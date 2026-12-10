//! Saved collision summaries of stock `UBodySetup` objects.
//!
//! Everything here is tagged-property data: `AggGeom`'s simple shapes, `CollisionTraceFlag`,
//! `bDoubleSidedGeometry` and the `DefaultInstance` body. A property the object didn't save keeps
//! the stock class default: `CTF_UseDefault` (BodySetupCore.cpp), the `Custom` collision profile
//! and `QueryAndPhysics` (BodyInstance.cpp), and `ECC_PhysicsBody`, which the `UBodySetup`
//! constructor sets (BodySetup.cpp). Array elements save every field. `CTF_UseDefault` resolves
//! to the project's `DefaultShapeComplexity`, which only the host knows.
use serde::Serialize;
use uasset_parser::asset::{AssetDecodeContext, AssetDecodeSession, DecodedAsset, DecodedUObject};
use uasset_parser::property::{NativeProperty, PropertyStream, PropertyValue};
use uasset_parser::{Package, PackageError};

use crate::decoded_exports::DecodedExports;

pub const BODY_SETUP_CLASS: &str = "/Script/Engine.BodySetup";
/// `ECollisionTraceFlag` in declaration order (BodySetupEnums.h).
pub const COLLISION_TRACE_FLAGS: [&str; 4] = [
    "CTF_UseDefault",
    "CTF_UseSimpleAndComplex",
    "CTF_UseSimpleAsComplex",
    "CTF_UseComplexAsSimple",
];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BodySetupsOutput {
    pub schema_version: u8,
    pub status: &'static str,
    pub path: String,
    pub body_setups: Vec<BodySetupSummary>,
    pub diagnostics: Vec<BodySetupDiagnostic>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BodySetupDiagnostic {
    pub object_path: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BodySetupSummary {
    pub object_path: String,
    pub collision_trace_flag: String,
    /// `collision_trace_flag`, with `CTF_UseDefault` resolved by the host-supplied project
    /// default; `None` when it is `CTF_UseDefault` and the host supplied none.
    pub effective_collision_trace_flag: Option<String>,
    pub double_sided: bool,
    pub collision_profile: String,
    /// A named profile's object type and collision come from the project's profile table when
    /// the body loads, so the saved values below may not be the ones in effect.
    pub profile_from_project: bool,
    pub collision_enabled: String,
    pub object_type: String,
    pub counts: ShapeCounts,
    pub shapes: Vec<CollisionShape>,
    pub coverage_gaps: Vec<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ShapeCounts {
    pub boxes: usize,
    pub spheres: usize,
    pub capsules: usize,
    pub convex: usize,
    pub tapered_capsules: usize,
    pub level_sets: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    Box,
    Sphere,
    Capsule,
    Convex,
    TaperedCapsule,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CollisionShape {
    pub kind: ShapeKind,
    pub name: String,
    pub contribute_to_mass: Option<bool>,
    pub collision_enabled: Option<String>,
    pub center: Option<[f64; 3]>,
    /// Pitch, yaw and roll in degrees.
    pub rotation: Option<[f64; 3]>,
    /// A box's full X, Y and Z extents.
    pub size: Option<[f64; 3]>,
    pub radius: Option<f64>,
    /// A tapered capsule's two radii.
    pub radii: Option<[f64; 2]>,
    pub length: Option<f64>,
    pub convex_vertices: Option<usize>,
    pub convex_indices: Option<usize>,
    pub bounds_min: Option<[f64; 3]>,
    pub bounds_max: Option<[f64; 3]>,
    pub translation: Option<[f64; 3]>,
}

pub fn inspect_body_setups_bytes(
    path: &str,
    bytes: &[u8],
    default_shape_complexity: Option<&str>,
) -> Result<BodySetupsOutput, PackageError> {
    let package = Package::parse(bytes)?;
    Ok(inspect_body_setups_from_package(
        path,
        &package,
        bytes,
        None,
        default_shape_complexity,
    ))
}

pub fn inspect_body_setups_from_package(
    path: &str,
    package: &Package,
    bytes: &[u8],
    cache: Option<&DecodedExports>,
    default_shape_complexity: Option<&str>,
) -> BodySetupsOutput {
    let mut assets = Vec::new();
    let mut diagnostics = Vec::new();
    let context = AssetDecodeContext {
        property_filter: None,
        source: bytes,
        package,
        schemas: uasset_parser::schema::embedded_source_model(),
    };
    let mut decoder = AssetDecodeSession::new(&context);
    for index in body_setup_exports(package) {
        let export = &package.exports[index];
        let decoded = DecodedExports::decode_with_session(cache, index, export, &mut decoder);
        if let Err(error) = &*decoded {
            diagnostics.push(BodySetupDiagnostic {
                object_path: export.object_path.to_string(),
                message: error.to_string(),
            });
        } else if let Some(asset) = decoded.into_asset() {
            assets.push(asset);
        }
    }
    let body_setups = project_body_setups(package, &assets, default_shape_complexity);
    let partial = !diagnostics.is_empty()
        || body_setups
            .iter()
            .any(|body| !body.coverage_gaps.is_empty());
    BodySetupsOutput {
        schema_version: 1,
        status: if partial { "partial" } else { "complete" },
        path: path.into(),
        body_setups,
        diagnostics,
    }
}

/// The exports [`inspect_body_setups_from_package`] decodes, in export order: the stock body
/// setups the projection reads, chosen from the header alone. Every other export (the mesh, its
/// materials and import data) is never decoded, so a host can skip a package that has none and
/// read a matching one only through the end of these exports.
#[must_use]
pub fn body_setup_exports(package: &Package) -> Vec<usize> {
    package
        .exports
        .iter()
        .enumerate()
        .filter(|(_, export)| {
            export
                .class_path
                .as_ref()
                .is_some_and(|class| class.as_str() == BODY_SETUP_CLASS)
        })
        .map(|(index, _)| index)
        .collect()
}

pub fn project_body_setups(
    package: &Package,
    assets: &[DecodedAsset],
    default_shape_complexity: Option<&str>,
) -> Vec<BodySetupSummary> {
    assets
        .iter()
        .filter_map(|asset| match asset {
            DecodedAsset::UObject(object) if object.class_path.as_str() == BODY_SETUP_CLASS => {
                Some(object)
            }
            _ => None,
        })
        .map(|object| project(package, object, default_shape_complexity))
        .collect()
}

struct Reader<'a> {
    package: &'a Package,
    gaps: Vec<String>,
}

impl Reader<'_> {
    fn get<'s>(&self, stream: &'s PropertyStream, name: &str) -> Option<&'s PropertyValue> {
        stream
            .records
            .iter()
            .find(|record| {
                record.array_index == 0 && self.package.resolve_name_str(record.name) == Some(name)
            })
            .map(|record| &record.value)
    }

    /// An enum's member name without its `Enum::` qualifier.
    fn enumeration(&mut self, stream: &PropertyStream, name: &str, path: &str) -> Option<String> {
        match self.get(stream, name)? {
            PropertyValue::Enum(value) | PropertyValue::Name(value) => {
                let text = self.package.resolve_name(*value)?;
                Some(text.rsplit("::").next().unwrap_or(&text).to_owned())
            }
            _ => {
                self.gaps.push(path.to_owned());
                None
            }
        }
    }

    fn name(&self, stream: &PropertyStream, name: &str) -> Option<String> {
        match self.get(stream, name)? {
            PropertyValue::Name(value) => self.package.resolve_name(*value),
            _ => None,
        }
    }

    fn boolean(&self, stream: &PropertyStream, name: &str) -> Option<bool> {
        match self.get(stream, name)? {
            PropertyValue::Bool(value) => Some(*value),
            _ => None,
        }
    }

    fn number(&self, stream: &PropertyStream, name: &str) -> Option<f64> {
        match self.get(stream, name)? {
            PropertyValue::Float(value) => Some(f64::from(*value)),
            PropertyValue::Double(value) => Some(*value),
            _ => None,
        }
    }

    fn vector(&self, stream: &PropertyStream, name: &str) -> Option<[f64; 3]> {
        match self.get(stream, name)? {
            PropertyValue::Vector(value) => Some([value.x, value.y, value.z]),
            PropertyValue::Struct(inner) => Some([
                self.number(inner, "X")?,
                self.number(inner, "Y")?,
                self.number(inner, "Z")?,
            ]),
            _ => None,
        }
    }

    fn rotator(&self, stream: &PropertyStream, name: &str) -> Option<[f64; 3]> {
        match self.get(stream, name)? {
            PropertyValue::Rotator(value) => Some([value.pitch, value.yaw, value.roll]),
            _ => None,
        }
    }

    fn structure<'s>(&self, stream: &'s PropertyStream, name: &str) -> Option<&'s PropertyStream> {
        match self.get(stream, name)? {
            PropertyValue::Struct(inner) => Some(inner),
            _ => None,
        }
    }

    fn elements<'s>(&mut self, stream: &'s PropertyStream, name: &str) -> Vec<&'s PropertyStream> {
        match self.get(stream, name) {
            None => Vec::new(),
            Some(PropertyValue::Array(values)) => values
                .iter()
                .filter_map(|value| match value {
                    PropertyValue::Struct(inner) => Some(inner.as_ref()),
                    _ => {
                        self.gaps.push(format!("AggGeom.{name}"));
                        None
                    }
                })
                .collect(),
            Some(_) => {
                self.gaps.push(format!("AggGeom.{name}"));
                Vec::new()
            }
        }
    }

    fn shape(&mut self, kind: ShapeKind, element: &PropertyStream) -> CollisionShape {
        CollisionShape {
            kind,
            name: self
                .name(element, "Name")
                .unwrap_or_else(|| "None".to_owned()),
            contribute_to_mass: self.boolean(element, "bContributeToMass"),
            collision_enabled: self.enumeration(
                element,
                "CollisionEnabled",
                "AggGeom.CollisionEnabled",
            ),
            center: self.vector(element, "Center"),
            rotation: self.rotator(element, "Rotation"),
            size: None,
            radius: None,
            radii: None,
            length: None,
            convex_vertices: None,
            convex_indices: None,
            bounds_min: None,
            bounds_max: None,
            translation: None,
        }
    }
}

fn project(
    package: &Package,
    object: &DecodedUObject,
    default_shape_complexity: Option<&str>,
) -> BodySetupSummary {
    let mut reader = Reader {
        package,
        gaps: Vec::new(),
    };
    let properties = &object.properties;
    let collision_trace_flag = reader
        .enumeration(properties, "CollisionTraceFlag", "CollisionTraceFlag")
        .unwrap_or_else(|| COLLISION_TRACE_FLAGS[0].to_owned());
    let effective_collision_trace_flag = if collision_trace_flag == COLLISION_TRACE_FLAGS[0] {
        default_shape_complexity.map(str::to_owned)
    } else {
        Some(collision_trace_flag.clone())
    };
    let instance = reader.structure(properties, "DefaultInstance");
    let collision_profile = instance
        .and_then(|instance| reader.name(instance, "CollisionProfileName"))
        .unwrap_or_else(|| "Custom".to_owned());
    let collision_enabled = instance
        .and_then(|instance| {
            reader.enumeration(
                instance,
                "CollisionEnabled",
                "DefaultInstance.CollisionEnabled",
            )
        })
        .unwrap_or_else(|| "QueryAndPhysics".to_owned());
    let object_type = instance
        .and_then(|instance| {
            reader.enumeration(instance, "ObjectType", "DefaultInstance.ObjectType")
        })
        .unwrap_or_else(|| "ECC_PhysicsBody".to_owned());
    let mut shapes = Vec::new();
    let mut counts = ShapeCounts::default();
    if let Some(geometry) = reader.structure(properties, "AggGeom") {
        for element in reader.elements(geometry, "BoxElems") {
            let mut shape = reader.shape(ShapeKind::Box, element);
            shape.size = Some([
                reader.number(element, "X").unwrap_or(0.0),
                reader.number(element, "Y").unwrap_or(0.0),
                reader.number(element, "Z").unwrap_or(0.0),
            ]);
            shapes.push(shape);
            counts.boxes += 1;
        }
        for element in reader.elements(geometry, "SphereElems") {
            let mut shape = reader.shape(ShapeKind::Sphere, element);
            shape.radius = reader.number(element, "Radius");
            shapes.push(shape);
            counts.spheres += 1;
        }
        for element in reader.elements(geometry, "SphylElems") {
            let mut shape = reader.shape(ShapeKind::Capsule, element);
            shape.radius = reader.number(element, "Radius");
            shape.length = reader.number(element, "Length");
            shapes.push(shape);
            counts.capsules += 1;
        }
        for element in reader.elements(geometry, "ConvexElems") {
            let mut shape = reader.shape(ShapeKind::Convex, element);
            let length = |name| match reader.get(element, name) {
                Some(PropertyValue::Array(values)) => Some(values.len()),
                _ => Some(0),
            };
            shape.convex_vertices = length("VertexData");
            shape.convex_indices = length("IndexData");
            // FBox serializes natively: Min, Max and IsValid.
            if let Some(PropertyValue::NativeStruct { fields }) = reader.get(element, "ElemBox") {
                shape.bounds_min = native_vector(fields, "Min");
                shape.bounds_max = native_vector(fields, "Max");
            }
            shape.translation = reader
                .structure(element, "Transform")
                .and_then(|transform| reader.vector(transform, "Translation"));
            shapes.push(shape);
            counts.convex += 1;
        }
        for element in reader.elements(geometry, "TaperedCapsuleElems") {
            let mut shape = reader.shape(ShapeKind::TaperedCapsule, element);
            shape.radii = reader
                .number(element, "Radius0")
                .zip(reader.number(element, "Radius1"))
                .map(|(first, second)| [first, second]);
            shape.length = reader.number(element, "Length");
            shapes.push(shape);
            counts.tapered_capsules += 1;
        }
        counts.level_sets = reader.elements(geometry, "LevelSetElems").len();
    }
    BodySetupSummary {
        object_path: object.object_path.to_string(),
        effective_collision_trace_flag,
        collision_trace_flag,
        double_sided: reader
            .boolean(properties, "bDoubleSidedGeometry")
            .unwrap_or(false),
        profile_from_project: collision_profile != "Custom",
        collision_profile,
        collision_enabled,
        object_type,
        counts,
        shapes,
        coverage_gaps: reader.gaps,
    }
}

fn native_vector(fields: &[NativeProperty], name: &str) -> Option<[f64; 3]> {
    let PropertyValue::NativeStruct { fields } =
        &fields.iter().find(|field| field.name == name)?.value
    else {
        return None;
    };
    let component = |axis: &str| match fields.iter().find(|field| field.name == axis)?.value {
        PropertyValue::Double(value) => Some(value),
        PropertyValue::Float(value) => Some(f64::from(value)),
        _ => None,
    };
    Some([component("X")?, component("Y")?, component("Z")?])
}
