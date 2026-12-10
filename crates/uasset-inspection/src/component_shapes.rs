//! World-space box, sphere and capsule components.
//!
//! The scaled extents are `UBoxComponent::GetScaledBoxExtent`,
//! `USphereComponent::GetScaledSphereRadius` and `UCapsuleComponent::GetScaledCapsuleSize`; the
//! bounds are each class's `CalcBounds`. Which shape a component is comes from its class: the
//! engine's three shape classes, their engine subclasses, and whatever the host adds for the
//! project's own native subclasses, which a saved package cannot describe.

use uasset_parser::property::PropertyValue;

use crate::archetype::{ArchetypeResolver, ClassRef, ObjectHandle, Resolved};
use crate::component_transform::{BoxSphereBounds, ComponentTransform};
use crate::composed_world::{FieldSource, TransformIssue, default_source};
use crate::saved_world::SavedWorldVector;

/// The properties this module reads; pass them to
/// [`ArchetypeResolver::with_properties`] with
/// [`crate::composed_world::TRANSFORM_PROPERTIES`].
pub const SHAPE_PROPERTIES: [&str; 4] = [
    "BoxExtent",
    "SphereRadius",
    "CapsuleRadius",
    "CapsuleHalfHeight",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShapeKind {
    Box,
    Sphere,
    Capsule,
}

impl ShapeKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Box => "box",
            Self::Sphere => "sphere",
            Self::Capsule => "capsule",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "box" => Some(Self::Box),
            "sphere" => Some(Self::Sphere),
            "capsule" => Some(Self::Capsule),
            _ => None,
        }
    }
}

/// The shape of one of the engine's own shape component classes.
#[must_use]
pub fn engine_shape_class(class_path: &str) -> Option<ShapeKind> {
    match class_path {
        "/Script/Engine.BoxComponent" => Some(ShapeKind::Box),
        "/Script/Engine.SphereComponent" | "/Script/Engine.DrawSphereComponent" => {
            Some(ShapeKind::Sphere)
        }
        "/Script/Engine.CapsuleComponent" => Some(ShapeKind::Capsule),
        _ => None,
    }
}

/// The shape of a component class: its first native class, looked up in the engine's shape
/// classes and then in `native_shapes`, the host's `(class path, shape)` list for the project's
/// native subclasses.
pub fn shape_of_class(
    resolver: &ArchetypeResolver<'_>,
    class: &ClassRef,
    native_shapes: &[(String, ShapeKind)],
) -> Option<ShapeKind> {
    let native = resolver.native_base(class);
    let ClassRef::Native(path) = &native else {
        return None;
    };
    native_shape_class(path, native_shapes)
}

/// The shape of a native class: an engine shape class, else one of the host's `native_shapes`.
#[must_use]
pub fn native_shape_class(
    class_path: &str,
    native_shapes: &[(String, ShapeKind)],
) -> Option<ShapeKind> {
    engine_shape_class(class_path).or_else(|| {
        native_shapes
            .iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(class_path))
            .map(|(_, shape)| *shape)
    })
}

/// A shape's size before and after its component's scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeExtent {
    /// `BoxExtent`: half extents on each axis.
    Box {
        unscaled: SavedWorldVector,
        scaled: SavedWorldVector,
    },
    Sphere {
        unscaled_radius: f64,
        scaled_radius: f64,
    },
    Capsule {
        unscaled_radius: f64,
        unscaled_half_height: f64,
        scaled_radius: f64,
        scaled_half_height: f64,
    },
}

/// A shape component placed in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeVolume {
    pub kind: ShapeKind,
    pub extent: ShapeExtent,
    /// Where the size came from. A capsule reports the weaker of its two fields.
    pub extent_source: FieldSource,
    /// The component's `CalcBounds` in world space.
    pub bounds: BoxSphereBounds,
}

impl ShapeVolume {
    /// Whether a world point is inside the shape. With `z` absent only the footprint on the XY
    /// plane of the shape's own frame is tested.
    #[must_use]
    pub fn contains(&self, world: ComponentTransform, x: f64, y: f64, z: Option<f64>) -> bool {
        let offset = SavedWorldVector {
            x: x - world.location.x,
            y: y - world.location.y,
            z: z.map_or(0.0, |z| z - world.location.z),
        };
        let inverse = crate::saved_world::SavedWorldQuaternion {
            x: -world.rotation.x,
            y: -world.rotation.y,
            z: -world.rotation.z,
            w: world.rotation.w,
        };
        let local = inverse.rotate(offset);
        match self.extent {
            ShapeExtent::Box { scaled, .. } => {
                local.x.abs() <= scaled.x.abs()
                    && local.y.abs() <= scaled.y.abs()
                    && (z.is_none() || local.z.abs() <= scaled.z.abs())
            }
            ShapeExtent::Sphere { scaled_radius, .. } => {
                let depth = if z.is_some() { local.z * local.z } else { 0.0 };
                local.x * local.x + local.y * local.y + depth <= scaled_radius * scaled_radius
            }
            ShapeExtent::Capsule {
                scaled_radius,
                scaled_half_height,
                ..
            } => {
                let radius = scaled_radius.abs();
                let flat = local.x * local.x + local.y * local.y;
                if z.is_none() {
                    return flat <= radius * radius;
                }
                let segment = (scaled_half_height.abs() - radius).max(0.0);
                let beyond = (local.z.abs() - segment).max(0.0);
                flat + beyond * beyond <= radius * radius
            }
        }
    }
}

/// The size and world bounds of a shape component whose world transform is `world`.
pub fn shape_volume(
    resolver: &mut ArchetypeResolver<'_>,
    component: &ObjectHandle,
    kind: ShapeKind,
    world: ComponentTransform,
) -> Result<ShapeVolume, TransformIssue> {
    let scale = world.scale;
    let zero = SavedWorldVector::ZERO;
    match kind {
        ShapeKind::Box => {
            let (unscaled, extent_source) = match resolver.resolve(component, "BoxExtent") {
                Resolved::Saved(saved) => (
                    match &saved.value {
                        PropertyValue::Vector(value) => value.into(),
                        _ => vector(32.0, 32.0, 32.0),
                    },
                    FieldSource::Saved { depth: saved.depth },
                ),
                other => (vector(32.0, 32.0, 32.0), default_source(other)?),
            };
            Ok(ShapeVolume {
                kind,
                extent: ShapeExtent::Box {
                    unscaled,
                    scaled: unscaled.component_mul(scale),
                },
                extent_source,
                bounds: BoxSphereBounds {
                    origin: zero,
                    box_extent: unscaled,
                    // FBoxSphereBounds(FBox) takes the box's half diagonal as its radius.
                    sphere_radius: (unscaled.x.powi(2) + unscaled.y.powi(2) + unscaled.z.powi(2))
                        .sqrt(),
                }
                .transform_by(world),
            })
        }
        ShapeKind::Sphere => {
            let (unscaled_radius, extent_source) =
                scalar(resolver, component, "SphereRadius", 32.0)?;
            let shape_scale = scale.x.abs().min(scale.y.abs()).min(scale.z.abs());
            Ok(ShapeVolume {
                kind,
                extent: ShapeExtent::Sphere {
                    unscaled_radius,
                    scaled_radius: unscaled_radius * shape_scale,
                },
                extent_source,
                bounds: BoxSphereBounds {
                    origin: zero,
                    box_extent: vector(unscaled_radius, unscaled_radius, unscaled_radius),
                    sphere_radius: unscaled_radius,
                }
                .transform_by(world),
            })
        }
        ShapeKind::Capsule => {
            let (unscaled_radius, radius_source) =
                scalar(resolver, component, "CapsuleRadius", 22.0)?;
            let (saved_half_height, height_source) =
                scalar(resolver, component, "CapsuleHalfHeight", 44.0)?;
            // UCapsuleComponent::PostLoad keeps the half height at least the radius.
            let unscaled_half_height = saved_half_height.max(unscaled_radius).max(0.0);
            let extent_source = weaker(radius_source, height_source);
            Ok(ShapeVolume {
                kind,
                extent: ShapeExtent::Capsule {
                    unscaled_radius,
                    unscaled_half_height,
                    scaled_radius: unscaled_radius * scale.x.min(scale.y),
                    scaled_half_height: unscaled_half_height * scale.z,
                },
                extent_source,
                bounds: BoxSphereBounds {
                    origin: zero,
                    box_extent: vector(unscaled_radius, unscaled_radius, unscaled_half_height),
                    sphere_radius: unscaled_half_height,
                }
                .transform_by(world),
            })
        }
    }
}

fn vector(x: f64, y: f64, z: f64) -> SavedWorldVector {
    SavedWorldVector { x, y, z }
}

fn scalar(
    resolver: &mut ArchetypeResolver<'_>,
    component: &ObjectHandle,
    name: &str,
    class_default: f64,
) -> Result<(f64, FieldSource), TransformIssue> {
    match resolver.resolve(component, name) {
        Resolved::Saved(saved) => Ok((
            match saved.value {
                PropertyValue::Float(value) => f64::from(value),
                PropertyValue::Double(value) => value,
                _ => class_default,
            },
            FieldSource::Saved { depth: saved.depth },
        )),
        other => Ok((class_default, default_source(other)?)),
    }
}

/// The less certain of two sources: a native constructor's value over a class default over a
/// saved value.
fn weaker(left: FieldSource, right: FieldSource) -> FieldSource {
    let rank = |source: FieldSource| match source {
        FieldSource::Saved { .. } => 0,
        FieldSource::ClassDefault => 1,
        FieldSource::NativeConstructor => 2,
    };
    if rank(right) > rank(left) {
        right
    } else {
        left
    }
}
