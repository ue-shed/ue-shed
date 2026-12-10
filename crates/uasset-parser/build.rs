//! Precompiles the committed source models into compact blobs the parser decodes at startup.
//!
//! The JSON files under `source-models/` stay the single source of truth. This script reads them
//! with mirrors of the runtime serde types (same tags, renames and unknown-field rules, so it
//! accepts and rejects exactly what `serde_json::from_str::<SourceModel>` would) and writes a
//! blob with interned strings and one-byte variant tags. `src/schema/embedded.rs` decodes it
//! without JSON lexing or string unescaping; a unit test there proves the decoded model equals
//! the JSON one. Keep the tags below in step with that decoder.
#![expect(
    clippy::expect_used,
    reason = "a build script reports a missing input or invalid source model by panicking"
)]

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::{env, fs};

use serde::Deserialize;

const MODELS: [(&str, &str); 2] = [
    ("ue57-data-assets.json", "ue57-data-assets.bin"),
    ("ue58-property-bags.json", "ue58-property-bags.bin"),
];

/// Bumped whenever the blob layout changes; the decoder rejects any other value.
const BLOB_VERSION: u8 = 1;
const MAGIC: &[u8; 4] = b"USM\0";

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    println!("cargo:rerun-if-changed=build.rs");
    for (source, blob) in MODELS {
        let path = manifest.join("source-models").join(source);
        println!("cargo:rerun-if-changed=source-models/{source}");
        let bytes = encode_file(&path);
        fs::write(out.join(blob), bytes).expect("write source-model blob");
    }
}

fn encode_file(path: &Path) -> Vec<u8> {
    let text =
        fs::read_to_string(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let model: SourceModel = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{} is not a valid source model: {error}", path.display()));
    let mut body = Encoder::default();
    body.model(&model);
    let mut blob = Vec::with_capacity(body.bytes.len() + body.text.len() + 64);
    blob.extend_from_slice(MAGIC);
    blob.push(BLOB_VERSION);
    // String table: count, each length, then the concatenated UTF-8 text.
    write_varint(&mut blob, body.lengths.len());
    for length in &body.lengths {
        write_varint(&mut blob, *length);
    }
    blob.extend_from_slice(body.text.as_bytes());
    blob.extend_from_slice(&body.bytes);
    blob
}

// Mirrors of `src/schema.rs` and `src/native.rs`. Only the serde attributes matter here.

#[derive(Deserialize)]
struct SourceModel {
    schema_version: u8,
    engine_version: String,
    classes: Vec<ClassSchema>,
    structs: Vec<StructSchema>,
    native_layouts: BTreeMap<String, NativeLayout>,
}

#[derive(Deserialize)]
struct StructSchema {
    path: String,
    cpp_name: String,
    super_path: Option<String>,
    fields: Vec<FieldSchema>,
}

#[derive(Deserialize)]
struct ClassSchema {
    path: String,
    cpp_name: String,
    super_path: Option<String>,
    fields: Vec<FieldSchema>,
    serialization: Vec<SerializationOperation>,
}

#[derive(Deserialize)]
struct FieldSchema {
    name: String,
    #[serde(rename = "type")]
    field_type: FieldType,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum FieldType {
    Bool,
    Int8,
    #[serde(rename = "uint8")]
    UInt8,
    Int16,
    #[serde(rename = "uint16")]
    UInt16,
    Int32,
    #[serde(rename = "uint32")]
    UInt32,
    Int64,
    #[serde(rename = "uint64")]
    UInt64,
    Float,
    Double,
    Name,
    String,
    Text,
    Enum {
        path: String,
    },
    Struct {
        path: String,
    },
    Class {
        class_path: Option<String>,
    },
    Object {
        class_path: Option<String>,
    },
    SoftObject {
        class_path: Option<String>,
    },
    Array {
        inner: Box<FieldType>,
    },
    Set {
        inner: Box<FieldType>,
    },
    Map {
        key: Box<FieldType>,
        value: Box<FieldType>,
    },
    Unknown {
        cpp_type: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SerializationOperation {
    TaggedProperties,
    ObjectGuid,
    DataTableRows { row_struct_property: String },
    CurveTableRows,
    EnumData,
    StructDefinition,
    StructFlags,
    StructDefaultInstance,
    SkeletonReferenceBones,
    AnimationSkeletonGuid,
    AnimSequenceUncookedData,
    StringTableData,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum NativeLayout {
    String,
    Name,
    Int64,
    Int32,
    Float,
    Double,
    Bool,
    UInt8,
    Padding { bytes: u8 },
    Record { fields: Vec<NativeField> },
    Array { element: Box<Self> },
    SizedArray { stride: u32, element: Box<Self> },
    Map { key: Box<Self>, value: Box<Self> },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeField {
    name: String,
    layout: NativeLayout,
}

#[derive(Default)]
struct Encoder {
    bytes: Vec<u8>,
    text: String,
    lengths: Vec<usize>,
    interned: HashMap<String, usize>,
}

impl Encoder {
    fn varint(&mut self, value: usize) {
        write_varint(&mut self.bytes, value);
    }

    fn tag(&mut self, tag: u8) {
        self.bytes.push(tag);
    }

    fn intern(&mut self, value: &str) -> usize {
        if let Some(index) = self.interned.get(value) {
            return *index;
        }
        let index = self.lengths.len();
        self.text.push_str(value);
        self.lengths.push(value.len());
        self.interned.insert(value.to_owned(), index);
        index
    }

    fn str(&mut self, value: &str) {
        let index = self.intern(value);
        self.varint(index);
    }

    /// `None` is 0; `Some` is its string index plus one.
    fn optional_str(&mut self, value: Option<&str>) {
        let index = value.map_or(0, |value| self.intern(value) + 1);
        self.varint(index);
    }

    fn model(&mut self, model: &SourceModel) {
        self.tag(model.schema_version);
        self.str(&model.engine_version);
        self.varint(model.classes.len());
        for class in &model.classes {
            self.str(&class.path);
            self.str(&class.cpp_name);
            self.optional_str(class.super_path.as_deref());
            self.fields(&class.fields);
            self.varint(class.serialization.len());
            for operation in &class.serialization {
                self.operation(operation);
            }
        }
        self.varint(model.structs.len());
        for structure in &model.structs {
            self.str(&structure.path);
            self.str(&structure.cpp_name);
            self.optional_str(structure.super_path.as_deref());
            self.fields(&structure.fields);
        }
        self.varint(model.native_layouts.len());
        for (name, layout) in &model.native_layouts {
            self.str(name);
            self.layout(layout);
        }
    }

    fn fields(&mut self, fields: &[FieldSchema]) {
        self.varint(fields.len());
        for field in fields {
            self.str(&field.name);
            self.field_type(&field.field_type);
        }
    }

    fn field_type(&mut self, field_type: &FieldType) {
        match field_type {
            FieldType::Bool => self.tag(0),
            FieldType::Int8 => self.tag(1),
            FieldType::UInt8 => self.tag(2),
            FieldType::Int16 => self.tag(3),
            FieldType::UInt16 => self.tag(4),
            FieldType::Int32 => self.tag(5),
            FieldType::UInt32 => self.tag(6),
            FieldType::Int64 => self.tag(7),
            FieldType::UInt64 => self.tag(8),
            FieldType::Float => self.tag(9),
            FieldType::Double => self.tag(10),
            FieldType::Name => self.tag(11),
            FieldType::String => self.tag(12),
            FieldType::Text => self.tag(13),
            FieldType::Enum { path } => {
                self.tag(14);
                self.str(path);
            }
            FieldType::Struct { path } => {
                self.tag(15);
                self.str(path);
            }
            FieldType::Class { class_path } => {
                self.tag(16);
                self.optional_str(class_path.as_deref());
            }
            FieldType::Object { class_path } => {
                self.tag(17);
                self.optional_str(class_path.as_deref());
            }
            FieldType::SoftObject { class_path } => {
                self.tag(18);
                self.optional_str(class_path.as_deref());
            }
            FieldType::Array { inner } => {
                self.tag(19);
                self.field_type(inner);
            }
            FieldType::Set { inner } => {
                self.tag(20);
                self.field_type(inner);
            }
            FieldType::Map { key, value } => {
                self.tag(21);
                self.field_type(key);
                self.field_type(value);
            }
            FieldType::Unknown { cpp_type } => {
                self.tag(22);
                self.str(cpp_type);
            }
        }
    }

    fn operation(&mut self, operation: &SerializationOperation) {
        match operation {
            SerializationOperation::TaggedProperties => self.tag(0),
            SerializationOperation::ObjectGuid => self.tag(1),
            SerializationOperation::DataTableRows {
                row_struct_property,
            } => {
                self.tag(2);
                self.str(row_struct_property);
            }
            SerializationOperation::CurveTableRows => self.tag(3),
            SerializationOperation::EnumData => self.tag(4),
            SerializationOperation::StructDefinition => self.tag(5),
            SerializationOperation::StructFlags => self.tag(6),
            SerializationOperation::StructDefaultInstance => self.tag(7),
            SerializationOperation::SkeletonReferenceBones => self.tag(8),
            SerializationOperation::AnimationSkeletonGuid => self.tag(9),
            SerializationOperation::AnimSequenceUncookedData => self.tag(10),
            SerializationOperation::StringTableData => self.tag(11),
        }
    }

    fn layout(&mut self, layout: &NativeLayout) {
        match layout {
            NativeLayout::String => self.tag(0),
            NativeLayout::Name => self.tag(1),
            NativeLayout::Int64 => self.tag(2),
            NativeLayout::Int32 => self.tag(3),
            NativeLayout::Float => self.tag(4),
            NativeLayout::Double => self.tag(5),
            NativeLayout::Bool => self.tag(6),
            NativeLayout::UInt8 => self.tag(7),
            NativeLayout::Padding { bytes } => {
                self.tag(8);
                self.tag(*bytes);
            }
            NativeLayout::Record { fields } => {
                self.tag(9);
                self.varint(fields.len());
                for field in fields {
                    self.str(&field.name);
                    self.layout(&field.layout);
                }
            }
            NativeLayout::Array { element } => {
                self.tag(10);
                self.layout(element);
            }
            NativeLayout::SizedArray { stride, element } => {
                self.tag(11);
                self.varint(*stride as usize);
                self.layout(element);
            }
            NativeLayout::Map { key, value } => {
                self.tag(12);
                self.layout(key);
                self.layout(value);
            }
        }
    }
}

/// Unsigned LEB128.
fn write_varint(bytes: &mut Vec<u8>, mut value: usize) {
    loop {
        let low = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            bytes.push(low);
            return;
        }
        bytes.push(low | 0x80);
    }
}
