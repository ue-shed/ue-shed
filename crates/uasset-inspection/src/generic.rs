use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;
use uasset_parser::asset::{
    ANIM_SEQUENCE_CLASS, DATA_ASSET_CLASS, PRIMARY_DATA_ASSET_CLASS, SKELETON_CLASS,
    USERDEFINEDENUM_CLASS, USERDEFINEDSTRUCT_CLASS,
};
use uasset_parser::asset::{
    AssetDecodeContext, AssetDecodeSession, AssetErrorKind, DecodedAsset, EnumCppForm,
};
use uasset_parser::package::{
    ObjectPath, PackageError, PackageErrorKind, PackageIndex, TableLocation,
};
use uasset_parser::property::{PropertyRecord, PropertyValue, RawReason};
use uasset_parser::schema::{SchemaProvider, embedded_source_model};
use uasset_parser::{Package, PackageSummary};

mod json;

pub use json::{
    InspectionJsonError, InspectionJsonStatus, inspect_bytes_json, write_inspection_json,
    write_inspection_json_from_package, write_inspection_json_from_package_with_schemas,
    write_inspection_json_with_schemas,
};

pub const SCHEMA_VERSION: u8 = 8;

fn serialize_f32_as_f64<S>(value: &f32, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_f64(f64::from(*value))
}

/// Decodes one package into the typed generic inspection projection.
///
/// This is the native ownership boundary for package inspection. Serialization is kept in
/// [`inspect_bytes_json`] and [`inspect_bytes_value`] for the WASM and compatibility adapters;
/// callers that already have a Rust protocol boundary should consume this result directly.
pub fn inspect_bytes(path: &str, bytes: &[u8]) -> Result<InspectOutput, Box<ErrorOutput>> {
    inspect_bytes_with_schemas(path, bytes, embedded_source_model())
}

/// Decodes one package with an explicit generated source model.
///
/// Hosts that generate project-native class metadata can use this without changing package bytes
/// or relying on parser-global state. Ordinary callers use [`inspect_bytes`]'s embedded engine-only
/// model.
pub fn inspect_bytes_with_schemas(
    path: &str,
    bytes: &[u8],
    schemas: &dyn SchemaProvider,
) -> Result<InspectOutput, Box<ErrorOutput>> {
    match Package::parse(bytes) {
        Ok(package) => Ok(InspectOutput::from_package(
            path.to_owned(),
            bytes,
            &package,
            schemas,
        )),
        Err(error) => Err(Box::new(ErrorOutput::package(path.to_owned(), &error))),
    }
}

/// Returns the generic inspection projection as a JSON value without an intermediate UTF-8
/// string. Native protocol execution should use [`inspect_bytes`] instead of converting this
/// value back into Rust structs.
pub fn inspect_bytes_value(path: &str, bytes: &[u8]) -> Value {
    let serialized = match inspect_bytes(path, bytes) {
        Ok(output) => serde_json::to_value(output),
        Err(error) => serde_json::to_value(*error),
    };
    serialized.unwrap_or_else(|error| {
        serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "status": "error",
            "path": path,
            "kind": "internal",
            "message": error.to_string()
        })
    })
}

#[derive(Serialize)]
pub struct InspectOutput {
    pub schema_version: u8,
    pub status: &'static str,
    pub path: String,
    pub package: PackageOutput,
    pub assets: Vec<AssetOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<uasset_parser::metadata::PackageMetadata>,
    /// Exports that failed to decode. Non-empty implies `status: "partial"`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub decode_errors: Vec<DecodeErrorOutput>,
}

#[derive(Debug, Serialize)]
pub struct DecodeErrorOutput {
    pub object_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_path: Option<String>,
    pub kind: &'static str,
    pub message: String,
    /// The logical field being read when decoding failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// The absolute byte offset in the package where decoding failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
}

impl InspectOutput {
    fn from_summary(path: String, summary: &PackageSummary) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            status: "ok",
            path,
            package: PackageOutput {
                name: summary.package_name.clone(),
                version: VersionOutput {
                    legacy_file: summary.versions.legacy_file_version,
                    legacy_ue3: summary.versions.legacy_ue3,
                    ue4: summary.versions.ue4,
                    ue5: summary.versions.ue5,
                    licensee: summary.versions.licensee,
                },
                package_flags: summary.versions.package_flags.bits(),
                summary_size: summary.span.len(),
                total_header_size: summary.total_header_size,
                names: TableOutput::from(summary.names),
                soft_object_paths: summary
                    .soft_object_paths
                    .map(|table| SoftObjectPathsOutput {
                        count: table.count,
                        offset: table.offset.get(),
                        parsed_count: 0,
                    }),
                imports: TableOutput::from(summary.imports),
                exports: TableOutput::from(summary.exports),
            },
            assets: Vec::new(),
            metadata: None,
            decode_errors: Vec::new(),
        }
    }

    /// Decodes every export, collecting per-export failures instead of aborting.
    /// A single unsupported or malformed export no longer blanks the whole file;
    /// callers report `status: "partial"` when `decode_errors` is non-empty.
    fn from_package(
        path: String,
        source: &[u8],
        package: &Package,
        schemas: &dyn SchemaProvider,
    ) -> Self {
        let mut output = Self::from_summary(path, &package.summary);
        if let Some(table) = &mut output.package.soft_object_paths {
            table.parsed_count = package.soft_object_paths.len();
        }
        output.metadata = match package.read_metadata(source) {
            Ok(metadata) => {
                metadata.filter(|data| !data.root.is_empty() || !data.objects.is_empty())
            }
            Err(error) => {
                output.decode_errors.push(DecodeErrorOutput {
                    object_path: package.summary.package_name.clone(),
                    class_path: None,
                    kind: ErrorOutput::package(String::new(), &error).kind,
                    message: error.to_string(),
                    field: Some(error.path().to_owned()),
                    offset: error.offset(),
                });
                None
            }
        };
        let context = AssetDecodeContext {
            property_filter: None,
            source,
            package,
            schemas,
        };
        let mut decoder = AssetDecodeSession::new(&context);
        for export in &package.exports {
            match decoder.decode(export) {
                Ok(Some(decoded)) => {
                    output
                        .assets
                        .push(asset_output_from_decoded(package, decoded));
                }
                Ok(None) => {}
                Err(error) => {
                    output.decode_errors.push(DecodeErrorOutput {
                        object_path: export.object_path.to_string(),
                        class_path: export.class_path.as_ref().map(ToString::to_string),
                        kind: asset_error_kind_name(error.kind()),
                        message: error.message().to_owned(),
                        field: error.field().map(ToOwned::to_owned),
                        offset: error.offset(),
                    });
                }
            }
        }
        if !output.decode_errors.is_empty() {
            output.status = "partial";
        }
        output
    }
}

fn asset_error_kind_name(kind: AssetErrorKind) -> &'static str {
    match kind {
        AssetErrorKind::MalformedData => "malformed_data",
        AssetErrorKind::ResourceLimit => "resource_limit",
        AssetErrorKind::UnsupportedFormat => "unsupported_format",
        AssetErrorKind::UnsupportedVersion => "unsupported_version",
        AssetErrorKind::UnsupportedCapability => "unsupported_capability",
    }
}

fn asset_output_from_decoded(package: &Package, decoded: DecodedAsset) -> AssetOutput {
    match decoded {
        DecodedAsset::DataTable(datatable) => {
            let row_count = datatable.rows.len();
            AssetOutput {
                native_data: None,
                tail_bytes: 0,
                bones: Vec::new(),
                reference_pose: None,
                kind: match datatable.kind {
                    uasset_parser::asset::DataTableKind::Plain => "DataTable",
                    uasset_parser::asset::DataTableKind::Composite => "CompositeDataTable",
                },
                object_path: datatable.object_path.into_string(),
                class_path: None,
                object_guid: datatable.object_guid.map(|guid| guid.to_string()),
                row_struct: datatable.row_struct.map(ObjectPath::into_string),
                parent_tables: datatable
                    .parent_tables
                    .into_iter()
                    .map(ObjectPath::into_string)
                    .collect(),
                string_table_namespace: None,
                string_table_entries: Vec::new(),
                string_table_metadata: Default::default(),
                enum_cpp_form: None,
                enum_entries: Vec::new(),
                struct_flags: None,
                struct_fields: Vec::new(),
                properties: Vec::new(),
                row_count,
                curve_rows: Vec::new(),
                rows: datatable
                    .rows
                    .into_iter()
                    .map(|row| RowOutput {
                        name: resolve_name_or_placeholder(package, row.name),
                        properties: property_outputs(package, row.properties),
                    })
                    .collect(),
            }
        }
        DecodedAsset::CurveTable(curve_table) => {
            let row_count = curve_table.rows.len();
            AssetOutput {
                native_data: None,
                tail_bytes: 0,
                bones: Vec::new(),
                reference_pose: None,
                kind: "CurveTable",
                object_path: curve_table.object_path.into_string(),
                class_path: Some(uasset_parser::asset::CURVETABLE_CLASS.to_owned()),
                object_guid: None,
                row_struct: None,
                parent_tables: Vec::new(),
                string_table_namespace: None,
                string_table_entries: Vec::new(),
                string_table_metadata: Default::default(),
                enum_cpp_form: None,
                enum_entries: Vec::new(),
                struct_flags: None,
                struct_fields: Vec::new(),
                properties: property_outputs(package, curve_table.properties),
                row_count,
                curve_rows: curve_table
                    .rows
                    .into_iter()
                    .map(|row| CurveRowOutput {
                        name: resolve_name_or_placeholder(package, row.name),
                        keys: row
                            .keys
                            .into_iter()
                            .map(|key| CurveKeyOutput {
                                time: key.time(),
                                value: key.value(),
                            })
                            .collect(),
                    })
                    .collect(),
                rows: Vec::new(),
            }
        }
        DecodedAsset::StringTable(string_table) => AssetOutput {
            native_data: None,
            tail_bytes: 0,
            bones: Vec::new(),
            reference_pose: None,
            kind: "StringTable",
            object_path: string_table.object_path.into_string(),
            class_path: Some(uasset_parser::asset::STRINGTABLE_CLASS.to_owned()),
            object_guid: None,
            row_struct: None,
            parent_tables: Vec::new(),
            string_table_namespace: Some(string_table.namespace),
            string_table_metadata: string_table.metadata,
            string_table_entries: string_table
                .entries
                .into_iter()
                .map(|entry| StringTableEntryOutput {
                    key: entry.key,
                    source: entry.source,
                    dev_notes: entry.dev_notes,
                })
                .collect(),
            enum_cpp_form: None,
            enum_entries: Vec::new(),
            struct_flags: None,
            struct_fields: Vec::new(),
            properties: Vec::new(),
            row_count: 0,
            curve_rows: Vec::new(),
            rows: Vec::new(),
        },
        DecodedAsset::DataAsset(data_asset) => {
            let kind = data_asset_kind(data_asset.class_path.as_str());
            AssetOutput {
                native_data: None,
                tail_bytes: 0,
                bones: Vec::new(),
                reference_pose: None,
                kind,
                object_path: data_asset.object_path.into_string(),
                class_path: Some(data_asset.class_path.into_string()),
                object_guid: data_asset.object_guid.map(|guid| guid.to_string()),
                row_struct: None,
                parent_tables: Vec::new(),
                string_table_namespace: None,
                string_table_entries: Vec::new(),
                string_table_metadata: Default::default(),
                enum_cpp_form: None,
                enum_entries: Vec::new(),
                struct_flags: None,
                struct_fields: Vec::new(),
                properties: property_outputs(package, data_asset.properties),
                row_count: 0,
                curve_rows: Vec::new(),
                rows: Vec::new(),
            }
        }
        DecodedAsset::UObject(object)
        | DecodedAsset::Function(uasset_parser::asset::DecodedFunction { object, .. }) => {
            AssetOutput {
                kind: "UObject",
                object_path: object.object_path.into_string(),
                class_path: Some(object.class_path.into_string()),
                object_guid: object.object_guid.map(|guid| guid.to_string()),
                row_struct: None,
                parent_tables: Vec::new(),
                string_table_namespace: None,
                string_table_entries: Vec::new(),
                string_table_metadata: Default::default(),
                enum_cpp_form: None,
                enum_entries: Vec::new(),
                struct_flags: None,
                struct_fields: Vec::new(),
                properties: property_outputs(package, object.properties),
                native_data: object
                    .native_data
                    .map(|value| Box::new(value_output(package, *value))),
                tail_bytes: object.tail.len(),
                bones: Vec::new(),
                reference_pose: None,
                row_count: 0,
                curve_rows: Vec::new(),
                rows: Vec::new(),
            }
        }
        DecodedAsset::BlueprintGraphNode(node) => AssetOutput {
            kind: "UObject",
            object_path: node.object_path.into_string(),
            class_path: Some(node.class_path.into_string()),
            object_guid: node.object_guid.map(|guid| guid.to_string()),
            row_struct: None,
            parent_tables: Vec::new(),
            string_table_namespace: None,
            string_table_entries: Vec::new(),
            string_table_metadata: Default::default(),
            enum_cpp_form: None,
            enum_entries: Vec::new(),
            struct_flags: None,
            struct_fields: Vec::new(),
            properties: property_outputs(package, node.properties),
            native_data: None,
            tail_bytes: node.tail.len(),
            bones: Vec::new(),
            reference_pose: None,
            row_count: 0,
            curve_rows: Vec::new(),
            rows: Vec::new(),
        },
        DecodedAsset::AnimSequence(sequence) => AssetOutput {
            kind: "UObject",
            object_path: sequence.object_path.into_string(),
            class_path: Some(ANIM_SEQUENCE_CLASS.to_owned()),
            object_guid: sequence.object_guid.map(|guid| guid.to_string()),
            row_struct: None,
            parent_tables: Vec::new(),
            string_table_namespace: None,
            string_table_entries: Vec::new(),
            string_table_metadata: Default::default(),
            enum_cpp_form: None,
            enum_entries: Vec::new(),
            struct_flags: None,
            struct_fields: Vec::new(),
            properties: property_outputs(package, sequence.properties),
            native_data: None,
            tail_bytes: 0,
            bones: Vec::new(),
            reference_pose: None,
            row_count: 0,
            curve_rows: Vec::new(),
            rows: Vec::new(),
        },
        DecodedAsset::Skeleton(skeleton) => AssetOutput {
            kind: "Skeleton",
            object_path: skeleton.object_path.into_string(),
            class_path: Some(SKELETON_CLASS.to_owned()),
            object_guid: skeleton.object_guid.map(|guid| guid.to_string()),
            row_struct: None,
            parent_tables: Vec::new(),
            string_table_namespace: None,
            string_table_entries: Vec::new(),
            string_table_metadata: Default::default(),
            enum_cpp_form: None,
            enum_entries: Vec::new(),
            struct_flags: None,
            struct_fields: Vec::new(),
            properties: property_outputs(package, skeleton.properties),
            native_data: None,
            tail_bytes: skeleton.tail.len(),
            reference_pose: skeleton
                .reference_pose
                .map(|value| Box::new(value_output(package, value))),
            bones: skeleton
                .bones
                .into_iter()
                .map(|bone| BoneOutput {
                    name: resolve_name_or_placeholder(package, bone.name),
                    parent_index: bone.parent_index,
                })
                .collect(),
            row_count: 0,
            curve_rows: Vec::new(),
            rows: Vec::new(),
        },
        DecodedAsset::Enum(decoded_enum) => {
            let row_count = decoded_enum.entries.len();
            AssetOutput {
                native_data: None,
                tail_bytes: 0,
                bones: Vec::new(),
                reference_pose: None,
                kind: "Enum",
                object_path: decoded_enum.object_path.into_string(),
                class_path: Some(USERDEFINEDENUM_CLASS.to_owned()),
                object_guid: None,
                row_struct: None,
                parent_tables: Vec::new(),
                string_table_namespace: None,
                string_table_entries: Vec::new(),
                string_table_metadata: Default::default(),
                enum_cpp_form: Some(enum_cpp_form_name(decoded_enum.cpp_form)),
                enum_entries: decoded_enum
                    .entries
                    .into_iter()
                    .map(|entry| EnumEntryOutput {
                        name: resolve_name_or_placeholder(package, entry.name),
                        value: entry.value,
                        display_name: entry.display_name,
                    })
                    .collect(),
                struct_flags: None,
                struct_fields: Vec::new(),
                properties: Vec::new(),
                row_count,
                curve_rows: Vec::new(),
                rows: Vec::new(),
            }
        }
        DecodedAsset::Struct(decoded_struct) => {
            let row_count = decoded_struct.fields.len();
            AssetOutput {
                native_data: None,
                tail_bytes: 0,
                bones: Vec::new(),
                reference_pose: None,
                kind: "Struct",
                object_path: decoded_struct.object_path.into_string(),
                class_path: Some(USERDEFINEDSTRUCT_CLASS.to_owned()),
                object_guid: None,
                row_struct: None,
                parent_tables: Vec::new(),
                string_table_namespace: None,
                string_table_entries: Vec::new(),
                string_table_metadata: Default::default(),
                enum_cpp_form: None,
                enum_entries: Vec::new(),
                struct_flags: Some(decoded_struct.struct_flags),
                struct_fields: decoded_struct
                    .fields
                    .into_iter()
                    .map(|field| StructFieldOutput {
                        name: resolve_name_or_placeholder(package, field.name),
                        type_name: resolve_name_or_placeholder(package, field.type_name),
                        referenced_path: field.referenced_path.map(ObjectPath::into_string),
                        display_name: field.display_name,
                    })
                    .collect(),
                properties: property_outputs(package, decoded_struct.default_values),
                row_count,
                curve_rows: Vec::new(),
                rows: Vec::new(),
            }
        }
    }
}

fn enum_cpp_form_name(cpp_form: EnumCppForm) -> &'static str {
    match cpp_form {
        EnumCppForm::Regular => "Regular",
        EnumCppForm::Namespaced => "Namespaced",
        EnumCppForm::EnumClass => "EnumClass",
    }
}

pub(crate) fn property_outputs(
    package: &Package,
    stream: uasset_parser::property::PropertyStream,
) -> Vec<PropertyOutput> {
    stream
        .records
        .into_iter()
        .map(|record| PropertyOutput::from_record(record, package))
        .collect()
}

fn data_asset_kind(class_path: &str) -> &'static str {
    match class_path {
        PRIMARY_DATA_ASSET_CLASS => "PrimaryDataAsset",
        DATA_ASSET_CLASS => "DataAsset",
        _ => "DataAsset",
    }
}

#[derive(Serialize)]
pub struct PackageOutput {
    pub name: String,
    pub version: VersionOutput,
    pub package_flags: u32,
    pub summary_size: u64,
    pub total_header_size: u32,
    pub names: TableOutput,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_object_paths: Option<SoftObjectPathsOutput>,
    pub imports: TableOutput,
    pub exports: TableOutput,
}

#[derive(Serialize)]
pub struct SoftObjectPathsOutput {
    pub count: u32,
    pub offset: u64,
    pub parsed_count: usize,
}

#[derive(Serialize)]
pub struct AssetOutput {
    pub kind: &'static str,
    pub object_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_guid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_struct: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parent_tables: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub string_table_namespace: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub string_table_entries: Vec<StringTableEntryOutput>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub string_table_metadata: uasset_parser::asset::StringTableMetadata,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enum_cpp_form: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub enum_entries: Vec<EnumEntryOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub struct_flags: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub struct_fields: Vec<StructFieldOutput>,
    pub properties: Vec<PropertyOutput>,
    /// Decoded native records, separate from tagged properties.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_data: Option<Box<PropertyValueOutput>>,
    /// Count of unparsed class-specific bytes retained after the property stream
    /// (e.g. a `StaticMesh`/`Texture2D` binary tail). Omitted when zero.
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub tail_bytes: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bones: Vec<BoneOutput>,
    /// Box the optional pose so assets without a Skeleton do not reserve a full value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_pose: Option<Box<PropertyValueOutput>>,
    pub row_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub curve_rows: Vec<CurveRowOutput>,
    pub rows: Vec<RowOutput>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

#[derive(Serialize)]
pub struct BoneOutput {
    pub name: String,
    pub parent_index: i32,
}

#[derive(Serialize)]
pub struct EnumEntryOutput {
    pub name: String,
    pub value: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[derive(Serialize)]
pub struct StructFieldOutput {
    pub name: String,
    #[serde(rename = "type")]
    pub type_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub referenced_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[derive(Serialize)]
pub struct RowOutput {
    pub name: String,
    pub properties: Vec<PropertyOutput>,
}

#[derive(Serialize)]
pub struct CurveRowOutput {
    pub name: String,
    pub keys: Vec<CurveKeyOutput>,
}

#[derive(Serialize)]
pub struct CurveKeyOutput {
    #[serde(serialize_with = "serialize_f32_as_f64")]
    pub time: f32,
    #[serde(serialize_with = "serialize_f32_as_f64")]
    pub value: f32,
}

#[derive(Serialize)]
pub struct StringTableEntryOutput {
    pub key: String,
    pub source: String,
    pub dev_notes: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PropertyOutput {
    pub name: String,
    #[serde(rename = "type")]
    pub type_name: String,
    #[serde(flatten)]
    pub value: PropertyValueOutput,
}

impl Serialize for PropertyOutput {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(2 + self.value.field_count()))?;
        map.serialize_entry("name", &self.name)?;
        map.serialize_entry("type", &self.type_name)?;
        self.value.serialize_fields_into_map(&mut map)?;
        map.end()
    }
}

impl PropertyOutput {
    fn from_record(record: PropertyRecord, package: &Package) -> Self {
        // `value_output` is the single `PropertyValue -> PropertyValueOutput`
        // seam, so a new value kind is added in exactly one place. Only the
        // top-level `Raw` size is record-specific: nested raw values inside
        // arrays/maps/structs have no owning payload span and report 0.
        let mut value = value_output(package, record.value);
        if let PropertyValueOutput::Raw { size, .. } = &mut value {
            *size = record.payload.len();
        }
        Self {
            name: resolve_name_or_placeholder(package, record.name),
            type_name: resolve_name_or_placeholder(package, record.type_name.name),
            value,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct MapEntryOutput {
    pub key: PropertyValueOutput,
    pub value: PropertyValueOutput,
}

struct F32AsF64(f32);

impl Serialize for F32AsF64 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serialize_f32_as_f64(&self.0, serializer)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "value_kind", rename_all = "snake_case")]
pub enum PropertyValueOutput {
    NativeStruct {
        fields: Vec<NativeFieldOutput>,
    },
    InstancedStruct {
        struct_type: Option<String>,
        size: u64,
        value: Option<Box<PropertyValueOutput>>,
    },
    Bool {
        value: bool,
    },
    Int {
        value: i64,
    },
    Uint {
        value: u64,
    },
    Float {
        value: f32,
    },
    Double {
        value: f64,
    },
    Name {
        value: String,
    },
    Enum {
        value: String,
    },
    String {
        value: String,
    },
    Text {
        value: String,
        history: String,
        namespace: Option<String>,
        table_id: Option<String>,
        key: Option<String>,
        #[serde(default)]
        dev_notes: Option<String>,
    },
    Vector {
        x: f64,
        y: f64,
        z: f64,
    },
    IntPoint {
        x: i32,
        y: i32,
    },
    Rotator {
        pitch: f64,
        yaw: f64,
        roll: f64,
    },
    Color {
        r: u8,
        g: u8,
        b: u8,
        a: u8,
    },
    LinearColor {
        r: f32,
        g: f32,
        b: f32,
        a: f32,
    },
    DataTableRowHandle {
        table_object_path: Option<String>,
        row_name: String,
    },
    ObjectRef {
        value: Option<String>,
    },
    Guid {
        value: String,
    },
    SoftObjectPath {
        value: String,
    },
    Array {
        values: Vec<PropertyValueOutput>,
    },
    Set {
        values: Vec<PropertyValueOutput>,
    },
    Map {
        entries: Vec<MapEntryOutput>,
    },
    Struct {
        properties: Vec<PropertyOutput>,
    },
    Raw {
        reason: String,
        size: u64,
    },
}

impl PropertyValueOutput {
    fn field_count(&self) -> usize {
        match self {
            Self::NativeStruct { .. }
            | Self::Bool { .. }
            | Self::Int { .. }
            | Self::Uint { .. }
            | Self::Float { .. }
            | Self::Double { .. }
            | Self::Name { .. }
            | Self::Enum { .. }
            | Self::String { .. }
            | Self::ObjectRef { .. }
            | Self::Guid { .. }
            | Self::SoftObjectPath { .. }
            | Self::Array { .. }
            | Self::Set { .. }
            | Self::Map { .. }
            | Self::Struct { .. } => 2,
            Self::IntPoint { .. } | Self::DataTableRowHandle { .. } | Self::Raw { .. } => 3,
            Self::InstancedStruct { .. } | Self::Vector { .. } | Self::Rotator { .. } => 4,
            Self::Color { .. } | Self::LinearColor { .. } => 5,
            Self::Text {
                namespace,
                table_id,
                key,
                dev_notes,
                ..
            } => {
                3 + usize::from(namespace.is_some())
                    + usize::from(table_id.is_some())
                    + usize::from(key.is_some())
                    + usize::from(dev_notes.is_some())
            }
        }
    }

    fn serialize_fields_into_map<M: SerializeMap>(&self, map: &mut M) -> Result<(), M::Error> {
        match self {
            Self::NativeStruct { fields } => {
                map.serialize_entry("value_kind", "native_struct")?;
                map.serialize_entry("fields", fields)
            }
            Self::InstancedStruct {
                struct_type,
                size,
                value,
            } => {
                map.serialize_entry("value_kind", "instanced_struct")?;
                map.serialize_entry("struct_type", struct_type)?;
                map.serialize_entry("size", size)?;
                map.serialize_entry("value", value)
            }
            Self::Bool { value } => {
                map.serialize_entry("value_kind", "bool")?;
                map.serialize_entry("value", value)
            }
            Self::Int { value } => {
                map.serialize_entry("value_kind", "int")?;
                map.serialize_entry("value", value)
            }
            Self::Uint { value } => {
                map.serialize_entry("value_kind", "uint")?;
                map.serialize_entry("value", value)
            }
            Self::Float { value } => {
                map.serialize_entry("value_kind", "float")?;
                map.serialize_entry("value", &F32AsF64(*value))
            }
            Self::Double { value } => {
                map.serialize_entry("value_kind", "double")?;
                map.serialize_entry("value", value)
            }
            Self::Name { value } => {
                map.serialize_entry("value_kind", "name")?;
                map.serialize_entry("value", value)
            }
            Self::Enum { value } => {
                map.serialize_entry("value_kind", "enum")?;
                map.serialize_entry("value", value)
            }
            Self::String { value } => {
                map.serialize_entry("value_kind", "string")?;
                map.serialize_entry("value", value)
            }
            Self::Text {
                value,
                history,
                namespace,
                table_id,
                key,
                dev_notes,
            } => {
                map.serialize_entry("value_kind", "text")?;
                map.serialize_entry("value", value)?;
                map.serialize_entry("history", history)?;
                if let Some(namespace) = namespace {
                    map.serialize_entry("namespace", namespace)?;
                }
                if let Some(table_id) = table_id {
                    map.serialize_entry("table_id", table_id)?;
                }
                if let Some(key) = key {
                    map.serialize_entry("key", key)?;
                }
                if let Some(dev_notes) = dev_notes {
                    map.serialize_entry("dev_notes", dev_notes)?;
                }
                Ok(())
            }
            Self::Vector { x, y, z } => {
                map.serialize_entry("value_kind", "vector")?;
                map.serialize_entry("x", x)?;
                map.serialize_entry("y", y)?;
                map.serialize_entry("z", z)
            }
            Self::IntPoint { x, y } => {
                map.serialize_entry("value_kind", "int_point")?;
                map.serialize_entry("x", x)?;
                map.serialize_entry("y", y)
            }
            Self::Rotator { pitch, yaw, roll } => {
                map.serialize_entry("value_kind", "rotator")?;
                map.serialize_entry("pitch", pitch)?;
                map.serialize_entry("yaw", yaw)?;
                map.serialize_entry("roll", roll)
            }
            Self::Color { r, g, b, a } => {
                map.serialize_entry("value_kind", "color")?;
                map.serialize_entry("r", r)?;
                map.serialize_entry("g", g)?;
                map.serialize_entry("b", b)?;
                map.serialize_entry("a", a)
            }
            Self::LinearColor { r, g, b, a } => {
                map.serialize_entry("value_kind", "linear_color")?;
                map.serialize_entry("r", &F32AsF64(*r))?;
                map.serialize_entry("g", &F32AsF64(*g))?;
                map.serialize_entry("b", &F32AsF64(*b))?;
                map.serialize_entry("a", &F32AsF64(*a))
            }
            Self::DataTableRowHandle {
                table_object_path,
                row_name,
            } => {
                map.serialize_entry("value_kind", "data_table_row_handle")?;
                map.serialize_entry("table_object_path", table_object_path)?;
                map.serialize_entry("row_name", row_name)
            }
            Self::ObjectRef { value } => {
                map.serialize_entry("value_kind", "object_ref")?;
                map.serialize_entry("value", value)
            }
            Self::Guid { value } => {
                map.serialize_entry("value_kind", "guid")?;
                map.serialize_entry("value", value)
            }
            Self::SoftObjectPath { value } => {
                map.serialize_entry("value_kind", "soft_object_path")?;
                map.serialize_entry("value", value)
            }
            Self::Array { values } => {
                map.serialize_entry("value_kind", "array")?;
                map.serialize_entry("values", values)
            }
            Self::Set { values } => {
                map.serialize_entry("value_kind", "set")?;
                map.serialize_entry("values", values)
            }
            Self::Map { entries } => {
                map.serialize_entry("value_kind", "map")?;
                map.serialize_entry("entries", entries)
            }
            Self::Struct { properties } => {
                map.serialize_entry("value_kind", "struct")?;
                map.serialize_entry("properties", properties)
            }
            Self::Raw { reason, size } => {
                map.serialize_entry("value_kind", "raw")?;
                map.serialize_entry("reason", reason)?;
                map.serialize_entry("size", size)
            }
        }
    }
}

impl Serialize for PropertyValueOutput {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.field_count()))?;
        self.serialize_fields_into_map(&mut map)?;
        map.end()
    }
}

pub(crate) fn value_output(package: &Package, value: PropertyValue) -> PropertyValueOutput {
    match value {
        PropertyValue::NativeStruct { fields } => PropertyValueOutput::NativeStruct {
            fields: fields
                .into_iter()
                .map(|field| NativeFieldOutput {
                    name: field.name.into_owned(),
                    value: value_output(package, field.value),
                })
                .collect(),
        },
        PropertyValue::InstancedStruct(instance) => {
            let uasset_parser::property::InstancedStructValue {
                struct_type,
                payload,
                value,
            } = *instance;
            PropertyValueOutput::InstancedStruct {
                struct_type: resolve_object_ref(package, struct_type),
                size: payload.len(),
                value: value.map(|value| {
                    let mut output = value_output(package, *value);
                    if let PropertyValueOutput::Raw { size, .. } = &mut output {
                        *size = payload.len();
                    }
                    Box::new(output)
                }),
            }
        }
        PropertyValue::Bool(value) => PropertyValueOutput::Bool { value },
        PropertyValue::Int(value) => PropertyValueOutput::Int { value },
        PropertyValue::UInt(value) => PropertyValueOutput::Uint { value },
        PropertyValue::Float(value) => PropertyValueOutput::Float { value },
        PropertyValue::Double(value) => PropertyValueOutput::Double { value },
        PropertyValue::Name(name) => PropertyValueOutput::Name {
            value: resolve_name_or_placeholder(package, name),
        },
        PropertyValue::Enum(name) => PropertyValueOutput::Enum {
            value: resolve_name_or_placeholder(package, name),
        },
        PropertyValue::String(value) => PropertyValueOutput::String { value },
        PropertyValue::Text(text) => text_value_output(*text),
        PropertyValue::Vector(vector) => PropertyValueOutput::Vector {
            x: vector.x,
            y: vector.y,
            z: vector.z,
        },
        PropertyValue::IntPoint(point) => PropertyValueOutput::IntPoint {
            x: point.x,
            y: point.y,
        },
        PropertyValue::Rotator(rotator) => PropertyValueOutput::Rotator {
            pitch: rotator.pitch,
            yaw: rotator.yaw,
            roll: rotator.roll,
        },
        PropertyValue::Color(color) => PropertyValueOutput::Color {
            r: color.r,
            g: color.g,
            b: color.b,
            a: color.a,
        },
        PropertyValue::LinearColor(color) => PropertyValueOutput::LinearColor {
            r: color.r,
            g: color.g,
            b: color.b,
            a: color.a,
        },
        PropertyValue::DataTableRowHandle(handle) => PropertyValueOutput::DataTableRowHandle {
            table_object_path: resolve_object_ref(package, handle.table),
            row_name: resolve_name_or_placeholder(package, handle.row_name),
        },
        PropertyValue::DateTime(_) => PropertyValueOutput::Raw {
            reason: "decoded native date time; omitted from generic schema v8".to_owned(),
            size: 0,
        },
        PropertyValue::FrameRange(_) => PropertyValueOutput::Raw {
            reason: "decoded native frame range; omitted from generic schema v8".to_owned(),
            size: 0,
        },
        PropertyValue::ObjectRef(index) => PropertyValueOutput::ObjectRef {
            value: resolve_object_ref(package, index),
        },
        PropertyValue::Guid(guid) => PropertyValueOutput::Guid {
            value: guid.to_string(),
        },
        PropertyValue::SoftObjectPath(path) => PropertyValueOutput::SoftObjectPath { value: path },
        PropertyValue::Array(values) => PropertyValueOutput::Array {
            values: values
                .into_iter()
                .map(|value| value_output(package, value))
                .collect(),
        },
        PropertyValue::Set(values) => PropertyValueOutput::Set {
            values: values
                .into_iter()
                .map(|value| value_output(package, value))
                .collect(),
        },
        PropertyValue::Map(entries) => PropertyValueOutput::Map {
            entries: entries
                .into_iter()
                .map(|entry| MapEntryOutput {
                    key: value_output(package, entry.key),
                    value: value_output(package, entry.value),
                })
                .collect(),
        },
        PropertyValue::Struct(stream) => PropertyValueOutput::Struct {
            properties: property_outputs(package, *stream),
        },
        PropertyValue::Raw { reason } => PropertyValueOutput::Raw {
            reason: render_raw_reason(reason),
            size: 0,
        },
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct NativeFieldOutput {
    pub name: String,
    pub value: PropertyValueOutput,
}

fn text_value_output(text: uasset_parser::property::TextValue) -> PropertyValueOutput {
    use uasset_parser::property::TextHistory;

    let dev_notes = text.dev_notes().map(str::to_owned);
    match text.history {
        TextHistory::None => PropertyValueOutput::Text {
            value: text.source,
            dev_notes,
            history: "none".to_owned(),
            namespace: None,
            table_id: None,
            key: None,
        },
        TextHistory::Base { namespace, key, .. } => PropertyValueOutput::Text {
            value: text.source,
            dev_notes,
            history: "base".to_owned(),
            namespace: Some(namespace),
            table_id: None,
            key: Some(key),
        },
        TextHistory::StringTableEntry { table_id, key } => PropertyValueOutput::Text {
            value: text.source,
            dev_notes,
            history: "string_table".to_owned(),
            namespace: None,
            table_id: Some(table_id),
            key: Some(key),
        },
        TextHistory::NamedFormat { format, .. } | TextHistory::OrderedFormat { format, .. } => {
            let (history, namespace, table_id, key) = text_identity_parts(&format);
            PropertyValueOutput::Text {
                value: text.source,
                dev_notes,
                history: history.to_owned(),
                namespace,
                table_id,
                key,
            }
        }
    }
}

fn text_identity_parts(
    text: &uasset_parser::property::TextValue,
) -> (&'static str, Option<String>, Option<String>, Option<String>) {
    use uasset_parser::property::TextHistory;

    match &text.history {
        TextHistory::Base { namespace, key, .. } => {
            ("base", Some(namespace.clone()), None, Some(key.clone()))
        }
        TextHistory::NamedFormat { format, .. } | TextHistory::OrderedFormat { format, .. } => {
            text_identity_parts(format)
        }
        TextHistory::None => ("none", None, None, None),
        TextHistory::StringTableEntry { table_id, key } => (
            "string_table",
            None,
            Some(table_id.clone()),
            Some(key.clone()),
        ),
    }
}

fn resolve_name_or_placeholder(package: &Package, name: uasset_parser::archive::NameRef) -> String {
    package
        .resolve_name(name)
        .unwrap_or_else(|| "<unresolved>".to_owned())
}

fn resolve_object_ref(package: &Package, index: PackageIndex) -> Option<String> {
    if index == PackageIndex::Null {
        None
    } else {
        package.resolve_index_str(index).map(str::to_owned)
    }
}

fn render_raw_reason(reason: RawReason) -> String {
    reason.detail().into_owned()
}

#[derive(Serialize)]
pub struct VersionOutput {
    pub legacy_file: i32,
    pub legacy_ue3: Option<i32>,
    pub ue4: i32,
    pub ue5: i32,
    pub licensee: i32,
}

#[derive(Serialize)]
pub struct TableOutput {
    pub count: u32,
    pub offset: u64,
}

impl From<TableLocation> for TableOutput {
    fn from(table: TableLocation) -> Self {
        Self {
            count: table.count,
            offset: table.offset.get(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ErrorOutput {
    pub schema_version: u8,
    pub status: &'static str,
    pub path: String,
    pub kind: &'static str,
    pub message: String,
    pub field: Option<String>,
    pub offset: Option<u64>,
}

impl ErrorOutput {
    pub fn package(path: String, error: &PackageError) -> Self {
        let kind = match error.kind() {
            PackageErrorKind::MalformedData => "malformed_data",
            PackageErrorKind::ResourceLimit => "resource_limit",
            PackageErrorKind::UnsupportedFormat => "unsupported_format",
            PackageErrorKind::UnsupportedVersion => "unsupported_version",
            PackageErrorKind::UnsupportedCapability => "unsupported_capability",
        };
        Self {
            schema_version: SCHEMA_VERSION,
            status: "error",
            path,
            kind,
            message: error.detail().to_owned(),
            field: Some(error.path().to_owned()),
            offset: error.offset(),
        }
    }
}
