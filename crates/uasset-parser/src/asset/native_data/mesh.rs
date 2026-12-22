//! Native records of the stock static-mesh component serializers, after the inherited actor
//! component and scene component records. UE 5.7/5.8 `UStaticMeshComponent::Serialize` saves
//! `LODData` and a mesh-paint cooked flag; `UInstancedStaticMeshComponent::Serialize` adds a
//! render-data cooked flag, a skip-serialization flag and the bulk per-instance arrays;
//! `UHierarchicalInstancedStaticMeshComponent::Serialize` adds the bulk cluster tree. Layouts
//! come from the source model; version gates are checked by the source generator.
use super::object::{MeshClass, MeshTailVersions};
use super::*;
use crate::archive::Reader;
use crate::native::{decode_compiled_to_property, decode_compiled_without_bulk};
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
        let instances = modeled_value(
            reader,
            context,
            "UInstancedStaticMeshComponent.PerInstanceSMData",
            path,
        )?;
        out.push(native("PerInstanceSMData", instances));
        if versions.instance_custom_data {
            let custom = modeled_value(
                reader,
                context,
                "UInstancedStaticMeshComponent.PerInstanceSMCustomData",
                path,
            )?;
            out.push(native("PerInstanceSMCustomData", custom));
        }
    }
    if class == MeshClass::Hierarchical {
        if !versions.cluster_tree {
            return Err(unsupported(path, "deprecated cluster tree layout"));
        }
        let tree = modeled_value(
            reader,
            context,
            "UHierarchicalInstancedStaticMeshComponent.ClusterTree",
            path,
        )?;
        out.push(native("ClusterTree", tree));
    }
    Ok(())
}

fn lod(
    reader: &mut Reader<'_>,
    context: &AssetDecodeContext<'_>,
    path: &ObjectPath,
) -> Result<PropertyValue, AssetError> {
    let prefix = modeled_value(reader, context, "FStaticMeshComponentLODInfo.Prefix", path)?;
    let [strip_flags, id] = record_values(prefix, ["StripFlags", "OriginalMapBuildDataId"], path)?;
    require_unstripped(&strip_flags, path)?;
    let mut fields = vec![native("OriginalMapBuildDataId", id)];
    match reader.read_u8(&format_args!("{path}.LODData.bLoadVertexColorData"))? {
        0 => {}
        1 => {
            let (buffer, omitted) =
                modeled_value_and_omitted(reader, context, "FColorVertexBuffer", path)?;
            let [strip_flags, stride, vertices, colors] = record_values(
                buffer,
                ["StripFlags", "Stride", "NumVertices", "VertexData"],
                path,
            )?;
            require_unstripped(&strip_flags, path)?;
            let (PropertyValue::Int(_), PropertyValue::Int(count), PropertyValue::Array(values)) =
                (&stride, &vertices, &colors)
            else {
                return Err(invalid_layout(path, "FColorVertexBuffer"));
            };
            // The flag is saved only for a non-empty buffer, whose data length is NumVertices.
            if *count <= 0 || usize::try_from(*count).ok() != Some(values.len() + omitted) {
                return Err(AssetError::new(
                    AssetErrorKind::MalformedData,
                    format!("{path}: override colour count disagrees with NumVertices"),
                ));
            }
            fields.push(native(
                "OverrideVertexColors",
                PropertyValue::NativeStruct {
                    fields: vec![
                        native("Stride", stride),
                        native("NumVertices", vertices),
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
    let painted = modeled_value(
        reader,
        context,
        "FStaticMeshComponentLODInfo.PaintedVertices",
        path,
    )?;
    fields.push(native("PaintedVertices", painted));
    Ok(PropertyValue::NativeStruct { fields })
}

/// Reads one source-modeled layout as [`convert`] reports it. The embedded model's layouts decode
/// straight into that form: vertex and instance arrays are most of a painted or instanced level.
fn modeled_value(
    reader: &mut Reader<'_>,
    context: &AssetDecodeContext<'_>,
    cpp_name: &str,
    path: &ObjectPath,
) -> Result<PropertyValue, AssetError> {
    modeled_value_and_omitted(reader, context, cpp_name, path).map(|(value, _)| value)
}

/// [`modeled_value`] with the number of array elements the decode filter let it leave out.
fn modeled_value_and_omitted(
    reader: &mut Reader<'_>,
    context: &AssetDecodeContext<'_>,
    cpp_name: &str,
    path: &ObjectPath,
) -> Result<(PropertyValue, usize), AssetError> {
    let omit = context
        .property_filter
        .is_some_and(PropertyDecodeFilter::omit_native_bulk_arrays);
    if crate::schema::is_embedded_schema_provider(context.schemas)
        && let Some(layout) = crate::schema::embedded_shaped_layout(cpp_name)
    {
        return if omit {
            decode_compiled_without_bulk(reader, layout, path.as_str())
        } else {
            decode_compiled_to_property(reader, layout, path.as_str()).map(|value| (value, 0))
        }
        .map_err(|error| match error {
            NativeError::Archive(error) => error.into(),
            NativeError::Layout(message) => invalid_layout(path, &message),
        });
    }
    let mut value = modeled_data(reader, context, cpp_name, path)?;
    let omitted = if omit {
        empty_bulk_arrays(&mut value)
    } else {
        0
    };
    Ok((convert(value), omitted))
}

/// Empties the arrays [`decode_compiled_without_bulk`] leaves out, in a value read through a
/// caller's own schemas, and returns how many elements they held.
fn empty_bulk_arrays(value: &mut NativeValue) -> usize {
    fn is_numeric(value: &NativeValue) -> bool {
        match value {
            NativeValue::Int64(_)
            | NativeValue::Int32(_)
            | NativeValue::Float(_)
            | NativeValue::Double(_)
            | NativeValue::UInt8(_)
            | NativeValue::Padding => true,
            NativeValue::Record(fields) => fields.iter().all(|(_, value)| is_numeric(value)),
            NativeValue::String(_)
            | NativeValue::Name(_)
            | NativeValue::Bool(_)
            | NativeValue::Array(_)
            | NativeValue::Map(_) => false,
        }
    }
    match value {
        NativeValue::Array(items) if items.first().is_some_and(is_numeric) => {
            std::mem::take(items).len()
        }
        NativeValue::Record(fields) => fields
            .iter_mut()
            .map(|(_, value)| empty_bulk_arrays(value))
            .sum(),
        _ => 0,
    }
}

/// The values of a record holding exactly the fields `names`, in any order.
fn record_values<const N: usize>(
    record: PropertyValue,
    names: [&str; N],
    path: &ObjectPath,
) -> Result<[PropertyValue; N], AssetError> {
    let PropertyValue::NativeStruct { mut fields } = record else {
        return Err(invalid_layout(path, "record"));
    };
    if fields.len() != N {
        return Err(invalid_layout(path, "unconsumed record fields"));
    }
    let mut values = [const { PropertyValue::Bool(false) }; N];
    for (value, name) in values.iter_mut().zip(names) {
        let index = fields
            .iter()
            .position(|field| field.name == name)
            .ok_or_else(|| invalid_layout(path, name))?;
        *value = fields.swap_remove(index).value;
    }
    Ok(values)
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
fn require_unstripped(flags: &PropertyValue, path: &ObjectPath) -> Result<(), AssetError> {
    let PropertyValue::NativeStruct { fields } = flags else {
        return Err(invalid_layout(path, "StripFlags"));
    };
    if fields
        .iter()
        .all(|field| matches!(field.value, PropertyValue::UInt(0)))
    {
        Ok(())
    } else {
        Err(unsupported(path, "stripped static mesh component LOD data"))
    }
}

/// Converts modeled records from a caller's own schemas into the shapes of
/// [`crate::native::RecordShapes::Core`].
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::NativeLayout;
    use crate::package::test_package;
    use crate::schema::embedded_source_model;
    use crate::test_support::push_i32;

    struct NoBulk;

    impl PropertyDecodeFilter for NoBulk {
        fn decode(&self, _: &Package, _: &crate::property::PropertyRecord) -> bool {
            true
        }

        fn omit_native_bulk_arrays(&self) -> bool {
            true
        }
    }

    /// Valid bytes for `layout`, with three distinct elements in every array.
    fn sample(layout: &NativeLayout, bytes: &mut Vec<u8>) {
        let mut fill = |count: usize| {
            for _ in 0..count {
                bytes.push(u8::try_from(bytes.len() % 60 + 1).unwrap());
            }
        };
        match layout {
            NativeLayout::Int64 | NativeLayout::Double => fill(8),
            NativeLayout::Int32 | NativeLayout::Float => fill(4),
            NativeLayout::UInt8 => fill(1),
            NativeLayout::Padding { bytes } => fill(usize::from(*bytes)),
            NativeLayout::Bool => push_i32(bytes, 1),
            NativeLayout::Record { fields } => {
                for field in fields {
                    sample(&field.layout, bytes);
                }
            }
            NativeLayout::Array { element } => {
                push_i32(bytes, 3);
                (0..3).for_each(|_| sample(element, bytes));
            }
            NativeLayout::SizedArray { stride, element } => {
                push_i32(bytes, i32::try_from(*stride).unwrap());
                push_i32(bytes, 3);
                (0..3).for_each(|_| sample(element, bytes));
            }
            NativeLayout::Name | NativeLayout::String | NativeLayout::Map { .. } => {
                panic!("mesh layouts hold numbers, not {layout:?}")
            }
        }
    }

    fn without_arrays(value: PropertyValue, omitted: &mut usize) -> PropertyValue {
        match value {
            PropertyValue::Array(values) => {
                *omitted += values.len();
                PropertyValue::Array(Vec::new())
            }
            PropertyValue::NativeStruct { fields } => PropertyValue::NativeStruct {
                fields: fields
                    .into_iter()
                    .map(|field| NativeProperty {
                        name: field.name,
                        value: without_arrays(field.value, omitted),
                    })
                    .collect(),
            },
            value => value,
        }
    }

    #[test]
    fn compiled_layouts_report_what_converted_records_do_and_can_leave_arrays_out() {
        let package = test_package(vec!["None".into()]);
        let path = ObjectPath::new("Fixture.Component");
        // The same model, but not the embedded one: a caller's own schemas.
        let own_model = embedded_source_model().clone();
        for name in [
            "FStaticMeshComponentLODInfo.Prefix",
            "FStaticMeshComponentLODInfo.PaintedVertices",
            "FColorVertexBuffer",
            "UInstancedStaticMeshComponent.PerInstanceSMData",
            "UInstancedStaticMeshComponent.PerInstanceSMCustomData",
            "UHierarchicalInstancedStaticMeshComponent.ClusterTree",
        ] {
            let mut bytes = Vec::new();
            sample(
                embedded_source_model().native_layout(name).unwrap(),
                &mut bytes,
            );
            for end in 0..=bytes.len() {
                let source = &bytes[..end];
                let context = |property_filter| AssetDecodeContext {
                    source,
                    package: &package,
                    schemas: embedded_source_model(),
                    property_filter,
                };
                let read_with = |schemas, property_filter| {
                    let mut reader = Reader::new(source);
                    let context = AssetDecodeContext {
                        schemas,
                        ..context(property_filter)
                    };
                    modeled_value_and_omitted(&mut reader, &context, name, &path)
                        .map(|value| (value, reader.tell()))
                        .ok()
                };
                let read = |filter| read_with(embedded_source_model(), filter);
                let mut reader = Reader::new(source);
                let converted = modeled_data(&mut reader, &context(None), name, &path)
                    .map(|value| ((convert(value), 0), reader.tell()))
                    .ok();
                assert_eq!(converted.is_some(), end == bytes.len(), "{name} to {end}");
                assert_eq!(read(None), converted, "{name} to {end}");
                let kept = converted.map(|((value, _), end)| {
                    let mut omitted = 0;
                    ((without_arrays(value, &mut omitted), omitted), end)
                });
                assert_eq!(read(Some(&NoBulk)), kept, "{name} to {end}");
                assert_eq!(
                    read_with(&own_model, Some(&NoBulk)),
                    kept,
                    "{name} to {end}"
                );
            }
        }
    }
}
