//! Scene component transform composition, as Unreal computes it.
//!
//! `USceneComponent::CalcNewComponentToWorld` multiplies a component's relative transform by its
//! attach parent's world transform and then, for each `bAbsolute*` flag, copies that part back
//! from the relative transform. `FTransform::Multiply` has two paths: quaternion arithmetic when
//! every scale component is non-negative, and a matrix round trip when either transform is
//! mirrored. Both are reproduced here in double precision, which is what a UE 5 editor uses.
//!
//! Nothing here reads a package. Callers supply the relative transform and the parent's world
//! transform; [`crate::composed_world`] resolves those from saved exports.

use crate::saved_world::{SavedWorldQuaternion, SavedWorldRotator, SavedWorldVector};

/// `UE_SMALL_NUMBER`, the default tolerance of `FMatrix::RemoveScaling`.
const SMALL_NUMBER: f64 = 1.0e-8;
/// `UE_KINDA_SMALL_NUMBER`, the default tolerance of `FVector::IsNearlyZero`.
const KINDA_SMALL_NUMBER: f64 = 1.0e-4;
/// `SINGULARITY_THRESHOLD` of `FQuat4d::Rotator`.
const SINGULARITY_THRESHOLD: f64 = 0.499_999_5;

/// A translation, rotation and scale, Unreal's `FTransform`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComponentTransform {
    pub location: SavedWorldVector,
    pub rotation: SavedWorldQuaternion,
    pub scale: SavedWorldVector,
}

impl ComponentTransform {
    pub const IDENTITY: Self = Self {
        location: SavedWorldVector::ZERO,
        rotation: SavedWorldQuaternion {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        },
        scale: SavedWorldVector::ONE,
    };

    /// The transform a component's saved `RelativeLocation`, `RelativeRotation` and
    /// `RelativeScale3D` describe.
    #[must_use]
    pub fn from_relative(
        location: SavedWorldVector,
        rotation: SavedWorldRotator,
        scale: SavedWorldVector,
    ) -> Self {
        Self {
            location,
            rotation: SavedWorldQuaternion::from_rotator(rotation),
            scale,
        }
    }

    #[must_use]
    pub fn is_finite(self) -> bool {
        self.location.is_finite() && self.rotation.is_finite() && self.scale.is_finite()
    }

    /// `FTransform::TransformPosition`: scale, rotate, then translate a point.
    #[must_use]
    pub fn transform_position(self, point: SavedWorldVector) -> SavedWorldVector {
        self.rotation
            .rotate(self.scale.component_mul(point))
            .add(self.location)
    }
}

/// Which parts of a component's relative transform are already in world space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AbsoluteFlags {
    pub location: bool,
    pub rotation: bool,
    pub scale: bool,
}

/// `relative * parent`, Unreal's `FTransform::Multiply(Out, A = relative, B = parent)`.
#[must_use]
pub fn multiply(relative: ComponentTransform, parent: ComponentTransform) -> ComponentTransform {
    if any_negative(relative.scale) || any_negative(parent.scale) {
        return multiply_using_matrix_with_scale(relative, parent);
    }
    ComponentTransform {
        location: parent
            .rotation
            .rotate(parent.scale.component_mul(relative.location))
            .add(parent.location),
        rotation: parent.rotation.multiply(relative.rotation),
        scale: relative.scale.component_mul(parent.scale),
    }
}

/// A component's world transform under an attach parent:
/// `USceneComponent::CalcNewComponentToWorld` for a parent attached without a socket.
#[must_use]
pub fn compose_component_to_world(
    relative: ComponentTransform,
    parent: ComponentTransform,
    absolute: AbsoluteFlags,
) -> ComponentTransform {
    let mut world = multiply(relative, parent);
    if absolute.location {
        world.location = relative.location;
    }
    if absolute.rotation {
        world.rotation = relative.rotation;
    }
    if absolute.scale {
        world.scale = relative.scale;
    }
    world
}

/// `FQuat4d::Rotator`: pitch, yaw and roll in degrees.
#[must_use]
pub fn rotator_from_quaternion(q: SavedWorldQuaternion) -> SavedWorldRotator {
    let singularity_test = q.z * q.x - q.w * q.y;
    let yaw_y = 2.0 * (q.w * q.z + q.x * q.y);
    let yaw_x = 1.0 - 2.0 * (q.y * q.y + q.z * q.z);
    let to_degrees = 180.0 / std::f64::consts::PI;
    if singularity_test < -SINGULARITY_THRESHOLD {
        SavedWorldRotator {
            pitch: -90.0,
            yaw: normalize_axis(-2.0 * q.x.atan2(q.w) * to_degrees),
            roll: 0.0,
        }
    } else if singularity_test > SINGULARITY_THRESHOLD {
        SavedWorldRotator {
            pitch: 90.0,
            yaw: normalize_axis(2.0 * q.x.atan2(q.w) * to_degrees),
            roll: 0.0,
        }
    } else {
        SavedWorldRotator {
            pitch: (2.0 * singularity_test).asin() * to_degrees,
            yaw: yaw_y.atan2(yaw_x) * to_degrees,
            roll: (-2.0 * (q.w * q.x + q.y * q.z)).atan2(1.0 - 2.0 * (q.x * q.x + q.y * q.y))
                * to_degrees,
        }
    }
}

/// An origin, box half extent and sphere radius, Unreal's `FBoxSphereBounds`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxSphereBounds {
    pub origin: SavedWorldVector,
    pub box_extent: SavedWorldVector,
    pub sphere_radius: f64,
}

impl BoxSphereBounds {
    /// `FBoxSphereBounds::TransformBy(const FTransform&)`: the world bounds of local bounds.
    #[must_use]
    pub fn transform_by(self, transform: ComponentTransform) -> Self {
        let m = to_matrix_with_scale(transform);
        let column = |index: usize| {
            self.origin.x * m[0][index]
                + self.origin.y * m[1][index]
                + self.origin.z * m[2][index]
                + m[3][index]
        };
        let extent = |index: usize| {
            (self.box_extent.x * m[0][index]).abs()
                + (self.box_extent.y * m[1][index]).abs()
                + (self.box_extent.z * m[2][index]).abs()
        };
        let box_extent = SavedWorldVector {
            x: extent(0),
            y: extent(1),
            z: extent(2),
        };
        let column_square =
            |index: usize| m[0][index].powi(2) + m[1][index].powi(2) + m[2][index].powi(2);
        let max_radius = column_square(0).max(column_square(1)).max(column_square(2));
        let box_magnitude =
            (box_extent.x.powi(2) + box_extent.y.powi(2) + box_extent.z.powi(2)).sqrt();
        Self {
            origin: SavedWorldVector {
                x: column(0),
                y: column(1),
                z: column(2),
            },
            box_extent,
            sphere_radius: (max_radius.sqrt() * self.sphere_radius).min(box_magnitude),
        }
    }
}

/// `FRotator::NormalizeAxis`: an angle in (-180, 180].
fn normalize_axis(angle: f64) -> f64 {
    let mut angle = angle % 360.0;
    if angle < 0.0 {
        angle += 360.0;
    }
    if angle > 180.0 {
        angle -= 360.0;
    }
    angle
}

fn any_negative(scale: SavedWorldVector) -> bool {
    scale.x < 0.0 || scale.y < 0.0 || scale.z < 0.0
}

/// Row-major 4x4 matrix with the translation in row 3, as `FMatrix` stores it.
type Matrix = [[f64; 4]; 4];

/// `FTransform::ToMatrixWithScale`.
fn to_matrix_with_scale(transform: ComponentTransform) -> Matrix {
    let ComponentTransform {
        location: t,
        rotation: r,
        scale: s,
    } = transform;
    let x2 = r.x + r.x;
    let y2 = r.y + r.y;
    let z2 = r.z + r.z;
    let (xx2, yy2, zz2) = (r.x * x2, r.y * y2, r.z * z2);
    let (yz2, wx2) = (r.y * z2, r.w * x2);
    let (xy2, wz2) = (r.x * y2, r.w * z2);
    let (xz2, wy2) = (r.x * z2, r.w * y2);
    [
        [
            (1.0 - (yy2 + zz2)) * s.x,
            (xy2 + wz2) * s.x,
            (xz2 - wy2) * s.x,
            0.0,
        ],
        [
            (xy2 - wz2) * s.y,
            (1.0 - (xx2 + zz2)) * s.y,
            (yz2 + wx2) * s.y,
            0.0,
        ],
        [
            (xz2 + wy2) * s.z,
            (yz2 - wx2) * s.z,
            (1.0 - (xx2 + yy2)) * s.z,
            0.0,
        ],
        [t.x, t.y, t.z, 1.0],
    ]
}

fn matrix_multiply(a: &Matrix, b: &Matrix) -> Matrix {
    let mut out = [[0.0; 4]; 4];
    for (row, out_row) in out.iter_mut().enumerate() {
        for (column, cell) in out_row.iter_mut().enumerate() {
            *cell = (0..4).map(|k| a[row][k] * b[k][column]).sum();
        }
    }
    out
}

/// `FTransform::MultiplyUsingMatrixWithScale`, through
/// `ConstructTransformFromMatrixWithDesiredScale`.
fn multiply_using_matrix_with_scale(
    relative: ComponentTransform,
    parent: ComponentTransform,
) -> ComponentTransform {
    let desired_scale = relative.scale.component_mul(parent.scale);
    let mut m = matrix_multiply(
        &to_matrix_with_scale(relative),
        &to_matrix_with_scale(parent),
    );
    // FMatrix::RemoveScaling: a row shorter than the tolerance keeps its length.
    for row in m.iter_mut().take(3) {
        let square_sum = row[0] * row[0] + row[1] * row[1] + row[2] * row[2];
        let scale = if square_sum - SMALL_NUMBER >= 0.0 {
            1.0 / square_sum.sqrt()
        } else {
            1.0
        };
        row[0] *= scale;
        row[1] *= scale;
        row[2] *= scale;
    }
    // Put the mirrored axes back: FVector::GetSignVector is 1 for zero and positive values.
    let signs = [desired_scale.x, desired_scale.y, desired_scale.z];
    for (row, sign) in m.iter_mut().take(3).zip(signs) {
        let sign = if sign >= 0.0 { 1.0 } else { -1.0 };
        row[0] *= sign;
        row[1] *= sign;
        row[2] *= sign;
    }
    ComponentTransform {
        location: SavedWorldVector {
            x: m[3][0],
            y: m[3][1],
            z: m[3][2],
        },
        rotation: normalize(quaternion_from_matrix(&m)),
        scale: desired_scale,
    }
}

/// `FQuat(const FMatrix&)`, including the editor build's identity fallbacks for a matrix with a
/// collapsed axis or one whose rotation part is not unit length.
fn quaternion_from_matrix(m: &Matrix) -> SavedWorldQuaternion {
    const IDENTITY: SavedWorldQuaternion = ComponentTransform::IDENTITY.rotation;
    let axis_square =
        |row: usize| m[row][0] * m[row][0] + m[row][1] * m[row][1] + m[row][2] * m[row][2];
    let nearly_zero = |row: usize| {
        m[row][..3]
            .iter()
            .all(|value| value.abs() <= KINDA_SMALL_NUMBER)
    };
    if (0..3).any(nearly_zero) {
        return IDENTITY;
    }
    if (0..3).any(|row| (1.0 - axis_square(row)).abs() > KINDA_SMALL_NUMBER) {
        return IDENTITY;
    }
    let trace = m[0][0] + m[1][1] + m[2][2];
    if trace > 0.0 {
        let inverse = 1.0 / (trace + 1.0).sqrt();
        let s = 0.5 * inverse;
        return SavedWorldQuaternion {
            x: (m[1][2] - m[2][1]) * s,
            y: (m[2][0] - m[0][2]) * s,
            z: (m[0][1] - m[1][0]) * s,
            w: 0.5 * (1.0 / inverse),
        };
    }
    let mut i = 0;
    if m[1][1] > m[0][0] {
        i = 1;
    }
    if m[2][2] > m[i][i] {
        i = 2;
    }
    const NEXT: [usize; 3] = [1, 2, 0];
    let j = NEXT[i];
    let k = NEXT[j];
    let inverse = 1.0 / (m[i][i] - m[j][j] - m[k][k] + 1.0).sqrt();
    let s = 0.5 * inverse;
    let mut q = [0.0; 4];
    q[i] = 0.5 * (1.0 / inverse);
    q[3] = (m[j][k] - m[k][j]) * s;
    q[j] = (m[i][j] + m[j][i]) * s;
    q[k] = (m[i][k] + m[k][i]) * s;
    SavedWorldQuaternion {
        x: q[0],
        y: q[1],
        z: q[2],
        w: q[3],
    }
}

/// `FQuat::Normalize`: identity when the quaternion is too short to normalize.
fn normalize(q: SavedWorldQuaternion) -> SavedWorldQuaternion {
    let square_sum = q.x * q.x + q.y * q.y + q.z * q.z + q.w * q.w;
    if square_sum >= SMALL_NUMBER {
        let scale = 1.0 / square_sum.sqrt();
        SavedWorldQuaternion {
            x: q.x * scale,
            y: q.y * scale,
            z: q.z * scale,
            w: q.w * scale,
        }
    } else {
        ComponentTransform::IDENTITY.rotation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vector(x: f64, y: f64, z: f64) -> SavedWorldVector {
        SavedWorldVector { x, y, z }
    }

    fn rotator(pitch: f64, yaw: f64, roll: f64) -> SavedWorldRotator {
        SavedWorldRotator { pitch, yaw, roll }
    }

    fn close(actual: SavedWorldVector, expected: SavedWorldVector) {
        for (a, e) in [
            (actual.x, expected.x),
            (actual.y, expected.y),
            (actual.z, expected.z),
        ] {
            assert!((a - e).abs() < 1.0e-9, "{actual:?} != {expected:?}");
        }
    }

    #[test]
    fn child_follows_a_rotated_scaled_parent() {
        let parent = ComponentTransform::from_relative(
            vector(100.0, 0.0, 0.0),
            rotator(0.0, 90.0, 0.0),
            vector(2.0, 2.0, 2.0),
        );
        let child = ComponentTransform::from_relative(
            vector(10.0, 0.0, 0.0),
            rotator(0.0, 0.0, 0.0),
            vector(1.0, 3.0, 1.0),
        );
        let world = compose_component_to_world(child, parent, AbsoluteFlags::default());
        close(world.location, vector(100.0, 20.0, 0.0));
        close(world.scale, vector(2.0, 6.0, 2.0));
        let yaw = rotator_from_quaternion(world.rotation).yaw;
        assert!((yaw - 90.0).abs() < 1.0e-9);
    }

    #[test]
    fn absolute_flags_copy_the_relative_part() {
        let parent = ComponentTransform::from_relative(
            vector(100.0, 50.0, 0.0),
            rotator(0.0, 90.0, 0.0),
            vector(2.0, 2.0, 2.0),
        );
        let child = ComponentTransform::from_relative(
            vector(10.0, 0.0, 0.0),
            rotator(0.0, 45.0, 0.0),
            vector(3.0, 3.0, 3.0),
        );
        let world = compose_component_to_world(
            child,
            parent,
            AbsoluteFlags {
                location: false,
                rotation: true,
                scale: true,
            },
        );
        close(world.location, vector(100.0, 70.0, 0.0));
        close(world.scale, vector(3.0, 3.0, 3.0));
        assert_eq!(world.rotation, child.rotation);

        let world = compose_component_to_world(
            child,
            parent,
            AbsoluteFlags {
                location: true,
                rotation: false,
                scale: false,
            },
        );
        close(world.location, vector(10.0, 0.0, 0.0));
        close(world.scale, vector(6.0, 6.0, 6.0));
    }

    #[test]
    fn mirrored_parent_takes_the_matrix_path() {
        // A parent mirrored on X: a child 10 units along X lands at -10, and the composed scale
        // keeps the mirror while the rotation stays a proper rotation.
        let parent = ComponentTransform::from_relative(
            vector(0.0, 0.0, 0.0),
            rotator(0.0, 0.0, 0.0),
            vector(-1.0, 1.0, 1.0),
        );
        let child = ComponentTransform::from_relative(
            vector(10.0, 5.0, 0.0),
            rotator(0.0, 90.0, 0.0),
            vector(1.0, 1.0, 1.0),
        );
        let world = compose_component_to_world(child, parent, AbsoluteFlags::default());
        close(world.location, vector(-10.0, 5.0, 0.0));
        close(world.scale, vector(-1.0, 1.0, 1.0));
        // The composed transform maps the child's local points where matrix multiplication does.
        let local = vector(1.0, 2.0, 3.0);
        let through_child = parent.transform_position(child.transform_position(local));
        close(world.transform_position(local), through_child);
        let length = world.rotation.x.powi(2)
            + world.rotation.y.powi(2)
            + world.rotation.z.powi(2)
            + world.rotation.w.powi(2);
        assert!((length - 1.0).abs() < 1.0e-9);
    }

    #[test]
    fn mirrored_and_unmirrored_paths_agree_for_positive_scale() {
        let parent = ComponentTransform::from_relative(
            vector(30.0, -20.0, 10.0),
            rotator(15.0, 70.0, -35.0),
            vector(2.0, 2.0, 2.0),
        );
        let child = ComponentTransform::from_relative(
            vector(4.0, 5.0, 6.0),
            rotator(-20.0, 10.0, 80.0),
            vector(1.5, 1.5, 1.5),
        );
        let fast = multiply(child, parent);
        let matrix = multiply_using_matrix_with_scale(child, parent);
        close(fast.location, matrix.location);
        close(fast.scale, matrix.scale);
        let local = vector(1.0, 2.0, 3.0);
        close(
            fast.transform_position(local),
            matrix.transform_position(local),
        );
    }

    #[test]
    fn rotator_round_trips_through_a_quaternion() {
        let saved = rotator(30.0, -120.0, 45.0);
        let back = rotator_from_quaternion(SavedWorldQuaternion::from_rotator(saved));
        assert!((back.pitch - saved.pitch).abs() < 1.0e-9);
        assert!((back.yaw - saved.yaw).abs() < 1.0e-9);
        assert!((back.roll - saved.roll).abs() < 1.0e-9);
        let straight_up =
            rotator_from_quaternion(SavedWorldQuaternion::from_rotator(rotator(90.0, 30.0, 0.0)));
        assert_eq!(straight_up.pitch, 90.0);
        assert_eq!(straight_up.roll, 0.0);
    }
}
