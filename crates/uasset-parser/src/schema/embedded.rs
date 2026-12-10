//! Decoder for the source-model blobs `build.rs` precompiles from `source-models/*.json`.
//!
//! The blob holds a string table (count, lengths, concatenated UTF-8) followed by the model with
//! LEB128 counts, string-table indexes and one-byte variant tags. Decoding is a single forward
//! pass with no JSON lexing or unescaping; it only fails if the build script and this decoder
//! disagree, which the equivalence test below catches. Keep the tags in step with `build.rs`.

use std::collections::BTreeMap;

use super::{
    ClassSchema, FieldSchema, FieldType, SerializationOperation, SourceModel, StructSchema,
};
use crate::native::{NativeField, NativeLayout};
use crate::package::ObjectPath;

pub(super) static UE57_DATA_ASSETS: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/ue57-data-assets.bin"));
pub(super) static UE58_PROPERTY_BAGS: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/ue58-property-bags.bin"));

const MAGIC: &[u8; 4] = b"USM\0";
const BLOB_VERSION: u8 = 1;

/// Decodes a precompiled source model, or `None` if the blob does not match this decoder.
pub(super) fn decode(blob: &'static [u8]) -> Option<SourceModel> {
    let rest = blob.strip_prefix(MAGIC)?;
    let (&version, rest) = rest.split_first()?;
    if version != BLOB_VERSION {
        return None;
    }
    let mut reader = Reader {
        bytes: rest,
        position: 0,
        strings: Vec::new(),
    };
    reader.string_table()?;
    let model = reader.model()?;
    (reader.position == reader.bytes.len()).then_some(model)
}

struct Reader {
    bytes: &'static [u8],
    position: usize,
    strings: Vec<&'static str>,
}

impl Reader {
    fn byte(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.position)?;
        self.position += 1;
        Some(byte)
    }

    fn varint(&mut self) -> Option<usize> {
        let mut value = 0_usize;
        let mut shift = 0_u32;
        loop {
            let byte = self.byte()?;
            value |= usize::from(byte & 0x7f).checked_shl(shift)?;
            if byte & 0x80 == 0 {
                return Some(value);
            }
            shift += 7;
            if shift >= usize::BITS {
                return None;
            }
        }
    }

    /// A count, capped by the bytes left so a bad blob cannot request a huge allocation.
    fn count(&mut self) -> Option<usize> {
        let count = self.varint()?;
        (count <= self.bytes.len() - self.position).then_some(count)
    }

    fn string_table(&mut self) -> Option<()> {
        let count = self.count()?;
        let mut lengths = Vec::with_capacity(count);
        let mut total = 0_usize;
        for _ in 0..count {
            let length = self.varint()?;
            total = total.checked_add(length)?;
            lengths.push(length);
        }
        let end = self.position.checked_add(total)?;
        let text = std::str::from_utf8(self.bytes.get(self.position..end)?).ok()?;
        self.position = end;
        self.strings.reserve_exact(count);
        let mut start = 0;
        for length in lengths {
            self.strings.push(text.get(start..start + length)?);
            start += length;
        }
        Some(())
    }

    fn str(&mut self) -> Option<&'static str> {
        let index = self.varint()?;
        self.strings.get(index).copied()
    }

    fn string(&mut self) -> Option<String> {
        self.str().map(str::to_owned)
    }

    fn path(&mut self) -> Option<ObjectPath> {
        self.str().map(ObjectPath::from_str_ref)
    }

    fn optional_path(&mut self) -> Option<Option<ObjectPath>> {
        match self.varint()? {
            0 => Some(None),
            index => Some(Some(ObjectPath::from_str_ref(self.strings.get(index - 1)?))),
        }
    }

    fn list<T>(&mut self, mut item: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let count = self.count()?;
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            items.push(item(self)?);
        }
        Some(items)
    }

    fn model(&mut self) -> Option<SourceModel> {
        let schema_version = self.byte()?;
        let engine_version = self.string()?;
        let classes = self.list(|reader| {
            Some(ClassSchema {
                path: reader.path()?,
                cpp_name: reader.string()?,
                super_path: reader.optional_path()?,
                fields: reader.fields()?,
                serialization: reader.list(Self::operation)?,
            })
        })?;
        let structs = self.list(|reader| {
            Some(StructSchema {
                path: reader.path()?,
                cpp_name: reader.string()?,
                super_path: reader.optional_path()?,
                fields: reader.fields()?,
            })
        })?;
        let count = self.count()?;
        let mut native_layouts = BTreeMap::new();
        for _ in 0..count {
            let name = self.string()?;
            let layout = self.layout()?;
            native_layouts.insert(name, layout);
        }
        Some(SourceModel {
            schema_version,
            engine_version,
            classes,
            structs,
            native_layouts,
        })
    }

    fn fields(&mut self) -> Option<Vec<FieldSchema>> {
        self.list(|reader| {
            Some(FieldSchema {
                name: reader.string()?,
                field_type: reader.field_type()?,
            })
        })
    }

    fn field_type(&mut self) -> Option<FieldType> {
        Some(match self.byte()? {
            0 => FieldType::Bool,
            1 => FieldType::Int8,
            2 => FieldType::UInt8,
            3 => FieldType::Int16,
            4 => FieldType::UInt16,
            5 => FieldType::Int32,
            6 => FieldType::UInt32,
            7 => FieldType::Int64,
            8 => FieldType::UInt64,
            9 => FieldType::Float,
            10 => FieldType::Double,
            11 => FieldType::Name,
            12 => FieldType::String,
            13 => FieldType::Text,
            14 => FieldType::Enum { path: self.path()? },
            15 => FieldType::Struct { path: self.path()? },
            16 => FieldType::Class {
                class_path: self.optional_path()?,
            },
            17 => FieldType::Object {
                class_path: self.optional_path()?,
            },
            18 => FieldType::SoftObject {
                class_path: self.optional_path()?,
            },
            19 => FieldType::Array {
                inner: Box::new(self.field_type()?),
            },
            20 => FieldType::Set {
                inner: Box::new(self.field_type()?),
            },
            21 => FieldType::Map {
                key: Box::new(self.field_type()?),
                value: Box::new(self.field_type()?),
            },
            22 => FieldType::Unknown {
                cpp_type: self.string()?,
            },
            _ => return None,
        })
    }

    fn operation(&mut self) -> Option<SerializationOperation> {
        Some(match self.byte()? {
            0 => SerializationOperation::TaggedProperties,
            1 => SerializationOperation::ObjectGuid,
            2 => SerializationOperation::DataTableRows {
                row_struct_property: self.string()?,
            },
            3 => SerializationOperation::CurveTableRows,
            4 => SerializationOperation::EnumData,
            5 => SerializationOperation::StructDefinition,
            6 => SerializationOperation::StructFlags,
            7 => SerializationOperation::StructDefaultInstance,
            8 => SerializationOperation::SkeletonReferenceBones,
            9 => SerializationOperation::AnimationSkeletonGuid,
            10 => SerializationOperation::AnimSequenceUncookedData,
            11 => SerializationOperation::StringTableData,
            _ => return None,
        })
    }

    fn layout(&mut self) -> Option<NativeLayout> {
        Some(match self.byte()? {
            0 => NativeLayout::String,
            1 => NativeLayout::Name,
            2 => NativeLayout::Int64,
            3 => NativeLayout::Int32,
            4 => NativeLayout::Float,
            5 => NativeLayout::Double,
            6 => NativeLayout::Bool,
            7 => NativeLayout::UInt8,
            8 => NativeLayout::Padding {
                bytes: self.byte()?,
            },
            9 => NativeLayout::Record {
                fields: self.list(|reader| {
                    Some(NativeField {
                        name: reader.string()?,
                        layout: reader.layout()?,
                    })
                })?,
            },
            10 => NativeLayout::Array {
                element: Box::new(self.layout()?),
            },
            11 => NativeLayout::SizedArray {
                stride: u32::try_from(self.varint()?).ok()?,
                element: Box::new(self.layout()?),
            },
            12 => NativeLayout::Map {
                key: Box::new(self.layout()?),
                value: Box::new(self.layout()?),
            },
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precompiled_models_equal_their_json_sources() {
        for (blob, json) in [
            (
                UE57_DATA_ASSETS,
                include_str!("../../source-models/ue57-data-assets.json"),
            ),
            (
                UE58_PROPERTY_BAGS,
                include_str!("../../source-models/ue58-property-bags.json"),
            ),
        ] {
            let expected: SourceModel = serde_json::from_str(json).unwrap();
            assert_eq!(decode(blob).unwrap(), expected);
        }
        assert_eq!(
            *super::super::embedded_source_model(),
            serde_json::from_str::<SourceModel>(include_str!(
                "../../source-models/ue57-data-assets.json"
            ))
            .unwrap()
        );
        assert_eq!(
            *super::super::embedded_property_bag_ue58_model(),
            serde_json::from_str::<SourceModel>(include_str!(
                "../../source-models/ue58-property-bags.json"
            ))
            .unwrap()
        );
    }

    #[test]
    fn mismatched_or_truncated_blobs_are_rejected() {
        assert!(decode(b"").is_none());
        assert!(decode(b"USM\0\x02").is_none());
        for end in 0..UE58_PROPERTY_BAGS.len() {
            let truncated: &'static [u8] = UE58_PROPERTY_BAGS[..end].to_vec().leak();
            assert!(decode(truncated).is_none(), "accepted a blob cut at {end}");
        }
    }
}
