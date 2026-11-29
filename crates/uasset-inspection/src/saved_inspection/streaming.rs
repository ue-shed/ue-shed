use std::cell::{Cell, RefCell};
use std::io;

use serde::ser::{SerializeMap, SerializeSeq, SerializeStruct};
use serde::{Serialize, Serializer};
use uasset_parser::Package;
use uasset_parser::archive::{Guid, NameRef};
use uasset_parser::asset::{
    ANIM_SEQUENCE_CLASS, AssetDecodeContext, AssetDecodeSession, CURVETABLE_CLASS, DataTableKind,
    DecodedAsset, PRIMARY_DATA_ASSET_CLASS, SKELETON_CLASS, USERDEFINEDENUM_CLASS,
    USERDEFINEDSTRUCT_CLASS,
};
use uasset_parser::package::{ObjectPath, PackageIndex};
use uasset_parser::property::{
    MapEntry, PropertyRecord, PropertyStream, PropertyValue, RawReason,
    TextHistory as ParserTextHistory,
};
use uasset_parser::schema::embedded_source_model;

use crate::decoded_exports::DecodedExports;
use crate::generic::SCHEMA_VERSION;

use super::{
    InspectionError, SavedAssetDecodeError, asset_error_kind, count, enum_cpp_form, f32_to_wire,
    finite_f64,
};

/// Streaming serializer for [`super::SavedAssetInspection`] that decodes, serializes, and drops
/// one export at a time without materializing the owned DTO tree.
pub struct StreamingSavedInspection<'a> {
    path: &'a str,
    source: &'a [u8],
    package: &'a Package,
    legacy_ue3: i32,
    cache: Option<&'a DecodedExports>,
    include_decode_error_location: bool,
    /// Whether the most recently completed serialization reported decode errors. Each
    /// serialization collects its own errors, so serializing the view again reports the same ones.
    partial: Cell<bool>,
}

impl<'a> StreamingSavedInspection<'a> {
    pub fn new(
        path: &'a str,
        source: &'a [u8],
        package: &'a Package,
        cache: Option<&'a DecodedExports>,
        include_decode_error_location: bool,
    ) -> Result<Self, InspectionError> {
        let legacy_ue3 = package.summary.versions.legacy_ue3.ok_or_else(|| {
            InspectionError::new(
                "contract",
                "inspection package version is missing legacy_ue3",
                false,
            )
        })?;
        Ok(Self {
            path,
            source,
            package,
            legacy_ue3,
            cache,
            include_decode_error_location,
            partial: Cell::new(false),
        })
    }

    #[must_use]
    pub fn is_partial(&self) -> bool {
        self.partial.get()
    }
}

/// Writes `SavedAssetInspection` JSON directly from a parsed package without constructing the
/// owned [`super::SavedAssetInspection`] DTO tree.
pub fn write_saved_inspection_json_from_package(
    path: &str,
    bytes: &[u8],
    package: &Package,
    cache: Option<&DecodedExports>,
    include_decode_error_location: bool,
    writer: impl io::Write,
) -> Result<bool, InspectionError> {
    let view =
        StreamingSavedInspection::new(path, bytes, package, cache, include_decode_error_location)?;
    serde_json::to_writer(writer, &view).map_err(|error| {
        InspectionError::new(
            "contract",
            format!("could not serialize saved inspection: {error}"),
            false,
        )
    })?;
    Ok(view.is_partial())
}

impl Serialize for StreamingSavedInspection<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let decode_errors = RefCell::new(Vec::new());
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("schema_version", &SCHEMA_VERSION)?;
        map.serialize_entry("path", self.path)?;
        map.serialize_entry(
            "package",
            &SavedPackageSummaryView {
                package: self.package,
                legacy_ue3: self.legacy_ue3,
            },
        )?;
        map.serialize_entry(
            "assets",
            &StreamingSavedAssetsView {
                package: self.package,
                source: self.source,
                cache: self.cache,
                include_decode_error_location: self.include_decode_error_location,
                decode_errors: &decode_errors,
            },
        )?;

        let metadata = match self.package.read_metadata(self.source) {
            Ok(metadata) => {
                metadata.filter(|data| !data.root.is_empty() || !data.objects.is_empty())
            }
            Err(error) => {
                decode_errors.borrow_mut().push(SavedAssetDecodeError {
                    object_path: self.package.summary.package_name.clone(),
                    class_path: None,
                    kind: asset_error_kind(error.kind().into()),
                    message: error.to_string(),
                    field: self
                        .include_decode_error_location
                        .then(|| error.path().to_owned()),
                    offset: self
                        .include_decode_error_location
                        .then(|| error.offset())
                        .flatten(),
                });
                None
            }
        };
        if let Some(metadata) = &metadata {
            map.serialize_entry("metadata", metadata)?;
        }

        let decode_errors = decode_errors.into_inner();
        map.serialize_entry(
            "status",
            if decode_errors.is_empty() {
                "ok"
            } else {
                "partial"
            },
        )?;
        map.serialize_entry("decode_errors", &decode_errors)?;
        let end = map.end()?;
        self.partial.set(!decode_errors.is_empty());
        Ok(end)
    }
}

struct SavedPackageSummaryView<'a> {
    package: &'a Package,
    legacy_ue3: i32,
}

impl Serialize for SavedPackageSummaryView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let summary = &self.package.summary;
        let version = &summary.versions;
        let mut s = serializer.serialize_struct("SavedPackageSummary", 5)?;
        s.serialize_field("name", summary.package_name.as_str())?;
        s.serialize_field(
            "version",
            &SavedPackageVersionView {
                legacy_file: f64::from(version.legacy_file_version),
                legacy_ue3: f64::from(self.legacy_ue3),
                ue4: f64::from(version.ue4),
                ue5: f64::from(version.ue5),
                licensee: f64::from(version.licensee),
            },
        )?;
        s.serialize_field("package_flags", &u64::from(version.package_flags.bits()))?;
        s.serialize_field("summary_size", &summary.span.len())?;
        s.serialize_field("total_header_size", &u64::from(summary.total_header_size))?;
        s.end()
    }
}

#[derive(Serialize)]
struct SavedPackageVersionView {
    legacy_file: f64,
    legacy_ue3: f64,
    ue4: f64,
    ue5: f64,
    licensee: f64,
}

struct StreamingSavedAssetsView<'a> {
    package: &'a Package,
    source: &'a [u8],
    cache: Option<&'a DecodedExports>,
    include_decode_error_location: bool,
    decode_errors: &'a RefCell<Vec<SavedAssetDecodeError>>,
}

impl Serialize for StreamingSavedAssetsView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let context = AssetDecodeContext {
            property_filter: None,
            source: self.source,
            package: self.package,
            schemas: embedded_source_model(),
        };
        let mut decoder = AssetDecodeSession::new(&context);
        let mut seq = serializer.serialize_seq(None)?;
        for (index, export) in self.package.exports.iter().enumerate() {
            match &*DecodedExports::decode_with_session(self.cache, index, export, &mut decoder) {
                Ok(Some(asset)) => seq.serialize_element(&SavedAssetView {
                    package: self.package,
                    asset,
                })?,
                Ok(None) => {}
                Err(error) => self.decode_errors.borrow_mut().push(SavedAssetDecodeError {
                    object_path: export.object_path.to_string(),
                    class_path: export.class_path.as_ref().map(ToString::to_string),
                    kind: asset_error_kind(error.kind()),
                    message: error.message().to_owned(),
                    field: self
                        .include_decode_error_location
                        .then(|| error.field().map(ToOwned::to_owned))
                        .flatten(),
                    offset: self
                        .include_decode_error_location
                        .then(|| error.offset())
                        .flatten(),
                }),
            }
        }
        seq.end()
    }
}

struct SavedAssetView<'a> {
    package: &'a Package,
    asset: &'a DecodedAsset,
}

impl Serialize for SavedAssetView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self.asset {
            DecodedAsset::DataTable(table) => {
                let kind = match table.kind {
                    DataTableKind::Plain => "DataTable",
                    DataTableKind::Composite => "CompositeDataTable",
                };
                let count_fields = 4
                    + usize::from(table.row_struct.is_some())
                    + usize::from(!table.parent_tables.is_empty());
                let mut map = serializer.serialize_map(Some(count_fields))?;
                map.serialize_entry("kind", kind)?;
                map.serialize_entry("object_path", table.object_path.as_str())?;
                if let Some(row_struct) = &table.row_struct {
                    map.serialize_entry("row_struct", row_struct.as_str())?;
                }
                if !table.parent_tables.is_empty() {
                    map.serialize_entry("parent_tables", &ObjectPathsView(&table.parent_tables))?;
                }
                map.serialize_entry("row_count", &count(table.rows.len()))?;
                map.serialize_entry(
                    "rows",
                    &SavedRowsView {
                        package: self.package,
                        rows: &table.rows,
                    },
                )?;
                map.end()
            }
            DecodedAsset::CurveTable(table) => {
                let mut map = serializer.serialize_map(Some(6))?;
                map.serialize_entry("kind", "CurveTable")?;
                map.serialize_entry("object_path", table.object_path.as_str())?;
                map.serialize_entry("class_path", CURVETABLE_CLASS)?;
                map.serialize_entry(
                    "properties",
                    &SavedPropertiesView::new(self.package, &table.properties),
                )?;
                map.serialize_entry("row_count", &count(table.rows.len()))?;
                map.serialize_entry(
                    "curve_rows",
                    &SavedCurveRowsView {
                        package: self.package,
                        rows: &table.rows,
                    },
                )?;
                map.end()
            }
            DecodedAsset::StringTable(table) => {
                let count_fields = 4 + usize::from(!table.metadata.is_empty());
                let mut map = serializer.serialize_map(Some(count_fields))?;
                map.serialize_entry("kind", "StringTable")?;
                map.serialize_entry("object_path", table.object_path.as_str())?;
                map.serialize_entry("string_table_namespace", table.namespace.as_str())?;
                map.serialize_entry(
                    "string_table_entries",
                    &SavedStringTableEntriesView(&table.entries),
                )?;
                if !table.metadata.is_empty() {
                    map.serialize_entry("string_table_metadata", &table.metadata)?;
                }
                map.end()
            }
            DecodedAsset::DataAsset(asset) => {
                let kind = if asset.class_path.as_str() == PRIMARY_DATA_ASSET_CLASS {
                    "PrimaryDataAsset"
                } else {
                    "DataAsset"
                };
                let count_fields = 4 + usize::from(asset.object_guid.is_some());
                let mut map = serializer.serialize_map(Some(count_fields))?;
                map.serialize_entry("kind", kind)?;
                map.serialize_entry("object_path", asset.object_path.as_str())?;
                map.serialize_entry("class_path", asset.class_path.as_str())?;
                if let Some(guid) = &asset.object_guid {
                    map.serialize_entry("object_guid", &GuidView(guid))?;
                }
                map.serialize_entry(
                    "properties",
                    &SavedPropertiesView::new(self.package, &asset.properties),
                )?;
                map.end()
            }
            DecodedAsset::UObject(object)
            | DecodedAsset::Function(uasset_parser::asset::DecodedFunction { object, .. }) => {
                let tail_bytes = (!object.tail.is_empty()).then_some(object.tail.len());
                let count_fields = 4
                    + usize::from(object.object_guid.is_some())
                    + usize::from(object.native_data.is_some())
                    + usize::from(tail_bytes.is_some());
                let mut map = serializer.serialize_map(Some(count_fields))?;
                map.serialize_entry("kind", "UObject")?;
                map.serialize_entry("object_path", object.object_path.as_str())?;
                map.serialize_entry("class_path", object.class_path.as_str())?;
                if let Some(guid) = &object.object_guid {
                    map.serialize_entry("object_guid", &GuidView(guid))?;
                }
                if let Some(native_data) = &object.native_data {
                    map.serialize_entry(
                        "native_data",
                        &SavedPropertyValueView::new(self.package, native_data, 0),
                    )?;
                }
                map.serialize_entry(
                    "properties",
                    &SavedPropertiesView::new(self.package, &object.properties),
                )?;
                if let Some(tail_bytes) = tail_bytes {
                    map.serialize_entry("tail_bytes", &tail_bytes)?;
                }
                map.end()
            }
            DecodedAsset::BlueprintGraphNode(node) => {
                let tail_bytes = (!node.tail.is_empty()).then_some(node.tail.len());
                let count_fields =
                    4 + usize::from(node.object_guid.is_some()) + usize::from(tail_bytes.is_some());
                let mut map = serializer.serialize_map(Some(count_fields))?;
                map.serialize_entry("kind", "UObject")?;
                map.serialize_entry("object_path", node.object_path.as_str())?;
                map.serialize_entry("class_path", node.class_path.as_str())?;
                if let Some(guid) = &node.object_guid {
                    map.serialize_entry("object_guid", &GuidView(guid))?;
                }
                map.serialize_entry(
                    "properties",
                    &SavedPropertiesView::new(self.package, &node.properties),
                )?;
                if let Some(tail_bytes) = tail_bytes {
                    map.serialize_entry("tail_bytes", &tail_bytes)?;
                }
                map.end()
            }
            DecodedAsset::AnimSequence(sequence) => {
                let count_fields = 4 + usize::from(sequence.object_guid.is_some());
                let mut map = serializer.serialize_map(Some(count_fields))?;
                map.serialize_entry("kind", "UObject")?;
                map.serialize_entry("object_path", sequence.object_path.as_str())?;
                map.serialize_entry("class_path", ANIM_SEQUENCE_CLASS)?;
                if let Some(guid) = &sequence.object_guid {
                    map.serialize_entry("object_guid", &GuidView(guid))?;
                }
                map.serialize_entry(
                    "properties",
                    &SavedPropertiesView::new(self.package, &sequence.properties),
                )?;
                map.end()
            }
            DecodedAsset::Skeleton(skeleton) => {
                let tail_bytes = (!skeleton.tail.is_empty()).then_some(skeleton.tail.len());
                let count_fields = 5
                    + usize::from(skeleton.object_guid.is_some())
                    + usize::from(skeleton.reference_pose.is_some())
                    + usize::from(tail_bytes.is_some());
                let mut map = serializer.serialize_map(Some(count_fields))?;
                map.serialize_entry("kind", "Skeleton")?;
                map.serialize_entry("object_path", skeleton.object_path.as_str())?;
                map.serialize_entry("class_path", SKELETON_CLASS)?;
                if let Some(guid) = &skeleton.object_guid {
                    map.serialize_entry("object_guid", &GuidView(guid))?;
                }
                map.serialize_entry(
                    "properties",
                    &SavedPropertiesView::new(self.package, &skeleton.properties),
                )?;
                map.serialize_entry(
                    "bones",
                    &SavedBonesView {
                        package: self.package,
                        bones: &skeleton.bones,
                    },
                )?;
                if let Some(reference_pose) = &skeleton.reference_pose {
                    map.serialize_entry(
                        "reference_pose",
                        &SavedPropertyValueView::new(self.package, reference_pose, 0),
                    )?;
                }
                if let Some(tail_bytes) = tail_bytes {
                    map.serialize_entry("tail_bytes", &tail_bytes)?;
                }
                map.end()
            }
            DecodedAsset::Enum(decoded) => {
                let mut map = serializer.serialize_map(Some(6))?;
                map.serialize_entry("kind", "Enum")?;
                map.serialize_entry("object_path", decoded.object_path.as_str())?;
                map.serialize_entry("class_path", USERDEFINEDENUM_CLASS)?;
                map.serialize_entry("enum_cpp_form", enum_cpp_form(decoded.cpp_form))?;
                map.serialize_entry(
                    "enum_entries",
                    &SavedEnumEntriesView {
                        package: self.package,
                        entries: &decoded.entries,
                    },
                )?;
                map.serialize_entry("row_count", &count(decoded.entries.len()))?;
                map.end()
            }
            DecodedAsset::Struct(decoded) => {
                let mut map = serializer.serialize_map(Some(7))?;
                map.serialize_entry("kind", "Struct")?;
                map.serialize_entry("object_path", decoded.object_path.as_str())?;
                map.serialize_entry("class_path", USERDEFINEDSTRUCT_CLASS)?;
                map.serialize_entry("struct_flags", &u64::from(decoded.struct_flags))?;
                map.serialize_entry(
                    "struct_fields",
                    &SavedStructFieldsView {
                        package: self.package,
                        fields: &decoded.fields,
                    },
                )?;
                map.serialize_entry(
                    "properties",
                    &SavedPropertiesView::new(self.package, &decoded.default_values),
                )?;
                map.serialize_entry("row_count", &count(decoded.fields.len()))?;
                map.end()
            }
        }
    }
}

struct ObjectPathsView<'a>(&'a [ObjectPath]);

impl Serialize for ObjectPathsView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for path in self.0 {
            seq.serialize_element(path.as_str())?;
        }
        seq.end()
    }
}

struct SavedStringTableEntriesView<'a>(&'a [uasset_parser::asset::StringTableEntry]);

impl Serialize for SavedStringTableEntriesView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for entry in self.0 {
            seq.serialize_element(&SavedStringTableEntryView {
                key: &entry.key,
                source: &entry.source,
                dev_notes: &entry.dev_notes,
            })?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct SavedStringTableEntryView<'a> {
    key: &'a str,
    source: &'a str,
    dev_notes: &'a str,
}

struct SavedCurveRowsView<'a> {
    package: &'a Package,
    rows: &'a [uasset_parser::asset::CurveTableRow],
}

impl Serialize for SavedCurveRowsView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut seq = serializer.serialize_seq(Some(self.rows.len()))?;
        for row in self.rows {
            seq.serialize_element(&SavedCurveRowView {
                name: NameView::new(self.package, row.name),
                keys: SavedCurveKeysView(&row.keys),
            })?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct SavedCurveRowView<'a> {
    name: NameView<'a>,
    keys: SavedCurveKeysView<'a>,
}

struct SavedCurveKeysView<'a>(&'a [uasset_parser::asset::CurveKey]);

impl Serialize for SavedCurveKeysView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for key in self.0 {
            seq.serialize_element(&SavedCurveKeyView {
                time: f32_to_wire(key.time()),
                value: f32_to_wire(key.value()),
            })?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct SavedCurveKeyView {
    time: Option<f64>,
    value: Option<f64>,
}

struct SavedBonesView<'a> {
    package: &'a Package,
    bones: &'a [uasset_parser::asset::SkeletonBone],
}

impl Serialize for SavedBonesView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut seq = serializer.serialize_seq(Some(self.bones.len()))?;
        for bone in self.bones {
            seq.serialize_element(&SavedBoneView {
                name: NameView::new(self.package, bone.name),
                parent_index: i64::from(bone.parent_index),
            })?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct SavedBoneView<'a> {
    name: NameView<'a>,
    parent_index: i64,
}

struct SavedEnumEntriesView<'a> {
    package: &'a Package,
    entries: &'a [uasset_parser::asset::EnumEntry],
}

impl Serialize for SavedEnumEntriesView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut seq = serializer.serialize_seq(Some(self.entries.len()))?;
        for entry in self.entries {
            seq.serialize_element(&SavedEnumEntryView {
                name: NameView::new(self.package, entry.name),
                value: entry.value,
                display_name: entry.display_name.as_deref(),
            })?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct SavedEnumEntryView<'a> {
    name: NameView<'a>,
    value: i64,
    display_name: Option<&'a str>,
}

struct SavedStructFieldsView<'a> {
    package: &'a Package,
    fields: &'a [uasset_parser::asset::StructField],
}

impl Serialize for SavedStructFieldsView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut seq = serializer.serialize_seq(Some(self.fields.len()))?;
        for field in self.fields {
            seq.serialize_element(&SavedStructFieldView {
                name: NameView::new(self.package, field.name),
                type_name: NameView::new(self.package, field.type_name),
                referenced_path: field.referenced_path.as_ref().map(ObjectPath::as_str),
                display_name: field.display_name.as_deref(),
            })?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct SavedStructFieldView<'a> {
    name: NameView<'a>,
    #[serde(rename = "type")]
    type_name: NameView<'a>,
    referenced_path: Option<&'a str>,
    display_name: Option<&'a str>,
}

struct SavedRowsView<'a> {
    package: &'a Package,
    rows: &'a [uasset_parser::asset::DataTableRow],
}

impl Serialize for SavedRowsView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut seq = serializer.serialize_seq(Some(self.rows.len()))?;
        for row in self.rows {
            seq.serialize_element(&SavedRowView {
                name: NameView::new(self.package, row.name),
                properties: SavedPropertiesView::new(self.package, &row.properties),
            })?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct SavedRowView<'a> {
    name: NameView<'a>,
    properties: SavedPropertiesView<'a>,
}

struct SavedPropertiesView<'a> {
    package: &'a Package,
    records: &'a [PropertyRecord],
}

impl<'a> SavedPropertiesView<'a> {
    fn new(package: &'a Package, stream: &'a PropertyStream) -> Self {
        Self {
            package,
            records: &stream.records,
        }
    }
}

impl Serialize for SavedPropertiesView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut seq = serializer.serialize_seq(Some(self.records.len()))?;
        for record in self.records {
            seq.serialize_element(&SavedPropertyView::new(self.package, record))?;
        }
        seq.end()
    }
}

struct SavedPropertyView<'a> {
    name: NameView<'a>,
    type_name: NameView<'a>,
    value: SavedPropertyValueView<'a>,
}

impl<'a> SavedPropertyView<'a> {
    fn new(package: &'a Package, record: &'a PropertyRecord) -> Self {
        Self {
            name: NameView::new(package, record.name),
            type_name: NameView::new(package, record.type_name.name),
            value: SavedPropertyValueView::new(package, &record.value, record.payload.len()),
        }
    }
}

impl Serialize for SavedPropertyView<'_> {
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

enum SavedPropertyValueView<'a> {
    NativeStruct {
        fields: SavedNativeFieldsView<'a>,
    },
    InstancedStruct {
        struct_type: ObjectReferenceView<'a>,
        size: u64,
        value: Option<Box<SavedPropertyValueView<'a>>>,
    },
    Bool {
        value: bool,
    },
    Int {
        value: f64,
    },
    UInt {
        value: f64,
    },
    Float {
        value: Option<f64>,
    },
    Double {
        value: Option<f64>,
    },
    Name {
        value: NameView<'a>,
    },
    EnumValue {
        value: NameView<'a>,
    },
    StringValue {
        value: &'a str,
    },
    Guid {
        value: GuidView<'a>,
    },
    SoftObjectPath {
        value: &'a str,
    },
    Text {
        value: &'a str,
        history: &'static str,
        namespace: Option<&'a str>,
        table_id: Option<&'a str>,
        key: Option<&'a str>,
        dev_notes: Option<&'a str>,
    },
    ObjectRef {
        value: ObjectReferenceView<'a>,
    },
    DataTableRowHandle {
        table_object_path: ObjectReferenceView<'a>,
        row_name: NameView<'a>,
    },
    Vector {
        x: Option<f64>,
        y: Option<f64>,
        z: Option<f64>,
    },
    IntPoint {
        x: f64,
        y: f64,
    },
    Rotator {
        pitch: Option<f64>,
        yaw: Option<f64>,
        roll: Option<f64>,
    },
    Color {
        r: f64,
        g: f64,
        b: f64,
        a: f64,
    },
    LinearColor {
        r: Option<f64>,
        g: Option<f64>,
        b: Option<f64>,
        a: Option<f64>,
    },
    Array {
        values: SavedPropertyValuesView<'a>,
    },
    Set {
        values: SavedPropertyValuesView<'a>,
    },
    Map {
        entries: SavedMapEntriesView<'a>,
    },
    Struct {
        properties: SavedPropertiesView<'a>,
    },
    Raw {
        reason: RawReasonView<'a>,
        size: u64,
    },
    OmittedNative {
        reason: &'static str,
        size: u64,
    },
}

impl<'a> SavedPropertyValueView<'a> {
    fn new(package: &'a Package, value: &'a PropertyValue, raw_size: u64) -> Self {
        match value {
            PropertyValue::NativeStruct { fields } => Self::NativeStruct {
                fields: SavedNativeFieldsView { package, fields },
            },
            PropertyValue::InstancedStruct(instance) => Self::InstancedStruct {
                struct_type: ObjectReferenceView::new(package, instance.struct_type),
                size: instance.payload.len(),
                value: instance
                    .value
                    .as_ref()
                    .map(|value| Box::new(Self::new(package, value, instance.payload.len()))),
            },
            PropertyValue::Bool(value) => Self::Bool { value: *value },
            PropertyValue::Int(value) => Self::Int {
                value: *value as f64,
            },
            PropertyValue::UInt(value) => Self::UInt {
                value: *value as f64,
            },
            PropertyValue::Float(value) => Self::Float {
                value: f32_to_wire(*value),
            },
            PropertyValue::Double(value) => Self::Double {
                value: finite_f64(*value),
            },
            PropertyValue::Name(value) => Self::Name {
                value: NameView::new(package, *value),
            },
            PropertyValue::Enum(value) => Self::EnumValue {
                value: NameView::new(package, *value),
            },
            PropertyValue::String(value) => Self::StringValue { value },
            PropertyValue::Text(text) => match &text.history {
                ParserTextHistory::None => Self::Text {
                    value: &text.source,
                    dev_notes: text.dev_notes(),
                    history: "none",
                    namespace: None,
                    table_id: None,
                    key: None,
                },
                ParserTextHistory::Base { namespace, key, .. } => Self::Text {
                    value: &text.source,
                    dev_notes: text.dev_notes(),
                    history: "base",
                    namespace: Some(namespace),
                    table_id: None,
                    key: Some(key),
                },
                ParserTextHistory::StringTableEntry { table_id, key } => Self::Text {
                    value: &text.source,
                    dev_notes: text.dev_notes(),
                    history: "string_table",
                    namespace: None,
                    table_id: Some(table_id),
                    key: Some(key),
                },
                ParserTextHistory::NamedFormat { format, .. }
                | ParserTextHistory::OrderedFormat { format, .. } => {
                    let (history, namespace, table_id, key) = text_identity_parts_ref(format);
                    Self::Text {
                        value: &text.source,
                        dev_notes: text.dev_notes(),
                        history,
                        namespace,
                        table_id,
                        key,
                    }
                }
            },
            PropertyValue::Vector(value) => Self::Vector {
                x: finite_f64(value.x),
                y: finite_f64(value.y),
                z: finite_f64(value.z),
            },
            PropertyValue::IntPoint(value) => Self::IntPoint {
                x: f64::from(value.x),
                y: f64::from(value.y),
            },
            PropertyValue::Rotator(value) => Self::Rotator {
                pitch: finite_f64(value.pitch),
                yaw: finite_f64(value.yaw),
                roll: finite_f64(value.roll),
            },
            PropertyValue::Color(value) => Self::Color {
                r: f64::from(value.r),
                g: f64::from(value.g),
                b: f64::from(value.b),
                a: f64::from(value.a),
            },
            PropertyValue::LinearColor(value) => Self::LinearColor {
                r: f32_to_wire(value.r),
                g: f32_to_wire(value.g),
                b: f32_to_wire(value.b),
                a: f32_to_wire(value.a),
            },
            PropertyValue::DataTableRowHandle(value) => Self::DataTableRowHandle {
                table_object_path: ObjectReferenceView::new(package, value.table),
                row_name: NameView::new(package, value.row_name),
            },
            PropertyValue::DateTime(_) => Self::OmittedNative {
                reason: "decoded native date time; omitted from generic schema v8",
                size: raw_size,
            },
            PropertyValue::FrameRange(_) => Self::OmittedNative {
                reason: "decoded native frame range; omitted from generic schema v8",
                size: raw_size,
            },
            PropertyValue::ObjectRef(value) => Self::ObjectRef {
                value: ObjectReferenceView::new(package, *value),
            },
            PropertyValue::Guid(value) => Self::Guid {
                value: GuidView(value),
            },
            PropertyValue::SoftObjectPath(value) => Self::SoftObjectPath { value },
            PropertyValue::Array(values) => Self::Array {
                values: SavedPropertyValuesView { package, values },
            },
            PropertyValue::Set(values) => Self::Set {
                values: SavedPropertyValuesView { package, values },
            },
            PropertyValue::Map(entries) => Self::Map {
                entries: SavedMapEntriesView { package, entries },
            },
            PropertyValue::Struct(stream) => Self::Struct {
                properties: SavedPropertiesView::new(package, stream),
            },
            PropertyValue::Raw { reason } => Self::Raw {
                reason: RawReasonView(reason),
                size: raw_size,
            },
        }
    }

    fn field_count(&self) -> usize {
        match self {
            Self::NativeStruct { .. }
            | Self::Bool { .. }
            | Self::Int { .. }
            | Self::UInt { .. }
            | Self::Float { .. }
            | Self::Double { .. }
            | Self::Name { .. }
            | Self::EnumValue { .. }
            | Self::StringValue { .. }
            | Self::Guid { .. }
            | Self::SoftObjectPath { .. }
            | Self::ObjectRef { .. }
            | Self::Array { .. }
            | Self::Set { .. }
            | Self::Map { .. }
            | Self::Struct { .. } => 2,
            Self::IntPoint { .. }
            | Self::DataTableRowHandle { .. }
            | Self::Raw { .. }
            | Self::OmittedNative { .. } => 3,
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
            Self::UInt { value } => {
                map.serialize_entry("value_kind", "uint")?;
                map.serialize_entry("value", value)
            }
            Self::Float { value } => {
                map.serialize_entry("value_kind", "float")?;
                map.serialize_entry("value", value)
            }
            Self::Double { value } => {
                map.serialize_entry("value_kind", "double")?;
                map.serialize_entry("value", value)
            }
            Self::Name { value } => {
                map.serialize_entry("value_kind", "name")?;
                map.serialize_entry("value", value)
            }
            Self::EnumValue { value } => {
                map.serialize_entry("value_kind", "enum")?;
                map.serialize_entry("value", value)
            }
            Self::StringValue { value } => {
                map.serialize_entry("value_kind", "string")?;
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
            Self::ObjectRef { value } => {
                map.serialize_entry("value_kind", "object_ref")?;
                map.serialize_entry("value", value)
            }
            Self::DataTableRowHandle {
                table_object_path,
                row_name,
            } => {
                map.serialize_entry("value_kind", "data_table_row_handle")?;
                map.serialize_entry("table_object_path", table_object_path)?;
                map.serialize_entry("row_name", row_name)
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
                map.serialize_entry("r", r)?;
                map.serialize_entry("g", g)?;
                map.serialize_entry("b", b)?;
                map.serialize_entry("a", a)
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
            Self::OmittedNative { reason, size } => {
                map.serialize_entry("value_kind", "raw")?;
                map.serialize_entry("reason", reason)?;
                map.serialize_entry("size", size)
            }
        }
    }
}

impl Serialize for SavedPropertyValueView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.field_count()))?;
        self.serialize_fields_into_map(&mut map)?;
        map.end()
    }
}

struct SavedNativeFieldsView<'a> {
    package: &'a Package,
    fields: &'a [uasset_parser::property::NativeProperty],
}

impl Serialize for SavedNativeFieldsView<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Field<'a> {
            name: &'a str,
            value: SavedPropertyValueView<'a>,
        }
        let mut seq = serializer.serialize_seq(Some(self.fields.len()))?;
        for field in self.fields {
            seq.serialize_element(&Field {
                name: &field.name,
                value: SavedPropertyValueView::new(self.package, &field.value, 0),
            })?;
        }
        seq.end()
    }
}

struct SavedPropertyValuesView<'a> {
    package: &'a Package,
    values: &'a [PropertyValue],
}

impl Serialize for SavedPropertyValuesView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut seq = serializer.serialize_seq(Some(self.values.len()))?;
        for value in self.values {
            seq.serialize_element(&SavedPropertyValueView::new(self.package, value, 0))?;
        }
        seq.end()
    }
}

struct SavedMapEntriesView<'a> {
    package: &'a Package,
    entries: &'a [MapEntry],
}

impl Serialize for SavedMapEntriesView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut seq = serializer.serialize_seq(Some(self.entries.len()))?;
        for entry in self.entries {
            seq.serialize_element(&SavedMapEntryView {
                key: SavedPropertyValueView::new(self.package, &entry.key, 0),
                value: SavedPropertyValueView::new(self.package, &entry.value, 0),
            })?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct SavedMapEntryView<'a> {
    key: SavedPropertyValueView<'a>,
    value: SavedPropertyValueView<'a>,
}

fn text_identity_parts_ref(
    text: &uasset_parser::property::TextValue,
) -> (&'static str, Option<&str>, Option<&str>, Option<&str>) {
    match &text.history {
        ParserTextHistory::None => ("none", None, None, None),
        ParserTextHistory::StringTableEntry { table_id, key } => {
            ("string_table", None, Some(table_id), Some(key))
        }
        ParserTextHistory::Base { namespace, key, .. } => {
            ("base", Some(namespace), None, Some(key))
        }
        ParserTextHistory::NamedFormat { format, .. }
        | ParserTextHistory::OrderedFormat { format, .. } => text_identity_parts_ref(format),
    }
}

#[derive(Clone, Copy)]
struct GuidView<'a>(&'a Guid);

impl Serialize for GuidView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut buf = [b'-'; 35];
        for (word_index, word) in [self.0.a, self.0.b, self.0.c, self.0.d]
            .into_iter()
            .enumerate()
        {
            let base = word_index * 9;
            for digit in 0..8 {
                let nibble = ((word >> (28 - digit * 4)) & 0x0f) as usize;
                buf[base + digit] = HEX[nibble];
            }
        }
        let text = std::str::from_utf8(&buf).unwrap_or("");
        serializer.serialize_str(text)
    }
}

#[derive(Clone, Copy)]
struct NameView<'a> {
    package: &'a Package,
    name: NameRef,
}

impl<'a> NameView<'a> {
    fn new(package: &'a Package, name: NameRef) -> Self {
        Self { package, name }
    }
}

impl Serialize for NameView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self.package.resolve_name_parts(self.name) {
            Some((base, 0)) => serializer.serialize_str(base),
            Some((base, number)) => {
                let mut digits = [0u8; 10];
                let mut value = number - 1;
                let mut pos = digits.len();
                loop {
                    pos -= 1;
                    digits[pos] = b'0' + (value % 10) as u8;
                    value /= 10;
                    if value == 0 {
                        break;
                    }
                }
                let suffix = &digits[pos..];
                let total = base.len() + 1 + suffix.len();
                let mut stack = [0u8; 128];
                if total <= stack.len() {
                    stack[..base.len()].copy_from_slice(base.as_bytes());
                    stack[base.len()] = b'_';
                    stack[base.len() + 1..total].copy_from_slice(suffix);
                    if let Ok(text) = std::str::from_utf8(&stack[..total]) {
                        return serializer.serialize_str(text);
                    }
                }
                serializer.collect_str(&format_args!("{base}_{}", number - 1))
            }
            None => serializer.serialize_str("<unresolved>"),
        }
    }
}

#[derive(Clone, Copy)]
struct ObjectReferenceView<'a> {
    package: &'a Package,
    index: PackageIndex,
}

impl<'a> ObjectReferenceView<'a> {
    fn new(package: &'a Package, index: PackageIndex) -> Self {
        Self { package, index }
    }
}

impl Serialize for ObjectReferenceView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if self.index == PackageIndex::Null {
            serializer.serialize_none()
        } else if let Some(path) = self.package.resolve_index_str(self.index) {
            serializer.serialize_some(path)
        } else {
            serializer.serialize_none()
        }
    }
}

struct RawReasonView<'a>(&'a RawReason);

impl Serialize for RawReasonView<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0.detail())
    }
}

#[cfg(test)]
mod tests {
    use super::StreamingSavedInspection;
    use uasset_parser::Package;

    const COVERAGE_BATCH: &[u8] =
        include_bytes!("../../../../fixtures/parser-coverage/5.7/DA_CoverageBatch.uasset");

    #[test]
    fn reserializing_a_partial_view_reports_each_decode_error_once() {
        let mut bytes = COVERAGE_BATCH.to_vec();
        let offset = Package::parse(&bytes)
            .expect("parse package")
            .summary
            .metadata_offset
            .map(|offset| offset.get())
            .filter(|offset| *offset != 0)
            .expect("fixture has package metadata");
        let offset = usize::try_from(offset).expect("offset fits");
        // A negative object count is one package-level decode error.
        bytes[offset..offset + 4].copy_from_slice(&(-1i32).to_le_bytes());
        let package = Package::parse(&bytes).expect("parse corrupted package");
        let view =
            StreamingSavedInspection::new("DA_CoverageBatch.uasset", &bytes, &package, None, true)
                .expect("streaming view");

        let first: serde_json::Value =
            serde_json::from_slice(&serde_json::to_vec(&view).expect("first serialization"))
                .expect("first JSON");
        assert!(view.is_partial());
        assert_eq!(first["status"], "partial");
        assert_eq!(first["decode_errors"].as_array().map(Vec::len), Some(1));

        let second: serde_json::Value =
            serde_json::from_slice(&serde_json::to_vec(&view).expect("second serialization"))
                .expect("second JSON");
        assert_eq!(first, second);
        assert!(view.is_partial());
    }
}
