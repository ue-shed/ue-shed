use std::io;

use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};
use uasset_parser::archive::Guid;
use uasset_parser::asset::{
    ANIM_SEQUENCE_CLASS, AssetDecodeContext, AssetDecodeSession, CURVETABLE_CLASS, CurveTableRow,
    DataTableKind, DataTableRow, DecodedAsset, DecodedFunction, EnumEntry, SKELETON_CLASS,
    STRINGTABLE_CLASS, SkeletonBone, StringTableEntry, StringTableMetadata, StructField,
    USERDEFINEDENUM_CLASS, USERDEFINEDSTRUCT_CLASS,
};
use uasset_parser::package::{ObjectPath, Package, TableLocation};
use uasset_parser::property::{
    NativeProperty, PropertyRecord, PropertyValue, TextHistory, TextValue,
};
use uasset_parser::schema::{SchemaProvider, embedded_source_model};

use crate::decoded_exports::DecodedExports;

use super::{
    DecodeErrorOutput, ErrorOutput, SCHEMA_VERSION, asset_error_kind_name, data_asset_kind,
    enum_cpp_form_name,
};
use json_out::JsonOut;

mod json_out;

const MAX_INITIAL_JSON_CAPACITY: usize = 32 * 1024 * 1024;

/// Whether a successfully serialized inspection decoded every export.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InspectionJsonStatus {
    Ok,
    Partial,
}

impl InspectionJsonStatus {
    #[must_use]
    pub const fn is_partial(self) -> bool {
        matches!(self, Self::Partial)
    }
}

/// A failure before or during direct generic-inspection serialization.
#[derive(Debug)]
pub enum InspectionJsonError {
    Inspection(Box<ErrorOutput>),
    Serialization(String),
}

impl InspectionJsonError {
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Inspection(error) => error.kind,
            Self::Serialization(_) => "internal",
        }
    }

    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Inspection(error) => &error.message,
            Self::Serialization(message) => message,
        }
    }
}

/// Decodes and serializes one generic inspection without constructing the owned output DTO tree.
///
/// The caller owns the writer and can therefore keep output atomic in a temporary buffer or enforce
/// a hard byte limit. Package failures are returned before serialization begins; serialization
/// failures may leave bytes in the supplied writer.
pub fn write_inspection_json(
    path: &str,
    bytes: &[u8],
    writer: impl io::Write,
) -> Result<InspectionJsonStatus, InspectionJsonError> {
    write_inspection_json_with_schemas(path, bytes, embedded_source_model(), writer)
}

/// Streaming equivalent of `inspect_bytes_with_schemas` for callers with project-native models.
pub fn write_inspection_json_with_schemas(
    path: &str,
    bytes: &[u8],
    schemas: &dyn SchemaProvider,
    writer: impl io::Write,
) -> Result<InspectionJsonStatus, InspectionJsonError> {
    let package = Package::parse(bytes).map_err(|error| {
        InspectionJsonError::Inspection(Box::new(ErrorOutput::package(path.to_owned(), &error)))
    })?;
    write_inspection_json_from_package_with_schemas(path, bytes, &package, schemas, None, writer)
}

/// Writes generic inspection JSON from an already parsed package.
pub fn write_inspection_json_from_package(
    path: &str,
    bytes: &[u8],
    package: &Package,
    writer: impl io::Write,
) -> Result<InspectionJsonStatus, InspectionJsonError> {
    write_inspection_json_from_package_with_schemas(
        path,
        bytes,
        package,
        embedded_source_model(),
        None,
        writer,
    )
}

/// Writes generic inspection JSON from an already parsed package, optionally sharing a cache of
/// exports decoded with the same schemas.
pub fn write_inspection_json_from_package_with_schemas(
    path: &str,
    bytes: &[u8],
    package: &Package,
    schemas: &dyn SchemaProvider,
    decoded: Option<&DecodedExports>,
    mut writer: impl io::Write,
) -> Result<InspectionJsonStatus, InspectionJsonError> {
    let mut output = JsonOut::streaming(package, &mut writer);
    let status = write_inspection(path, bytes, schemas, decoded, &mut output)
        .and_then(|status| output.finish().map(|_| status))
        .map_err(|error| InspectionJsonError::Serialization(error.to_string()))?;
    Ok(status)
}

/// Returns the schema-versioned generic inspection JSON used by compatibility and WASM adapters.
#[must_use]
pub fn inspect_bytes_json(path: &str, bytes: &[u8]) -> String {
    let package = match Package::parse(bytes) {
        Ok(package) => package,
        Err(error) => {
            return serde_json::to_string(&ErrorOutput::package(path.to_owned(), &error))
                .unwrap_or_else(|error| internal_error_json(path, error.to_string()));
        }
    };
    let capacity = bytes.len().saturating_mul(2).min(MAX_INITIAL_JSON_CAPACITY);
    let mut output = JsonOut::buffered(&package, capacity);
    write_inspection(path, bytes, embedded_source_model(), None, &mut output)
        .and_then(|_| output.finish())
        .map_err(|error| error.to_string())
        .and_then(|json| String::from_utf8(json).map_err(|error| error.to_string()))
        .unwrap_or_else(|message| internal_error_json(path, message))
}

fn internal_error_json(path: &str, message: String) -> String {
    serde_json::json!({
        "schema_version": SCHEMA_VERSION,
        "status": "error",
        "path": path,
        "kind": "internal",
        "message": message
    })
    .to_string()
}

/// Writes the document in field order. An error comes from the caller's writer.
fn write_inspection(
    path: &str,
    source: &[u8],
    schemas: &dyn SchemaProvider,
    decoded: Option<&DecodedExports>,
    output: &mut JsonOut<'_>,
) -> io::Result<InspectionJsonStatus> {
    let package = output.package();
    let mut decode_errors = Vec::new();
    output.raw("{\"schema_version\":");
    output.value(&SCHEMA_VERSION)?;
    match package.read_metadata(source) {
        Ok(Some(metadata)) if !metadata.root.is_empty() || !metadata.objects.is_empty() => {
            output.raw(",\"metadata\":");
            output.value(&metadata)?;
        }
        Ok(_) => {}
        Err(error) => decode_errors.push(DecodeErrorOutput {
            object_path: package.summary.package_name.clone(),
            class_path: None,
            kind: ErrorOutput::package(String::new(), &error).kind,
            message: error.to_string(),
            field: Some(error.path().to_owned()),
            offset: error.offset(),
        }),
    }
    output.raw(",\"path\":");
    output.string(path)?;
    output.raw(",\"package\":");
    output.value(&PackageView(package))?;
    output.raw(",\"assets\":[");
    let context = AssetDecodeContext {
        property_filter: None,
        source,
        package,
        schemas,
    };
    let mut decoder = AssetDecodeSession::new(&context);
    let mut first = true;
    for (index, export) in package.exports.iter().enumerate() {
        match &*DecodedExports::decode_with_session(decoded, index, export, &mut decoder) {
            Ok(Some(asset)) => {
                if !first {
                    output.raw(",");
                }
                first = false;
                write_asset(output, asset)?;
                output.flush_full()?;
            }
            Ok(None) => {}
            Err(error) => decode_errors.push(DecodeErrorOutput {
                object_path: export.object_path.to_string(),
                class_path: export.class_path.as_ref().map(ToString::to_string),
                kind: asset_error_kind_name(error.kind()),
                message: error.message().to_owned(),
                field: error.field().map(ToOwned::to_owned),
                offset: error.offset(),
            }),
        }
    }
    if decode_errors.is_empty() {
        output.raw("],\"status\":\"ok\"}");
        return Ok(InspectionJsonStatus::Ok);
    }
    output.raw("],\"status\":\"partial\",\"decode_errors\":");
    output.value(&decode_errors)?;
    output.raw("}");
    Ok(InspectionJsonStatus::Partial)
}

struct PackageView<'a>(&'a Package);

impl Serialize for PackageView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let package = self.0;
        let summary = &package.summary;
        let mut output = serializer.serialize_struct(
            "PackageOutput",
            if summary.soft_object_paths.is_some() {
                8
            } else {
                7
            },
        )?;
        output.serialize_field("name", summary.package_name.as_str())?;
        output.serialize_field(
            "version",
            &VersionView {
                legacy_file: summary.versions.legacy_file_version,
                legacy_ue3: summary.versions.legacy_ue3,
                ue4: summary.versions.ue4,
                ue5: summary.versions.ue5,
                licensee: summary.versions.licensee,
            },
        )?;
        output.serialize_field("package_flags", &summary.versions.package_flags.bits())?;
        output.serialize_field("summary_size", &summary.span.len())?;
        output.serialize_field("total_header_size", &summary.total_header_size)?;
        output.serialize_field("names", &TableView(summary.names))?;
        if let Some(table) = summary.soft_object_paths {
            output.serialize_field(
                "soft_object_paths",
                &SoftObjectPathsView {
                    count: table.count,
                    offset: table.offset.get(),
                    parsed_count: package.soft_object_paths.len(),
                },
            )?;
        }
        output.serialize_field("imports", &TableView(summary.imports))?;
        output.serialize_field("exports", &TableView(summary.exports))?;
        output.end()
    }
}

#[derive(Serialize)]
struct VersionView {
    legacy_file: i32,
    legacy_ue3: Option<i32>,
    ue4: i32,
    ue5: i32,
    licensee: i32,
}

struct TableView(TableLocation);

impl Serialize for TableView {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut output = serializer.serialize_struct("TableOutput", 2)?;
        output.serialize_field("count", &self.0.count)?;
        output.serialize_field("offset", &self.0.offset.get())?;
        output.end()
    }
}

#[derive(Serialize)]
struct SoftObjectPathsView {
    count: u32,
    offset: u64,
    parsed_count: usize,
}

/// One asset's fields. An empty or absent field is left out, except `properties`, `row_count` and
/// `rows`.
struct AssetFields<'a> {
    kind: &'static str,
    object_path: &'a str,
    class_path: Option<&'a str>,
    object_guid: Option<&'a Guid>,
    row_struct: Option<&'a str>,
    parent_tables: &'a [ObjectPath],
    string_table_namespace: Option<&'a str>,
    string_table_entries: &'a [StringTableEntry],
    string_table_metadata: Option<&'a StringTableMetadata>,
    enum_cpp_form: Option<&'static str>,
    enum_entries: &'a [EnumEntry],
    struct_flags: Option<u32>,
    struct_fields: &'a [StructField],
    properties: &'a [PropertyRecord],
    native_data: Option<&'a PropertyValue>,
    tail_bytes: u64,
    bones: &'a [SkeletonBone],
    reference_pose: Option<&'a PropertyValue>,
    row_count: usize,
    curve_rows: &'a [CurveTableRow],
    rows: &'a [DataTableRow],
}

impl<'a> AssetFields<'a> {
    fn new(kind: &'static str, object_path: &'a ObjectPath) -> Self {
        Self {
            kind,
            object_path: object_path.as_str(),
            class_path: None,
            object_guid: None,
            row_struct: None,
            parent_tables: &[],
            string_table_namespace: None,
            string_table_entries: &[],
            string_table_metadata: None,
            enum_cpp_form: None,
            enum_entries: &[],
            struct_flags: None,
            struct_fields: &[],
            properties: &[],
            native_data: None,
            tail_bytes: 0,
            bones: &[],
            reference_pose: None,
            row_count: 0,
            curve_rows: &[],
            rows: &[],
        }
    }

    fn of(asset: &'a DecodedAsset) -> Self {
        match asset {
            DecodedAsset::DataTable(table) => Self {
                object_guid: table.object_guid.as_ref(),
                row_struct: table.row_struct.as_ref().map(ObjectPath::as_str),
                parent_tables: &table.parent_tables,
                row_count: table.rows.len(),
                rows: &table.rows,
                ..Self::new(
                    match table.kind {
                        DataTableKind::Plain => "DataTable",
                        DataTableKind::Composite => "CompositeDataTable",
                    },
                    &table.object_path,
                )
            },
            DecodedAsset::CurveTable(table) => Self {
                class_path: Some(CURVETABLE_CLASS),
                properties: &table.properties.records,
                row_count: table.rows.len(),
                curve_rows: &table.rows,
                ..Self::new("CurveTable", &table.object_path)
            },
            DecodedAsset::StringTable(table) => Self {
                class_path: Some(STRINGTABLE_CLASS),
                string_table_namespace: Some(&table.namespace),
                string_table_entries: &table.entries,
                string_table_metadata: (!table.metadata.is_empty()).then_some(&table.metadata),
                ..Self::new("StringTable", &table.object_path)
            },
            DecodedAsset::DataAsset(asset) => Self {
                class_path: Some(asset.class_path.as_str()),
                object_guid: asset.object_guid.as_ref(),
                properties: &asset.properties.records,
                ..Self::new(
                    data_asset_kind(asset.class_path.as_str()),
                    &asset.object_path,
                )
            },
            DecodedAsset::UObject(object)
            | DecodedAsset::Function(DecodedFunction { object, .. }) => Self {
                class_path: Some(object.class_path.as_str()),
                object_guid: object.object_guid.as_ref(),
                properties: &object.properties.records,
                native_data: object.native_data.as_deref(),
                tail_bytes: object.tail.len(),
                ..Self::new("UObject", &object.object_path)
            },
            DecodedAsset::BlueprintGraphNode(node) => Self {
                class_path: Some(node.class_path.as_str()),
                object_guid: node.object_guid.as_ref(),
                properties: &node.properties.records,
                tail_bytes: node.tail.len(),
                ..Self::new("UObject", &node.object_path)
            },
            DecodedAsset::AnimSequence(sequence) => Self {
                class_path: Some(ANIM_SEQUENCE_CLASS),
                object_guid: sequence.object_guid.as_ref(),
                properties: &sequence.properties.records,
                ..Self::new("UObject", &sequence.object_path)
            },
            DecodedAsset::Skeleton(skeleton) => Self {
                class_path: Some(SKELETON_CLASS),
                object_guid: skeleton.object_guid.as_ref(),
                properties: &skeleton.properties.records,
                tail_bytes: skeleton.tail.len(),
                bones: &skeleton.bones,
                reference_pose: skeleton.reference_pose.as_ref(),
                ..Self::new("Skeleton", &skeleton.object_path)
            },
            DecodedAsset::Enum(decoded) => Self {
                class_path: Some(USERDEFINEDENUM_CLASS),
                enum_cpp_form: Some(enum_cpp_form_name(decoded.cpp_form)),
                enum_entries: &decoded.entries,
                row_count: decoded.entries.len(),
                ..Self::new("Enum", &decoded.object_path)
            },
            DecodedAsset::Struct(decoded) => Self {
                class_path: Some(USERDEFINEDSTRUCT_CLASS),
                struct_flags: Some(decoded.struct_flags),
                struct_fields: &decoded.fields,
                properties: &decoded.default_values.records,
                row_count: decoded.fields.len(),
                ..Self::new("Struct", &decoded.object_path)
            },
        }
    }
}

fn write_asset(output: &mut JsonOut<'_>, asset: &DecodedAsset) -> io::Result<()> {
    let fields = AssetFields::of(asset);
    output.raw("{\"kind\":");
    output.plain(fields.kind);
    output.raw(",\"object_path\":");
    output.string(fields.object_path)?;
    if let Some(class_path) = fields.class_path {
        output.raw(",\"class_path\":");
        output.string(class_path)?;
    }
    if let Some(guid) = fields.object_guid {
        output.raw(",\"object_guid\":");
        output.guid(guid);
    }
    if let Some(row_struct) = fields.row_struct {
        output.raw(",\"row_struct\":");
        output.string(row_struct)?;
    }
    if !fields.parent_tables.is_empty() {
        output.raw(",\"parent_tables\":");
        output.array(fields.parent_tables, |output, path| {
            output.string(path.as_str())
        })?;
    }
    if let Some(namespace) = fields.string_table_namespace {
        output.raw(",\"string_table_namespace\":");
        output.string(namespace)?;
    }
    if !fields.string_table_entries.is_empty() {
        output.raw(",\"string_table_entries\":");
        output.array(fields.string_table_entries, |output, entry| {
            output.raw("{\"key\":");
            output.string(&entry.key)?;
            output.raw(",\"source\":");
            output.string(&entry.source)?;
            output.raw(",\"dev_notes\":");
            output.string(&entry.dev_notes)?;
            output.raw("}");
            Ok(())
        })?;
    }
    if let Some(metadata) = fields.string_table_metadata {
        output.raw(",\"string_table_metadata\":");
        output.value(metadata)?;
    }
    if let Some(cpp_form) = fields.enum_cpp_form {
        output.raw(",\"enum_cpp_form\":");
        output.plain(cpp_form);
    }
    if !fields.enum_entries.is_empty() {
        output.raw(",\"enum_entries\":");
        output.array(fields.enum_entries, |output, entry| {
            output.raw("{\"name\":");
            output.name(entry.name)?;
            output.raw(",\"value\":");
            output.value(&entry.value)?;
            write_optional_string(output, ",\"display_name\":", entry.display_name.as_deref())?;
            output.raw("}");
            Ok(())
        })?;
    }
    if let Some(flags) = fields.struct_flags {
        output.raw(",\"struct_flags\":");
        output.value(&flags)?;
    }
    if !fields.struct_fields.is_empty() {
        output.raw(",\"struct_fields\":");
        output.array(fields.struct_fields, |output, field| {
            output.raw("{\"name\":");
            output.name(field.name)?;
            output.raw(",\"type\":");
            output.name(field.type_name)?;
            write_optional_string(
                output,
                ",\"referenced_path\":",
                field.referenced_path.as_ref().map(ObjectPath::as_str),
            )?;
            write_optional_string(output, ",\"display_name\":", field.display_name.as_deref())?;
            output.raw("}");
            Ok(())
        })?;
    }
    output.raw(",\"properties\":");
    write_records(output, fields.properties)?;
    if let Some(native_data) = fields.native_data {
        output.raw(",\"native_data\":");
        write_value(output, native_data, 0)?;
    }
    if fields.tail_bytes != 0 {
        output.raw(",\"tail_bytes\":");
        output.value(&fields.tail_bytes)?;
    }
    if !fields.bones.is_empty() {
        output.raw(",\"bones\":");
        output.array(fields.bones, |output, bone| {
            output.raw("{\"name\":");
            output.name(bone.name)?;
            output.raw(",\"parent_index\":");
            output.value(&bone.parent_index)?;
            output.raw("}");
            Ok(())
        })?;
    }
    if let Some(reference_pose) = fields.reference_pose {
        output.raw(",\"reference_pose\":");
        write_value(output, reference_pose, 0)?;
    }
    output.raw(",\"row_count\":");
    output.value(&fields.row_count)?;
    if !fields.curve_rows.is_empty() {
        output.raw(",\"curve_rows\":");
        output.array(fields.curve_rows, |output, row| {
            output.raw("{\"name\":");
            output.name(row.name)?;
            output.raw(",\"keys\":");
            output.array(&row.keys, |output, key| {
                output.raw("{\"time\":");
                output.float(key.time())?;
                output.raw(",\"value\":");
                output.float(key.value())?;
                output.raw("}");
                Ok(())
            })?;
            output.raw("}");
            Ok(())
        })?;
    }
    output.raw(",\"rows\":");
    output.array(fields.rows, |output, row| {
        output.raw("{\"name\":");
        output.name(row.name)?;
        output.raw(",\"properties\":");
        write_records(output, &row.properties.records)?;
        output.raw("}");
        Ok(())
    })?;
    output.raw("}");
    Ok(())
}

fn write_optional_string(
    output: &mut JsonOut<'_>,
    key: &str,
    text: Option<&str>,
) -> io::Result<()> {
    if let Some(text) = text {
        output.raw(key);
        output.string(text)?;
    }
    Ok(())
}

fn write_records(output: &mut JsonOut<'_>, records: &[PropertyRecord]) -> io::Result<()> {
    output.array(records, |output, record| {
        output.raw("{\"name\":");
        output.name(record.name)?;
        output.raw(",\"type\":");
        output.name(record.type_name.name)?;
        output.raw(",");
        write_value_fields(output, &record.value, record.payload.len())?;
        output.raw("}");
        Ok(())
    })
}

fn write_values(output: &mut JsonOut<'_>, values: &[PropertyValue]) -> io::Result<()> {
    output.array(values, |output, value| write_value(output, value, 0))
}

fn write_native_fields(output: &mut JsonOut<'_>, fields: &[NativeProperty]) -> io::Result<()> {
    output.array(fields, |output, field| {
        output.raw("{\"name\":");
        output.string(&field.name)?;
        output.raw(",\"value\":");
        write_value(output, &field.value, 0)?;
        output.raw("}");
        Ok(())
    })
}

fn write_value(output: &mut JsonOut<'_>, value: &PropertyValue, raw_size: u64) -> io::Result<()> {
    output.raw("{");
    write_value_fields(output, value, raw_size)?;
    output.raw("}");
    Ok(())
}

/// Writes a value's fields into an object the caller opened: a record's sit beside its name and
/// type. `raw_size` is the saved size reported for a value that was not decoded.
fn write_value_fields(
    output: &mut JsonOut<'_>,
    value: &PropertyValue,
    raw_size: u64,
) -> io::Result<()> {
    match value {
        PropertyValue::NativeStruct { fields } => {
            output.raw("\"value_kind\":\"native_struct\",\"fields\":");
            write_native_fields(output, fields)
        }
        PropertyValue::InstancedStruct(instance) => {
            output.raw("\"value_kind\":\"instanced_struct\",\"struct_type\":");
            output.object(instance.struct_type)?;
            output.raw(",\"size\":");
            output.value(&instance.payload.len())?;
            output.raw(",\"value\":");
            match &instance.value {
                Some(value) => write_value(output, value, instance.payload.len()),
                None => {
                    output.raw("null");
                    Ok(())
                }
            }
        }
        PropertyValue::Bool(value) => {
            output.raw(if *value {
                "\"value_kind\":\"bool\",\"value\":true"
            } else {
                "\"value_kind\":\"bool\",\"value\":false"
            });
            Ok(())
        }
        PropertyValue::Int(value) => {
            output.raw("\"value_kind\":\"int\",\"value\":");
            output.value(value)
        }
        PropertyValue::UInt(value) => {
            output.raw("\"value_kind\":\"uint\",\"value\":");
            output.value(value)
        }
        PropertyValue::Float(value) => {
            output.raw("\"value_kind\":\"float\",\"value\":");
            output.float(*value)
        }
        PropertyValue::Double(value) => {
            output.raw("\"value_kind\":\"double\",\"value\":");
            output.value(value)
        }
        PropertyValue::Name(value) => {
            output.raw("\"value_kind\":\"name\",\"value\":");
            output.name(*value)
        }
        PropertyValue::Enum(value) => {
            output.raw("\"value_kind\":\"enum\",\"value\":");
            output.name(*value)
        }
        PropertyValue::String(value) => {
            output.raw("\"value_kind\":\"string\",\"value\":");
            output.string(value)
        }
        PropertyValue::Text(text) => write_text_fields(output, text),
        PropertyValue::Vector(value) => {
            output.raw("\"value_kind\":\"vector\",\"x\":");
            output.value(&value.x)?;
            output.raw(",\"y\":");
            output.value(&value.y)?;
            output.raw(",\"z\":");
            output.value(&value.z)
        }
        PropertyValue::IntPoint(value) => {
            output.raw("\"value_kind\":\"int_point\",\"x\":");
            output.value(&value.x)?;
            output.raw(",\"y\":");
            output.value(&value.y)
        }
        PropertyValue::Rotator(value) => {
            output.raw("\"value_kind\":\"rotator\",\"pitch\":");
            output.value(&value.pitch)?;
            output.raw(",\"yaw\":");
            output.value(&value.yaw)?;
            output.raw(",\"roll\":");
            output.value(&value.roll)
        }
        PropertyValue::Color(value) => {
            output.raw("\"value_kind\":\"color\",\"r\":");
            output.value(&value.r)?;
            output.raw(",\"g\":");
            output.value(&value.g)?;
            output.raw(",\"b\":");
            output.value(&value.b)?;
            output.raw(",\"a\":");
            output.value(&value.a)
        }
        PropertyValue::LinearColor(value) => {
            output.raw("\"value_kind\":\"linear_color\",\"r\":");
            output.float(value.r)?;
            output.raw(",\"g\":");
            output.float(value.g)?;
            output.raw(",\"b\":");
            output.float(value.b)?;
            output.raw(",\"a\":");
            output.float(value.a)
        }
        PropertyValue::DataTableRowHandle(value) => {
            output.raw("\"value_kind\":\"data_table_row_handle\",\"table_object_path\":");
            output.object(value.table)?;
            output.raw(",\"row_name\":");
            output.name(value.row_name)
        }
        PropertyValue::DateTime(_) => write_raw_fields(
            output,
            "decoded native date time; omitted from generic schema v8",
            raw_size,
        ),
        PropertyValue::FrameRange(_) => write_raw_fields(
            output,
            "decoded native frame range; omitted from generic schema v8",
            raw_size,
        ),
        PropertyValue::ObjectRef(value) => {
            output.raw("\"value_kind\":\"object_ref\",\"value\":");
            output.object(*value)
        }
        PropertyValue::Guid(value) => {
            output.raw("\"value_kind\":\"guid\",\"value\":");
            output.guid(value);
            Ok(())
        }
        PropertyValue::SoftObjectPath(value) => {
            output.raw("\"value_kind\":\"soft_object_path\",\"value\":");
            output.string(value)
        }
        PropertyValue::Array(values) => {
            output.raw("\"value_kind\":\"array\",\"values\":");
            write_values(output, values)
        }
        PropertyValue::Set(values) => {
            output.raw("\"value_kind\":\"set\",\"values\":");
            write_values(output, values)
        }
        PropertyValue::Map(entries) => {
            output.raw("\"value_kind\":\"map\",\"entries\":");
            output.array(entries, |output, entry| {
                output.raw("{\"key\":");
                write_value(output, &entry.key, 0)?;
                output.raw(",\"value\":");
                write_value(output, &entry.value, 0)?;
                output.raw("}");
                Ok(())
            })
        }
        PropertyValue::Struct(stream) => {
            output.raw("\"value_kind\":\"struct\",\"properties\":");
            write_records(output, &stream.records)
        }
        PropertyValue::Raw { reason } => write_raw_fields(output, &reason.detail(), raw_size),
    }
}

fn write_raw_fields(output: &mut JsonOut<'_>, reason: &str, size: u64) -> io::Result<()> {
    output.raw("\"value_kind\":\"raw\",\"reason\":");
    output.string(reason)?;
    output.raw(",\"size\":");
    output.value(&size)
}

fn write_text_fields(output: &mut JsonOut<'_>, text: &TextValue) -> io::Result<()> {
    let (history, namespace, table_id, key) = text_identity_parts(text);
    output.raw("\"value_kind\":\"text\",\"value\":");
    output.string(&text.source)?;
    output.raw(",\"history\":");
    output.plain(history);
    write_optional_string(output, ",\"namespace\":", namespace)?;
    write_optional_string(output, ",\"table_id\":", table_id)?;
    write_optional_string(output, ",\"key\":", key)?;
    write_optional_string(output, ",\"dev_notes\":", text.dev_notes())
}

fn text_identity_parts(
    text: &TextValue,
) -> (&'static str, Option<&str>, Option<&str>, Option<&str>) {
    match &text.history {
        TextHistory::None => ("none", None, None, None),
        TextHistory::StringTableEntry { table_id, key } => {
            ("string_table", None, Some(table_id), Some(key))
        }
        TextHistory::Base { namespace, key, .. } => ("base", Some(namespace), None, Some(key)),
        TextHistory::NamedFormat { format, .. } | TextHistory::OrderedFormat { format, .. } => {
            text_identity_parts(format)
        }
    }
}
