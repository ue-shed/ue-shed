//! Canonical encoding of every parser type. Each struct is destructured in full and each enum is
//! matched exhaustively, so a field or variant added to the parser breaks this build.
//!
//! Types with private fields (`Span`, `NameRef`, `IoHash` and the errors) can only be read through
//! their accessors; the build cannot notice a private field added to one of those.

use std::error::Error;

use uasset_parser::archive::{ArchiveError, ArchiveErrorKind, Guid, IoHash, NameRef, Span};
use uasset_parser::asset::{
    AssetError, AssetErrorKind, CurveKey, CurveTableMode, CurveTableRow, DataTableKind,
    DataTableRow, DecodedAnimSequence, DecodedAsset, DecodedBlueprintGraphNode, DecodedCurveTable,
    DecodedDataAsset, DecodedDataTable, DecodedEnum, DecodedFunction, DecodedSkeleton,
    DecodedStringTable, DecodedStruct, DecodedUObject, EdGraphMemberReference, EdGraphPin,
    EdGraphPinContainerType, EdGraphPinDirection, EdGraphPinReference, EdGraphPinType,
    EdGraphTerminalType, EdGraphUserPin, EnumCppForm, EnumEntry, RichCurveKey, SimpleCurveKey,
    SkeletonBone, StringTableEntry, StructField,
};
use uasset_parser::dependencies::PackageDependency;
use uasset_parser::gatherable_text::{GatherableText, GatherableTextSite};
use uasset_parser::metadata::PackageMetadata;
use uasset_parser::package::{
    CustomVersion, EngineVersion, Export, FileOffset, GenerationInfo, Import, ObjectPath,
    PackageError, PackageErrorKind, PackageIndex, PackageSummary, TableLocation,
};
use uasset_parser::property::{
    ClassSerializationControlExtensions, ColorValue, DataTableRowHandleValue, FrameRangeBound,
    FrameRangeValue, InstancedStructValue, IntPointValue, LinearColorValue, MapEntry,
    NamedTextFormatArgument, NativeProperty, PropertyError, PropertyErrorKind, PropertyRecord,
    PropertyStream, PropertyTagExtensions, PropertyTagFlags, PropertyTypeName, PropertyValue,
    RangeBoundKind, RawReason, RotatorValue, TextFormatArgumentValue, TextHistory, TextValue,
    TypeParameters, VectorValue,
};
use uasset_parser::version::{PackageFlags, VersionContext};

use crate::canon::{Canon, Encode};

/// `[field,...]` in declaration order.
macro_rules! structs {
    ($($type:ident { $($field:ident),* $(,)? })*) => {$(
        impl Encode for $type {
            fn encode(&self, canon: &mut Canon<'_>) {
                let Self { $($field),* } = self;
                canon.array(|canon| {$(
                    canon.enter(concat!(stringify!($type), ".", stringify!($field)));
                    $field.encode(canon);
                )*});
            }
        }
    )*};
}

/// `["tag",payload,...]`.
macro_rules! tagged {
    ($type:ident { $($variant:pat => $tag:literal [$($payload:ident),*],)* }) => {
        impl Encode for $type {
            fn encode(&self, canon: &mut Canon<'_>) {
                match self {$(
                    $variant => canon.array(|canon| {
                        canon.tag(stringify!($type), $tag);
                        $(
                            canon.enter(concat!(
                                stringify!($type), "::", $tag, ".", stringify!($payload)
                            ));
                            $payload.encode(canon);
                        )*
                    }),
                )*}
            }
        }
        impl Tags for $type {
            const TAGS: &'static [&'static str] = &[$($tag),*];
        }
    };
}

/// A bare `"tag"`.
macro_rules! names {
    ($($type:ident { $($variant:ident => $tag:literal,)* })*) => {$(
        impl Named for $type {
            fn name(self) -> &'static str {
                match self {$(Self::$variant => $tag),*}
            }
        }
        impl Encode for $type {
            fn encode(&self, canon: &mut Canon<'_>) {
                canon.tag(stringify!($type), self.name());
            }
        }
        impl Tags for $type {
            const TAGS: &'static [&'static str] = &[$($tag),*];
        }
    )*};
}

/// The canonical name of an enum without payloads.
pub trait Named {
    fn name(self) -> &'static str;
}

trait Tags {
    const TAGS: &'static [&'static str];
}

macro_rules! families {
    ($($type:ident),* $(,)?) => {
        /// Every counted enum with every tag it can write.
        pub const FAMILIES: &[(&str, &[&str])] = &[
            $((stringify!($type), <$type as Tags>::TAGS)),*
        ];
    };
}
families!(
    ArchiveErrorKind,
    AssetErrorKind,
    CurveKey,
    CurveTableMode,
    DataTableKind,
    DecodedAsset,
    EdGraphPinContainerType,
    EdGraphPinDirection,
    EnumCppForm,
    PackageErrorKind,
    PackageIndex,
    PropertyErrorKind,
    PropertyValue,
    RangeBoundKind,
    RawReason,
    TextFormatArgumentValue,
    TextHistory,
);

names! {
    ArchiveErrorKind {
        OutOfBounds => "out_of_bounds",
        InvalidSeek => "invalid_seek",
        InvalidCount => "invalid_count",
        InvalidBoolean => "invalid_boolean",
        AllocationLimit => "allocation_limit",
        MissingNullTerminator => "missing_null_terminator",
        InvalidString => "invalid_string",
        InvalidNameReference => "invalid_name_reference",
        IntegerOverflow => "integer_overflow",
    }
    PackageErrorKind {
        MalformedData => "malformed_data",
        ResourceLimit => "resource_limit",
        UnsupportedFormat => "unsupported_format",
        UnsupportedVersion => "unsupported_version",
        UnsupportedCapability => "unsupported_capability",
    }
    PropertyErrorKind {
        MalformedData => "malformed_data",
        ResourceLimit => "resource_limit",
        UnsupportedVersion => "unsupported_version",
        UnsupportedCapability => "unsupported_capability",
    }
    AssetErrorKind {
        MalformedData => "malformed_data",
        ResourceLimit => "resource_limit",
        UnsupportedFormat => "unsupported_format",
        UnsupportedVersion => "unsupported_version",
        UnsupportedCapability => "unsupported_capability",
    }
    RangeBoundKind {
        Exclusive => "exclusive",
        Inclusive => "inclusive",
        Open => "open",
    }
    DataTableKind {
        Plain => "plain",
        Composite => "composite",
    }
    CurveTableMode {
        Empty => "empty",
        SimpleCurves => "simple_curves",
        RichCurves => "rich_curves",
    }
    EnumCppForm {
        Regular => "regular",
        Namespaced => "namespaced",
        EnumClass => "enum_class",
    }
    EdGraphPinDirection {
        Input => "input",
        Output => "output",
    }
    EdGraphPinContainerType {
        None => "none",
        Array => "array",
        Set => "set",
        Map => "map",
    }
}

tagged!(PackageIndex {
    Self::Null => "null" [],
    Self::Import(index) => "import" [index],
    Self::Export(index) => "export" [index],
});
tagged!(RawReason {
    Self::NotRequested => "not_requested" [],
    Self::UnsupportedType => "unsupported_type" [],
    Self::DecoderRejected(detail) => "decoder_rejected" [detail],
    Self::LegacyDecoderRejected(detail) => "legacy_decoder_rejected" [detail],
    Self::LegacyContainerElementWithoutTypeInformation =>
        "legacy_container_element_without_type_information" [],
    Self::FeatureUnavailableForEngineVersion(detail) =>
        "feature_unavailable_for_engine_version" [detail],
    Self::UnsupportedTextHistory(history) => "unsupported_text_history" [history],
});
tagged!(TextHistory {
    Self::StringTableEntry { table_id, key } => "string_table_entry" [table_id, key],
    Self::None => "none" [],
    Self::Base { namespace, key, dev_notes } => "base" [namespace, key, dev_notes],
    Self::NamedFormat { format, arguments } => "named_format" [format, arguments],
    Self::OrderedFormat { format, arguments } => "ordered_format" [format, arguments],
});
tagged!(TextFormatArgumentValue {
    Self::Int(value) => "int" [value],
    Self::UInt(value) => "uint" [value],
    Self::Float(value) => "float" [value],
    Self::Double(value) => "double" [value],
    Self::Text(value) => "text" [value],
    Self::Gender(value) => "gender" [value],
});
tagged!(PropertyValue {
    Self::Bool(value) => "bool" [value],
    Self::Float(value) => "float" [value],
    Self::Double(value) => "double" [value],
    Self::Int(value) => "int" [value],
    Self::UInt(value) => "uint" [value],
    Self::Name(value) => "name" [value],
    Self::Enum(value) => "enum" [value],
    Self::String(value) => "string" [value],
    Self::Text(value) => "text" [value],
    Self::Vector(value) => "vector" [value],
    Self::IntPoint(value) => "int_point" [value],
    Self::Rotator(value) => "rotator" [value],
    Self::Color(value) => "color" [value],
    Self::LinearColor(value) => "linear_color" [value],
    Self::DataTableRowHandle(value) => "data_table_row_handle" [value],
    Self::DateTime(value) => "date_time" [value],
    Self::FrameRange(value) => "frame_range" [value],
    Self::ObjectRef(value) => "object_ref" [value],
    Self::Guid(value) => "guid" [value],
    Self::SoftObjectPath(value) => "soft_object_path" [value],
    Self::Array(values) => "array" [values],
    Self::Set(values) => "set" [values],
    Self::Map(entries) => "map" [entries],
    Self::Struct(stream) => "struct" [stream],
    Self::NativeStruct { fields } => "native_struct" [fields],
    Self::InstancedStruct(value) => "instanced_struct" [value],
    Self::Raw { reason } => "raw" [reason],
});
tagged!(CurveKey {
    Self::Simple(key) => "simple" [key],
    Self::Rich(key) => "rich" [key],
});
tagged!(DecodedAsset {
    Self::DataTable(asset) => "data_table" [asset],
    Self::CurveTable(asset) => "curve_table" [asset],
    Self::StringTable(asset) => "string_table" [asset],
    Self::DataAsset(asset) => "data_asset" [asset],
    Self::UObject(asset) => "u_object" [asset],
    Self::Enum(asset) => "enum" [asset],
    Self::Struct(asset) => "struct" [asset],
    Self::Skeleton(asset) => "skeleton" [asset],
    Self::AnimSequence(asset) => "anim_sequence" [asset],
    Self::BlueprintGraphNode(asset) => "blueprint_graph_node" [asset],
    Self::Function(asset) => "function" [asset],
});

structs! {
    Guid { a, b, c, d }
    PackageSummary {
        span, versions, custom_versions, saved_hash, total_header_size, package_name, names,
        soft_object_paths, localization_id, gatherable_text_data, exports, imports, cell_exports,
        cell_imports, metadata_offset, depends_offset, soft_package_references,
        searchable_names_offset, thumbnail_table_offset, import_type_hierarchies, persistent_guid,
        generations, saved_by_engine_version, compatible_with_engine_version, compression_flags,
        package_source, asset_registry_data_offset, bulk_data_start_offset,
        world_tile_info_data_offset, chunk_ids, preload_dependencies,
        names_referenced_from_export_data_count, payload_toc_offset, data_resource_offset,
    }
    VersionContext { legacy_file_version, legacy_ue3, ue4, ue5, licensee, package_flags }
    TableLocation { count, offset }
    CustomVersion { key, version, friendly_name }
    GenerationInfo { export_count, name_count }
    EngineVersion { major, minor, patch, changelist, branch }
    Import {
        class_package, class_name, outer_index, object_name, package_name, import_optional,
        object_path, class_path,
    }
    Export {
        class_index, super_index, template_index, outer_index, object_name, object_flags,
        serial_size, serial_offset, forced_export, not_for_client, not_for_server,
        inherited_instance, package_flags, not_always_loaded_for_editor_game, is_asset,
        generate_public_hash, script_serialization_start_offset, script_serialization_end_offset,
        object_path, class_path,
    }
    PackageMetadata { root, objects }
    PackageDependency { package, hard, game, build }
    GatherableText { namespace, source, sites }
    GatherableTextSite { key, site_description, is_editor_only, is_optional }

    PropertyTypeName { name, parameters }
    PropertyStream { class_extensions, records, terminator }
    ClassSerializationControlExtensions { raw_flags, overridable_operation }
    PropertyRecord {
        name, type_name, array_index, flags, property_guid, struct_guid, extensions, payload,
        value,
    }
    PropertyTagExtensions { raw_flags, override_operation, experimental_overridable_logic }
    TextValue { source, history }
    NamedTextFormatArgument { name, value }
    VectorValue { x, y, z }
    IntPointValue { x, y }
    FrameRangeBound { kind, value }
    FrameRangeValue { lower, upper }
    RotatorValue { pitch, yaw, roll }
    ColorValue { r, g, b, a }
    LinearColorValue { r, g, b, a }
    DataTableRowHandleValue { table, row_name }
    MapEntry { key, value }
    NativeProperty { name, value }
    InstancedStructValue { struct_type, payload, value }

    DecodedDataTable {
        kind, object_path, object_guid, row_struct, parent_tables, properties, rows,
    }
    DataTableRow { name, properties }
    DecodedCurveTable { object_path, mode, properties, rows }
    CurveTableRow { name, keys }
    SimpleCurveKey { time, value }
    RichCurveKey {
        interp_mode, tangent_mode, tangent_weight_mode, time, value, arrive_tangent,
        arrive_tangent_weight, leave_tangent, leave_tangent_weight,
    }
    DecodedStringTable { object_path, namespace, entries, metadata }
    StringTableEntry { key, source, dev_notes }
    DecodedDataAsset { object_path, class_path, object_guid, properties }
    DecodedUObject { native_data, object_path, class_path, object_guid, properties, tail }
    DecodedEnum { object_path, cpp_form, properties, entries }
    EnumEntry { name, value, display_name }
    DecodedStruct { object_path, struct_flags, properties, fields, default_values }
    StructField { name, type_name, referenced_path, display_name }
    DecodedSkeleton { object_path, object_guid, properties, bones, reference_pose, tail }
    SkeletonBone { name, parent_index }
    DecodedAnimSequence {
        object_path, object_guid, properties, skeleton_guid, global_strip_flags,
        class_strip_flags, legacy_raw_track_count, serialized_compressed_data,
    }
    DecodedFunction { object, script_texts }
    DecodedBlueprintGraphNode {
        object_path, class_path, object_guid, properties, pins, user_defined_pins, tail,
    }
    EdGraphPin {
        owning_node, id, name, friendly_name, source_index, tooltip, direction, pin_type,
        default_value, autogenerated_default_value, default_object, default_text_value, linked_to,
        sub_pins, parent_pin, reference_pass_through_connection, persistent_guid, flags,
    }
    EdGraphUserPin { name, pin_type, direction, default_value }
    EdGraphPinType {
        category, subcategory, subcategory_object, container_type, value_type, is_reference,
        is_weak_pointer, member_reference, is_const, is_uobject_wrapper,
        serialize_as_single_precision_float,
    }
    EdGraphTerminalType {
        category, subcategory, subcategory_object, is_const, is_weak_pointer, is_uobject_wrapper,
    }
    EdGraphMemberReference { parent, name, guid }
    EdGraphPinReference { owning_node, pin_id }
}

impl Encode for Span {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.array(|canon| {
            self.offset().encode(canon);
            self.len().encode(canon);
        });
    }
}

impl Encode for NameRef {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.array(|canon| {
            self.index().get().encode(canon);
            self.number().encode(canon);
        });
    }
}

impl Encode for IoHash {
    fn encode(&self, canon: &mut Canon<'_>) {
        let hex: String = self.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
        canon.string(&hex);
    }
}

impl Encode for FileOffset {
    fn encode(&self, canon: &mut Canon<'_>) {
        self.get().encode(canon);
    }
}

impl Encode for PackageFlags {
    fn encode(&self, canon: &mut Canon<'_>) {
        self.bits().encode(canon);
    }
}

impl Encode for PropertyTagFlags {
    fn encode(&self, canon: &mut Canon<'_>) {
        let Self(bits) = self;
        bits.encode(canon);
    }
}

impl Encode for ObjectPath {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.string(self.as_str());
    }
}

impl Encode for TypeParameters {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.list(self.iter());
    }
}

impl Encode for ArchiveError {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.array(|canon| {
            canon.string("archive_error");
            self.kind().encode(canon);
            self.offset().encode(canon);
            canon.string(self.path());
            canon.string(self.detail());
        });
    }
}

impl Encode for PackageError {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.array(|canon| {
            canon.string("package_error");
            self.kind().encode(canon);
            canon.enter("PackageError.offset");
            self.offset().encode(canon);
            canon.string(self.path());
            canon.string(self.detail());
            canon.enter("PackageError.source");
            self.source().map(ErrorSource).encode(canon);
        });
    }
}

/// `raw_reason` is private to the parser and left out of the format.
impl Encode for PropertyError {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.array(|canon| {
            canon.string("property_error");
            self.kind().encode(canon);
            canon.enter("PropertyError.offset");
            self.offset().encode(canon);
            canon.string(self.path());
            canon.string(self.detail());
            canon.enter("PropertyError.source");
            self.source().map(ErrorSource).encode(canon);
        });
    }
}

impl Encode for AssetError {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.array(|canon| {
            canon.string("asset_error");
            self.kind().encode(canon);
            canon.string(self.message());
            canon.enter("AssetError.offset");
            self.offset().encode(canon);
            canon.enter("AssetError.field");
            self.field().encode(canon);
            canon.enter("AssetError.source");
            self.source().map(ErrorSource).encode(canon);
        });
    }
}

struct ErrorSource<'a>(&'a (dyn Error + 'static));

impl Encode for ErrorSource<'_> {
    fn encode(&self, canon: &mut Canon<'_>) {
        let Self(source) = self;
        if let Some(error) = source.downcast_ref::<ArchiveError>() {
            error.encode(canon);
        } else if let Some(error) = source.downcast_ref::<PropertyError>() {
            error.encode(canon);
        } else if let Some(error) = source.downcast_ref::<PackageError>() {
            error.encode(canon);
        } else {
            panic!("the canonical format has no encoding for error source {source:?}");
        }
    }
}
