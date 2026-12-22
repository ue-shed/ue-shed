//! Native records of UE 5.7/5.8 `UMorphTarget::Serialize`: strip flags, a cooked flag and the
//! per-LOD morph models (`FMorphTargetLODModel`) with their saved vertex deltas. Layouts come
//! from the source model; the version gates below are checked by the source generator.
use super::*;
use crate::archive::Reader;
use crate::property::{NativeProperty, VectorValue};
use std::borrow::Cow;

/// The versions an editor save of the current morph layout carries. Older layouts drop fields.
#[derive(Clone, Copy)]
pub(super) struct MorphTailVersions {
    /// EditorObjectVersion::AddedMorphTargetSectionIndices (23).
    pub(super) section_indices: bool,
    /// FortniteMain SaveGeneratedMorphTargetByEngine (6), MorphTargetCustomImport (158) and
    /// MorphTargetCookedCPUDataCompressed (211).
    pub(super) generated_flag_source_and_cooked_flag: bool,
    /// UE5SpecialProjectStreamObjectVersion::StripMorphTargetSourceDataForCookedBuilds (8).
    pub(super) stripped_vertices_flag: bool,
}

impl MorphTailVersions {
    pub(super) fn supported(self) -> bool {
        self.section_indices
            && self.generated_flag_source_and_cooked_flag
            && self.stripped_vertices_flag
    }
}

pub(super) fn decode(
    reader: &mut Reader<'_>,
    context: &AssetDecodeContext<'_>,
    path: &ObjectPath,
    versions: MorphTailVersions,
) -> Result<Vec<NativeProperty>, AssetError> {
    if !versions.supported() {
        return Err(unsupported(path, "morph target layout predates UE 5.7"));
    }
    let mut prefix = modeled_data(reader, context, "UMorphTarget.Prefix", path)?;
    let NativeValue::Record(flags) = field(&mut prefix, "StripFlags", path)? else {
        return Err(invalid_layout(path, "StripFlags"));
    };
    if !flags
        .iter()
        .all(|(_, value)| matches!(value, NativeValue::UInt8(0)))
    {
        return Err(unsupported(path, "stripped morph target data"));
    }
    if !matches!(
        field(&mut prefix, "Cooked", path)?,
        NativeValue::Bool(false)
    ) {
        return Err(unsupported(path, "cooked morph target data"));
    }
    finish_record(prefix, path)?;
    let NativeValue::Array(models) =
        modeled_data(reader, context, "UMorphTarget.MorphLODModels", path)?
    else {
        return Err(invalid_layout(path, "MorphLODModels"));
    };
    let mut lods = Vec::with_capacity(models.len());
    for mut model in models {
        if !matches!(
            field(&mut model, "VerticesStrippedForCookedBuilds", path)?,
            NativeValue::Bool(false)
        ) {
            return Err(unsupported(
                path,
                "morph vertices stripped for a cooked build",
            ));
        }
        let NativeValue::Array(raw_vertices) = field(&mut model, "Vertices", path)? else {
            return Err(invalid_layout(path, "Vertices"));
        };
        let mut vertices = Vec::with_capacity(raw_vertices.len());
        for mut vertex in raw_vertices {
            let position = vector(field(&mut vertex, "PositionDelta", path)?, path)?;
            let tangent = vector(field(&mut vertex, "TangentZDelta", path)?, path)?;
            let NativeValue::Int32(source) = field(&mut vertex, "SourceIdx", path)? else {
                return Err(invalid_layout(path, "SourceIdx"));
            };
            finish_record(vertex, path)?;
            vertices.push(PropertyValue::NativeStruct {
                fields: vec![
                    native("PositionDelta", PropertyValue::Vector(position)),
                    native("TangentZDelta", PropertyValue::Vector(tangent)),
                    // The engine's uint32, read as the same four bytes.
                    native("SourceIdx", PropertyValue::UInt((source as u32).into())),
                ],
            });
        }
        let NativeValue::Int32(base_vertices) = field(&mut model, "NumBaseMeshVerts", path)? else {
            return Err(invalid_layout(path, "NumBaseMeshVerts"));
        };
        let NativeValue::Array(raw_sections) = field(&mut model, "SectionIndices", path)? else {
            return Err(invalid_layout(path, "SectionIndices"));
        };
        let sections = raw_sections
            .into_iter()
            .map(|section| match section {
                NativeValue::Int32(section) => Ok(PropertyValue::Int(section.into())),
                _ => Err(invalid_layout(path, "SectionIndices")),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let NativeValue::Bool(generated) = field(&mut model, "GeneratedByEngine", path)? else {
            return Err(invalid_layout(path, "GeneratedByEngine"));
        };
        let source = string(field(&mut model, "SourceFilename", path)?, path)?;
        finish_record(model, path)?;
        lods.push(PropertyValue::NativeStruct {
            fields: vec![
                native("Vertices", PropertyValue::Array(vertices)),
                native("NumBaseMeshVerts", PropertyValue::Int(base_vertices.into())),
                native("SectionIndices", PropertyValue::Array(sections)),
                native("GeneratedByEngine", PropertyValue::Bool(generated)),
                native("SourceFilename", PropertyValue::String(source)),
            ],
        });
    }
    Ok(vec![native("MorphLODModels", PropertyValue::Array(lods))])
}

fn vector(value: NativeValue, path: &ObjectPath) -> Result<VectorValue, AssetError> {
    let NativeValue::Record(fields) = value else {
        return Err(invalid_layout(path, "FVector3f"));
    };
    match fields.as_slice() {
        [
            (_, NativeValue::Float(x)),
            (_, NativeValue::Float(y)),
            (_, NativeValue::Float(z)),
        ] => Ok(VectorValue {
            x: f64::from(*x),
            y: f64::from(*y),
            z: f64::from(*z),
        }),
        _ => Err(invalid_layout(path, "FVector3f")),
    }
}

fn native(name: &'static str, value: PropertyValue) -> NativeProperty {
    NativeProperty {
        name: Cow::Borrowed(name),
        value,
    }
}

fn unsupported(path: &ObjectPath, message: &str) -> AssetError {
    AssetError::new(
        AssetErrorKind::UnsupportedFormat,
        format!("{path}: {message}"),
    )
}
