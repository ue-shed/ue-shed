//! Saved morph target deltas checked against the UE 5.7/5.8 morph delta codec.
//!
//! `UE::MorphTargetVertexCodec::Encode` (MorphTargetVertexCodec.cpp) quantizes each position
//! component to a 28-bit signed cell of `ComputePositionPrecision(tolerance)` and each tangent
//! component to a 16-bit signed cell of `ComputeTangentPrecision()`, clamping values outside the
//! range, and drops a delta whose quantized position and tangent are both zero. The tolerance is
//! the owning skeletal mesh LOD's `MorphTargetPositionErrorTolerance`. UE 4.27's half-float rule
//! isn't modeled: these engines no longer store half-float deltas.
use serde::Serialize;
use std::collections::HashMap;
use uasset_parser::asset::{
    AssetDecodeContext, AssetDecodeSession, DecodedAsset, DecodedUObject, saved_native_class,
};
use uasset_parser::package::{Export, PackageIndex};
use uasset_parser::property::{NativeProperty, PropertyStream, PropertyValue};
use uasset_parser::{Package, PackageError};

use crate::decoded_exports::DecodedExports;

const MORPH_TARGET_CLASS: &str = "/Script/Engine.MorphTarget";
const SKELETAL_MESH_CLASS: &str = "/Script/Engine.SkeletalMesh";
const POSITION_MIN: f32 = -134_217_728.0;
const POSITION_MAX: f32 = 134_217_720.0;
const TANGENT_MIN: f32 = -32_768.0;
const TANGENT_MAX: f32 = 32_767.0;
/// `FSkeletalMeshLODInfo::MorphTargetPositionErrorTolerance`'s default (SkinnedAssetCommon.h).
pub const DEFAULT_POSITION_TOLERANCE: f32 = 20.0;
/// `FMorphTargetImportedSourceFileInfo::GeneratedByEnginePrefix`; loading moves it to the flag.
const GENERATED_BY_ENGINE_PREFIX: &str = "GeneratedByEngine_";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MorphTargetsOutput {
    pub schema_version: u8,
    pub status: &'static str,
    pub path: String,
    pub morph_targets: Vec<MorphTargetSummary>,
    pub diagnostics: Vec<MorphTargetDiagnostic>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MorphTargetDiagnostic {
    pub object_path: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MorphTargetSummary {
    pub object_path: String,
    /// The saved `BaseSkelMesh` reference, when this object saved it.
    pub base_skeletal_mesh: Option<String>,
    pub lods: Vec<MorphTargetLod>,
    /// The morph target's native records weren't decoded (an older or cooked layout).
    pub undecoded: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToleranceSource {
    /// The base skeletal mesh in this package saved the LOD's tolerance.
    SkeletalMesh,
    /// The base skeletal mesh in this package saved the LOD without the field: the default.
    SkeletalMeshDefault,
    /// The base skeletal mesh isn't in this package; the host-supplied value was used.
    Host,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MorphTargetLod {
    pub index: usize,
    pub deltas: usize,
    pub base_mesh_vertices: i64,
    pub section_indices: Vec<i64>,
    /// After the engine's load-time fix-up of the generated-by-engine source prefix.
    pub generated_by_engine: bool,
    pub source_filename: String,
    pub position_tolerance: f32,
    pub tolerance_source: ToleranceSource,
    pub position_precision: f32,
    pub tangent_precision: f32,
    /// Deltas whose position the codec clamps, by source vertex index.
    pub position_clamped: Vec<u64>,
    /// Deltas whose tangent the codec clamps, by source vertex index.
    pub tangent_clamped: Vec<u64>,
    /// Deltas the codec drops because both quantize to zero, by source vertex index.
    pub dropped: Vec<u64>,
}

/// `ComputePositionPrecision`, in the engine's single-precision order.
pub fn position_precision(tolerance: f32) -> f32 {
    tolerance * 2.0 * 1e-6 * 100.0
}

/// `ComputeTangentPrecision`.
pub fn tangent_precision() -> f32 {
    1.0 / 2048.0
}

/// What `Encode` does to one delta component: its scaled value, whether it clamps, and its cell.
fn quantize(value: f32, reciprocal: f32, min: f32, max: f32) -> (bool, i64) {
    let scaled = value * reciprocal;
    let clamped = scaled < min || scaled > max;
    // FMath::RoundToInt(float) is FloorToInt(F + 0.5f).
    (clamped, (scaled.clamp(min, max) + 0.5).floor() as i64)
}

pub fn inspect_morph_targets_bytes(
    path: &str,
    bytes: &[u8],
    host_tolerance: f32,
) -> Result<MorphTargetsOutput, PackageError> {
    let package = Package::parse(bytes)?;
    Ok(inspect_morph_targets_from_package(
        path,
        &package,
        bytes,
        None,
        host_tolerance,
    ))
}

pub fn inspect_morph_targets_from_package(
    path: &str,
    package: &Package,
    bytes: &[u8],
    cache: Option<&DecodedExports>,
    host_tolerance: f32,
) -> MorphTargetsOutput {
    let mut assets = Vec::new();
    let mut diagnostics = Vec::new();
    let context = AssetDecodeContext {
        property_filter: None,
        source: bytes,
        package,
        schemas: uasset_parser::schema::embedded_source_model(),
    };
    let mut decoder = AssetDecodeSession::new(&context);
    for index in morph_target_exports(package) {
        let export = &package.exports[index];
        let decoded = DecodedExports::decode_with_session(cache, index, export, &mut decoder);
        if let Err(error) = &*decoded {
            diagnostics.push(MorphTargetDiagnostic {
                object_path: export.object_path.to_string(),
                message: error.to_string(),
            });
        } else if let Some(asset) = decoded.into_asset() {
            assets.push(asset);
        }
    }
    let morph_targets = project_morph_targets(package, &assets, host_tolerance);
    let partial = !diagnostics.is_empty() || morph_targets.iter().any(|morph| morph.undecoded);
    MorphTargetsOutput {
        schema_version: 1,
        status: if partial { "partial" } else { "complete" },
        path: path.into(),
        morph_targets,
        diagnostics,
    }
}

/// The exports [`inspect_morph_targets_from_package`] decodes, in export order, chosen from the
/// header alone: the morph targets the projection keeps and, only when there is one, the
/// skeletal meshes whose `LODInfo` can give a morph its tolerance (every export whose class is a
/// `USkeletalMesh`, directly or through saved Blueprint-generated classes, and each morph's
/// outer). Nothing is decoded in a package without morph targets.
#[must_use]
pub fn morph_target_exports(package: &Package) -> Vec<usize> {
    use uasset_parser::schema::SchemaProvider;
    let schemas = uasset_parser::schema::embedded_source_model();
    let class_is = |export: &Export, base: &str| {
        export
            .class_path
            .as_ref()
            .is_some_and(|class| schemas.class_is_a_str(class.as_str(), base))
    };
    let morphs: Vec<bool> = package
        .exports
        .iter()
        .map(|export| class_is(export, MORPH_TARGET_CLASS))
        .collect();
    if !morphs.contains(&true) {
        return Vec::new();
    }
    let mut keep = morphs.clone();
    for (index, export) in package.exports.iter().enumerate() {
        if class_is(export, SKELETAL_MESH_CLASS)
            || saved_native_class(package, export)
                .is_some_and(|class| schemas.class_is_a_str(class, SKELETAL_MESH_CLASS))
        {
            keep[index] = true;
        }
        if morphs[index]
            && let PackageIndex::Export(outer) = export.outer_index
            && let Some(slot) = keep.get_mut(outer as usize)
        {
            *slot = true;
        }
    }
    keep.iter()
        .enumerate()
        .filter_map(|(index, keep)| keep.then_some(index))
        .collect()
}

pub fn project_morph_targets(
    package: &Package,
    assets: &[DecodedAsset],
    host_tolerance: f32,
) -> Vec<MorphTargetSummary> {
    let schemas = uasset_parser::schema::embedded_source_model();
    let objects: HashMap<&str, &DecodedUObject> = assets
        .iter()
        .filter_map(|asset| match asset {
            DecodedAsset::UObject(object) => Some((object.object_path.as_str(), object)),
            _ => None,
        })
        .collect();
    let mut morphs: Vec<_> = objects
        .values()
        .filter(|object| {
            use uasset_parser::schema::SchemaProvider;
            schemas.class_is_a_str(object.class_path.as_str(), MORPH_TARGET_CLASS)
        })
        .map(|object| project(package, object, &objects, host_tolerance))
        .collect();
    morphs.sort_by(|a, b| a.object_path.cmp(&b.object_path));
    morphs
}

fn project(
    package: &Package,
    object: &DecodedUObject,
    objects: &HashMap<&str, &DecodedUObject>,
    host_tolerance: f32,
) -> MorphTargetSummary {
    let base_skeletal_mesh =
        property(package, &object.properties, "BaseSkelMesh").and_then(|value| match value {
            PropertyValue::ObjectRef(index) => package.resolve_index_str(*index).map(str::to_owned),
            _ => None,
        });
    let mesh_lods = base_skeletal_mesh
        .as_deref()
        .and_then(|path| objects.get(path))
        .map(
            |mesh| match property(package, &mesh.properties, "LODInfo") {
                Some(PropertyValue::Array(lods)) => lods.as_slice(),
                _ => &[],
            },
        );
    let mut summary = MorphTargetSummary {
        object_path: object.object_path.to_string(),
        base_skeletal_mesh,
        lods: Vec::new(),
        undecoded: false,
    };
    let models = match object.native_data.as_deref() {
        Some(PropertyValue::NativeStruct { fields }) => match find(fields, "MorphLODModels") {
            Some(PropertyValue::Array(models)) => models,
            _ => {
                summary.undecoded = true;
                return summary;
            }
        },
        _ => {
            summary.undecoded = true;
            return summary;
        }
    };
    for (index, model) in models.iter().enumerate() {
        let PropertyValue::NativeStruct { fields } = model else {
            continue;
        };
        let (position_tolerance, tolerance_source) = match mesh_lods {
            Some(lods) => match lods.get(index) {
                Some(PropertyValue::Struct(lod)) => {
                    match property(package, lod, "MorphTargetPositionErrorTolerance") {
                        Some(PropertyValue::Float(value)) => {
                            (*value, ToleranceSource::SkeletalMesh)
                        }
                        _ => (
                            DEFAULT_POSITION_TOLERANCE,
                            ToleranceSource::SkeletalMeshDefault,
                        ),
                    }
                }
                _ => (host_tolerance, ToleranceSource::Host),
            },
            None => (host_tolerance, ToleranceSource::Host),
        };
        summary
            .lods
            .push(lod(index, fields, position_tolerance, tolerance_source));
    }
    summary
}

fn lod(
    index: usize,
    fields: &[NativeProperty],
    position_tolerance: f32,
    tolerance_source: ToleranceSource,
) -> MorphTargetLod {
    let position_precision = position_precision(position_tolerance);
    let tangent_precision = tangent_precision();
    let position_reciprocal = 1.0 / position_precision;
    let tangent_reciprocal = 1.0 / tangent_precision;
    let mut source_filename = match find(fields, "SourceFilename") {
        Some(PropertyValue::String(value)) => value.clone(),
        _ => String::new(),
    };
    let mut generated_by_engine = matches!(
        find(fields, "GeneratedByEngine"),
        Some(PropertyValue::Bool(true))
    );
    // MorphTarget.cpp: loading moves a generated-by-engine source prefix to the flag.
    if source_filename.starts_with(GENERATED_BY_ENGINE_PREFIX) {
        generated_by_engine = true;
        source_filename.clear();
    }
    let mut record = MorphTargetLod {
        index,
        deltas: 0,
        base_mesh_vertices: match find(fields, "NumBaseMeshVerts") {
            Some(PropertyValue::Int(value)) => *value,
            _ => 0,
        },
        section_indices: match find(fields, "SectionIndices") {
            Some(PropertyValue::Array(values)) => values
                .iter()
                .filter_map(|value| match value {
                    PropertyValue::Int(value) => Some(*value),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        },
        generated_by_engine,
        source_filename,
        position_tolerance,
        tolerance_source,
        position_precision,
        tangent_precision,
        position_clamped: Vec::new(),
        tangent_clamped: Vec::new(),
        dropped: Vec::new(),
    };
    let Some(PropertyValue::Array(vertices)) = find(fields, "Vertices") else {
        return record;
    };
    record.deltas = vertices.len();
    for vertex in vertices {
        let PropertyValue::NativeStruct { fields: vertex } = vertex else {
            continue;
        };
        let (
            Some(PropertyValue::Vector(position)),
            Some(PropertyValue::Vector(tangent)),
            Some(PropertyValue::UInt(source)),
        ) = (
            find(vertex, "PositionDelta"),
            find(vertex, "TangentZDelta"),
            find(vertex, "SourceIdx"),
        )
        else {
            continue;
        };
        // The saved components are single precision; the parser widened them exactly.
        let position = [position.x, position.y, position.z].map(|value| {
            quantize(
                value as f32,
                position_reciprocal,
                POSITION_MIN,
                POSITION_MAX,
            )
        });
        let tangent = [tangent.x, tangent.y, tangent.z]
            .map(|value| quantize(value as f32, tangent_reciprocal, TANGENT_MIN, TANGENT_MAX));
        if position.iter().any(|(clamped, _)| *clamped) {
            record.position_clamped.push(*source);
        }
        if tangent.iter().any(|(clamped, _)| *clamped) {
            record.tangent_clamped.push(*source);
        }
        if position.iter().chain(&tangent).all(|(_, cell)| *cell == 0) {
            record.dropped.push(*source);
        }
    }
    record
}

fn find<'a>(fields: &'a [NativeProperty], name: &str) -> Option<&'a PropertyValue> {
    fields
        .iter()
        .find(|field| field.name == name)
        .map(|field| &field.value)
}

fn property<'a>(
    package: &Package,
    stream: &'a PropertyStream,
    name: &str,
) -> Option<&'a PropertyValue> {
    stream
        .records
        .iter()
        .find(|record| {
            record.array_index == 0 && package.resolve_name_str(record.name) == Some(name)
        })
        .map(|record| &record.value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_precision_and_clamp_follow_the_engine() {
        assert!((position_precision(DEFAULT_POSITION_TOLERANCE) - 0.004).abs() < 1e-9);
        let reciprocal = 1.0 / position_precision(DEFAULT_POSITION_TOLERANCE);
        assert!(quantize(600_000.0, reciprocal, POSITION_MIN, POSITION_MAX).0);
        assert!(!quantize(-536_870.0, reciprocal, POSITION_MIN, POSITION_MAX).0);
        assert_eq!(
            quantize(0.001, reciprocal, POSITION_MIN, POSITION_MAX),
            (false, 0)
        );
        let tangent = 1.0 / tangent_precision();
        assert!(quantize(20.0, tangent, TANGENT_MIN, TANGENT_MAX).0);
        assert!(!quantize(15.5, tangent, TANGENT_MIN, TANGENT_MAX).0);
    }
}
