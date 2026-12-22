//! Semantic adapters over reusable source-modeled native layouts.

use super::*;
mod class;
mod mesh;
mod morph;
mod object;
use crate::native::{NativeError, NativeValue, decode_native};
pub(super) use class::property_guids;
pub(super) use object::{ObjectTailFacts, TailSummary, decode as object_tail};

fn modeled_data(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    cpp_name: &str,
    path: &ObjectPath,
) -> Result<NativeValue, AssetError> {
    let layout = context
        .schemas
        .native_layout(cpp_name)
        .ok_or_else(|| invalid_layout(path, cpp_name))?;
    crate::native::decode_native_layout(reader, layout, path.as_str()).map_err(
        |error| match error {
            NativeError::Archive(error) => error.into(),
            NativeError::Layout(message) => invalid_layout(path, &message),
        },
    )
}

fn invalid_layout(path: &ObjectPath, field: &str) -> AssetError {
    AssetError::new(
        AssetErrorKind::UnsupportedCapability,
        format!("{path}: generated native layout has missing or incompatible {field}"),
    )
}

fn field(
    record: &mut NativeValue,
    name: &str,
    path: &ObjectPath,
) -> Result<NativeValue, AssetError> {
    let NativeValue::Record(fields) = record else {
        return Err(invalid_layout(path, name));
    };
    let index = fields
        .iter()
        .position(|(key, _)| key == name)
        .ok_or_else(|| invalid_layout(path, name))?;
    Ok(fields.remove(index).1)
}

fn string(value: NativeValue, path: &ObjectPath) -> Result<String, AssetError> {
    match value {
        NativeValue::String(value) => Ok(value),
        _ => Err(invalid_layout(path, "string")),
    }
}

fn finish_record(record: NativeValue, path: &ObjectPath) -> Result<(), AssetError> {
    match record {
        NativeValue::Record(fields) if fields.is_empty() => Ok(()),
        _ => Err(invalid_layout(path, "unconsumed record fields")),
    }
}

pub(super) fn string_table(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    path: &ObjectPath,
) -> Result<SourceStringTableData, AssetError> {
    // The embedded source model describes the UE 5.7 layout. Resolve the additive
    // editor-only entry field from package versions before decoding that layout.
    let has_dev_notes = context.package.summary.has_text_dev_notes();
    if crate::schema::is_embedded_schema_provider(context.schemas) {
        let path_str = path.as_str();
        let namespace = reader.read_fstring(&format_args!("{path_str}.Namespace"))?;
        let entry_count = reader.read_count(&format_args!("{path_str}.Entries.Count"))?;
        let entry_min = if has_dev_notes { 12 } else { 8 };
        let entry_cap = reader.checked_vec_capacity::<StringTableEntry>(
            entry_count,
            entry_min,
            &format_args!("{path_str}.Entries"),
        )?;
        let mut entries = Vec::with_capacity(entry_cap);
        for index in 0..entry_count {
            let key = reader.read_fstring(&format_args!("{path_str}.Entries[{index}].Key"))?;
            let source =
                reader.read_fstring(&format_args!("{path_str}.Entries[{index}].SourceString"))?;
            let dev_notes = if has_dev_notes {
                reader.read_fstring(&format_args!("{path_str}.Entries[{index}].DevNotes"))?
            } else {
                String::new()
            };
            entries.push(StringTableEntry {
                key,
                source,
                dev_notes,
            });
        }
        let meta_count = reader.read_count(&format_args!("{path_str}.MetaData.Count"))?;
        let meta_cap = reader.checked_vec_capacity::<(String, Vec<(NameRef, String)>)>(
            meta_count,
            8,
            &format_args!("{path_str}.MetaData"),
        )?;
        let mut raw_metadata = Vec::with_capacity(meta_cap);
        for index in 0..meta_count {
            let key = reader.read_fstring(&format_args!("{path_str}.MetaData[{index}].Key"))?;
            let val_count =
                reader.read_count(&format_args!("{path_str}.MetaData[{index}].Value.Count"))?;
            let val_cap = reader.checked_vec_capacity::<(NameRef, String)>(
                val_count,
                12,
                &format_args!("{path_str}.MetaData[{index}].Value"),
            )?;
            let mut inner = Vec::with_capacity(val_cap);
            for inner_index in 0..val_count {
                let name = reader.read_name_ref(&format_args!(
                    "{path_str}.MetaData[{index}].Value[{inner_index}].Key"
                ))?;
                let value = reader.read_fstring(&format_args!(
                    "{path_str}.MetaData[{index}].Value[{inner_index}].Value"
                ))?;
                inner.push((name, value));
            }
            raw_metadata.push((key, inner));
        }
        let mut metadata = std::collections::BTreeMap::new();
        for (key, values) in raw_metadata {
            let mut fields = std::collections::BTreeMap::new();
            for (name, value) in values {
                fields.insert(metadata_name(context.package, name, path)?, value);
            }
            metadata.insert(key, fields);
        }
        return Ok(SourceStringTableData {
            namespace,
            entries,
            metadata,
        });
    }
    let mut data = if has_dev_notes {
        use crate::native::{NativeField, NativeLayout};
        let mut layout = context
            .schemas
            .native_layout("FStringTable")
            .ok_or_else(|| invalid_layout(path, "FStringTable"))?
            .clone();
        let NativeLayout::Record { fields } = &mut layout else {
            return Err(invalid_layout(path, "FStringTable"));
        };
        let entries = fields
            .iter_mut()
            .find(|field| field.name == "Entries")
            .ok_or_else(|| invalid_layout(path, "Entries"))?;
        let NativeLayout::Array { element } = &mut entries.layout else {
            return Err(invalid_layout(path, "Entries"));
        };
        let NativeLayout::Record { fields } = element.as_mut() else {
            return Err(invalid_layout(path, "Entries.Element"));
        };
        if fields.len() != 2 || fields[0].name != "Key" || fields[1].name != "SourceString" {
            return Err(invalid_layout(path, "Entries.Element"));
        }
        fields.push(NativeField {
            name: "DevNotes".into(),
            layout: NativeLayout::String,
        });
        decode_native(reader, &layout, path.as_str()).map_err(|error| match error {
            NativeError::Archive(error) => AssetError::from(error),
            NativeError::Layout(message) => invalid_layout(path, &message),
        })?
    } else {
        modeled_data(reader, context, "FStringTable", path)?
    };
    let namespace = string(field(&mut data, "Namespace", path)?, path)?;
    let NativeValue::Array(raw_entries) = field(&mut data, "Entries", path)? else {
        return Err(invalid_layout(path, "Entries"));
    };
    let mut entries = Vec::with_capacity(raw_entries.len());
    for mut entry in raw_entries {
        let key = string(field(&mut entry, "Key", path)?, path)?;
        let source = string(field(&mut entry, "SourceString", path)?, path)?;
        let dev_notes = if has_dev_notes {
            string(field(&mut entry, "DevNotes", path)?, path)?
        } else {
            String::new()
        };
        finish_record(entry, path)?;
        entries.push(StringTableEntry {
            key,
            source,
            dev_notes,
        });
    }
    let NativeValue::Map(raw_metadata) = field(&mut data, "MetaData", path)? else {
        return Err(invalid_layout(path, "MetaData"));
    };
    let mut metadata = std::collections::BTreeMap::new();
    for (key, values) in raw_metadata {
        let key = string(key, path)?;
        let NativeValue::Map(values) = values else {
            return Err(invalid_layout(path, "MetaData.Value"));
        };
        let mut fields = std::collections::BTreeMap::new();
        for (name, value) in values {
            let NativeValue::Name(name) = name else {
                return Err(invalid_layout(path, "MetaData.Name"));
            };
            fields.insert(
                metadata_name(context.package, name, path)?,
                string(value, path)?,
            );
        }
        metadata.insert(key, fields);
    }
    finish_record(data, path)?;
    Ok(SourceStringTableData {
        namespace,
        entries,
        metadata,
    })
}

pub(super) fn metadata_name(
    package: &Package,
    name: NameRef,
    path: &ObjectPath,
) -> Result<String, AssetError> {
    package.resolve_name(name).ok_or_else(|| {
        AssetError::new(
            AssetErrorKind::MalformedData,
            format!("{path}.MetaData: unresolved metadata name {name:?}"),
        )
    })
}

pub(super) fn enumeration(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    properties: &PropertyStream,
    path: &ObjectPath,
) -> Result<SourceEnumData, AssetError> {
    let (raw_pairs, raw_form) = if crate::schema::is_embedded_schema_provider(context.schemas) {
        let path_str = path.as_str();
        let count = reader.read_count(&format_args!("{path_str}.Names.Count"))?;
        let capacity = reader.checked_vec_capacity::<(NameRef, i64)>(
            count,
            16,
            &format_args!("{path_str}.Names"),
        )?;
        let mut pairs = Vec::with_capacity(capacity);
        for index in 0..count {
            let name = reader.read_name_ref(&format_args!("{path_str}.Names[{index}].Name"))?;
            let value = reader.read_i64(&format_args!("{path_str}.Names[{index}].Value"))?;
            pairs.push((name, value));
        }
        let raw_form = reader.read_u8(&format_args!("{path_str}.CppForm"))?;
        (pairs, raw_form)
    } else {
        let mut data = modeled_data(reader, context, "UEnum", path)?;
        let NativeValue::Array(raw_entries) = field(&mut data, "Names", path)? else {
            return Err(invalid_layout(path, "Names"));
        };
        let NativeValue::UInt8(raw_form) = field(&mut data, "CppForm", path)? else {
            return Err(invalid_layout(path, "CppForm"));
        };
        let mut pairs = Vec::with_capacity(raw_entries.len());
        for mut entry in raw_entries {
            let NativeValue::Name(name) = field(&mut entry, "Name", path)? else {
                return Err(invalid_layout(path, "Name"));
            };
            let NativeValue::Int64(value) = field(&mut entry, "Value", path)? else {
                return Err(invalid_layout(path, "Value"));
            };
            finish_record(entry, path)?;
            pairs.push((name, value));
        }
        finish_record(data, path)?;
        (pairs, raw_form)
    };
    let cpp_form = enum_cpp_form(raw_form, reader.tell().saturating_sub(1))?;
    skip_enum_underlying_type(reader, context, path)?;
    let display_names = display_name_map(context.package, properties);
    let display_index: Option<std::collections::HashMap<NameRef, &str>> = (display_names.len() > 8)
        .then(|| {
            let mut map = std::collections::HashMap::with_capacity(display_names.len());
            for (key, value) in &display_names {
                // Keep first match to match `.iter().find()` semantics on duplicates.
                map.entry(*key).or_insert(value.as_str());
            }
            map
        });
    let mut entries = Vec::with_capacity(raw_pairs.len());
    for (name, value) in raw_pairs {
        let display_name = match &display_index {
            Some(map) => map.get(&name).map(|value| (*value).to_owned()),
            None => display_names
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.clone()),
        };
        entries.push(EnumEntry {
            name,
            value,
            display_name,
        });
    }
    Ok(SourceEnumData { cpp_form, entries })
}
