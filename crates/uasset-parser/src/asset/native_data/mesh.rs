//! Native records of the stock static-mesh component serializers, after the inherited actor
//! component and scene component records. UE 5.7/5.8 `UStaticMeshComponent::Serialize` saves
//! `LODData` and a mesh-paint cooked flag; `UInstancedStaticMeshComponent::Serialize` adds a
//! render-data cooked flag, a skip-serialization flag and the bulk per-instance arrays;
//! `UHierarchicalInstancedStaticMeshComponent::Serialize` adds the bulk cluster tree. Layouts
//! come from the source model; version gates are checked by the source generator.
use super::object::{MeshClass, MeshTailVersions};
use super::*;
use crate::archive::Reader;
use crate::property::{ColorValue, NativeProperty, VectorValue};
use std::borrow::Cow;

pub(super) fn decode(
    reader: &mut Reader<'_>,
    context: &AssetDecodeContext<'_>,
    path: &ObjectPath,
    class: MeshClass,
    versions: MeshTailVersions,
    out: &mut Vec<NativeProperty>,
) -> Result<(), AssetError> {
    if !versions.lods {
        return Err(unsupported(
            path,
            "static mesh component LOD layout predates UE5 LWC",
        ));
    }
    let path_str = path.as_str();
    let count = reader.read_count(&format_args!("{path_str}.LODData.Count"))?;
    let capacity = reader.checked_vec_capacity::<PropertyValue>(count, 23, path_str)?;
    let mut lods = Vec::with_capacity(capacity);
    for _ in 0..count {
        lods.push(lod(reader, context, path)?);
    }
    out.push(native("LODData", PropertyValue::Array(lods)));
    if versions.paint_texture_flag {
        out.push(native(
            "MeshPaintTextureIsCooked",
            uncooked(reader, path, "MeshPaintTexture")?,
        ));
    }
    if class == MeshClass::StaticMesh {
        return Ok(());
    }
    if !versions.instance_data {
        return Err(unsupported(path, "deprecated per-instance layout"));
    }
    if versions.instance_cooked_flag {
        out.push(native(
            "RenderDataIsCooked",
            uncooked(reader, path, "instance render data")?,
        ));
    }
    let has_data = if versions.instance_data_flag {
        reader.read_bool(&format_args!(
            "{path_str}.HasSkipSerializationPropertiesData"
        ))?
    } else {
        true
    };
    out.push(native(
        "HasSkipSerializationPropertiesData",
        PropertyValue::Bool(has_data),
    ));
    if has_data {
        let instances = modeled_data(
            reader,
            context,
            "UInstancedStaticMeshComponent.PerInstanceSMData",
            path,
        )?;
        out.push(native("PerInstanceSMData", convert(instances)));
        if versions.instance_custom_data {
            let custom = modeled_data(
                reader,
                context,
                "UInstancedStaticMeshComponent.PerInstanceSMCustomData",
                path,
            )?;
            out.push(native("PerInstanceSMCustomData", convert(custom)));
        }
    }
    if class == MeshClass::Hierarchical {
        if !versions.cluster_tree {
            return Err(unsupported(path, "deprecated cluster tree layout"));
        }
        let tree = modeled_data(
            reader,
            context,
            "UHierarchicalInstancedStaticMeshComponent.ClusterTree",
            path,
        )?;
        out.push(native("ClusterTree", convert(tree)));
    }
    Ok(())
}

fn lod(
    reader: &mut Reader<'_>,
    context: &AssetDecodeContext<'_>,
    path: &ObjectPath,
) -> Result<PropertyValue, AssetError> {
    let mut prefix = modeled_data(reader, context, "FStaticMeshComponentLODInfo.Prefix", path)?;
    require_unstripped(field(&mut prefix, "StripFlags", path)?, path)?;
    let id = convert(field(&mut prefix, "OriginalMapBuildDataId", path)?);
    finish_record(prefix, path)?;
    let mut fields = vec![native("OriginalMapBuildDataId", id)];
    match reader.read_u8(&format_args!("{path}.LODData.bLoadVertexColorData"))? {
        0 => {}
        1 => {
            let mut buffer = modeled_data(reader, context, "FColorVertexBuffer", path)?;
            require_unstripped(field(&mut buffer, "StripFlags", path)?, path)?;
            let stride = int(field(&mut buffer, "Stride", path)?, path)?;
            let vertices = int(field(&mut buffer, "NumVertices", path)?, path)?;
            let colors = convert(field(&mut buffer, "VertexData", path)?);
            finish_record(buffer, path)?;
            let PropertyValue::Array(values) = &colors else {
                return Err(invalid_layout(path, "VertexData"));
            };
            // The flag is saved only for a non-empty buffer, whose data length is NumVertices.
            if vertices <= 0 || usize::try_from(vertices).ok() != Some(values.len()) {
                return Err(AssetError::new(
                    AssetErrorKind::MalformedData,
                    format!("{path}: override colour count disagrees with NumVertices"),
                ));
            }
            fields.push(native(
                "OverrideVertexColors",
                PropertyValue::NativeStruct {
                    fields: vec![
                        native("Stride", PropertyValue::Int(stride.into())),
                        native("NumVertices", PropertyValue::Int(vertices.into())),
                        native("VertexData", colors),
                    ],
                },
            ));
        }
        flag => {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!("{path}: invalid vertex colour flag {flag}"),
            ));
        }
    }
    let painted = modeled_data(
        reader,
        context,
        "FStaticMeshComponentLODInfo.PaintedVertices",
        path,
    )?;
    fields.push(native("PaintedVertices", convert(painted)));
    Ok(PropertyValue::NativeStruct { fields })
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

fn uncooked(
    reader: &mut Reader<'_>,
    path: &ObjectPath,
    what: &str,
) -> Result<PropertyValue, AssetError> {
    if reader.read_bool(&format_args!("{path}.{what}.Cooked"))? {
        Err(AssetError::new(
            AssetErrorKind::UnsupportedFormat,
            format!("{path}: {what} contains cooked data in an uncooked package"),
        ))
    } else {
        Ok(PropertyValue::Bool(false))
    }
}

/// Stripped LOD records change the field set; editor saves strip nothing.
fn require_unstripped(flags: NativeValue, path: &ObjectPath) -> Result<(), AssetError> {
    let NativeValue::Record(values) = flags else {
        return Err(invalid_layout(path, "StripFlags"));
    };
    if values
        .iter()
        .all(|(_, value)| matches!(value, NativeValue::UInt8(0)))
    {
        Ok(())
    } else {
        Err(unsupported(path, "stripped static mesh component LOD data"))
    }
}

fn int(value: NativeValue, path: &ObjectPath) -> Result<i32, AssetError> {
    match value {
        NativeValue::Int32(value) => Ok(value),
        _ => Err(invalid_layout(path, "int32")),
    }
}

/// Converts this module's modeled records. Within these layouts a record of four `int32` words
/// named A–D is an `FGuid`, four bytes named B, G, R, A an `FColor`, and three doubles X–Y–Z an
/// `FVector`; every other record keeps its native field names.
fn convert(value: NativeValue) -> PropertyValue {
    match value {
        NativeValue::Record(fields) => record(fields),
        NativeValue::Array(items) => PropertyValue::Array(items.into_iter().map(convert).collect()),
        NativeValue::Int32(value) => PropertyValue::Int(value.into()),
        NativeValue::Int64(value) => PropertyValue::Int(value),
        NativeValue::UInt8(value) => PropertyValue::UInt(value.into()),
        NativeValue::Float(value) => PropertyValue::Float(value),
        NativeValue::Double(value) => PropertyValue::Double(value),
        NativeValue::Bool(value) => PropertyValue::Bool(value),
        NativeValue::String(value) => PropertyValue::String(value),
        NativeValue::Name(value) => PropertyValue::Name(value),
        NativeValue::Padding | NativeValue::Map(_) => PropertyValue::Raw {
            reason: crate::property::RawReason::UnsupportedType,
        },
    }
}

fn record(fields: Vec<(String, NativeValue)>) -> PropertyValue {
    let names: Vec<&str> = fields.iter().map(|(name, _)| name.as_str()).collect();
    match (names.as_slice(), fields.as_slice()) {
        (
            ["A", "B", "C", "D"],
            [
                (_, NativeValue::Int32(a)),
                (_, NativeValue::Int32(b)),
                (_, NativeValue::Int32(c)),
                (_, NativeValue::Int32(d)),
            ],
        ) => PropertyValue::Guid(Guid {
            a: *a as u32,
            b: *b as u32,
            c: *c as u32,
            d: *d as u32,
        }),
        (
            ["B", "G", "R", "A"],
            [
                (_, NativeValue::UInt8(b)),
                (_, NativeValue::UInt8(g)),
                (_, NativeValue::UInt8(r)),
                (_, NativeValue::UInt8(a)),
            ],
        ) => PropertyValue::Color(ColorValue {
            r: *r,
            g: *g,
            b: *b,
            a: *a,
        }),
        (
            ["X", "Y", "Z"],
            [
                (_, NativeValue::Double(x)),
                (_, NativeValue::Double(y)),
                (_, NativeValue::Double(z)),
            ],
        ) => PropertyValue::Vector(VectorValue {
            x: *x,
            y: *y,
            z: *z,
        }),
        _ => PropertyValue::NativeStruct {
            fields: fields
                .into_iter()
                .map(|(name, value)| NativeProperty {
                    name: Cow::Owned(name),
                    value: convert(value),
                })
                .collect(),
        },
    }
}
