//! Asset-level decoders.
//!
//! The class constants below are dispatch targets, not a list of supported asset types. Any class
//! this module does not specifically claim reaches [`is_generic_uobject_class`], which is a
//! permissive default, and decodes through the generic UObject tagged-property path. Levels rely
//! entirely on that fallback: a `.umap` needs no level-specific decoder, and its actors, components,
//! `Level`, `World`, and `WorldSettings` exports all decode as generic UObjects.
//!
//! The boundary that does exist is native serialization. Classes with a custom `UObject::Serialize`
//! write binary after their tagged properties. Selected inherited actor/component records are
//! decoded as separate native evidence; remaining bytes are preserved as `tail_bytes`. A non-zero
//! count means "undecoded native payload", not "failed parse".

use std::fmt;

mod native_data;
mod script;
mod session;
pub use script::{DecodedFunction, FUNCTION_CLASS, FunctionDecoder};
pub(crate) use session::FnvHasher;

use crate::archive::{ArchiveError, ArchiveErrorKind, Guid, NameRef, Span};
use crate::codec::{DecodeScope, decode_property_stream_values_at_depth};
use crate::package::{Export, ObjectPath, Package, PackageError, PackageErrorKind, PackageIndex};
use crate::property::{
    NamedTextFormatArgument, PropertyError, PropertyErrorKind, PropertyRecord, PropertyStream,
    PropertyValue, TaggedStreamReplay, TextFormatArgumentValue, TextHistory, TextValue,
    read_tagged_property_stream,
};
use crate::schema::{SchemaProvider, SerializationOperation};

/// Decides which tagged properties a decode materializes. A host supplies the
/// policy; the parser still decodes every property its own decoders read by name.
pub trait PropertyDecodeFilter: Sync {
    fn decode(&self, package: &Package, record: &PropertyRecord) -> bool;

    /// Whether [`PropertyDecodeFilter::decode`] is a pure function of the package and the
    /// record's header: its name, type tree, array index, property GUID, struct GUID and
    /// extensions, never its flags, payload span or value, with no state kept between calls.
    ///
    /// Only then may the parser reuse one answer for later records that repeat the same saved
    /// header, instead of calling `decode` for each. The default, `false`, keeps one call per
    /// record.
    fn depends_only_on_record_header(&self) -> bool {
        false
    }

    /// Whether the caller ignores `RawReason::NotRequested` records and permits the parser
    /// to omit unrequested records from materialized property streams.
    ///
    /// The default (`false`) retains every record as `RawReason::NotRequested`, preserving
    /// complete property envelopes. Callers that never inspect omitted records may return `true`.
    ///
    /// When `true`, a declined record is still read and validated from the saved stream, but is
    /// left out of [`PropertyStream::records`]. A tagged struct element of an array, set or map
    /// whose records are all declined becomes `PropertyValue::Raw` with
    /// `RawReason::NotRequested` in its slot, so element indices are unchanged. Properties the
    /// parser's own decoders read by name are always decoded and kept.
    fn omit_unrequested_records(&self) -> bool {
        false
    }

    /// Whether [`PropertyDecodeFilter::decode`] could return `true` for some record with this
    /// tag name and top-level type name, whatever its type parameters, struct GUID or payload.
    ///
    /// Returning `false` is a promise that `decode` declines every such record. It must be a
    /// pure function of its arguments: the parser may reuse one answer for repeated headers.
    /// When [`PropertyDecodeFilter::omit_unrequested_records`] is also `true`, the parser
    /// validates such a tag and steps over its payload without building its record. Properties
    /// the parser's own decoders read are still decoded. The default, `true`, builds every tag.
    fn may_decode_tag(&self, _package: &Package, _name: NameRef, _top_type: NameRef) -> bool {
        true
    }

    /// Whether the filter also judges the records of streams nested in a property: the members
    /// of a tagged struct, and the elements of arrays, sets and maps.
    ///
    /// The default, `true`, applies it at every tagged stream. A filter that returns `false`
    /// chooses top-level properties only: every property it accepts is decoded whole, so asking
    /// for `BodyInstance` keeps all of its members without naming each one.
    fn applies_to_nested_streams(&self) -> bool {
        true
    }

    /// Whether the caller reads only the `FText` fields of Blueprint graph pins
    /// ([`EdGraphPin::friendly_name`] and [`EdGraphPin::default_text_value`]).
    ///
    /// When `true`, graph node pins are still read and validated exactly as before, with the
    /// same errors and the same [`DecodedBlueprintGraphNode::tail`], but their strings and
    /// pin-reference arrays are left empty: [`EdGraphPin::tooltip`],
    /// [`EdGraphPin::default_value`], [`EdGraphPin::autogenerated_default_value`],
    /// [`EdGraphPin::linked_to`], [`EdGraphPin::sub_pins`] and
    /// [`EdGraphUserPin::default_value`]. The default, `false`, decodes every field.
    fn omit_non_text_pin_fields(&self) -> bool {
        false
    }

    /// Whether the caller ignores the bulk numeric arrays saved natively by mesh components:
    /// painted vertices, override vertex colours, instance transforms and custom data, and
    /// cluster trees.
    ///
    /// When `true`, each array is still read and bounds-checked exactly as before, with the same
    /// errors and the same [`DecodedUObject::tail`], but is left empty in
    /// [`DecodedUObject::native_data`]. The default, `false`, decodes every element.
    fn omit_native_bulk_arrays(&self) -> bool {
        false
    }
}

// These names are read from decoded streams by parser helpers, independently of host policy.
// Nested codec reads are included as well; the filter applies at every tagged stream.
pub(crate) const DECODER_READ_PROPERTIES: &[&str] = &[
    "Nodes",                      // graph_node_paths
    "DisplayNameMap",             // display_name_map
    "Keys",                       // decode_simple_curve_keys, decode_rich_curve_keys
    "ParentTables",               // parent_tables_paths
    "RowStruct",                  // row_struct_path
    "PropertyGuids",              // native_data::class::property_guids
    "bComputeBoundsOnceForGame",  // native_data::object::decode
    "InstanceParameterOverrides", // codec::legacy_structs::object_containers
    "DataTable",                  // codec::decode_data_table_row_handle
    "RowName",                    // codec::decode_data_table_row_handle
    "BindingIdToReferences",      // codec::legacy_structs::declared_containers
    "AnimSequenceInstances",      // codec::legacy_structs::declared_containers
    "UserParameterRedirects",     // codec::legacy_structs::declared_containers
];

pub struct AssetDecodeContext<'a> {
    pub source: &'a [u8],
    pub package: &'a Package,
    pub schemas: &'a dyn SchemaProvider,
    pub property_filter: Option<&'a dyn PropertyDecodeFilter>,
}

/// Reuses validated property headers while decoding exports from one borrowed context.
/// Values, native records, filters and failures are still evaluated for every export.
///
/// The session borrows its context, and so its package, for its whole life. Facts that depend
/// only on that package (class dispatch, native tail predicates, version flags and the parser's
/// own property names) are settled once and reused for every export.
pub struct AssetDecodeSession<'a> {
    context: &'a AssetDecodeContext<'a>,
    streams: StreamReplayCache<'a>,
    struct_replays: std::cell::RefCell<crate::codec::StructReplayCache<'a>>,
    tables: session::SessionTables,
}

impl<'a> AssetDecodeSession<'a> {
    #[must_use]
    pub fn new(context: &'a AssetDecodeContext<'a>) -> Self {
        Self {
            context,
            streams: StreamReplayCache::default(),
            struct_replays: std::cell::RefCell::new(crate::codec::StructReplayCache::default()),
            tables: session::SessionTables::new(context),
        }
    }

    pub fn decode(&mut self, export: &Export) -> Result<Option<DecodedAsset>, AssetError> {
        decode_export_with_replay(
            export,
            self.context,
            Some((&mut self.streams, &self.struct_replays, &mut self.tables)),
        )
    }
}

type StreamReplayCache<'a> = session::FnvMap<PackageIndex, StreamReplayState<'a>>;

/// What a session lends one export's decode.
struct SessionRefs<'s, 'a> {
    streams: &'s mut StreamReplayCache<'a>,
    struct_replays: &'s std::cell::RefCell<crate::codec::StructReplayCache<'a>>,
    facts: session::ClassFacts,
    /// [`crate::codec::decoder_read_name_table`] of the session's package, when filtered.
    names: Option<&'s [bool]>,
}

impl<'a> SessionRefs<'_, 'a> {
    fn reborrow(&mut self) -> SessionRefs<'_, 'a> {
        SessionRefs {
            streams: self.streams,
            struct_replays: self.struct_replays,
            facts: self.facts,
            names: self.names,
        }
    }
}

enum StreamReplayState<'a> {
    Active {
        replays: Vec<TaggedStreamReplay<'a>>,
        misses: u8,
    },
    Disabled,
}

pub const DATATABLE_CLASS: &str = "/Script/Engine.DataTable";
pub const COMPOSITE_DATATABLE_CLASS: &str = "/Script/Engine.CompositeDataTable";
pub const CURVETABLE_CLASS: &str = "/Script/Engine.CurveTable";
pub const DATA_ASSET_CLASS: &str = "/Script/Engine.DataAsset";
pub const PRIMARY_DATA_ASSET_CLASS: &str = "/Script/Engine.PrimaryDataAsset";
pub const STRINGTABLE_CLASS: &str = "/Script/Engine.StringTable";
pub const USERDEFINEDENUM_CLASS: &str = "/Script/Engine.UserDefinedEnum";
pub const USERDEFINEDSTRUCT_CLASS: &str = "/Script/CoreUObject.UserDefinedStruct";
pub const SKELETON_CLASS: &str = "/Script/Engine.Skeleton";
pub const ANIM_SEQUENCE_CLASS: &str = "/Script/Engine.AnimSequence";
pub const ED_GRAPH_CLASS: &str = "/Script/Engine.EdGraph";
const BLUEPRINT_PACKAGE_VERSIONS: std::ops::RangeInclusive<i32> = 1000..=1018;
const MAX_FIELD_DEPTH: usize = 64;
const STRIP_EDITOR_ONLY: u8 = 1;

/// Package/meta exports that share the package file but are not inspectable assets.
const SKIP_UOBJECT_DECODE_CLASSES: &[&str] = &[
    "/Script/CoreUObject.Package",
    "/Script/CoreUObject.MetaData",
    "/Script/Engine.AssetImportData",
];

/// Classes whose `Serialize` writes only native binary and never calls `UObject::Serialize`, so
/// their export has no tagged-property stream. They are skipped rather than reported as decode
/// failures; nothing generic can be read from them.
///
/// - `ULandscapeHeightmapTextureEdgeFixup::Serialize` (UE 5.7/5.8 LandscapeEdgeFixup.cpp) writes
///   only its `FHeightmapTextureEdgeSnapshot`.
const BINARY_ONLY_EXPORT_CLASSES: &[&str] =
    &["/Script/Landscape.LandscapeHeightmapTextureEdgeFixup"];

/// Returns whether an export of `class_path` holds only native binary with no tagged properties.
#[must_use]
pub fn is_binary_only_export_class(class_path: &str) -> bool {
    BINARY_ONLY_EXPORT_CLASSES.contains(&class_path)
}

/// Returns whether `class_path` names a UObject Data Asset type.
///
/// Matches engine base classes and native subclasses whose UClass name ends in
/// `DataAsset` (for example `/Script/E2EFixtures.E2EFixtureScalarsDataAsset`).
pub fn is_data_asset_class(class_path: &str) -> bool {
    class_path.ends_with("DataAsset")
}

/// Returns whether `class_path` should use the generic UObject property decoder.
///
/// This is a permissive default rather than an allowlist: it returns `true` for every class without
/// a specific decoder, which is why level actors and components decode with no level-specific code.
pub fn is_generic_uobject_class(class_path: &str) -> bool {
    !DataTableDecoder::supports_class(class_path)
        && class_path != CURVETABLE_CLASS
        && class_path != STRINGTABLE_CLASS
        && class_path != USERDEFINEDENUM_CLASS
        && class_path != USERDEFINEDSTRUCT_CLASS
        && class_path != ANIM_SEQUENCE_CLASS
        && !is_data_asset_class(class_path)
        && !SKIP_UOBJECT_DECODE_CLASSES.contains(&class_path)
        && !is_binary_only_export_class(class_path)
}

/// Returns whether a class uses UE 5.7's optimized `UEdGraphNode` pin serialization.
///
/// Blueprint node subclasses keep the conventional `K2Node` prefix even when supplied by a game
/// or plugin module. Comment nodes use the shared engine `EdGraphNode_Comment` class and participate
/// in the same graph node arrays, so they are decoded through the same base node representation.
pub fn is_blueprint_graph_node_class(class_path: &str) -> bool {
    class_path.rsplit('.').next().is_some_and(|class_name| {
        class_name == "K2Node"
            || class_name.starts_with("K2Node_")
            || class_name == "EdGraphNode_Comment"
    })
}

/// Graph membership also identifies plugin nodes without the K2Node naming convention.
#[must_use]
pub fn is_blueprint_graph_node_export(context: &AssetDecodeContext<'_>, export: &Export) -> bool {
    if export
        .class_path
        .as_ref()
        .is_some_and(|class_path| is_blueprint_graph_node_class(class_path.as_str()))
    {
        return true;
    }
    let package = context.package;
    let PackageIndex::Export(index) = export.outer_index else {
        return false;
    };
    let Some(outer) = package.exports.get(index as usize) else {
        return false;
    };
    // Ordinary level/asset exports avoid repeatedly decoding their outer's properties.
    if !is_blueprint_owned_export(package, outer) {
        return false;
    }
    let slots = package.decode_memo.graph_nodes.get_or_init(|| {
        (0..package.exports.len())
            .map(|_| once_cell::sync::OnceCell::new())
            .collect()
    });
    let Some(slot) = slots.get(index as usize) else {
        return false;
    };
    if slot.get().is_none() {
        // Decoded outside `get_or_init`: the outer's own decode may consult the memo.
        let nodes = graph_node_paths(context, outer);
        let _ = slot.set(nodes);
    }
    slot.get().is_some_and(|nodes| {
        nodes
            .as_ref()
            .is_some_and(|nodes| nodes.contains(export.object_path.as_str()))
    })
}

/// The object paths an outer export's saved `Nodes` array references. Callers keep the answer
/// per outer: a large Blueprint asks for every graph and node it owns.
fn graph_node_paths(
    context: &AssetDecodeContext<'_>,
    outer: &Export,
) -> Option<std::collections::HashSet<String>> {
    let package = context.package;
    decode_uobject_properties(outer, context)
        .ok()
        .map(|(properties, _)| {
            let mut paths = std::collections::HashSet::new();
            for property in &properties.records {
                if package.resolve_name_str(property.name) != Some("Nodes") {
                    continue;
                }
                if let PropertyValue::Array(nodes) = &property.value {
                    for node in nodes {
                        if let PropertyValue::ObjectRef(node) = node
                            && let Some(path) = package.resolve_index_str(*node)
                        {
                            paths.insert(path.to_owned());
                        }
                    }
                }
            }
            paths
        })
}

/// Whether an export belongs to a Blueprint, including custom graphs and their nodes.
#[must_use]
pub fn is_blueprint_owned_export(package: &Package, export: &Export) -> bool {
    let mut owner = Some(export);
    for _ in 0..MAX_FIELD_DEPTH {
        let Some(object) = owner else { break };
        if object
            .class_path
            .as_ref()
            .is_some_and(|class_path| class_path.as_str().ends_with("Blueprint"))
        {
            return true;
        }
        owner = match object.outer_index {
            PackageIndex::Export(index) => package.exports.get(index as usize),
            _ => None,
        };
    }
    false
}

/// Returns whether a package uses a saved revision covered by the Blueprint graph decoder.
///
/// UE 5.6–5.8 EdGraphPin.cpp has the same persistent layout (new pin flags share
/// the existing uint32), plus the separately decoded UE 4.27 native pin layout. This is not a Blueprint compilation contract.
#[must_use]
pub fn supports_blueprint_graph_package_version(versions: &crate::version::VersionContext) -> bool {
    versions.ue4 == crate::version::VersionContext::LATEST_SUPPORTED_UE4
        && (versions.ue5 == 0 || BLUEPRINT_PACKAGE_VERSIONS.contains(&versions.ue5))
}

/// Resolves a native serialization owner through saved Blueprint-generated classes only.
/// Imported content classes and native subclasses with unknown serializers stay unresolved.
#[must_use]
pub fn saved_native_class<'a>(package: &'a Package, export: &'a Export) -> Option<&'a str> {
    let mut class = export.class_path.as_ref()?.as_str();
    let mut index = export.class_index;
    for _ in 0..64 {
        if class.starts_with("/Script/") {
            return Some(class);
        }
        let PackageIndex::Export(class_index) = index else {
            return None;
        };
        let generated = package.exports.get(class_index as usize)?;
        // UE 4.27 / 5.7 BlueprintGeneratedClass.cpp, UBlueprintGeneratedClass::Serialize:
        // a Blueprint adds reflected properties, never a new C++ instance serializer.
        if generated.object_path.as_str() != class
            || generated.class_path.as_ref().map(ObjectPath::as_str)
                != Some("/Script/Engine.BlueprintGeneratedClass")
        {
            return None;
        }
        index = generated.super_index;
        class = package.resolve_index_str(index)?;
    }
    None
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DataTableKind {
    Plain,
    Composite,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DecodedAsset {
    DataTable(DecodedDataTable),
    CurveTable(DecodedCurveTable),
    StringTable(DecodedStringTable),
    DataAsset(DecodedDataAsset),
    UObject(DecodedUObject),
    Enum(DecodedEnum),
    Struct(DecodedStruct),
    Skeleton(DecodedSkeleton),
    AnimSequence(DecodedAnimSequence),
    BlueprintGraphNode(DecodedBlueprintGraphNode),
    Function(DecodedFunction),
}

/// A UE 5.7 Blueprint graph node with its shared native pin stream decoded.
///
/// Node subclasses may append their own native payload after the base pin array. That evidence is
/// retained in `tail` so supporting the common graph topology never hides subclass-specific gaps.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedBlueprintGraphNode {
    pub object_path: ObjectPath,
    pub class_path: ObjectPath,
    pub object_guid: Option<Guid>,
    pub properties: PropertyStream,
    pub pins: Vec<Option<EdGraphPin>>,
    pub user_defined_pins: Vec<EdGraphUserPin>,
    pub tail: Span,
}

/// UK2Node_EditablePinBase's FUserPinInfo records (not additional FText values).
#[derive(Clone, Debug, PartialEq)]
pub struct EdGraphUserPin {
    pub name: NameRef,
    pub pin_type: EdGraphPinType,
    pub direction: u8,
    pub default_value: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EdGraphPin {
    pub owning_node: PackageIndex,
    pub id: Guid,
    pub name: NameRef,
    pub friendly_name: TextValue,
    pub source_index: i32,
    pub tooltip: String,
    pub direction: EdGraphPinDirection,
    pub pin_type: EdGraphPinType,
    pub default_value: String,
    pub autogenerated_default_value: String,
    pub default_object: PackageIndex,
    pub default_text_value: TextValue,
    pub linked_to: Vec<Option<EdGraphPinReference>>,
    pub sub_pins: Vec<Option<EdGraphPinReference>>,
    pub parent_pin: Option<EdGraphPinReference>,
    pub reference_pass_through_connection: Option<EdGraphPinReference>,
    pub persistent_guid: Guid,
    pub flags: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EdGraphPinDirection {
    Input,
    Output,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EdGraphPinContainerType {
    None,
    Array,
    Set,
    Map,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EdGraphPinType {
    pub category: NameRef,
    pub subcategory: NameRef,
    pub subcategory_object: PackageIndex,
    pub container_type: EdGraphPinContainerType,
    pub value_type: Option<EdGraphTerminalType>,
    pub is_reference: bool,
    pub is_weak_pointer: bool,
    pub member_reference: EdGraphMemberReference,
    pub is_const: bool,
    pub is_uobject_wrapper: bool,
    pub serialize_as_single_precision_float: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EdGraphTerminalType {
    pub category: NameRef,
    pub subcategory: NameRef,
    pub subcategory_object: PackageIndex,
    pub is_const: bool,
    pub is_weak_pointer: bool,
    pub is_uobject_wrapper: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EdGraphMemberReference {
    pub parent: PackageIndex,
    pub name: NameRef,
    pub guid: Guid,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EdGraphPinReference {
    pub owning_node: PackageIndex,
    pub pin_id: Guid,
}

/// A decoded uncooked `UAnimSequence` export.
///
/// Source tracks live in a separately exported animation-data-model object in UE 5.7. This model
/// owns the sequence's tagged properties and the small native trailer that `UAnimationAsset` and
/// `UAnimSequence::Serialize` append around that source-model reference. Cooked compressed streams
/// remain outside the supported saved-package boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedAnimSequence {
    pub object_path: ObjectPath,
    pub object_guid: Option<Guid>,
    pub properties: PropertyStream,
    pub skeleton_guid: Guid,
    pub global_strip_flags: u8,
    pub class_strip_flags: u8,
    pub legacy_raw_track_count: u32,
    pub serialized_compressed_data: bool,
}

/// A decoded `USkeleton` export: its tagged properties plus the
/// `FReferenceSkeleton` bone hierarchy parsed from the export tail.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedSkeleton {
    pub object_path: ObjectPath,
    pub object_guid: Option<Guid>,
    pub properties: PropertyStream,
    pub bones: Vec<SkeletonBone>,
    pub reference_pose: Option<PropertyValue>,
    pub tail: Span,
}

/// One bone from a `USkeleton`'s `FReferenceSkeleton` (`FMeshBoneInfo`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkeletonBone {
    pub name: NameRef,
    /// Index into the bone array of this bone's parent; `-1` for the root.
    pub parent_index: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedDataAsset {
    pub object_path: ObjectPath,
    pub class_path: ObjectPath,
    pub object_guid: Option<Guid>,
    pub properties: PropertyStream,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedUObject {
    /// Source-checked inherited native evidence, distinct from tagged properties.
    pub native_data: Option<Box<PropertyValue>>,
    pub object_path: ObjectPath,
    pub class_path: ObjectPath,
    pub object_guid: Option<Guid>,
    pub properties: PropertyStream,
    /// Unparsed class-specific bytes after the tagged-property stream (and any
    /// object-guid footer). Empty when the export is a plain property object.
    /// Retained rather than decoded so classes with a binary tail (e.g.
    /// `StaticMesh`, `SkeletalMesh`, `Texture2D`) still surface their properties.
    pub tail: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedDataTable {
    pub kind: DataTableKind,
    pub object_path: ObjectPath,
    pub object_guid: Option<Guid>,
    pub row_struct: Option<ObjectPath>,
    pub parent_tables: Vec<ObjectPath>,
    pub properties: PropertyStream,
    pub rows: Vec<DataTableRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DataTableRow {
    pub name: NameRef,
    pub properties: PropertyStream,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedCurveTable {
    pub object_path: ObjectPath,
    pub mode: CurveTableMode,
    pub properties: PropertyStream,
    pub rows: Vec<CurveTableRow>,
}

/// A decoded `UUserDefinedEnum` export.
///
/// The `DisplayNameMap` (`TMap<FName, FText>`) rides in the tagged-property
/// stream and is retained in `properties`; each entry's `display_name` is the
/// resolved value from that map, when present.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedEnum {
    pub object_path: ObjectPath,
    pub cpp_form: EnumCppForm,
    pub properties: PropertyStream,
    pub entries: Vec<EnumEntry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumEntry {
    /// Qualified `FName` for the entry, e.g. `MyEnum::Entry0`.
    pub name: NameRef,
    pub value: i64,
    pub display_name: Option<String>,
}

/// A decoded `UUserDefinedStruct` export.
///
/// Carries the struct's own tagged properties (`Status`, `Guid`), the field
/// schema parsed from `ChildProperties`, the serialized `StructFlags`, and the
/// default-instance property stream.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedStruct {
    pub object_path: ObjectPath,
    pub struct_flags: u32,
    pub properties: PropertyStream,
    pub fields: Vec<StructField>,
    pub default_values: PropertyStream,
}

/// One field from a `UUserDefinedStruct`'s `ChildProperties` (`FProperty`).
#[derive(Clone, Debug, PartialEq)]
pub struct StructField {
    /// On-disk `FName` of the field (GUID-mangled, e.g. `IntValue_2_<hex>`).
    pub name: NameRef,
    /// `FProperty` subclass name, e.g. `IntProperty`, `StructProperty`.
    pub type_name: NameRef,
    /// Resolved struct/enum/class/object path the field references, when any.
    pub referenced_path: Option<ObjectPath>,
    /// Friendly display name from the field's `DisplayName` metadata, when present.
    pub display_name: Option<String>,
}

/// How a `UEnum` was originally declared (`UEnum::ECppForm`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnumCppForm {
    Regular,
    Namespaced,
    EnumClass,
}

pub type StringTableMetadata =
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>;

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedStringTable {
    pub object_path: ObjectPath,
    pub namespace: String,
    pub entries: Vec<StringTableEntry>,
    pub metadata: StringTableMetadata,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StringTableEntry {
    pub key: String,
    pub source: String,
    pub dev_notes: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CurveTableMode {
    Empty,
    SimpleCurves,
    RichCurves,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CurveTableRow {
    pub name: NameRef,
    pub keys: Vec<CurveKey>,
}

struct SourceCurveTableData {
    mode: CurveTableMode,
    rows: Vec<CurveTableRow>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CurveKey {
    Simple(SimpleCurveKey),
    Rich(RichCurveKey),
}

impl CurveKey {
    #[must_use]
    pub const fn time(self) -> f32 {
        match self {
            Self::Simple(key) => key.time,
            Self::Rich(key) => key.time,
        }
    }

    #[must_use]
    pub const fn value(self) -> f32 {
        match self {
            Self::Simple(key) => key.value,
            Self::Rich(key) => key.value,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimpleCurveKey {
    pub time: f32,
    pub value: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RichCurveKey {
    pub interp_mode: u8,
    pub tangent_mode: u8,
    pub tangent_weight_mode: u8,
    pub time: f32,
    pub value: f32,
    pub arrive_tangent: f32,
    pub arrive_tangent_weight: f32,
    pub leave_tangent: f32,
    pub leave_tangent_weight: f32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssetErrorKind {
    MalformedData,
    ResourceLimit,
    UnsupportedFormat,
    UnsupportedVersion,
    UnsupportedCapability,
}

pub struct AssetError {
    inner: Box<AssetErrorData>,
}

struct AssetErrorData {
    kind: AssetErrorKind,
    message: String,
    offset: Option<u64>,
    field: Option<String>,
    source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl AssetError {
    fn new(kind: AssetErrorKind, message: impl Into<String>) -> Self {
        Self {
            inner: Box::new(AssetErrorData {
                kind,
                message: message.into(),
                offset: None,
                field: None,
                source: None,
            }),
        }
    }

    #[must_use]
    pub const fn kind(&self) -> AssetErrorKind {
        self.inner.kind
    }

    #[must_use]
    pub fn message(&self) -> &str {
        &self.inner.message
    }

    /// The absolute byte offset in the package where decoding failed, when the failure has one.
    #[must_use]
    pub const fn offset(&self) -> Option<u64> {
        self.inner.offset
    }

    /// The logical field path being read when decoding failed, when the failure has one.
    #[must_use]
    pub fn field(&self) -> Option<&str> {
        self.inner.field.as_deref()
    }
}

impl From<PackageErrorKind> for AssetErrorKind {
    fn from(kind: PackageErrorKind) -> Self {
        match kind {
            PackageErrorKind::MalformedData => Self::MalformedData,
            PackageErrorKind::ResourceLimit => Self::ResourceLimit,
            PackageErrorKind::UnsupportedFormat => Self::UnsupportedFormat,
            PackageErrorKind::UnsupportedVersion => Self::UnsupportedVersion,
            PackageErrorKind::UnsupportedCapability => Self::UnsupportedCapability,
        }
    }
}

impl fmt::Display for AssetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?}: {}", self.inner.kind, self.inner.message)
    }
}

impl std::error::Error for AssetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.inner
            .source
            .as_ref()
            .map(|source| source.as_ref() as &(dyn std::error::Error + 'static))
    }
}

impl From<PackageError> for AssetError {
    fn from(source: PackageError) -> Self {
        Self {
            inner: Box::new(AssetErrorData {
                kind: source.kind().into(),
                message: source.to_string(),
                offset: source.offset(),
                field: Some(source.path().to_owned()),
                source: Some(Box::new(source)),
            }),
        }
    }
}

impl From<PropertyError> for AssetError {
    fn from(source: PropertyError) -> Self {
        let kind = match source.kind() {
            PropertyErrorKind::MalformedData => AssetErrorKind::MalformedData,
            PropertyErrorKind::ResourceLimit => AssetErrorKind::ResourceLimit,
            PropertyErrorKind::UnsupportedVersion => AssetErrorKind::UnsupportedVersion,
            PropertyErrorKind::UnsupportedCapability => AssetErrorKind::UnsupportedCapability,
        };
        Self {
            inner: Box::new(AssetErrorData {
                kind,
                message: source.to_string(),
                offset: source.offset(),
                field: Some(source.path().to_owned()),
                source: Some(Box::new(source)),
            }),
        }
    }
}

impl From<ArchiveError> for AssetError {
    fn from(source: ArchiveError) -> Self {
        let kind = match source.kind() {
            ArchiveErrorKind::OutOfBounds
            | ArchiveErrorKind::InvalidSeek
            | ArchiveErrorKind::InvalidCount
            | ArchiveErrorKind::InvalidBoolean
            | ArchiveErrorKind::MissingNullTerminator
            | ArchiveErrorKind::InvalidString
            | ArchiveErrorKind::InvalidNameReference
            | ArchiveErrorKind::IntegerOverflow => AssetErrorKind::MalformedData,
            ArchiveErrorKind::AllocationLimit => AssetErrorKind::ResourceLimit,
        };
        Self {
            inner: Box::new(AssetErrorData {
                kind,
                message: source.to_string(),
                offset: Some(source.offset()),
                field: Some(source.path().to_owned()),
                source: Some(Box::new(source)),
            }),
        }
    }
}

impl fmt::Debug for AssetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AssetError")
            .field("kind", &self.inner.kind)
            .field("message", &self.inner.message)
            .field("offset", &self.inner.offset)
            .field("field", &self.inner.field)
            .field("source", &self.inner.source)
            .finish()
    }
}

pub trait AssetDecoder {
    fn supports(&self, class_path: &ObjectPath) -> bool;

    fn decode(
        &self,
        export: &Export,
        context: &AssetDecodeContext<'_>,
    ) -> Result<DecodedAsset, AssetError>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DataTableDecoder;

impl AssetDecoder for DataTableDecoder {
    fn supports(&self, class_path: &ObjectPath) -> bool {
        Self::supports_class(class_path.as_str())
    }

    fn decode(
        &self,
        export: &Export,
        context: &AssetDecodeContext<'_>,
    ) -> Result<DecodedAsset, AssetError> {
        let Some(class_path) = export.class_path.as_ref() else {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("export {} has no resolved class", export.object_path),
            ));
        };
        let kind = if class_path.as_str() == COMPOSITE_DATATABLE_CLASS
            || context
                .schemas
                .class_is_a(class_path, COMPOSITE_DATATABLE_CLASS)
        {
            DataTableKind::Composite
        } else if class_path.as_str() == DATATABLE_CLASS
            || context.schemas.class_is_a(class_path, DATATABLE_CLASS)
        {
            DataTableKind::Plain
        } else {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("unsupported asset class {class_path}"),
            ));
        };
        validate_source_serialization(context.schemas, class_path, SourcePlanKind::DataTable)?;

        let (properties, mut reader) = decode_uobject_properties(export, context)?;
        let row_struct = row_struct_path(context.package, &properties);
        let parent_tables = parent_tables_paths(context.package, &properties);

        let object_guid = consume_inline_object_guid_footer(&mut reader, &export.object_path)?;

        let rows = decode_data_table_rows(&mut reader, context, &export.object_path, None)?;

        if reader.remaining() != 0 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!(
                    "DataTable export {} left {} trailing bytes",
                    export.object_path,
                    reader.remaining()
                ),
            ));
        }

        Ok(DecodedAsset::DataTable(DecodedDataTable {
            kind,
            object_path: export.object_path.clone(),
            object_guid,
            row_struct,
            parent_tables,
            properties,
            rows,
        }))
    }
}

impl DataTableDecoder {
    fn supports_class(class_path: &str) -> bool {
        matches!(class_path, DATATABLE_CLASS | COMPOSITE_DATATABLE_CLASS)
    }
}

fn decode_data_table_rows(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    object_path: &ObjectPath,
    names: Option<&[bool]>,
) -> Result<Vec<DataTableRow>, AssetError> {
    let scope = DecodeScope::root_with_names(context.property_filter, names);
    let row_count_offset = reader.tell();
    let row_count = reader.read_i32(&format_args!("{object_path}.Rows.Count"))?;
    if row_count < 0 {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("negative DataTable row count {row_count} at byte {row_count_offset}"),
        ));
    }
    let capacity = reader.checked_vec_capacity::<DataTableRow>(
        crate::convert::usize_from_checked(row_count),
        8,
        &format_args!("{object_path}.Rows.Count"),
    )?;
    let mut rows = Vec::with_capacity(capacity);
    // Default omissions and payload lengths can vary across otherwise similar rows.
    // Bound optional learning; every miss retains the ordinary parser.
    let mut replays: Vec<TaggedStreamReplay<'_>> = Vec::new();
    let mut misses = 0u8;
    let mut learning = true;
    let mut skipped = Vec::new();
    for index in 0..row_count {
        let name = reader.read_name_ref(&format_args!("{object_path}.Rows[{index}].Name"))?;
        let decode = |record: &mut crate::property::PropertyRecord, plan| {
            crate::codec::decode_replayed_property_record(
                context.source,
                record,
                context.package,
                scope,
                plan,
            )
        };
        let matched = crate::property::read_with_any(
            &mut replays,
            reader,
            &format_args!("{object_path}.Rows[{index}].Value"),
            scope.omits_unrequested(),
            decode,
        );
        let (mut row_properties, decoded) = if let Some((slot, stream)) = matched {
            replays[..=slot].rotate_right(1);
            misses = 0;
            (stream?, true)
        } else {
            let start = reader.tell();
            skipped.clear();
            let stream = crate::codec::read_tagged_stream_for_scope(
                reader,
                context.package,
                scope,
                &format_args!("{object_path}.Rows[{index}].Value"),
                learning.then_some(&mut skipped),
            )?;
            if learning {
                misses += 1;
                if misses >= 8 {
                    learning = false;
                    replays.clear();
                } else if let Some(replay) = TaggedStreamReplay::with_skipped(
                    context.source,
                    start,
                    &context.package.summary.versions,
                    &stream,
                    &skipped,
                )
                .map(|replay| replay.with_decode_plans(context.package, context.property_filter))
                {
                    if replays.len() == 4 {
                        replays.pop();
                    }
                    replays.insert(0, replay);
                }
            }
            (stream, false)
        };
        if !decoded {
            decode_property_stream_values_at_depth(
                context.source,
                &mut row_properties,
                context.package,
                scope,
            )?;
        }
        rows.push(DataTableRow {
            name,
            properties: row_properties,
        });
    }
    Ok(rows)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CurveTableDecoder;

impl AssetDecoder for CurveTableDecoder {
    fn supports(&self, class_path: &ObjectPath) -> bool {
        class_path.as_str() == CURVETABLE_CLASS
    }

    fn decode(
        &self,
        export: &Export,
        context: &AssetDecodeContext<'_>,
    ) -> Result<DecodedAsset, AssetError> {
        let Some(class_path) = export.class_path.as_ref() else {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("export {} has no resolved class", export.object_path),
            ));
        };
        if class_path.as_str() != CURVETABLE_CLASS {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("unsupported asset class {class_path}"),
            ));
        }
        validate_source_serialization(context.schemas, class_path, SourcePlanKind::CurveTable)?;

        let (properties, mut reader) = decode_uobject_properties(export, context)?;
        let footer_offset = reader.tell();
        let footer = reader.read_i32(&format_args!("{}.ExportFooter", export.object_path))?;
        if footer != 0 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!(
                    "expected zero CurveTable UObject footer at byte {footer_offset}, got {footer}"
                ),
            ));
        }

        let curve_table = decode_curve_table_data(&mut reader, context, &export.object_path)?;

        if reader.remaining() != 0 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!(
                    "CurveTable export {} left {} trailing bytes",
                    export.object_path,
                    reader.remaining()
                ),
            ));
        }

        Ok(DecodedAsset::CurveTable(DecodedCurveTable {
            object_path: export.object_path.clone(),
            mode: curve_table.mode,
            properties,
            rows: curve_table.rows,
        }))
    }
}

fn decode_curve_table_data(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    object_path: &ObjectPath,
) -> Result<SourceCurveTableData, AssetError> {
    let row_count_offset = reader.tell();
    let row_count = reader.read_i32(&format_args!("{object_path}.Rows.Count"))?;
    if row_count < 0 {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("negative CurveTable row count {row_count} at byte {row_count_offset}"),
        ));
    }

    let raw_mode = reader.read_u8(&format_args!("{object_path}.Mode"))?;
    let mode = match raw_mode {
        0 => CurveTableMode::Empty,
        1 => CurveTableMode::SimpleCurves,
        2 => CurveTableMode::RichCurves,
        value => {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!("unsupported CurveTable mode {value}"),
            ));
        }
    };
    let capacity = reader.checked_vec_capacity::<CurveTableRow>(
        crate::convert::usize_from_checked(row_count),
        16,
        &format_args!("{object_path}.Rows.Count"),
    )?;
    let mut rows = Vec::with_capacity(capacity);
    for index in 0..row_count {
        let row_path = format!("{object_path}.Rows[{index}]");
        let name = reader.read_name_ref(&format_args!("{row_path}.Name"))?;
        let stream = read_tagged_property_stream(
            reader,
            &context.package.summary.versions,
            &context.package.names,
            &format_args!("{row_path}.Curve"),
        )?;
        let keys = match mode {
            CurveTableMode::Empty => Vec::new(),
            CurveTableMode::SimpleCurves => {
                decode_simple_curve_keys(context.source, context.package, &stream, &row_path)?
            }
            CurveTableMode::RichCurves => {
                decode_rich_curve_keys(context.source, context.package, &stream, &row_path)?
            }
        };
        rows.push(CurveTableRow { name, keys });
    }
    Ok(SourceCurveTableData { mode, rows })
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DataAssetDecoder;

impl AssetDecoder for DataAssetDecoder {
    fn supports(&self, class_path: &ObjectPath) -> bool {
        is_data_asset_class(class_path.as_str())
    }

    fn decode(
        &self,
        export: &Export,
        context: &AssetDecodeContext<'_>,
    ) -> Result<DecodedAsset, AssetError> {
        let Some(class_path) = export.class_path.as_ref() else {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("export {} has no resolved class", export.object_path),
            ));
        };
        if !is_data_asset_class(class_path.as_str())
            && !context.schemas.class_is_a(class_path, DATA_ASSET_CLASS)
        {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("unsupported asset class {class_path}"),
            ));
        }
        validate_source_serialization(context.schemas, class_path, SourcePlanKind::DataAsset)?;

        let (properties, class_path, object_guid) =
            decode_uobject_asset_properties(export, context)?;

        Ok(DecodedAsset::DataAsset(DecodedDataAsset {
            object_path: export.object_path.clone(),
            class_path,
            object_guid,
            properties,
        }))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct StringTableDecoder;

impl AssetDecoder for StringTableDecoder {
    fn supports(&self, class_path: &ObjectPath) -> bool {
        class_path.as_str() == STRINGTABLE_CLASS
    }

    fn decode(
        &self,
        export: &Export,
        context: &AssetDecodeContext<'_>,
    ) -> Result<DecodedAsset, AssetError> {
        let Some(class_path) = export.class_path.as_ref() else {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("export {} has no resolved class", export.object_path),
            ));
        };
        if class_path.as_str() != STRINGTABLE_CLASS {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("unsupported asset class {class_path}"),
            ));
        }
        validate_source_serialization(context.schemas, class_path, SourcePlanKind::StringTable)?;

        let (_properties, mut reader) = decode_uobject_properties(export, context)?;
        let footer_offset = reader.tell();
        let footer = reader.read_i32(&format_args!("{}.ExportFooter", export.object_path))?;
        if footer != 0 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!(
                    "expected zero StringTable UObject footer at byte {footer_offset}, got {footer}"
                ),
            ));
        }

        let data = decode_string_table_data(&mut reader, context.package, &export.object_path)?;

        if reader.remaining() != 0 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!(
                    "StringTable export {} left {} trailing bytes",
                    export.object_path,
                    reader.remaining()
                ),
            ));
        }

        Ok(DecodedAsset::StringTable(DecodedStringTable {
            object_path: export.object_path.clone(),
            namespace: data.namespace,
            entries: data.entries,
            metadata: data.metadata,
        }))
    }
}

struct SourceStringTableData {
    namespace: String,
    entries: Vec<StringTableEntry>,
    metadata: StringTableMetadata,
}

/// The `{object_path}.MetaData[{index}]` breadcrumb, formatted only when a read fails.
struct MetaDataPath<'a> {
    object_path: &'a ObjectPath,
    index: usize,
}

impl fmt::Display for MetaDataPath<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.MetaData[{}]", self.object_path, self.index)
    }
}

fn decode_string_table_data(
    reader: &mut crate::archive::Reader<'_>,
    package: &Package,
    object_path: &ObjectPath,
) -> Result<SourceStringTableData, AssetError> {
    let namespace = reader.read_fstring(&format_args!("{object_path}.Namespace"))?;
    let entry_count_offset = reader.tell();
    let entry_count = reader.read_i32(&format_args!("{object_path}.Entries.Count"))?;
    if entry_count < 0 {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("negative StringTable entry count {entry_count} at byte {entry_count_offset}"),
        ));
    }
    let capacity = reader.checked_vec_capacity::<StringTableEntry>(
        crate::convert::usize_from_checked(entry_count),
        8,
        &format_args!("{object_path}.Entries.Count"),
    )?;
    let mut entries = Vec::with_capacity(capacity);
    for index in 0..entry_count {
        let key = reader.read_fstring(&format_args!("{object_path}.Entries[{index}].Key"))?;
        let source =
            reader.read_fstring(&format_args!("{object_path}.Entries[{index}].SourceString"))?;
        let dev_notes = if package.summary.has_text_dev_notes() {
            reader.read_fstring(&format_args!("{object_path}.Entries[{index}].DevNotes"))?
        } else {
            String::new()
        };
        entries.push(StringTableEntry {
            key,
            source,
            dev_notes,
        });
    }

    let raw_metadata = reader.read_tarray(
        &format_args!("{object_path}.MetaData"),
        8,
        |reader, index| {
            let path = MetaDataPath { object_path, index };
            let key = reader.read_fstring(&format_args!("{path}.Key"))?;
            let fields =
                reader.read_tarray(&format_args!("{path}.Value"), 12, |reader, index| {
                    let name = reader.read_name_ref(&format_args!("{path}.Value[{index}].Key"))?;
                    let value =
                        reader.read_fstring(&format_args!("{path}.Value[{index}].Value"))?;
                    Ok((name, value))
                })?;
            Ok((key, fields))
        },
    )?;
    let mut metadata = StringTableMetadata::new();
    for (key, fields) in raw_metadata {
        let mut resolved = std::collections::BTreeMap::new();
        for (name, value) in fields {
            resolved.insert(
                native_data::metadata_name(package, name, object_path)?,
                value,
            );
        }
        metadata.insert(key, resolved);
    }
    Ok(SourceStringTableData {
        namespace,
        entries,
        metadata,
    })
}

#[derive(Clone, Copy, Debug, Default)]
pub struct EnumDecoder;

struct SourceEnumData {
    cpp_form: EnumCppForm,
    entries: Vec<EnumEntry>,
}

fn decode_enum_data(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    properties: &PropertyStream,
    object_path: &ObjectPath,
) -> Result<SourceEnumData, AssetError> {
    // `UEnum::Serialize` writes the names as `int32 Num` followed by
    // `Num` × (`FName`, `int64`) pairs, then a `uint8 CppForm`.
    let count_offset = reader.tell();
    let count = reader.read_i32(&format_args!("{object_path}.Names.Count"))?;
    if count < 0 {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("negative Enum name count {count} at byte {count_offset}"),
        ));
    }
    let capacity = reader.checked_vec_capacity::<(NameRef, i64)>(
        crate::convert::usize_from_checked(count),
        16,
        &format_args!("{object_path}.Names.Count"),
    )?;
    let mut raw_entries = Vec::with_capacity(capacity);
    for index in 0..count {
        let name = reader.read_name_ref(&format_args!("{object_path}.Names[{index}].Name"))?;
        let value = reader.read_i64(&format_args!("{object_path}.Names[{index}].Value"))?;
        raw_entries.push((name, value));
    }

    let cpp_form_offset = reader.tell();
    let raw_form = reader.read_u8(&format_args!("{object_path}.CppForm"))?;
    let cpp_form = enum_cpp_form(raw_form, cpp_form_offset)?;
    skip_enum_underlying_type(reader, context, object_path)?;

    let entries = enum_entries(context.package, properties, cpp_form, raw_entries);

    Ok(SourceEnumData { cpp_form, entries })
}

fn enum_cpp_form(raw_form: u8, cpp_form_offset: u64) -> Result<EnumCppForm, AssetError> {
    let cpp_form = match raw_form {
        0 => EnumCppForm::Regular,
        1 => EnumCppForm::Namespaced,
        2 => EnumCppForm::EnumClass,
        value => {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!("unsupported Enum CppForm {value} at byte {cpp_form_offset}"),
            ));
        }
    };
    Ok(cpp_form)
}

/// Validates the `uint8 UnderlyingType` UE 5.8 saves after `CppForm`.
///
/// The shared `UEnum` layout recipe stops at `CppForm`; the saved custom version selects this
/// UE 5.8 suffix (`FFortniteMainBranchObjectVersion::EnumUnderlyingType`).
fn skip_enum_underlying_type(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    object_path: &ObjectPath,
) -> Result<(), AssetError> {
    if !context.package.summary.has_enum_underlying_type() {
        return Ok(());
    }
    let offset = reader.tell();
    let underlying = reader.read_u8(&format_args!("{object_path}.UnderlyingType"))?;
    // `UEnum::EUnderlyingType`: int8 through uint64.
    if underlying > 7 {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("unsupported Enum UnderlyingType {underlying} at byte {offset}"),
        ));
    }
    Ok(())
}

impl AssetDecoder for EnumDecoder {
    fn supports(&self, class_path: &ObjectPath) -> bool {
        class_path.as_str() == USERDEFINEDENUM_CLASS
    }

    fn decode(
        &self,
        export: &Export,
        context: &AssetDecodeContext<'_>,
    ) -> Result<DecodedAsset, AssetError> {
        let Some(class_path) = export.class_path.as_ref() else {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("export {} has no resolved class", export.object_path),
            ));
        };
        if class_path.as_str() != USERDEFINEDENUM_CLASS {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("unsupported asset class {class_path}"),
            ));
        }

        let (properties, mut reader) = decode_uobject_properties(export, context)?;
        let footer_offset = reader.tell();
        let footer = reader.read_i32(&format_args!("{}.ExportFooter", export.object_path))?;
        if footer != 0 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!("expected zero Enum UObject footer at byte {footer_offset}, got {footer}"),
            ));
        }

        let data = decode_enum_data(&mut reader, context, &properties, &export.object_path)?;

        if reader.remaining() != 0 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!(
                    "Enum export {} left {} trailing bytes",
                    export.object_path,
                    reader.remaining()
                ),
            ));
        }

        Ok(DecodedAsset::Enum(DecodedEnum {
            object_path: export.object_path.clone(),
            cpp_form: data.cpp_form,
            properties,
            entries: data.entries,
        }))
    }
}

/// Joins an enum's saved entries with their display names.
///
/// `UUserDefinedEnum::GetDisplayNameTextByIndex` looks an entry up in the `DisplayNameMap`
/// (`TMap<FName, FText>`) by `UEnum::GetNameStringByIndex`, which leaves the enum's own name out:
/// `E_Color::Red` is saved under `Red` (UserDefinedEnum.cpp and Enum.cpp, UE 4.27/5.7/5.8).
/// Entries have distinct names, so each display name is used once.
fn enum_entries(
    package: &Package,
    properties: &PropertyStream,
    cpp_form: EnumCppForm,
    entries: Vec<(NameRef, i64)>,
) -> Vec<EnumEntry> {
    let mut display_names = DisplayNames::of(package, properties);
    let mut ids = std::collections::HashMap::new();
    entries
        .into_iter()
        .map(|(name, value)| {
            let id = *ids.entry(name.index()).or_insert_with(|| {
                let qualified = package.name_base(name)?;
                display_names.id(match cpp_form {
                    EnumCppForm::Regular => qualified,
                    _ => qualified.split_once("::")?.1,
                })
            });
            let display_name = id
                .and_then(|id| display_names.texts.remove(&(id, name.number())))
                .map(str::to_owned);
            EnumEntry {
                name,
                value,
                display_name,
            }
        })
        .collect()
}

/// The display strings of a decoded `UUserDefinedEnum` property stream by entry name. Names compare
/// as `FName` does, without case, and the first of two equal ones counts. Empty when the map is
/// absent or carries unexpected value types.
///
/// Many numbered names can share one long base, so each base is folded and kept once.
#[derive(Default)]
struct DisplayNames<'a> {
    ids: std::collections::HashMap<String, usize>,
    /// By the ID of the base name and the number.
    texts: std::collections::HashMap<(usize, u32), &'a str>,
}

impl<'a> DisplayNames<'a> {
    fn of(package: &Package, properties: &'a PropertyStream) -> Self {
        let mut names = Self::default();
        let mut ids = std::collections::HashMap::new();
        let map = properties
            .records
            .iter()
            .find(|record| package.resolve_name_str(record.name) == Some("DisplayNameMap"));
        if let Some(PropertyValue::Map(entries)) = map.map(|record| &record.value) {
            for entry in entries {
                if let PropertyValue::Name(name) = entry.key
                    && let PropertyValue::Text(text) = &entry.value
                    && let Some(base) = package.name_base(name)
                {
                    let id = *ids.entry(name.index()).or_insert_with(|| {
                        let next = names.ids.len();
                        *names.ids.entry(base.to_ascii_lowercase()).or_insert(next)
                    });
                    names
                        .texts
                        .entry((id, name.number()))
                        .or_insert(text.source.as_str());
                }
            }
        }
        names
    }

    fn id(&self, base: &str) -> Option<usize> {
        self.ids.get(&base.to_ascii_lowercase()).copied()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct StructDecoder;

impl AssetDecoder for StructDecoder {
    fn supports(&self, class_path: &ObjectPath) -> bool {
        class_path.as_str() == USERDEFINEDSTRUCT_CLASS
    }

    fn decode(
        &self,
        export: &Export,
        context: &AssetDecodeContext<'_>,
    ) -> Result<DecodedAsset, AssetError> {
        let Some(class_path) = export.class_path.as_ref() else {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("export {} has no resolved class", export.object_path),
            ));
        };
        if class_path.as_str() != USERDEFINEDSTRUCT_CLASS {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("unsupported asset class {class_path}"),
            ));
        }

        let (properties, mut reader) = decode_uobject_properties(export, context)?;

        let footer_offset = reader.tell();
        let footer = reader.read_i32(&format_args!("{}.ExportFooter", export.object_path))?;
        if footer != 0 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!(
                    "expected zero struct UObject footer at byte {footer_offset}, got {footer}"
                ),
            ));
        }

        let fields = decode_struct_definition(&mut reader, context, &export.object_path)?;
        let struct_flags = decode_struct_flags(&mut reader, &export.object_path)?;
        let default_values =
            decode_struct_default_instance(&mut reader, context, &export.object_path)?;

        if reader.remaining() != 0 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!(
                    "struct export {} left {} trailing bytes",
                    export.object_path,
                    reader.remaining()
                ),
            ));
        }

        Ok(DecodedAsset::Struct(DecodedStruct {
            object_path: export.object_path.clone(),
            struct_flags,
            properties,
            fields,
            default_values,
        }))
    }
}

fn decode_struct_definition(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    object_path: &ObjectPath,
) -> Result<Vec<StructField>, AssetError> {
    let fields = decode_struct_members(reader, context, object_path)?;

    // FStructScriptLoader reads the bytecode and serialized-storage sizes.
    // User-defined structs should not carry script, but preserve the legacy
    // rejection boundary if malformed input claims that they do.
    let bytecode_size = reader.read_i32(&format_args!("{object_path}.ScriptBytecodeSize"))?;
    let storage_size = reader.read_i32(&format_args!("{object_path}.ScriptStorageSize"))?;
    if bytecode_size != 0 || storage_size != 0 {
        return Err(AssetError::new(
            AssetErrorKind::UnsupportedCapability,
            format!(
                "struct {object_path} carries {storage_size} bytes of script bytecode (unsupported)"
            ),
        ));
    }
    Ok(fields)
}

/// `UStruct::Serialize` up to its script: SuperStruct, Children and ChildProperties.
fn decode_struct_members(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    object_path: &ObjectPath,
) -> Result<Vec<StructField>, AssetError> {
    // UStruct::Serialize tail. SuperStruct is an FPackageIndex; user structs
    // have no super, so it is null (0). Children is a TArray<UField*>; user
    // structs carry their members as ChildProperties (FFields), not UFields.
    let _super_struct = reader.read_i32(&format_args!("{object_path}.SuperStruct"))?;
    let child_count = reader.read_count(&format_args!("{object_path}.Children.Count"))?;
    reader.checked_vec_capacity::<PackageIndex>(child_count, 4, object_path.as_str())?;
    for index in 0..child_count {
        reader.read_i32(&format_args!("{object_path}.Children[{index}]"))?;
    }

    let field_count_offset = reader.tell();
    let field_count = reader.read_i32(&format_args!("{object_path}.ChildProperties.Count"))?;
    if field_count < 0 {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("negative struct field count {field_count} at byte {field_count_offset}"),
        ));
    }
    let capacity = reader.checked_vec_capacity::<StructField>(
        crate::convert::usize_from_checked(field_count),
        1,
        &format_args!("{object_path}.ChildProperties.Count"),
    )?;
    let mut fields = Vec::with_capacity(capacity);
    for index in 0..field_count {
        let field_path = format!("{object_path}.ChildProperties[{index}]");
        if let Some(field) = read_field(reader, context, &field_path)? {
            fields.push(field);
        }
    }
    Ok(fields)
}

fn decode_struct_flags(
    reader: &mut crate::archive::Reader<'_>,
    object_path: &ObjectPath,
) -> Result<u32, AssetError> {
    reader
        .read_u32(&format_args!("{object_path}.StructFlags"))
        .map_err(Into::into)
}

fn decode_struct_default_instance(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    object_path: &ObjectPath,
) -> Result<PropertyStream, AssetError> {
    let scope = DecodeScope::root(context.property_filter);
    let mut default_values = crate::codec::read_tagged_stream_for_scope(
        reader,
        context.package,
        scope,
        &format_args!("{object_path}.DefaultInstance"),
        None,
    )?;
    decode_property_stream_values_at_depth(
        context.source,
        &mut default_values,
        context.package,
        scope,
    )?;
    Ok(default_values)
}

/// Reads one `FField`/`FProperty` as written by `UStruct::SerializeProperties`
/// (and `SerializeSingleField` for inner fields): a leading type `FName`, then
/// `FField::Serialize` (name + flags + optional metadata map), then
/// `FProperty::Serialize`, then any type-specific tail. Returns `None` for a
/// `NAME_None` type (a null inner field).
fn read_field(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    path: &str,
) -> Result<Option<StructField>, AssetError> {
    read_field_at_depth(reader, context, path, 0)
}

fn read_field_at_depth(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    path: &str,
    depth: usize,
) -> Result<Option<StructField>, AssetError> {
    if depth >= MAX_FIELD_DEPTH {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("struct field nesting exceeds depth limit {MAX_FIELD_DEPTH} at {path}"),
        ));
    }
    let type_name = reader.read_name_ref(&format_args!("{path}.Type"))?;
    let type_str = context
        .package
        .resolve_name_cow(type_name)
        .unwrap_or_default();
    if type_str == "None" || type_str.is_empty() {
        return Ok(None);
    }

    // FField::Serialize: name, flags, then (uncooked) the metadata map.
    let name = reader.read_name_ref(&format_args!("{path}.Name"))?;
    let _flags = reader.read_u32(&format_args!("{path}.Flags"))?;
    let display_name = read_field_metadata(reader, context, path)?;

    // FProperty::Serialize.
    let _array_dim = reader.read_i32(&format_args!("{path}.ArrayDim"))?;
    let _element_size = reader.read_i32(&format_args!("{path}.ElementSize"))?;
    let _property_flags = reader.read_u64(&format_args!("{path}.PropertyFlags"))?;
    // FProperty::RepIndex is a uint16 (serialized as a default 0 on save).
    let _rep_index = reader.read_u16(&format_args!("{path}.RepIndex"))?;
    let _rep_notify = reader.read_name_ref(&format_args!("{path}.RepNotifyFunc"))?;
    let _bp_rep_condition =
        reader.read_u8(&format_args!("{path}.BlueprintReplicationCondition"))?;

    // Type-specific tail.
    let referenced_path = read_field_type_tail(reader, context, path, &type_str, depth)?;

    Ok(Some(StructField {
        name,
        type_name,
        referenced_path,
        display_name,
    }))
}

/// Reads the per-type tail of an `FProperty`, returning the struct/enum/class
/// path it references when applicable. Recurses for container inner fields.
fn read_field_type_tail(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    path: &str,
    type_str: &str,
    depth: usize,
) -> Result<Option<ObjectPath>, AssetError> {
    let read_ref = |reader: &mut crate::archive::Reader<'_>,
                    field: &str|
     -> Result<Option<ObjectPath>, AssetError> {
        let raw = reader.read_i32(&format_args!("{path}.{field}"))?;
        Ok(context.package.resolve_index(PackageIndex::from_raw(raw)))
    };

    match type_str {
        "BoolProperty" => {
            // FieldSize, ByteOffset, ByteMask, FieldMask, BoolSize, NativeBool: u8 each.
            reader.skip(6, &format_args!("{path}.BoolLayout"))?;
            Ok(None)
        }
        "ByteProperty" => read_ref(reader, "Enum"),
        "EnumProperty" => {
            let enum_ref = read_ref(reader, "Enum")?;
            read_field_at_depth(
                reader,
                context,
                &format!("{path}.UnderlyingProp"),
                depth + 1,
            )?;
            Ok(enum_ref)
        }
        "StructProperty" => read_ref(reader, "Struct"),
        "ObjectProperty" | "WeakObjectProperty" | "LazyObjectProperty" | "SoftObjectProperty" => {
            read_ref(reader, "PropertyClass")
        }
        "ClassProperty" | "SoftClassProperty" => {
            let property_class = read_ref(reader, "PropertyClass")?;
            read_ref(reader, "MetaClass")?;
            Ok(property_class)
        }
        "InterfaceProperty" => read_ref(reader, "InterfaceClass"),
        // FDelegateProperty and FMulticastDelegateProperty::Serialize: the signature UFunction.
        "DelegateProperty"
        | "MulticastDelegateProperty"
        | "MulticastInlineDelegateProperty"
        | "MulticastSparseDelegateProperty" => read_ref(reader, "SignatureFunction"),
        // FFieldPathProperty::Serialize: the FFieldClass, saved as its name.
        "FieldPathProperty" => {
            reader.read_name_ref(&format_args!("{path}.PropertyClass"))?;
            Ok(None)
        }
        "ArrayProperty" => {
            read_field_at_depth(reader, context, &format!("{path}.Inner"), depth + 1)?;
            Ok(None)
        }
        "SetProperty" | "OptionalProperty" => {
            read_field_at_depth(reader, context, &format!("{path}.Element"), depth + 1)?;
            Ok(None)
        }
        "MapProperty" => {
            read_field_at_depth(reader, context, &format!("{path}.Key"), depth + 1)?;
            read_field_at_depth(reader, context, &format!("{path}.Value"), depth + 1)?;
            Ok(None)
        }
        "IntProperty" | "Int8Property" | "Int16Property" | "Int64Property" | "UInt16Property"
        | "UInt32Property" | "UInt64Property" | "FloatProperty" | "DoubleProperty"
        | "StrProperty" | "NameProperty" | "TextProperty" => Ok(None),
        other => Err(AssetError::new(
            AssetErrorKind::UnsupportedCapability,
            format!("struct field property type {other} is not supported yet"),
        )),
    }
}

/// Reads `FField`'s optional metadata map (`bHasMetaData` + `TMap<FName,FString>`)
/// for an uncooked package, returning the `DisplayName` value when present.
fn read_field_metadata(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    path: &str,
) -> Result<Option<String>, AssetError> {
    let has_metadata = reader.read_u32(&format_args!("{path}.HasMetaData"))?;
    if has_metadata == 0 {
        return Ok(None);
    }
    let count = reader.read_i32(&format_args!("{path}.MetaData.Count"))?;
    if count < 0 {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("negative struct field metadata count {count}"),
        ));
    }
    let mut display_name = None;
    for index in 0..count {
        let key = reader.read_name_ref(&format_args!("{path}.MetaData[{index}].Key"))?;
        let value = reader.read_fstring(&format_args!("{path}.MetaData[{index}].Value"))?;
        if context.package.resolve_name_str(key) == Some("DisplayName") {
            display_name = Some(value);
        }
    }
    Ok(display_name)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SkeletonDecoder;

impl AssetDecoder for SkeletonDecoder {
    fn supports(&self, class_path: &ObjectPath) -> bool {
        class_path.as_str() == SKELETON_CLASS
    }

    fn decode(
        &self,
        export: &Export,
        context: &AssetDecodeContext<'_>,
    ) -> Result<DecodedAsset, AssetError> {
        let Some(class_path) = export.class_path.as_ref() else {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("export {} has no resolved class", export.object_path),
            ));
        };
        if class_path.as_str() != SKELETON_CLASS {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("unsupported asset class {class_path}"),
            ));
        }

        let (properties, mut reader) = decode_uobject_properties(export, context)?;
        // `USkeleton::Serialize` runs `Super::Serialize` (properties + object-guid
        // footer) then `Ar << ReferenceSkeleton`.
        let object_guid = consume_inline_object_guid_footer(&mut reader, &export.object_path)?;

        let bones = decode_skeleton_reference_bones(&mut reader, context, &export.object_path)?;
        let reference_pose =
            decode_skeleton_reference_pose(&mut reader, context, &bones, &export.object_path)?;
        let tail = Span::new(reader.tell(), reader.remaining())?;

        Ok(DecodedAsset::Skeleton(DecodedSkeleton {
            object_path: export.object_path.clone(),
            object_guid,
            properties,
            bones,
            reference_pose,
            tail,
        }))
    }
}

fn decode_skeleton_reference_pose(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    bones: &[SkeletonBone],
    path: &ObjectPath,
) -> Result<Option<PropertyValue>, AssetError> {
    // Older revisions retain the pre-existing opaque native boundary.
    if context.package.summary.versions.ue5 != crate::version::VersionContext::LATEST_SUPPORTED_UE5
    {
        return Ok(None);
    }
    let value = crate::codec::native_values::read_compiled_property(
        reader,
        "FReferenceSkeletonPose",
        &path.as_str(),
    )?;
    let PropertyValue::NativeStruct { fields } = &value else {
        unreachable!()
    };
    let PropertyValue::Array(poses) = &fields[0].value else {
        unreachable!()
    };
    let PropertyValue::Map(indices) = &fields[1].value else {
        unreachable!()
    };
    if poses.len() != bones.len() || indices.len() != bones.len() {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("{path}: reference pose, bone and lookup counts disagree"),
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for entry in indices {
        let (PropertyValue::Name(name), PropertyValue::Int(index)) = (&entry.key, &entry.value)
        else {
            unreachable!()
        };
        if *index < 0
            || bones
                .get(*index as usize)
                .is_none_or(|bone| bone.name != *name)
            || !seen.insert(*index)
        {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!("{path}: invalid reference skeleton name-to-index map"),
            ));
        }
    }
    Ok(Some(value))
}

fn decode_skeleton_reference_bones(
    reader: &mut crate::archive::Reader<'_>,
    context: &AssetDecodeContext<'_>,
    object_path: &ObjectPath,
) -> Result<Vec<SkeletonBone>, AssetError> {
    if context.package.summary.versions.uses_legacy_property_tags() {
        return Err(AssetError::new(
            AssetErrorKind::UnsupportedVersion,
            "Skeleton native serialization requires a verified UE 5.7/5.8 package revision",
        ));
    }
    // `FReferenceSkeleton` begins with `TArray<FMeshBoneInfo>` (FName Name,
    // i32 ParentIndex, and an editor-only FString ExportName). The legacy
    // contract intentionally stops before RawRefBonePose and later Skeleton data.
    let editor_data_present = !context
        .package
        .summary
        .versions
        .package_flags
        .contains(crate::version::PackageFlags::FILTER_EDITOR_ONLY);
    let count_offset = reader.tell();
    let count = reader.read_i32(&format_args!("{object_path}.ReferenceSkeleton.Num"))?;
    if count < 0 {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("negative reference-skeleton bone count {count} at byte {count_offset}"),
        ));
    }
    let capacity = reader.checked_vec_capacity::<SkeletonBone>(
        crate::convert::usize_from_checked(count),
        if editor_data_present { 16 } else { 12 },
        &format_args!("{object_path}.ReferenceSkeleton.Num"),
    )?;
    let mut bones = Vec::with_capacity(capacity);
    for index in 0..count {
        let path = format!("{object_path}.ReferenceSkeleton.Bones[{index}]");
        let name = reader.read_name_ref(&format_args!("{path}.Name"))?;
        let parent_index = reader.read_i32(&format_args!("{path}.ParentIndex"))?;
        if editor_data_present {
            reader.read_fstring(&format_args!("{path}.ExportName"))?;
        }
        bones.push(SkeletonBone { name, parent_index });
    }
    Ok(bones)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AnimSequenceDecoder;

impl AssetDecoder for AnimSequenceDecoder {
    fn supports(&self, class_path: &ObjectPath) -> bool {
        class_path.as_str() == ANIM_SEQUENCE_CLASS
    }

    fn decode(
        &self,
        export: &Export,
        context: &AssetDecodeContext<'_>,
    ) -> Result<DecodedAsset, AssetError> {
        let Some(class_path) = export.class_path.as_ref() else {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("export {} has no resolved class", export.object_path),
            ));
        };
        if class_path.as_str() != ANIM_SEQUENCE_CLASS {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("unsupported asset class {class_path}"),
            ));
        }
        validate_anim_sequence_boundary(context.package)?;

        let (properties, mut reader) = decode_uobject_properties(export, context)?;

        // UE 5.7's uncooked trailer is:
        // UObject's optional object-guid footer, UAnimationAsset::SkeletonGuid, FStripDataFlags,
        // the deprecated RawAnimationData array, then bSerializeCompressedData.
        let object_guid = consume_inline_object_guid_footer(&mut reader, &export.object_path)?;
        let skeleton_guid = decode_animation_skeleton_guid(&mut reader, &export.object_path)?;
        let animation_data = decode_anim_sequence_uncooked_data(&mut reader, &export.object_path)?;

        if reader.remaining() != 0 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!(
                    "AnimSequence export {} left {} trailing bytes",
                    export.object_path,
                    reader.remaining()
                ),
            ));
        }
        Ok(DecodedAsset::AnimSequence(DecodedAnimSequence {
            object_path: export.object_path.clone(),
            object_guid,
            properties,
            skeleton_guid,
            global_strip_flags: animation_data.global_strip_flags,
            class_strip_flags: animation_data.class_strip_flags,
            legacy_raw_track_count: animation_data.legacy_raw_track_count,
            serialized_compressed_data: animation_data.serialized_compressed_data,
        }))
    }
}

fn validate_anim_sequence_boundary(package: &Package) -> Result<(), AssetError> {
    let versions = &package.summary.versions;
    if versions.ue4 != crate::version::VersionContext::LATEST_SUPPORTED_UE4
        || versions.ue5 != crate::version::VersionContext::LATEST_SUPPORTED_UE5
    {
        return Err(AssetError::new(
            AssetErrorKind::UnsupportedVersion,
            format!(
                "AnimSequence native serialization is verified only for UE 5.7 package versions (ue4={}, ue5={})",
                versions.ue4, versions.ue5
            ),
        ));
    }
    if versions
        .package_flags
        .contains(crate::version::PackageFlags::COOKED)
        || versions
            .package_flags
            .contains(crate::version::PackageFlags::FILTER_EDITOR_ONLY)
    {
        return Err(AssetError::new(
            AssetErrorKind::UnsupportedCapability,
            "cooked or editor-data-stripped AnimSequence packages are outside the supported boundary",
        ));
    }
    Ok(())
}

fn decode_animation_skeleton_guid(
    reader: &mut crate::archive::Reader<'_>,
    object_path: &ObjectPath,
) -> Result<Guid, AssetError> {
    reader
        .read_guid(&format_args!("{object_path}.SkeletonGuid"))
        .map_err(AssetError::from)
}

struct SourceAnimSequenceData {
    global_strip_flags: u8,
    class_strip_flags: u8,
    legacy_raw_track_count: u32,
    serialized_compressed_data: bool,
}

fn decode_anim_sequence_uncooked_data(
    reader: &mut crate::archive::Reader<'_>,
    object_path: &ObjectPath,
) -> Result<SourceAnimSequenceData, AssetError> {
    let global_strip_flags = reader
        .read_u8(&format_args!("{object_path}.StripFlags.Global"))
        .map_err(AssetError::from)?;
    let class_strip_flags = reader
        .read_u8(&format_args!("{object_path}.StripFlags.Class"))
        .map_err(AssetError::from)?;

    let legacy_raw_track_count = if global_strip_flags & STRIP_EDITOR_ONLY == 0 {
        let count = reader
            .read_i32(&format_args!("{object_path}.RawAnimationData.Num"))
            .map_err(AssetError::from)?;
        if count < 0 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!("negative legacy animation track count {count}"),
            ));
        }
        crate::convert::u32_from_checked(count)
    } else {
        0
    };
    if legacy_raw_track_count != 0 {
        return Err(AssetError::new(
            AssetErrorKind::UnsupportedCapability,
            format!(
                "legacy raw animation tracks are not supported yet (found {legacy_raw_track_count})"
            ),
        ));
    }

    let serialize_compressed_data = reader
        .read_u32(&format_args!("{object_path}.SerializeCompressedData"))
        .map_err(AssetError::from)?;
    let serialized_compressed_data = match serialize_compressed_data {
        0 => false,
        1 => true,
        other => {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!("invalid archive bool for compressed animation data: {other}"),
            ));
        }
    };
    if serialized_compressed_data {
        return Err(AssetError::new(
            AssetErrorKind::UnsupportedCapability,
            "serialized compressed animation data is outside the uncooked editor-package boundary",
        ));
    }

    Ok(SourceAnimSequenceData {
        global_strip_flags,
        class_strip_flags,
        legacy_raw_track_count,
        serialized_compressed_data,
    })
}

/// Consumes a UObject object-guid footer that is followed by more class-specific
/// data (so [`consume_uobject_export_footer`]'s end-of-stream sizing cannot be
/// used). The footer is a `0` `i32` (no guid) or a `1` marker plus an `FGuid`.
fn consume_inline_object_guid_footer(
    reader: &mut crate::archive::Reader<'_>,
    object_path: &ObjectPath,
) -> Result<Option<Guid>, AssetError> {
    let offset = reader.tell();
    let marker = reader
        .read_i32(&format_args!("{object_path}.ExportFooter.HasObjectGuid"))
        .map_err(AssetError::from)?;
    match marker {
        0 => Ok(None),
        1 => Ok(Some(
            reader
                .read_guid(&format_args!("{object_path}.ExportFooter.ObjectGuid"))
                .map_err(AssetError::from)?,
        )),
        other => Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("unexpected object-guid footer marker {other} at byte {offset}"),
        )),
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BlueprintGraphNodeDecoder;

impl AssetDecoder for BlueprintGraphNodeDecoder {
    fn supports(&self, class_path: &ObjectPath) -> bool {
        is_blueprint_graph_node_class(class_path.as_str())
    }

    fn decode(
        &self,
        export: &Export,
        context: &AssetDecodeContext<'_>,
    ) -> Result<DecodedAsset, AssetError> {
        let class_path = export.class_path.as_ref().ok_or_else(|| {
            AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("export {} has no resolved class", export.object_path),
            )
        })?;
        if !self.supports(class_path) {
            return Err(AssetError::new(
                AssetErrorKind::UnsupportedFormat,
                format!("unsupported Blueprint graph node class {class_path}"),
            ));
        }

        decode_saved_blueprint_graph_node(export, context).map(DecodedAsset::BlueprintGraphNode)
    }
}

/// Decodes the shared native `UEdGraphNode` payload for an export that a saved graph references in
/// its `Nodes` array. The graph membership is the capability proof, allowing arbitrary engine,
/// plugin, and project node subclasses without guessing from their class names.
pub fn decode_saved_blueprint_graph_node(
    export: &Export,
    context: &AssetDecodeContext<'_>,
) -> Result<DecodedBlueprintGraphNode, AssetError> {
    let class_path = export.class_path.clone().ok_or_else(|| {
        AssetError::new(
            AssetErrorKind::UnsupportedFormat,
            format!("export {} has no resolved class", export.object_path),
        )
    })?;

    let versions = &context.package.summary.versions;
    if !supports_blueprint_graph_package_version(versions) {
        return Err(AssetError::new(
            AssetErrorKind::UnsupportedVersion,
            format!(
                "Blueprint graph pin decoding supports UE 4.27 and the source-verified UE 5.6–5.8 saved package revisions (UE4 {}, UE5 {:?}); {} uses UE4 {}, UE5 {}",
                crate::version::VersionContext::LATEST_SUPPORTED_UE4,
                BLUEPRINT_PACKAGE_VERSIONS,
                export.object_path,
                versions.ue4,
                versions.ue5
            ),
        ));
    }
    if !matches!(versions.ue5, 0 | 1012 | 1013 | 1017 | 1018)
        && (!matches!(
            graph_custom_version(
                context.package,
                [0xCFFC743F, 0x43B04480, 0x939114DF, 0x171D2073]
            ),
            Some(31..)
        ) || !matches!(
            graph_custom_version(
                context.package,
                [0x9C54D522, 0xA8264FBE, 0x94210746, 0x61B482D0]
            ),
            Some(32..)
        ))
    {
        return Err(AssetError::new(
            AssetErrorKind::UnsupportedVersion,
            "graph pins require the modern Framework and Release custom versions",
        ));
    }
    if context
        .package
        .summary
        .versions
        .package_flags
        .contains(crate::version::PackageFlags::FILTER_EDITOR_ONLY)
    {
        return Err(AssetError::new(
            AssetErrorKind::UnsupportedCapability,
            format!(
                "Blueprint graph pins are editor-only and were filtered from {}",
                export.object_path
            ),
        ));
    }

    let (properties, mut reader) = decode_uobject_properties(export, context)?;
    let object_guid = consume_inline_object_guid_footer(&mut reader, &export.object_path)?;
    let text_only = context
        .property_filter
        .is_some_and(PropertyDecodeFilter::omit_non_text_pin_fields);
    let pins = read_ed_graph_pin_array(
        &mut reader,
        &export.object_path,
        SavedText {
            has_dev_notes: context.package.summary.has_text_dev_notes(),
            package: Some(context.package),
        },
        text_only,
    )?;
    let mut suffix = reader.clone();
    let user_defined_pins = match read_editable_user_pin_array(
        &mut suffix,
        &class_path,
        &export.object_path,
        graph_omits_precision_flag(context.package),
        text_only,
    ) {
        Ok(pins) => {
            reader = suffix;
            pins
        }
        Err(_) => Vec::new(),
    };
    consume_dynamic_cast_suffix(&mut reader, &class_path, context.package);
    // A rejected subclass suffix must not discard FText already read from the base pins.
    // Its bytes remain in tail, keeping an explicit conservative coverage gap.
    let tail = Span::new(reader.tell(), reader.remaining()).map_err(AssetError::from)?;

    Ok(DecodedBlueprintGraphNode {
        object_path: export.object_path.clone(),
        class_path,
        object_guid,
        properties,
        pins,
        user_defined_pins,
        tail,
    })
}

fn graph_custom_version(package: &Package, words: [u32; 4]) -> Option<i32> {
    package
        .summary
        .custom_versions
        .iter()
        .find(|v| [v.key.a, v.key.b, v.key.c, v.key.d] == words)
        .map(|v| v.version)
}

fn graph_omits_precision_flag(package: &Package) -> bool {
    package.summary.versions.ue5 == 0
        || graph_custom_version(package, [0xD89B5E42, 0x24BD4D46, 0x8412ACA8, 0xDF641779]).map_or(
            !matches!(package.summary.versions.ue5, 1012 | 1013 | 1017 | 1018),
            |version| version < 36,
        )
}

/// UE 5.6–5.8 K2Node_DynamicCast.cpp ::Serialize writes EPureState (uint8)
/// from FortniteMain DynamicCastNodesUsePureStateEnum=85. Earlier saves use tagged
/// bIsPureCast_DEPRECATED. Probe without discarding base pins or unknown suffix bytes.
fn consume_dynamic_cast_suffix(
    reader: &mut crate::archive::Reader<'_>,
    class_path: &ObjectPath,
    package: &Package,
) {
    if package.summary.versions.ue5 == 0
        || class_path.as_str() != "/Script/BlueprintGraph.K2Node_DynamicCast"
        || !package.summary.custom_versions.iter().any(|version| {
            [version.key.a, version.key.b, version.key.c, version.key.d]
                == [0x601D1886, 0xAC644F84, 0xAA16D3DE, 0x0DEAC7D6]
                && version.version >= 85
        })
    {
        return;
    }
    let mut probe = reader.clone();
    if matches!(probe.read_u8("DynamicCast.PureState"), Ok(0..=2)) {
        *reader = probe;
    }
}

fn read_editable_user_pin_array(
    reader: &mut crate::archive::Reader<'_>,
    class_path: &ObjectPath,
    object_path: &ObjectPath,
    omit_precision: bool,
    text_only: bool,
) -> Result<Vec<EdGraphUserPin>, AssetError> {
    let class_name = class_path.as_str().strip_prefix("/Script/BlueprintGraph.");
    if !matches!(
        class_name,
        Some(
            "K2Node_Event"
                | "K2Node_CustomEvent"
                | "K2Node_ComponentBoundEvent"
                | "K2Node_ActorBoundEvent"
                | "K2Node_InputActionEvent"
                | "K2Node_InputAxisEvent"
                | "K2Node_InputAxisKeyEvent"
                | "K2Node_InputKeyEvent"
                | "K2Node_InputTouchEvent"
                | "K2Node_FunctionEntry"
                | "K2Node_FunctionResult"
                | "K2Node_FunctionTerminator"
                | "K2Node_Tunnel"
                | "K2Node_MacroInstance"
                | "K2Node_Composite"
        )
    ) {
        return Ok(Vec::new());
    }

    // UE 4.27 / 5.7 BlueprintGraph/Private/K2Node_EditablePinBase.cpp,
    // UK2Node_EditablePinBase::Serialize and operator<<(FUserPinInfo&).
    // DesiredPinDirection is TEnumAsByte serialized as uint8 in these versions.
    let count = reader.read_count(&format_args!("{object_path}.UserDefinedPins.Count"))?;
    let capacity = reader.checked_vec_capacity::<EdGraphUserPin>(
        count,
        8,
        &format_args!("{object_path}.UserDefinedPins"),
    )?;
    let mut pins = Vec::with_capacity(capacity);
    for index in 0..count {
        let path = ElementPath {
            owner: object_path,
            field: "UserDefinedPins",
            index,
        };
        let name = reader.read_name_ref(&format_args!("{path}.PinName"))?;
        let pin_type =
            read_ed_graph_pin_type(reader, &format_args!("{path}.PinType"), omit_precision)?;
        let direction = reader.read_u8(&format_args!("{path}.DesiredPinDirection"))?;
        // EEdGraphPinDirection also defines EGPD_MAX (2); FUserPinInfo initializes
        // its desired direction to that sentinel and repairs it on load.
        if direction > 2 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!("{path}: invalid pin direction {direction}"),
            ));
        }
        let default_value = if text_only {
            reader.skip_fstring(&format_args!("{path}.PinDefaultValue"))?;
            String::new()
        } else {
            reader.read_fstring(&format_args!("{path}.PinDefaultValue"))?
        };
        pins.push(EdGraphUserPin {
            name,
            pin_type,
            direction,
            default_value,
        });
    }
    Ok(pins)
}

/// `{owner}.{field}[{index}]`, formatted only when a diagnostic needs it.
struct ElementPath<'a> {
    owner: &'a ObjectPath,
    field: &'static str,
    index: usize,
}

impl fmt::Display for ElementPath<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}[{}]", self.owner, self.field, self.index)
    }
}

fn read_ed_graph_pin_array(
    reader: &mut crate::archive::Reader<'_>,
    object_path: &ObjectPath,
    text: SavedText<'_>,
    text_only: bool,
) -> Result<Vec<Option<EdGraphPin>>, AssetError> {
    let count = reader.read_count(&format_args!("{object_path}.Pins.Count"))?;
    let capacity = reader.checked_vec_capacity::<Option<EdGraphPin>>(
        count,
        4,
        &format_args!("{object_path}.Pins.Count"),
    )?;
    let mut pins = Vec::with_capacity(capacity);
    let layout = PinLayout::of(text.package);
    for index in 0..count {
        let path = ElementPath {
            owner: object_path,
            field: "Pins",
            index,
        };
        pins.push(read_ed_graph_pin(reader, &path, text, layout, text_only)?);
    }
    Ok(pins)
}

/// The version-gated fields of every pin in one package, decided once per pin array.
#[derive(Clone, Copy)]
struct PinLayout {
    omit_precision: bool,
    has_source_index: bool,
}

impl PinLayout {
    fn of(package: Option<&Package>) -> Self {
        // UE 5.6–5.8 EdGraphPin.cpp gates SourceIndex at UE5Main=50 and the
        // precision flag at UE5Release=36 independently of the saved package revision.
        Self {
            omit_precision: package.is_some_and(graph_omits_precision_flag),
            has_source_index: package.is_none_or(|package| {
                package.summary.versions.ue5 != 0
                    && graph_custom_version(
                        package,
                        [0x697DD581, 0xE64F41AB, 0xAA4A51EC, 0xBEB7B628],
                    )
                    .map_or(
                        matches!(package.summary.versions.ue5, 1012 | 1013 | 1017 | 1018),
                        |version| version >= 50,
                    )
            }),
        }
    }
}

fn read_ed_graph_pin(
    reader: &mut crate::archive::Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
    text: SavedText<'_>,
    layout: PinLayout,
    text_only: bool,
) -> Result<Option<EdGraphPin>, AssetError> {
    // With `text_only`, discarded strings and reference arrays are validated and stepped over
    // with the same errors, so the cursor, failures and `FText` values are unchanged.
    let string = |reader: &mut crate::archive::Reader<'_>, field: &str| {
        if text_only {
            skip_blueprint_pin_string(reader, &format_args!("{path}.{field}"))
                .map(|()| String::new())
        } else {
            read_blueprint_pin_string(reader, &format_args!("{path}.{field}"))
        }
    };
    let references = |reader: &mut crate::archive::Reader<'_>, field: &str| {
        if text_only {
            skip_ed_graph_pin_references(reader, &format_args!("{path}.{field}"))
                .map(|()| Vec::new())
        } else {
            read_ed_graph_pin_references(reader, &format_args!("{path}.{field}"))
        }
    };
    let Some(reference) = read_ed_graph_pin_reference(reader, &format_args!("{path}.Reference"))?
    else {
        return Ok(None);
    };

    let owning_node = read_package_index(reader, &format_args!("{path}.OwningNode"))?;
    let id = reader.read_guid(&format_args!("{path}.PinId"))?;
    if reference.owning_node != owning_node || reference.pin_id != id {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("{path} owner reference and serialized pin identity disagree"),
        ));
    }

    let name = reader.read_name_ref(&format_args!("{path}.PinName"))?;
    let friendly_name = read_saved_text(reader, &format_args!("{path}.PinFriendlyName"), text)?;
    let PinLayout {
        omit_precision,
        has_source_index,
    } = layout;
    let source_index = if !has_source_index {
        -1
    } else {
        reader.read_i32(&format_args!("{path}.SourceIndex"))?
    };
    let tooltip = string(reader, "PinToolTip")?;
    let direction = match reader.read_u8(&format_args!("{path}.Direction"))? {
        0 => EdGraphPinDirection::Input,
        1 => EdGraphPinDirection::Output,
        value => {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!("{path}.Direction has invalid UE 5.7 value {value}"),
            ));
        }
    };
    let pin_type = read_ed_graph_pin_type(reader, &format_args!("{path}.PinType"), omit_precision)?;
    let default_value = string(reader, "DefaultValue")?;
    let autogenerated_default_value = string(reader, "AutogeneratedDefaultValue")?;
    let default_object = read_package_index(reader, &format_args!("{path}.DefaultObject"))?;
    let default_text_value =
        read_saved_text(reader, &format_args!("{path}.DefaultTextValue"), text)?;
    let linked_to = references(reader, "LinkedTo")?;
    let sub_pins = references(reader, "SubPins")?;
    let parent_pin = read_ed_graph_pin_reference(reader, &format_args!("{path}.ParentPin"))?;
    let reference_pass_through_connection = read_ed_graph_pin_reference(
        reader,
        &format_args!("{path}.ReferencePassThroughConnection"),
    )?;
    let persistent_guid = reader.read_guid(&format_args!("{path}.PersistentGuid"))?;
    let flags = reader.read_u32(&format_args!("{path}.Flags"))?;

    Ok(Some(EdGraphPin {
        owning_node,
        id,
        name,
        friendly_name,
        source_index,
        tooltip,
        direction,
        pin_type,
        default_value,
        autogenerated_default_value,
        default_object,
        default_text_value,
        linked_to,
        sub_pins,
        parent_pin,
        reference_pass_through_connection,
        persistent_guid,
        flags,
    }))
}

fn read_blueprint_pin_string(
    reader: &mut crate::archive::Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<String, AssetError> {
    // Current editor packages may prefix a native pin FString with an i32 -1 encoding marker.
    // A direct FString also occurs, including negative UTF-16 lengths. The otherwise-empty direct
    // UTF-16 length -1 is not emitted for a useful string, so it is unambiguous as the envelope.
    skip_blueprint_pin_string_marker(reader, path)?;
    Ok(reader.read_fstring(path)?)
}

/// Validates and steps over a pin string exactly as [`read_blueprint_pin_string`] reads it.
fn skip_blueprint_pin_string(
    reader: &mut crate::archive::Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<(), AssetError> {
    skip_blueprint_pin_string_marker(reader, path)?;
    Ok(reader.skip_fstring(path)?)
}

fn skip_blueprint_pin_string_marker(
    reader: &mut crate::archive::Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<(), AssetError> {
    let mut probe = reader.clone();
    if probe.read_i32(&format_args!("{path}.Encoding"))? == -1 {
        *reader = probe;
    }
    Ok(())
}

fn read_ed_graph_pin_type(
    reader: &mut crate::archive::Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
    omit_precision: bool,
) -> Result<EdGraphPinType, AssetError> {
    let category = reader.read_name_ref(&format_args!("{path}.PinCategory"))?;
    let subcategory = reader.read_name_ref(&format_args!("{path}.PinSubCategory"))?;
    let subcategory_object =
        read_package_index(reader, &format_args!("{path}.PinSubCategoryObject"))?;
    let container_type = match reader.read_u8(&format_args!("{path}.ContainerType"))? {
        0 => EdGraphPinContainerType::None,
        1 => EdGraphPinContainerType::Array,
        2 => EdGraphPinContainerType::Set,
        3 => EdGraphPinContainerType::Map,
        value => {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!("{path}.ContainerType has invalid UE 5.7 value {value}"),
            ));
        }
    };
    let value_type = if container_type == EdGraphPinContainerType::Map {
        Some(read_ed_graph_terminal_type(
            reader,
            &format_args!("{path}.PinValueType"),
        )?)
    } else {
        None
    };
    let is_reference = read_archive_bool(reader, &format_args!("{path}.IsReference"))?;
    let is_weak_pointer = read_archive_bool(reader, &format_args!("{path}.IsWeakPointer"))?;
    let member_reference = EdGraphMemberReference {
        parent: read_package_index(
            reader,
            &format_args!("{path}.PinSubCategoryMemberReference.MemberParent"),
        )?,
        name: reader.read_name_ref(&format_args!(
            "{path}.PinSubCategoryMemberReference.MemberName"
        ))?,
        guid: reader.read_guid(&format_args!(
            "{path}.PinSubCategoryMemberReference.MemberGuid"
        ))?,
    };
    let is_const = read_archive_bool(reader, &format_args!("{path}.IsConst"))?;
    let is_uobject_wrapper = read_archive_bool(reader, &format_args!("{path}.IsUObjectWrapper"))?;
    let serialize_as_single_precision_float = !omit_precision
        && read_archive_bool(
            reader,
            &format_args!("{path}.SerializeAsSinglePrecisionFloat"),
        )?;

    Ok(EdGraphPinType {
        category,
        subcategory,
        subcategory_object,
        container_type,
        value_type,
        is_reference,
        is_weak_pointer,
        member_reference,
        is_const,
        is_uobject_wrapper,
        serialize_as_single_precision_float,
    })
}

fn read_ed_graph_terminal_type(
    reader: &mut crate::archive::Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<EdGraphTerminalType, AssetError> {
    Ok(EdGraphTerminalType {
        category: reader.read_name_ref(&format_args!("{path}.TerminalCategory"))?,
        subcategory: reader.read_name_ref(&format_args!("{path}.TerminalSubCategory"))?,
        subcategory_object: read_package_index(
            reader,
            &format_args!("{path}.TerminalSubCategoryObject"),
        )?,
        is_const: read_archive_bool(reader, &format_args!("{path}.IsConst"))?,
        is_weak_pointer: read_archive_bool(reader, &format_args!("{path}.IsWeakPointer"))?,
        is_uobject_wrapper: read_archive_bool(reader, &format_args!("{path}.IsUObjectWrapper"))?,
    })
}

fn read_ed_graph_pin_references(
    reader: &mut crate::archive::Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<Vec<Option<EdGraphPinReference>>, AssetError> {
    let count = reader.read_count(&format_args!("{path}.Count"))?;
    let capacity = reader.checked_vec_capacity::<Option<EdGraphPinReference>>(
        count,
        4,
        &format_args!("{path}.Count"),
    )?;
    let mut references = Vec::with_capacity(capacity);
    for index in 0..count {
        references.push(read_ed_graph_pin_reference(
            reader,
            &format_args!("{path}[{index}]"),
        )?);
    }
    Ok(references)
}

/// Validates and steps over a pin-reference array exactly as [`read_ed_graph_pin_references`]
/// reads it, with the same count, budget and element errors, without collecting it.
fn skip_ed_graph_pin_references(
    reader: &mut crate::archive::Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<(), AssetError> {
    let count = reader.read_count(&format_args!("{path}.Count"))?;
    reader.checked_vec_capacity::<Option<EdGraphPinReference>>(
        count,
        4,
        &format_args!("{path}.Count"),
    )?;
    for index in 0..count {
        read_ed_graph_pin_reference(reader, &format_args!("{path}[{index}]"))?;
    }
    Ok(())
}

fn read_ed_graph_pin_reference(
    reader: &mut crate::archive::Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<Option<EdGraphPinReference>, AssetError> {
    if read_archive_bool(reader, &format_args!("{path}.IsNull"))? {
        return Ok(None);
    }
    Ok(Some(EdGraphPinReference {
        owning_node: read_package_index(reader, &format_args!("{path}.OwningNode"))?,
        pin_id: reader.read_guid(&format_args!("{path}.PinId"))?,
    }))
}

fn read_package_index(
    reader: &mut crate::archive::Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<PackageIndex, AssetError> {
    Ok(PackageIndex::from_raw(reader.read_i32(path)?))
}

fn read_archive_bool(
    reader: &mut crate::archive::Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<bool, AssetError> {
    let offset = reader.tell();
    match reader.read_u32(path)? {
        0 => Ok(false),
        1 => Ok(true),
        value => Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("invalid archive bool {value} at byte {offset} while reading {path}"),
        )),
    }
}

/// How saved `FText` is read where it is not a tagged property: whether the package writes
/// translator notes, and its name table, which a String Table reference's table ID points into.
#[derive(Clone, Copy)]
struct SavedText<'a> {
    has_dev_notes: bool,
    package: Option<&'a Package>,
}

fn read_saved_text(
    reader: &mut crate::archive::Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
    text: SavedText<'_>,
) -> Result<TextValue, AssetError> {
    read_saved_text_at_depth(reader, &path, 0, text)
}

pub(crate) const MAX_TEXT_HISTORY_DEPTH: usize = 16;

fn read_saved_text_at_depth(
    reader: &mut crate::archive::Reader<'_>,
    path: &dyn fmt::Display,
    depth: usize,
    text: SavedText<'_>,
) -> Result<TextValue, AssetError> {
    if depth >= MAX_TEXT_HISTORY_DEPTH {
        return Err(AssetError::new(
            AssetErrorKind::ResourceLimit,
            format!("{path} exceeds FText history depth limit {MAX_TEXT_HISTORY_DEPTH}"),
        ));
    }

    let start = reader.tell();
    let _flags = reader.read_i32(&format_args!("{path}.Flags"))?;
    match reader.read_i8(&format_args!("{path}.HistoryType"))? {
        -1 => {
            let culture_invariant =
                read_archive_bool(reader, &format_args!("{path}.CultureInvariant"))?;
            let source = if culture_invariant {
                reader.read_fstring(&format_args!("{path}.CultureInvariantString"))?
            } else {
                String::new()
            };
            Ok(TextValue {
                source,
                history: TextHistory::None,
            })
        }
        0 => {
            let namespace = reader.read_fstring(&format_args!("{path}.Namespace"))?;
            let key = reader.read_fstring(&format_args!("{path}.Key"))?;
            let source = reader.read_fstring(&format_args!("{path}.SourceString"))?;
            let dev_notes = if text.has_dev_notes {
                reader.read_fstring(&format_args!("{path}.DevNotes"))?
            } else {
                String::new()
            };
            Ok(TextValue {
                source,
                history: TextHistory::Base {
                    namespace,
                    key,
                    dev_notes,
                },
            })
        }
        1 => {
            let format = Box::new(read_saved_text_at_depth(
                reader,
                &format_args!("{path}.FormatText"),
                depth + 1,
                text,
            )?);
            let arguments_path = format!("{path}.Arguments");
            let mut count = reader.read_count(&format_args!("{arguments_path}.Count"))?;
            if count == 0 {
                // Some saved editor text uses the same delta-map framing as a tagged map: an
                // empty keys-to-remove array followed by the actual named-argument count. Older
                // saves write the argument count directly. Probe the optional second count without
                // disturbing a genuinely empty argument map.
                let mut probe = reader.clone();
                if let Ok(entry_count) =
                    probe.read_count(&format_args!("{arguments_path}.Entries.Count"))
                    && entry_count > 0
                {
                    *reader = probe;
                    count = entry_count;
                }
            }
            let capacity = reader.checked_vec_capacity::<NamedTextFormatArgument>(
                count,
                5,
                &format_args!("{arguments_path}.Count"),
            )?;
            let mut arguments = Vec::with_capacity(capacity);
            for index in 0..count {
                let argument_path = format!("{arguments_path}[{index}]");
                let name = reader.read_fstring(&format_args!("{argument_path}.Name"))?;
                let value = read_text_format_argument(
                    reader,
                    &format_args!("{argument_path}.Value"),
                    depth + 1,
                    text,
                )?;
                arguments.push(NamedTextFormatArgument { name, value });
            }
            let limit = crate::codec::rendered_text_limit(
                reader.tell() - start,
                &format,
                arguments.iter().map(|argument| &argument.value),
            );
            let source =
                render_named_text_format(&format.source, &arguments, limit).ok_or_else(|| {
                    AssetError::new(
                        AssetErrorKind::ResourceLimit,
                        format!("{path} renders more than {limit} bytes of text"),
                    )
                })?;
            Ok(TextValue {
                source,
                history: TextHistory::NamedFormat { format, arguments },
            })
        }
        // `ETextHistoryType::StringTableEntry`: an FName table ID and an FString key. The source
        // belongs to the table and is not saved here, as in tagged text properties.
        11 => {
            let table_id_ref = reader.read_name_ref(&format_args!("{path}.TableId"))?;
            let key = reader.read_fstring(&format_args!("{path}.Key"))?;
            let table_id = text
                .package
                .and_then(|package| package.resolve_name(table_id_ref))
                .ok_or_else(|| {
                    AssetError::new(
                        AssetErrorKind::MalformedData,
                        format!("{path} is a String Table reference with an unresolved table ID"),
                    )
                })?;
            Ok(TextValue {
                source: String::new(),
                history: TextHistory::StringTableEntry { table_id, key },
            })
        }
        history_type => Err(AssetError::new(
            AssetErrorKind::UnsupportedCapability,
            format!("{path} uses unsupported FText history {history_type}"),
        )),
    }
}

fn read_text_format_argument(
    reader: &mut crate::archive::Reader<'_>,
    path: &dyn fmt::Display,
    depth: usize,
    text: SavedText<'_>,
) -> Result<TextFormatArgumentValue, AssetError> {
    match reader.read_i8(&format_args!("{path}.Type"))? {
        0 => Ok(TextFormatArgumentValue::Int(
            reader.read_i64(&format_args!("{path}.Int"))?,
        )),
        1 => Ok(TextFormatArgumentValue::UInt(
            reader.read_u64(&format_args!("{path}.UInt"))?,
        )),
        2 => Ok(TextFormatArgumentValue::Float(
            reader.read_f32(&format_args!("{path}.Float"))?,
        )),
        3 => Ok(TextFormatArgumentValue::Double(
            reader.read_f64(&format_args!("{path}.Double"))?,
        )),
        4 => Ok(TextFormatArgumentValue::Text(Box::new(
            read_saved_text_at_depth(reader, &format_args!("{path}.Text"), depth, text)?,
        ))),
        5 => Ok(TextFormatArgumentValue::Gender(
            reader.read_u64(&format_args!("{path}.Gender"))?,
        )),
        argument_type => Err(AssetError::new(
            AssetErrorKind::UnsupportedCapability,
            format!("{path} uses unsupported FText format argument type {argument_type}"),
        )),
    }
}

/// Fills a format's `{Name}` arguments in one pass, as `FTextFormatData::Format_NoLock` does
/// (TextFormatter.cpp, UE 4.27/5.7/5.8): inserted text is never a pattern itself, an unknown name
/// stays as written, and a backtick makes the next `` ` ``, `{`, `}` or `|` plain. Argument
/// modifiers such as `|plural(...)` depend on the locale, so unlike in Unreal they are plain text
/// after their value, in which `{Name}` is filled in too.
///
/// Returns `None` when the text is longer than `limit` bytes.
fn render_named_text_format(
    format: &str,
    arguments: &[NamedTextFormatArgument],
    limit: usize,
) -> Option<String> {
    let mut values = std::collections::HashMap::with_capacity(arguments.len());
    for argument in arguments {
        values
            .entry(argument.name.as_str())
            .or_insert(&argument.value);
    }
    let mut rendered = String::new();
    let mut append = |text: &str| crate::codec::append_rendered_text(&mut rendered, text, limit);
    let mut tail = format;
    let mut closes = true;
    while let Some(start) = tail.find(['`', '{']) {
        append(&tail[..start])?;
        let (pattern, rest) = tail[start..].split_at(1);
        tail = rest;
        if pattern == "`" {
            if rest.starts_with(['`', '{', '}', '|']) {
                append(&rest[..1])?;
                tail = &rest[1..];
            } else {
                append(pattern)?;
            }
            continue;
        }
        let argument = if closes { rest.split_once('}') } else { None };
        let Some((name, rest)) = argument else {
            closes = false; // Nor does any later brace, so don't search the rest again.
            append(pattern)?;
            continue;
        };
        if name.is_empty() {
            append("{}")?;
            tail = rest;
            continue;
        }
        match values.get(name) {
            Some(TextFormatArgumentValue::Text(value)) => append(&value.source)?,
            Some(TextFormatArgumentValue::UInt(value) | TextFormatArgumentValue::Gender(value)) => {
                append(&value.to_string())?
            }
            Some(TextFormatArgumentValue::Int(value)) => append(&value.to_string())?,
            Some(TextFormatArgumentValue::Float(value)) => append(&value.to_string())?,
            Some(TextFormatArgumentValue::Double(value)) => append(&value.to_string())?,
            None => {
                append(pattern)?;
                append(name)?;
                append("}")?;
            }
        }
        tail = rest;
    }
    append(tail)?;
    Some(rendered)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct UObjectDecoder;

impl AssetDecoder for UObjectDecoder {
    fn supports(&self, class_path: &ObjectPath) -> bool {
        is_generic_uobject_class(class_path.as_str())
    }

    fn decode(
        &self,
        export: &Export,
        context: &AssetDecodeContext<'_>,
    ) -> Result<DecodedAsset, AssetError> {
        decode_uobject_with_replay(export, context, None)
    }
}

fn decode_uobject_with_replay<'a>(
    export: &Export,
    context: &AssetDecodeContext<'a>,
    session: Option<SessionRefs<'_, 'a>>,
) -> Result<DecodedAsset, AssetError> {
    let Some(class_path) = export.class_path.as_ref() else {
        return Err(AssetError::new(
            AssetErrorKind::UnsupportedFormat,
            format!("export {} has no resolved class", export.object_path),
        ));
    };
    if !is_generic_uobject_class(class_path.as_str()) {
        return Err(AssetError::new(
            AssetErrorKind::UnsupportedFormat,
            format!("unsupported asset class {class_path}"),
        ));
    }

    let (streams, struct_replays, names, facts) = match session {
        Some(session) => (
            Some(session.streams),
            Some(session.struct_replays),
            session.names,
            Some(session.facts.tail),
        ),
        None => (None, None, None, None),
    };
    let (properties, mut reader) =
        decode_uobject_properties_with_replay(export, context, streams, struct_replays, names)?;
    let (object_guid, native_data, tail) =
        native_data::object_tail(export, context, &properties, &mut reader, facts.as_ref())?;

    Ok(DecodedAsset::UObject(DecodedUObject {
        native_data,
        object_path: export.object_path.clone(),
        class_path: class_path.clone(),
        object_guid,
        properties,
        tail,
    }))
}

/// Attempts to decode one export with the first matching asset adapter.
///
/// Returns `Ok(None)` when the export has no class, zero serial payload, a binary-only class
/// ([`is_binary_only_export_class`]), or no adapter applies. Returns an error when a matching
/// adapter rejects malformed payload data.
pub fn decode_export(
    export: &Export,
    context: &AssetDecodeContext<'_>,
) -> Result<Option<DecodedAsset>, AssetError> {
    decode_export_with_replay(export, context, None)
}

fn decode_export_with_replay<'a>(
    export: &Export,
    context: &AssetDecodeContext<'a>,
    session: Option<(
        &mut StreamReplayCache<'a>,
        &std::cell::RefCell<crate::codec::StructReplayCache<'a>>,
        &mut session::SessionTables,
    )>,
) -> Result<Option<DecodedAsset>, AssetError> {
    if export.serial_size == 0 {
        return Ok(None);
    }
    let Some(class_path) = export.class_path.as_ref() else {
        return Ok(None);
    };
    let mut has_blueprint_export = true;
    let mut session = session.map(|(streams, struct_replays, tables)| {
        let facts = tables.class_facts(export, class_path, context);
        has_blueprint_export = tables.summary.has_blueprint_export;
        SessionRefs {
            streams,
            struct_replays,
            facts,
            names: tables.decoder_read_names.as_deref(),
        }
    });
    if session.as_ref().map_or_else(
        || is_binary_only_export_class(class_path.as_str()),
        |session| session.facts.binary_only,
    ) {
        return Ok(None);
    }

    // Before source models: a function's script follows its UStruct body, which no generated
    // model describes.
    if FunctionDecoder.supports(class_path) {
        return FunctionDecoder.decode(export, context).map(Some);
    }

    // The source model's generic UObject plan preserves the native pin stream as a tail.
    // Decode nodes before that fallback so text extraction can see their FText values.
    // Without any Blueprint export in the package, no export is Blueprint-owned, so only the
    // class name can make a graph node.
    let graph_node = match &session {
        Some(session) => {
            session.facts.graph_node_class
                || (has_blueprint_export && is_blueprint_graph_node_export(context, export))
        }
        None => is_blueprint_graph_node_export(context, export),
    };
    if graph_node {
        return decode_saved_blueprint_graph_node(export, context)
            .map(DecodedAsset::BlueprintGraphNode)
            .map(Some);
    }

    if let Some(decoded) = decode_modeled_export_with_replay(
        export,
        context,
        session.as_mut().map(SessionRefs::reborrow),
    )? {
        return Ok(Some(decoded));
    }

    if DataTableDecoder.supports(class_path) {
        return DataTableDecoder.decode(export, context).map(Some);
    }
    if CurveTableDecoder.supports(class_path) {
        return CurveTableDecoder.decode(export, context).map(Some);
    }
    if StringTableDecoder.supports(class_path) {
        return StringTableDecoder.decode(export, context).map(Some);
    }
    if DataAssetDecoder.supports(class_path) {
        return DataAssetDecoder.decode(export, context).map(Some);
    }
    if EnumDecoder.supports(class_path) {
        return EnumDecoder.decode(export, context).map(Some);
    }
    if StructDecoder.supports(class_path) {
        return StructDecoder.decode(export, context).map(Some);
    }
    if SkeletonDecoder.supports(class_path) {
        return SkeletonDecoder.decode(export, context).map(Some);
    }
    if AnimSequenceDecoder.supports(class_path) {
        return AnimSequenceDecoder.decode(export, context).map(Some);
    }
    if UObjectDecoder.supports(class_path) {
        return decode_uobject_with_replay(export, context, session).map(Some);
    }
    Ok(None)
}

/// Decodes a supported asset only when the supplied source model owns its class hierarchy and
/// serialization plan.
///
/// Returning `Ok(None)` is deliberate: callers can use this as a strict equivalence lane with no
/// handwritten class-name fallback, while [`decode_export`] retains compatibility for projects
/// that have not generated models for their native subclasses.
pub fn decode_modeled_export(
    export: &Export,
    context: &AssetDecodeContext<'_>,
) -> Result<Option<DecodedAsset>, AssetError> {
    decode_modeled_export_with_replay(export, context, None)
}

fn decode_modeled_export_with_replay<'a>(
    export: &Export,
    context: &AssetDecodeContext<'a>,
    session: Option<SessionRefs<'_, 'a>>,
) -> Result<Option<DecodedAsset>, AssetError> {
    if export.serial_size == 0 {
        return Ok(None);
    }
    let Some(class_path) = export.class_path.as_ref() else {
        return Ok(None);
    };
    let (dispatch, streams, struct_replays, names, tail_facts) = match session {
        Some(session) => (
            session.facts.modeled,
            Some(session.streams),
            Some(session.struct_replays),
            session.names,
            Some(session.facts.tail),
        ),
        None => (
            ModeledDispatch::of(context.schemas, class_path),
            None,
            None,
            None,
            None,
        ),
    };
    let Some(plan) = dispatch.plan else {
        return Ok(None);
    };

    if plan == SourcePlanKind::DataTable {
        dispatch.validate(context.schemas, class_path)?;
        let source = execute_source_serialization(export, context, names)?;
        let kind = if dispatch.composite {
            DataTableKind::Composite
        } else {
            DataTableKind::Plain
        };
        let row_struct = row_struct_path(context.package, &source.properties);
        let parent_tables = parent_tables_paths(context.package, &source.properties);
        let rows = source.rows.ok_or_else(|| {
            AssetError::new(
                AssetErrorKind::UnsupportedCapability,
                format!("generated serialization layout for {class_path} did not produce rows"),
            )
        })?;
        return Ok(Some(DecodedAsset::DataTable(DecodedDataTable {
            kind,
            object_path: export.object_path.clone(),
            object_guid: source.object_guid,
            row_struct,
            parent_tables,
            properties: source.properties,
            rows,
        })));
    }
    if plan == SourcePlanKind::CurveTable {
        dispatch.validate(context.schemas, class_path)?;
        let mut source = execute_source_serialization(export, context, names)?;
        let curve_table = source.curve_table.take().ok_or_else(|| {
            AssetError::new(
                AssetErrorKind::UnsupportedCapability,
                format!(
                    "generated serialization layout for {class_path} did not produce CurveTable rows"
                ),
            )
        })?;
        return Ok(Some(DecodedAsset::CurveTable(DecodedCurveTable {
            object_path: export.object_path.clone(),
            mode: curve_table.mode,
            properties: source.properties,
            rows: curve_table.rows,
        })));
    }
    if plan == SourcePlanKind::StringTable {
        dispatch.validate(context.schemas, class_path)?;
        let mut source = execute_source_serialization(export, context, names)?;
        let string_table = source.string_table.take().ok_or_else(|| {
            AssetError::new(
                AssetErrorKind::UnsupportedCapability,
                format!(
                    "generated serialization layout for {class_path} did not produce StringTable data"
                ),
            )
        })?;
        return Ok(Some(DecodedAsset::StringTable(DecodedStringTable {
            object_path: export.object_path.clone(),
            namespace: string_table.namespace,
            entries: string_table.entries,
            metadata: string_table.metadata,
        })));
    }
    if plan == SourcePlanKind::Enum {
        dispatch.validate(context.schemas, class_path)?;
        let mut source = execute_source_serialization(export, context, names)?;
        let enum_data = source.enum_data.take().ok_or_else(|| {
            AssetError::new(
                AssetErrorKind::UnsupportedCapability,
                format!(
                    "generated serialization layout for {class_path} did not produce Enum data"
                ),
            )
        })?;
        return Ok(Some(DecodedAsset::Enum(DecodedEnum {
            object_path: export.object_path.clone(),
            cpp_form: enum_data.cpp_form,
            properties: source.properties,
            entries: enum_data.entries,
        })));
    }
    if plan == SourcePlanKind::Struct {
        dispatch.validate(context.schemas, class_path)?;
        let mut source = execute_source_serialization(export, context, names)?;
        let fields = source.struct_fields.take().ok_or_else(|| {
            AssetError::new(
                AssetErrorKind::UnsupportedCapability,
                format!(
                    "generated serialization layout for {class_path} did not produce Struct fields"
                ),
            )
        })?;
        let struct_flags = source.struct_flags.ok_or_else(|| {
            AssetError::new(
                AssetErrorKind::UnsupportedCapability,
                format!(
                    "generated serialization layout for {class_path} did not produce StructFlags"
                ),
            )
        })?;
        let default_values = source.struct_default_values.take().ok_or_else(|| {
            AssetError::new(
                AssetErrorKind::UnsupportedCapability,
                format!(
                    "generated serialization layout for {class_path} did not produce a default instance"
                ),
            )
        })?;
        return Ok(Some(DecodedAsset::Struct(DecodedStruct {
            object_path: export.object_path.clone(),
            struct_flags,
            properties: source.properties,
            fields,
            default_values,
        })));
    }
    if plan == SourcePlanKind::Skeleton {
        dispatch.validate(context.schemas, class_path)?;
        let mut source = execute_source_serialization(export, context, names)?;
        let bones = source.skeleton_bones.take().ok_or_else(|| {
            AssetError::new(
                AssetErrorKind::UnsupportedCapability,
                format!(
                    "generated serialization layout for {class_path} did not produce reference-skeleton bones"
                ),
            )
        })?;
        return Ok(Some(DecodedAsset::Skeleton(DecodedSkeleton {
            object_path: export.object_path.clone(),
            object_guid: source.object_guid,
            properties: source.properties,
            bones,
            reference_pose: source.skeleton_reference_pose,
            tail: source.skeleton_tail,
        })));
    }
    if plan == SourcePlanKind::AnimSequence {
        validate_anim_sequence_boundary(context.package)?;
        dispatch.validate(context.schemas, class_path)?;
        let mut source = execute_source_serialization(export, context, names)?;
        let skeleton_guid = source.animation_skeleton_guid.ok_or_else(|| {
            AssetError::new(
                AssetErrorKind::UnsupportedCapability,
                format!(
                    "generated serialization layout for {class_path} did not produce SkeletonGuid"
                ),
            )
        })?;
        let animation_data = source.anim_sequence_data.take().ok_or_else(|| {
            AssetError::new(
                AssetErrorKind::UnsupportedCapability,
                format!(
                    "generated serialization layout for {class_path} did not produce uncooked animation data"
                ),
            )
        })?;
        return Ok(Some(DecodedAsset::AnimSequence(DecodedAnimSequence {
            object_path: export.object_path.clone(),
            object_guid: source.object_guid,
            properties: source.properties,
            skeleton_guid,
            global_strip_flags: animation_data.global_strip_flags,
            class_strip_flags: animation_data.class_strip_flags,
            legacy_raw_track_count: animation_data.legacy_raw_track_count,
            serialized_compressed_data: animation_data.serialized_compressed_data,
        })));
    }
    if plan == SourcePlanKind::DataAsset {
        dispatch.validate(context.schemas, class_path)?;
        let source = execute_source_serialization(export, context, names)?;
        return Ok(Some(DecodedAsset::DataAsset(DecodedDataAsset {
            object_path: export.object_path.clone(),
            class_path: class_path.clone(),
            object_guid: source.object_guid,
            properties: source.properties,
        })));
    }
    if plan == SourcePlanKind::UObject {
        dispatch.validate(context.schemas, class_path)?;
        let (properties, mut reader) =
            decode_uobject_properties_with_replay(export, context, streams, struct_replays, names)?;
        let (object_guid, native_data, tail) = native_data::object_tail(
            export,
            context,
            &properties,
            &mut reader,
            tail_facts.as_ref(),
        )?;
        return Ok(Some(DecodedAsset::UObject(DecodedUObject {
            native_data,
            object_path: export.object_path.clone(),
            class_path: class_path.clone(),
            object_guid,
            properties,
            tail,
        })));
    }
    Ok(None)
}

struct SourceSerializationOutput {
    properties: PropertyStream,
    object_guid: Option<Guid>,
    rows: Option<Vec<DataTableRow>>,
    curve_table: Option<SourceCurveTableData>,
    enum_data: Option<SourceEnumData>,
    struct_fields: Option<Vec<StructField>>,
    struct_flags: Option<u32>,
    struct_default_values: Option<PropertyStream>,
    skeleton_bones: Option<Vec<SkeletonBone>>,
    skeleton_reference_pose: Option<PropertyValue>,
    skeleton_tail: Span,
    animation_skeleton_guid: Option<Guid>,
    anim_sequence_data: Option<SourceAnimSequenceData>,
    string_table: Option<SourceStringTableData>,
}

fn execute_source_serialization(
    export: &Export,
    context: &AssetDecodeContext<'_>,
    names: Option<&[bool]>,
) -> Result<SourceSerializationOutput, AssetError> {
    let class_path = export.class_path.as_ref().ok_or_else(|| {
        AssetError::new(
            AssetErrorKind::UnsupportedFormat,
            format!("export {} has no resolved class", export.object_path),
        )
    })?;
    let schema = context.schemas.find_class(class_path).ok_or_else(|| {
        AssetError::new(
            AssetErrorKind::UnsupportedCapability,
            format!("no generated source model owns {class_path}"),
        )
    })?;
    let Some(SerializationOperation::TaggedProperties) = schema.serialization.first() else {
        return Err(unsupported_source_plan(class_path, &schema.serialization));
    };

    let (properties, mut reader) =
        decode_uobject_properties_with_replay(export, context, None, None, names)?;
    let mut object_guid = None;
    let mut rows = None;
    let mut curve_table = None;
    let mut enum_data = None;
    let mut struct_fields = None;
    let mut struct_flags = None;
    let mut struct_default_values = None;
    let mut skeleton_bones = None;
    let mut skeleton_reference_pose = None;
    let mut skeleton_tail = Span::default();
    let mut animation_skeleton_guid = None;
    let mut anim_sequence_data = None;
    let mut string_table = None;
    for (index, operation) in schema.serialization.iter().enumerate().skip(1) {
        match operation {
            SerializationOperation::ObjectGuid => {
                let followed_by_native_data = schema.serialization.get(index + 1).is_some();
                object_guid = if followed_by_native_data {
                    consume_inline_object_guid_footer(&mut reader, &export.object_path)?
                } else {
                    consume_uobject_export_footer(&mut reader, &export.object_path)?
                };
            }
            SerializationOperation::DataTableRows {
                row_struct_property,
            } if row_struct_property == "RowStruct" && rows.is_none() => {
                rows = Some(decode_data_table_rows(
                    &mut reader,
                    context,
                    &export.object_path,
                    names,
                )?);
            }
            SerializationOperation::CurveTableRows if curve_table.is_none() => {
                curve_table = Some(decode_curve_table_data(
                    &mut reader,
                    context,
                    &export.object_path,
                )?);
            }
            SerializationOperation::EnumData if enum_data.is_none() => {
                enum_data = Some(native_data::enumeration(
                    &mut reader,
                    context,
                    &properties,
                    &export.object_path,
                )?);
            }
            SerializationOperation::StructDefinition if struct_fields.is_none() => {
                struct_fields = Some(decode_struct_definition(
                    &mut reader,
                    context,
                    &export.object_path,
                )?);
            }
            SerializationOperation::StructFlags if struct_flags.is_none() => {
                struct_flags = Some(decode_struct_flags(&mut reader, &export.object_path)?);
            }
            SerializationOperation::StructDefaultInstance if struct_default_values.is_none() => {
                struct_default_values = Some(decode_struct_default_instance(
                    &mut reader,
                    context,
                    &export.object_path,
                )?);
            }
            SerializationOperation::SkeletonReferenceBones if skeleton_bones.is_none() => {
                let bones =
                    decode_skeleton_reference_bones(&mut reader, context, &export.object_path)?;
                skeleton_reference_pose = decode_skeleton_reference_pose(
                    &mut reader,
                    context,
                    &bones,
                    &export.object_path,
                )?;
                skeleton_tail = Span::new(reader.tell(), reader.remaining())?;
                skeleton_bones = Some(bones);
            }
            SerializationOperation::AnimationSkeletonGuid if animation_skeleton_guid.is_none() => {
                animation_skeleton_guid = Some(decode_animation_skeleton_guid(
                    &mut reader,
                    &export.object_path,
                )?);
            }
            SerializationOperation::AnimSequenceUncookedData if anim_sequence_data.is_none() => {
                anim_sequence_data = Some(decode_anim_sequence_uncooked_data(
                    &mut reader,
                    &export.object_path,
                )?);
            }
            SerializationOperation::StringTableData if string_table.is_none() => {
                string_table = Some(native_data::string_table(
                    &mut reader,
                    context,
                    &export.object_path,
                )?);
            }
            SerializationOperation::TaggedProperties
            | SerializationOperation::DataTableRows { .. }
            | SerializationOperation::CurveTableRows
            | SerializationOperation::EnumData
            | SerializationOperation::StructDefinition
            | SerializationOperation::StructFlags
            | SerializationOperation::StructDefaultInstance
            | SerializationOperation::SkeletonReferenceBones
            | SerializationOperation::AnimationSkeletonGuid
            | SerializationOperation::AnimSequenceUncookedData
            | SerializationOperation::StringTableData => {
                return Err(unsupported_source_plan(class_path, &schema.serialization));
            }
        }
    }
    let preserves_legacy_opaque_tail = schema
        .serialization
        .contains(&SerializationOperation::SkeletonReferenceBones);
    if reader.remaining() != 0 && !preserves_legacy_opaque_tail {
        if schema
            .serialization
            .contains(&SerializationOperation::AnimSequenceUncookedData)
        {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!(
                    "AnimSequence export {} left {} trailing bytes",
                    export.object_path,
                    reader.remaining()
                ),
            ));
        }
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!(
                "source-modeled export {} left {} trailing bytes",
                export.object_path,
                reader.remaining()
            ),
        ));
    }

    Ok(SourceSerializationOutput {
        properties,
        object_guid,
        rows,
        curve_table,
        enum_data,
        struct_fields,
        struct_flags,
        struct_default_values,
        skeleton_bones,
        skeleton_reference_pose,
        skeleton_tail,
        animation_skeleton_guid,
        anim_sequence_data,
        string_table,
    })
}

fn unsupported_source_plan(
    class_path: &ObjectPath,
    operations: &[SerializationOperation],
) -> AssetError {
    AssetError::new(
        AssetErrorKind::UnsupportedCapability,
        format!("generated serialization layout for {class_path} is not supported: {operations:?}"),
    )
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SourcePlanKind {
    AnimSequence,
    CurveTable,
    DataAsset,
    DataTable,
    Enum,
    Skeleton,
    Struct,
    StringTable,
    UObject,
}

/// Which source-modeled plan owns a class, decided by the same checks, in the same order, that
/// [`decode_modeled_export`] applies. A session settles it once per class.
#[derive(Clone, Copy)]
struct ModeledDispatch {
    /// `None` when no source model owns the class, or it owns no supported plan.
    plan: Option<SourcePlanKind>,
    /// A DataTable plan's class derives from `CompositeDataTable`.
    composite: bool,
    /// [`validate_source_serialization`] accepts the class for `plan`.
    plan_valid: bool,
}

impl ModeledDispatch {
    fn of(schemas: &dyn SchemaProvider, class_path: &ObjectPath) -> Self {
        let unowned = Self {
            plan: None,
            composite: false,
            plan_valid: false,
        };
        if is_binary_only_export_class(class_path.as_str())
            || schemas.find_class(class_path).is_none()
        {
            return unowned;
        }
        let plan = if schemas.class_is_a(class_path, DATATABLE_CLASS) {
            SourcePlanKind::DataTable
        } else if schemas.class_is_a(class_path, CURVETABLE_CLASS) {
            SourcePlanKind::CurveTable
        } else if schemas.class_is_a(class_path, STRINGTABLE_CLASS) {
            SourcePlanKind::StringTable
        } else if schemas.class_is_a(class_path, USERDEFINEDENUM_CLASS) {
            SourcePlanKind::Enum
        } else if schemas.class_is_a(class_path, USERDEFINEDSTRUCT_CLASS) {
            SourcePlanKind::Struct
        } else if schemas.class_is_a(class_path, SKELETON_CLASS) {
            SourcePlanKind::Skeleton
        } else if schemas.class_is_a(class_path, ANIM_SEQUENCE_CLASS) {
            SourcePlanKind::AnimSequence
        } else if schemas.class_is_a(class_path, DATA_ASSET_CLASS) {
            SourcePlanKind::DataAsset
        } else if is_generic_uobject_class(class_path.as_str()) {
            SourcePlanKind::UObject
        } else {
            return unowned;
        };
        Self {
            plan: Some(plan),
            composite: plan == SourcePlanKind::DataTable
                && schemas.class_is_a(class_path, COMPOSITE_DATATABLE_CLASS),
            plan_valid: validate_source_serialization(schemas, class_path, plan).is_ok(),
        }
    }

    /// [`validate_source_serialization`] for this plan: a settled pass, or the same error.
    fn validate(
        self,
        schemas: &dyn SchemaProvider,
        class_path: &ObjectPath,
    ) -> Result<(), AssetError> {
        match self.plan {
            Some(plan) if !self.plan_valid => {
                validate_source_serialization(schemas, class_path, plan)
            }
            _ => Ok(()),
        }
    }
}

fn validate_source_serialization(
    schemas: &dyn SchemaProvider,
    class_path: &ObjectPath,
    expected: SourcePlanKind,
) -> Result<(), AssetError> {
    let Some(schema) = schemas.find_class(class_path) else {
        return Ok(());
    };
    let operations = &schema.serialization;
    let supported = match expected {
        SourcePlanKind::AnimSequence => matches!(
            operations.as_slice(),
            [
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::AnimationSkeletonGuid,
                SerializationOperation::AnimSequenceUncookedData
            ]
        ),
        SourcePlanKind::CurveTable => matches!(
            operations.as_slice(),
            [
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::CurveTableRows
            ]
        ),
        SourcePlanKind::DataAsset => matches!(
            operations.as_slice(),
            [
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid
            ]
        ),
        SourcePlanKind::DataTable => matches!(
            operations.as_slice(),
            [
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::DataTableRows { row_struct_property }
            ] if row_struct_property == "RowStruct"
        ),
        SourcePlanKind::Enum => matches!(
            operations.as_slice(),
            [
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::EnumData
            ]
        ),
        SourcePlanKind::Struct => matches!(
            operations.as_slice(),
            [
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::StructDefinition,
                SerializationOperation::StructFlags,
                SerializationOperation::StructDefaultInstance
            ]
        ),
        SourcePlanKind::Skeleton => matches!(
            operations.as_slice(),
            [
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::SkeletonReferenceBones
            ]
        ),
        SourcePlanKind::StringTable => matches!(
            operations.as_slice(),
            [
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::StringTableData
            ]
        ),
        SourcePlanKind::UObject => matches!(
            operations.as_slice(),
            [
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                ..
            ]
        ),
    };
    if !supported {
        return Err(AssetError::new(
            AssetErrorKind::UnsupportedCapability,
            format!(
                "generated serialization layout for {class_path} is not supported: {operations:?}"
            ),
        ));
    }
    Ok(())
}

fn decode_uobject_asset_properties(
    export: &Export,
    context: &AssetDecodeContext<'_>,
) -> Result<(PropertyStream, ObjectPath, Option<Guid>), AssetError> {
    let class_path = export.class_path.clone().ok_or_else(|| {
        AssetError::new(
            AssetErrorKind::UnsupportedFormat,
            format!("export {} has no resolved class", export.object_path),
        )
    })?;
    let (properties, mut reader) = decode_uobject_properties(export, context)?;
    let object_guid = consume_uobject_export_footer(&mut reader, &export.object_path)?;
    Ok((properties, class_path, object_guid))
}

/// `UAssetImportData::Serialize` writes a JSON `FString` *before* its parent's
/// tagged-property stream when editor data is present (uncooked packages). Every
/// `*ImportData` sub-object (`FbxStaticMeshImportData`, `InterchangeAssetImportData`,
/// …) inherits this, so the property stream does not start at byte 0 of the export.
fn is_asset_import_data_class(class_path: &str) -> bool {
    class_path
        .rsplit('.')
        .next()
        .is_some_and(|leaf| leaf.ends_with("ImportData"))
}

fn read_uobject_stream_with_replay<'a>(
    reader: &mut crate::archive::Reader<'a>,
    export: &Export,
    context: &AssetDecodeContext<'a>,
    streams: &mut StreamReplayCache<'a>,
    scope: DecodeScope<'_, 'a>,
) -> Result<(PropertyStream, bool), PropertyError> {
    // Keep a small set of layouts for default-omission and variable-width properties.
    // Metadata, class count and repeated unsuccessful learning are all bounded.
    let has_capacity = streams.len() < 64;
    let learning = match streams.get_mut(&export.class_index) {
        Some(state) => match state {
            StreamReplayState::Active { replays, misses } => {
                let decode = |record: &mut PropertyRecord, plan| {
                    crate::codec::decode_replayed_property_record(
                        context.source,
                        record,
                        context.package,
                        scope,
                        plan,
                    )
                };
                // Exact layouts first; then the same headers with other payload sizes
                // (labels, text, arrays and structs vary between otherwise equal objects).
                if let Some((index, stream)) = crate::property::read_with_any(
                    replays,
                    reader,
                    export.object_path.as_str(),
                    scope.omits_unrequested(),
                    decode,
                ) {
                    replays[..=index].rotate_right(1);
                    *misses = 0;
                    return Ok((stream?, true));
                }
                *misses += 1;
                if *misses >= 8 {
                    *state = StreamReplayState::Disabled;
                    None
                } else {
                    Some(*misses)
                }
            }
            StreamReplayState::Disabled => None,
        },
        None if has_capacity => Some(0),
        None => None,
    };
    let start = reader.tell();
    // Tags stepped over without records still join the learned layout, as declined headers.
    let mut skipped = Vec::new();
    let stream = crate::codec::read_uobject_tagged_stream_for_scope(
        reader,
        context.package,
        scope,
        export.object_path.as_str(),
        learning.is_some().then_some(&mut skipped),
    )?;
    if let Some(misses) = learning {
        let replay = TaggedStreamReplay::with_skipped(
            context.source,
            start,
            &context.package.summary.versions,
            &stream,
            &skipped,
        )
        .map(|replay| replay.with_decode_plans(context.package, context.property_filter));
        if let Some(replay) = replay {
            match streams.get_mut(&export.class_index) {
                Some(StreamReplayState::Active { replays, .. }) => {
                    if replays.len() == 4 {
                        replays.pop();
                    }
                    replays.insert(0, replay);
                }
                _ => {
                    streams.insert(
                        export.class_index,
                        StreamReplayState::Active {
                            replays: vec![replay],
                            misses,
                        },
                    );
                }
            }
        } else {
            streams.insert(export.class_index, StreamReplayState::Disabled);
        }
    }
    Ok((stream, false))
}

fn decode_uobject_properties<'a>(
    export: &Export,
    context: &AssetDecodeContext<'a>,
) -> Result<(PropertyStream, crate::archive::Reader<'a>), AssetError> {
    decode_uobject_properties_with_replay(export, context, None, None, None)
}

fn decode_uobject_properties_with_replay<'a>(
    export: &Export,
    context: &AssetDecodeContext<'a>,
    streams: Option<&mut StreamReplayCache<'a>>,
    struct_replays: Option<&std::cell::RefCell<crate::codec::StructReplayCache<'a>>>,
    names: Option<&[bool]>,
) -> Result<(PropertyStream, crate::archive::Reader<'a>), AssetError> {
    let scope = DecodeScope::root_with_session(context.property_filter, names, struct_replays);
    let mut reader = context.package.export_reader(context.source, export)?;

    // Consume the leading `UAssetImportData` JSON blob before the property stream.
    let editor_data_present = !context
        .package
        .summary
        .versions
        .package_flags
        .contains(crate::version::PackageFlags::FILTER_EDITOR_ONLY);
    if editor_data_present
        && export
            .class_path
            .as_ref()
            .is_some_and(|class| is_asset_import_data_class(class.as_str()))
    {
        reader
            .read_fstring(&format_args!("{}.AssetImportData.Json", export.object_path))
            .map_err(AssetError::from)?;
    }

    let (mut properties, decoded) = match streams {
        Some(streams) => {
            read_uobject_stream_with_replay(&mut reader, export, context, streams, scope)?
        }
        None => (
            crate::codec::read_uobject_tagged_stream_for_scope(
                &mut reader,
                context.package,
                scope,
                export.object_path.as_str(),
                None,
            )?,
            false,
        ),
    };
    if !decoded {
        decode_property_stream_values_at_depth(
            context.source,
            &mut properties,
            context.package,
            scope,
        )?;
    }
    if context.package.summary.versions.uses_legacy_property_tags() {
        native_data::property_guids(export, context, &mut properties);
        if let Some(class) = saved_native_class(context.package, export) {
            crate::codec::object_containers(
                context.source,
                &mut properties,
                class,
                context.package,
                scope,
            );
        }
    }
    Ok((properties, reader))
}

/// UE5 editor exports may append a zero `i32` object-guid slot after tagged
/// properties (see `FLazyObjectPtr::PossiblySerializeObjectGuid`).
fn consume_uobject_export_footer(
    reader: &mut crate::archive::Reader<'_>,
    object_path: &ObjectPath,
) -> Result<Option<Guid>, AssetError> {
    if reader.remaining() == 4 {
        let offset = reader.tell();
        let footer = reader
            .read_i32(&format_args!("{object_path}.ExportFooter"))
            .map_err(AssetError::from)?;
        if footer != 0 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!("expected zero UObject export footer at byte {offset}, got {footer}"),
            ));
        }
        return Ok(None);
    }
    if reader.remaining() == 20 {
        let offset = reader.tell();
        let has_guid = reader
            .read_i32(&format_args!("{object_path}.ExportFooter.HasObjectGuid"))
            .map_err(AssetError::from)?;
        if has_guid != 1 {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!(
                    "expected UObject export footer object-guid marker 1 at byte {offset}, got {has_guid}"
                ),
            ));
        }
        let guid = reader
            .read_guid(&format_args!("{object_path}.ExportFooter.ObjectGuid"))
            .map_err(AssetError::from)?;
        return Ok(Some(guid));
    }
    if reader.remaining() != 0 {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!(
                "UObject export {object_path} left {} trailing bytes",
                reader.remaining()
            ),
        ));
    }
    Ok(None)
}

/// Like [`consume_uobject_export_footer`], but never fails on unexpected trailing
/// bytes: classes with a binary tail (`StaticMesh`, `Texture2D`, …) keep
/// arbitrary data after their properties. A canonical object-guid footer (a zero
/// `i32`, or a `1` marker + `FGuid`) is consumed and reported; anything else is
/// returned verbatim as a raw tail [`Span`] for callers to surface or ignore.
fn consume_uobject_export_footer_lenient(
    reader: &mut crate::archive::Reader<'_>,
    object_path: &ObjectPath,
) -> Result<(Option<Guid>, Span), AssetError> {
    let start = reader.tell();
    let empty = Span::new(start, 0).map_err(AssetError::from)?;
    match reader.remaining() {
        0 => Ok((None, empty)),
        4 => {
            let footer = reader
                .read_i32(&format_args!("{object_path}.ExportFooter"))
                .map_err(AssetError::from)?;
            if footer == 0 {
                Ok((None, empty))
            } else {
                Ok((None, Span::new(start, 4).map_err(AssetError::from)?))
            }
        }
        20 => {
            let has_guid = reader
                .read_i32(&format_args!("{object_path}.ExportFooter.HasObjectGuid"))
                .map_err(AssetError::from)?;
            if has_guid == 1 {
                let guid = reader
                    .read_guid(&format_args!("{object_path}.ExportFooter.ObjectGuid"))
                    .map_err(AssetError::from)?;
                Ok((Some(guid), empty))
            } else {
                Ok((None, Span::new(start, 20).map_err(AssetError::from)?))
            }
        }
        remaining => Ok((None, Span::new(start, remaining).map_err(AssetError::from)?)),
    }
}

/// Opens a curve's saved `Keys` and returns the reader at the first key with the key count, which
/// its bytes can hold. `None` when the curve has no `Keys`.
fn read_curve_key_count<'a>(
    source: &'a [u8],
    package: &Package,
    stream: &PropertyStream,
    path: &str,
    curve: &str,
    key_bytes: usize,
) -> Result<Option<(crate::archive::Reader<'a>, usize)>, AssetError> {
    let Some(record) = stream
        .records
        .iter()
        .find(|record| package.resolve_name_str(record.name) == Some("Keys"))
    else {
        return Ok(None);
    };
    if package.resolve_name_str(record.type_name.name) != Some("ArrayProperty") {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("{path}.Keys is not an ArrayProperty"),
        ));
    }

    let reader = crate::archive::Reader::new(source);
    let mut payload = reader
        .bounded(record.payload, &format_args!("{path}.Keys.Payload"))
        .map_err(AssetError::from)?;
    let count = payload.read_i32(&format_args!("{path}.Keys.Count"))?;
    if count < 0 {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!("negative {curve} key count {count}"),
        ));
    }
    let versions = &package.summary.versions;
    if versions.uses_legacy_property_tags() {
        // An array of structs saves one tag for its elements after their count, until
        // PROPERTY_TAG_COMPLETE_TYPE_NAME (UE 4.27 PropertyArray.cpp, FArrayProperty::SerializeItem).
        let path = format!("{path}.Keys.InnerTag");
        let name = payload.read_name_ref(&format_args!("{path}.Name"))?;
        let tag = crate::property::read_legacy_property_tag(
            &mut payload,
            versions,
            &package.names,
            name,
            &path,
        )?;
        let element = tag.type_name.parameters.first();
        let is_struct = |ty: &crate::property::PropertyTypeName| {
            package.resolve_name_str(ty.name) == Some("StructProperty")
        };
        if !record.type_name.parameters.first().is_some_and(is_struct)
            || !is_struct(&tag.type_name)
            || element.and_then(|element| package.resolve_name_str(element.name))
                != Some(&format!("{curve}Key"))
            || payload.remaining() != 0
        {
            return Err(AssetError::new(
                AssetErrorKind::MalformedData,
                format!("{path} does not describe all of the keys as {curve}Key"),
            ));
        }
        payload = reader.bounded(tag.payload, &path)?;
    }
    let capacity = payload.checked_vec_capacity::<CurveKey>(
        crate::convert::usize_from_checked(count),
        key_bytes,
        &format_args!("{path}.Keys.Count"),
    )?;
    Ok(Some((payload, capacity)))
}

fn decode_simple_curve_keys(
    source: &[u8],
    package: &Package,
    stream: &PropertyStream,
    path: &str,
) -> Result<Vec<CurveKey>, AssetError> {
    let Some((mut payload, count)) =
        read_curve_key_count(source, package, stream, path, "SimpleCurve", 8)?
    else {
        return Ok(Vec::new());
    };
    let mut keys = Vec::with_capacity(count);
    for index in 0..count {
        keys.push(CurveKey::Simple(SimpleCurveKey {
            time: payload.read_f32(&format_args!("{path}.Keys[{index}].Time"))?,
            value: payload.read_f32(&format_args!("{path}.Keys[{index}].Value"))?,
        }));
    }
    if payload.remaining() != 0 {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!(
                "{path}.Keys left {} trailing bytes after SimpleCurve key decode",
                payload.remaining()
            ),
        ));
    }
    Ok(keys)
}

fn decode_rich_curve_keys(
    source: &[u8],
    package: &Package,
    stream: &PropertyStream,
    path: &str,
) -> Result<Vec<CurveKey>, AssetError> {
    let Some((mut payload, count)) =
        read_curve_key_count(source, package, stream, path, "RichCurve", 27)?
    else {
        return Ok(Vec::new());
    };
    let mut keys = Vec::with_capacity(count);
    for index in 0..count {
        keys.push(CurveKey::Rich(RichCurveKey {
            interp_mode: payload.read_u8(&format_args!("{path}.Keys[{index}].InterpMode"))?,
            tangent_mode: payload.read_u8(&format_args!("{path}.Keys[{index}].TangentMode"))?,
            tangent_weight_mode: payload
                .read_u8(&format_args!("{path}.Keys[{index}].TangentWeightMode"))?,
            time: payload.read_f32(&format_args!("{path}.Keys[{index}].Time"))?,
            value: payload.read_f32(&format_args!("{path}.Keys[{index}].Value"))?,
            arrive_tangent: payload
                .read_f32(&format_args!("{path}.Keys[{index}].ArriveTangent"))?,
            arrive_tangent_weight: payload
                .read_f32(&format_args!("{path}.Keys[{index}].ArriveTangentWeight"))?,
            leave_tangent: payload.read_f32(&format_args!("{path}.Keys[{index}].LeaveTangent"))?,
            leave_tangent_weight: payload
                .read_f32(&format_args!("{path}.Keys[{index}].LeaveTangentWeight"))?,
        }));
    }
    if payload.remaining() != 0 {
        return Err(AssetError::new(
            AssetErrorKind::MalformedData,
            format!(
                "{path}.Keys left {} trailing bytes after RichCurve key decode",
                payload.remaining()
            ),
        ));
    }
    Ok(keys)
}

fn parent_tables_paths(package: &Package, properties: &PropertyStream) -> Vec<ObjectPath> {
    let Some(record) = properties
        .records
        .iter()
        .find(|record| package.resolve_name_str(record.name) == Some("ParentTables"))
    else {
        return Vec::new();
    };
    let PropertyValue::Array(entries) = &record.value else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|value| {
            let PropertyValue::ObjectRef(index) = value else {
                return None;
            };
            if *index == PackageIndex::Null {
                None
            } else {
                package.resolve_index(*index)
            }
        })
        .collect()
}

fn row_struct_path(package: &Package, properties: &PropertyStream) -> Option<ObjectPath> {
    let record = properties
        .records
        .iter()
        .find(|record| package.resolve_name_str(record.name) == Some("RowStruct"))?;
    let PropertyValue::ObjectRef(index) = record.value else {
        return None;
    };
    if index == PackageIndex::Null {
        None
    } else {
        package.resolve_index(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{ArchiveErrorKind, ArchiveLimits, Reader};
    use crate::package::{test_export, test_import, test_package};
    use crate::property::PropertyValue;
    use crate::schema::{
        ClassSchema, SchemaProvider, SerializationOperation, SourceModel, StructSchema,
        embedded_source_model,
    };
    use crate::test_support::{
        TypeParam, name_ref, push_f32, push_fstring, push_i32, write_datatable_export,
        write_int_property_tag, write_object_array_property_tag, write_object_property_tag,
        write_property_tag, write_property_terminator, write_uobject_export,
    };

    struct EmptySchemas;
    impl SchemaProvider for EmptySchemas {
        fn find_struct(&self, _path: &ObjectPath) -> Option<&StructSchema> {
            None
        }
        fn find_class(&self, _path: &ObjectPath) -> Option<&ClassSchema> {
            None
        }
    }

    fn names() -> Vec<String> {
        vec![
            "None".into(),
            "IntProperty".into(),
            "IntValue".into(),
            "Row_Alpha".into(),
            "ObjectProperty".into(),
            "RowStruct".into(),
            "E2EFixtureScalarsRow".into(),
            "Script/E2EFixtures".into(),
            "ArrayProperty".into(),
            "ParentTables".into(),
            "DT_Scalars".into(),
            "DT_Scalars2".into(),
            "Game/E2EFixture/Data".into(),
            "ArrayProperty".into(),
            "Keys".into(),
        ]
    }

    #[test]
    fn legacy_packages_keep_animation_boundaries_and_allow_verified_graph_revisions() {
        for ue5 in [0, 1000, 1009, 1010, 1011] {
            let mut package = test_package(vec!["None".into()]);
            package.summary.versions.ue5 = ue5;
            let context = AssetDecodeContext {
                property_filter: None,
                source: &[],
                package: &package,
                schemas: &EmptySchemas,
            };
            let mut reader = Reader::new(&[]);
            let error = decode_skeleton_reference_bones(
                &mut reader,
                &context,
                &ObjectPath::new("/Game/Fixture/Skeleton.Skeleton"),
            )
            .unwrap_err();
            assert_eq!(error.kind(), AssetErrorKind::UnsupportedVersion);
            assert_eq!(reader.tell(), 0);
            assert_eq!(
                validate_anim_sequence_boundary(&package)
                    .unwrap_err()
                    .kind(),
                AssetErrorKind::UnsupportedVersion
            );
            assert!(supports_blueprint_graph_package_version(
                &package.summary.versions
            ));
        }
    }

    #[test]
    fn dynamic_cast_suffix_is_versioned_and_never_discards_base_pins() {
        let mut package = test_package(vec!["None".into()]);
        let class = ObjectPath::new("/Script/BlueprintGraph.K2Node_DynamicCast");
        for ue5 in [1016, 1017, 1018] {
            package.summary.versions.ue5 = ue5;
            for version in [84, 85] {
                crate::test_support::text_version(&mut package, Some(version), 0);
                for (words, version) in [
                    ([0xCFFC743F, 0x43B04480, 0x939114DF, 0x171D2073], 31),
                    ([0x9C54D522, 0xA8264FBE, 0x94210746, 0x61B482D0], 32),
                ] {
                    package
                        .summary
                        .custom_versions
                        .push(crate::package::CustomVersion {
                            key: Guid {
                                a: words[0],
                                b: words[1],
                                c: words[2],
                                d: words[3],
                            },
                            version,
                            friendly_name: None,
                        });
                }

                for state in [0, 1, 2, 3] {
                    let mut bytes = write_uobject_export(0, &[]);
                    push_i32(&mut bytes, 0); // inline object GUID marker
                    push_i32(&mut bytes, 0); // owning-node pin array
                    bytes.push(state);
                    let export = test_export(bytes.len() as u64, "Fixture.Node", class.as_str());
                    let context = AssetDecodeContext {
                        property_filter: None,
                        source: &bytes,
                        package: &package,
                        schemas: &EmptySchemas,
                    };
                    let node = decode_saved_blueprint_graph_node(&export, &context).unwrap();
                    assert!(node.pins.is_empty());
                    assert_eq!(node.tail.len(), u64::from(!(version >= 85 && state <= 2)));
                    bytes.pop(); // truncated suffix still retains the decoded node
                    let export = test_export(bytes.len() as u64, "Fixture.Node", class.as_str());
                    let context = AssetDecodeContext {
                        property_filter: None,
                        source: &bytes,
                        package: &package,
                        schemas: &EmptySchemas,
                    };
                    assert!(
                        decode_saved_blueprint_graph_node(&export, &context)
                            .unwrap()
                            .pins
                            .is_empty()
                    );
                }
            }
        }
    }

    #[test]
    fn editable_node_user_pin_suffix_decodes_ue427_and_ue5_without_hiding_subclass_data() {
        // K2Node_EditablePinBase.cpp operator<<(FUserPinInfo&): FName, pin type,
        // TEnumAsByte direction, FString default. EdGraphPin.cpp FEdGraphPinType::Serialize.
        for is_ue4 in [true, false] {
            for class in [
                "K2Node_CustomEvent",
                "K2Node_ComponentBoundEvent",
                "K2Node_FunctionEntry",
            ] {
                let mut bytes = Vec::new();
                push_i32(&mut bytes, 1);
                bytes.extend([0; 8]); // pin name
                bytes.extend([0; 20]); // pin category, subcategory and object
                bytes.push(0); // not a container
                bytes.extend([0; 44]); // references, member reference, const, wrapper
                if !is_ue4 {
                    bytes.extend([0; 4]);
                }
                bytes.push(1); // desired direction, one byte
                crate::test_support::push_fstring(&mut bytes, "Default");
                let end = bytes.len();
                bytes.push(0xAA); // unknown subclass payload must stay unread
                let read = |bytes: &[u8], text_only| {
                    let mut reader = Reader::new(bytes);
                    let pins = read_editable_user_pin_array(
                        &mut reader,
                        &ObjectPath::new(format!("/Script/BlueprintGraph.{class}")),
                        &ObjectPath::new("Fixture.Node"),
                        is_ue4,
                        text_only,
                    );
                    (pins, reader.tell())
                };
                for text_only in [false, true] {
                    let (pins, tell) = read(&bytes, text_only);
                    let pins = pins.unwrap();
                    assert_eq!(pins.len(), 1);
                    assert_eq!(pins[0].direction, 1);
                    let expected_default = if text_only { "" } else { "Default" };
                    assert_eq!(pins[0].default_value, expected_default);
                    assert_eq!(tell, end as u64);
                }
                for end in 4..end {
                    let (full, _) = read(&bytes[..end], false);
                    let (lean, _) = read(&bytes[..end], true);
                    let (full, lean) = (full.unwrap_err(), lean.unwrap_err());
                    assert_eq!((full.kind(), full.message()), (lean.kind(), lean.message()));
                }
            }
        }
    }

    #[test]
    fn rejected_user_pin_suffix_preserves_the_decoded_base_pins() {
        let mut bytes =
            include_bytes!("../../../fixtures/graph-pin-text/4.27/BP_Keys.uasset").to_vec();
        let package = Package::parse(&bytes).unwrap();
        let export = package
            .exports
            .iter()
            .find(|export| {
                export
                    .class_path
                    .as_ref()
                    .is_some_and(|class| class.as_str() == "/Script/BlueprintGraph.K2Node_Event")
            })
            .unwrap();
        let context = AssetDecodeContext {
            property_filter: None,
            source: &bytes,
            package: &package,
            schemas: crate::schema::embedded_source_model(),
        };
        let original = decode_saved_blueprint_graph_node(export, &context).unwrap();
        assert!(original.tail.is_empty());
        let count = (export.serial_offset.get() + export.serial_size - 4) as usize;
        assert_eq!(&bytes[count..count + 4], &[0; 4]);
        bytes[count..count + 4].copy_from_slice(&(-1_i32).to_le_bytes());
        let context = AssetDecodeContext {
            property_filter: None,
            source: &bytes,
            package: &package,
            schemas: crate::schema::embedded_source_model(),
        };
        let rejected = decode_saved_blueprint_graph_node(export, &context).unwrap();
        assert_eq!(rejected.pins, original.pins);
        assert_eq!(rejected.tail.len(), 4);
    }

    /// Text-only pin arrays keep every `FText`, the cursor and every failure of a full read, on
    /// each graph node of every engine fixture and on every truncation of its pin bytes.
    #[test]
    fn text_only_pin_arrays_keep_text_cursor_and_failures() {
        let fixtures: [&[u8]; 4] = [
            include_bytes!("../../../fixtures/graph-pin-text/4.27/BP_Keys.uasset"),
            include_bytes!("../../../fixtures/graph-pin-text/5.6/BP_Keys.uasset"),
            include_bytes!("../../../fixtures/graph-pin-text/5.7/BP_Keys.uasset"),
            include_bytes!("../../../fixtures/graph-pin-text/5.8/BP_Keys.uasset"),
        ];
        let mut pins_compared = 0;
        for bytes in fixtures {
            let package = Package::parse(bytes).unwrap();
            let context = AssetDecodeContext {
                property_filter: None,
                source: bytes,
                package: &package,
                schemas: crate::schema::embedded_source_model(),
            };
            let text = SavedText {
                has_dev_notes: package.summary.has_text_dev_notes(),
                package: Some(&package),
            };
            for export in package.exports.iter().filter(|export| {
                export
                    .class_path
                    .as_ref()
                    .is_some_and(|class| is_blueprint_graph_node_class(class.as_str()))
            }) {
                let (_, mut reader) = decode_uobject_properties(export, &context).unwrap();
                consume_inline_object_guid_footer(&mut reader, &export.object_path).unwrap();
                let start = reader.tell();
                for length in (0..=reader.remaining()).rev() {
                    let span = Span::new(start, length).unwrap();
                    let mut full = Reader::new(bytes).bounded(span, "Pins").unwrap();
                    let mut lean = full.clone();
                    let path = &export.object_path;
                    match (
                        read_ed_graph_pin_array(&mut full, path, text, false),
                        read_ed_graph_pin_array(&mut lean, path, text, true),
                    ) {
                        (Ok(full_pins), Ok(lean_pins)) => {
                            assert_eq!(full_pins.len(), lean_pins.len());
                            for (full, lean) in full_pins.iter().zip(&lean_pins) {
                                let (Some(full), Some(lean)) = (full, lean) else {
                                    assert_eq!(full.is_none(), lean.is_none());
                                    continue;
                                };
                                let mut expected = full.clone();
                                expected.tooltip.clear();
                                expected.default_value.clear();
                                expected.autogenerated_default_value.clear();
                                expected.linked_to.clear();
                                expected.sub_pins.clear();
                                assert_eq!(*lean, expected);
                                pins_compared += 1;
                            }
                        }
                        (Err(full), Err(lean)) => assert_eq!(
                            (full.kind(), full.message()),
                            (lean.kind(), lean.message()),
                            "{path} truncated to {length} bytes"
                        ),
                        (full, lean) => panic!("{path}: {full:?} -> {lean:?}"),
                    }
                    assert_eq!(full.tell(), lean.tell());
                }
            }
        }
        assert!(pins_compared > 0);
    }

    #[test]
    fn maps_archive_allocation_limit_as_resource_limit() {
        let limits = ArchiveLimits {
            max_array_elements: 10,
            max_allocation_bytes: 7,
            ..ArchiveLimits::default()
        };
        let bytes = 2_i32.to_le_bytes();
        let archive_error = Reader::with_limits(&bytes, limits)
            .read_tarray::<u32>("Values", 4, |reader, _| reader.read_u32("Value"))
            .unwrap_err();
        assert_eq!(archive_error.kind(), ArchiveErrorKind::AllocationLimit);

        let error = AssetError::from(archive_error);

        assert_eq!(error.kind(), AssetErrorKind::ResourceLimit);
    }

    fn saved_text(has_dev_notes: bool) -> SavedText<'static> {
        SavedText {
            has_dev_notes,
            package: None,
        }
    }

    #[test]
    fn reads_string_table_ftext_framing_and_needs_the_name_table() {
        let mut bytes = Vec::new();
        push_i32(&mut bytes, 0); // flags
        bytes.push(11); // history type StringTableEntry
        push_i32(&mut bytes, 0); // table ID name index
        push_i32(&mut bytes, 0); // table ID name number
        push_fstring(&mut bytes, "Farewell");

        let mut reader = Reader::new(&bytes);
        let error =
            read_saved_text(&mut reader, "DefaultTextValue", saved_text(false)).unwrap_err();
        assert_eq!(error.kind(), AssetErrorKind::MalformedData);
        assert!(error.message().contains("unresolved table ID"));
        // The whole history was read before the table ID was resolved.
        assert_eq!(reader.remaining(), 0);
    }

    #[test]
    fn reads_culture_invariant_ftext_source() {
        let mut bytes = Vec::new();
        push_i32(&mut bytes, 2); // flags
        bytes.push(u8::MAX); // history type None
        push_i32(&mut bytes, 1); // has culture-invariant string
        push_fstring(&mut bytes, "X");

        let mut reader = Reader::new(&bytes);
        let text = read_saved_text(&mut reader, "FriendlyName", saved_text(false)).unwrap();
        assert_eq!(text.source, "X");
        assert_eq!(text.history, TextHistory::None);
        assert_eq!(reader.remaining(), 0);
    }

    #[test]
    fn reads_and_renders_named_format_ftext() {
        fn push_base_text(bytes: &mut Vec<u8>, source: &str) {
            push_i32(bytes, 0); // flags
            bytes.push(0); // history type Base
            push_fstring(bytes, ""); // namespace
            push_fstring(bytes, ""); // key
            push_fstring(bytes, source);
        }

        for uses_delta_map_framing in [false, true] {
            let mut bytes = Vec::new();
            push_i32(&mut bytes, 0); // flags
            bytes.push(1); // history type NamedFormat
            push_i32(&mut bytes, 8); // format-text flags
            bytes.push(0); // format-text history type Base
            push_fstring(&mut bytes, "KismetSchema");
            push_fstring(&mut bytes, "SplitPinFriendlyNameFormat");
            push_fstring(&mut bytes, "{PinDisplayName} {ProtoPinDisplayName}");
            if uses_delta_map_framing {
                push_i32(&mut bytes, 0); // keys to remove
            }
            push_i32(&mut bytes, 2); // named arguments
            push_fstring(&mut bytes, "PinDisplayName");
            bytes.push(4); // argument type Text
            push_base_text(&mut bytes, "Return Value");
            push_fstring(&mut bytes, "ProtoPinDisplayName");
            bytes.push(4); // argument type Text
            push_base_text(&mut bytes, "X");

            let mut reader = Reader::new(&bytes);
            let text = read_saved_text(&mut reader, "FriendlyName", saved_text(false)).unwrap();
            assert_eq!(text.source, "Return Value X");
            let TextHistory::NamedFormat { format, arguments } = text.history else {
                panic!("expected named-format history");
            };
            assert_eq!(format.source, "{PinDisplayName} {ProtoPinDisplayName}");
            assert_eq!(arguments.len(), 2);
            assert_eq!(reader.remaining(), 0);
        }
    }

    #[test]
    fn a_named_format_is_filled_in_one_pass() {
        let text = |source: &str| {
            TextFormatArgumentValue::Text(Box::new(TextValue {
                source: source.to_owned(),
                history: TextHistory::None,
            }))
        };
        let arguments = [
            ("a", text("{b}`{c}")),
            ("b", text("B")),
            ("a", text("second a")),
            ("n", TextFormatArgumentValue::Int(-3)),
            ("", text("nameless")),
        ]
        .map(|(name, value)| NamedTextFormatArgument {
            name: name.to_owned(),
            value,
        });
        for (format, expected) in [
            ("", ""),
            ("plain }| text", "plain }| text"),
            // Inserted text is not a pattern, and the first of two equal names counts.
            ("{a}{b}", "{b}`{c}B"),
            ("{A} {missing} {}", "{A} {missing} {}"),
            ("{n}|plural(one=x,other=y)", "-3|plural(one=x,other=y)"),
            ("`{a`} `` `| `x `", "{a} ` | `x `"),
            ("{b} {b {b}", "B {b {b}"),
            ("{b} {b `{ {a", "B {b { {a"),
            ("é{b}猫", "éB猫"),
        ] {
            let render = |limit| render_named_text_format(format, &arguments, limit);
            assert_eq!(
                render(expected.len()).as_deref(),
                Some(expected),
                "{format}"
            );
            if !expected.is_empty() {
                assert_eq!(render(expected.len() - 1), None, "{format}");
            }
        }
    }

    /// A format can repeat its arguments and formats nest, so a few saved bytes can ask for any
    /// amount of text.
    #[test]
    fn nested_formats_cannot_render_far_more_than_was_saved() {
        /// Each format repeats the text inside it, the last of `repeats` around all others.
        fn nested(bytes: &mut Vec<u8>, repeats: &[usize], text: &str) {
            push_i32(bytes, 0); // flags
            let template = repeats.last().map(|count| "{a}".repeat(*count));
            if template.is_some() {
                bytes.push(1); // NamedFormat
                push_i32(bytes, 0); // format-text flags
            }
            bytes.push(0); // Base
            for value in ["", "", template.as_deref().unwrap_or(text)] {
                push_fstring(bytes, value);
            }
            if let Some((_, inner)) = repeats.split_last() {
                push_i32(bytes, 1); // named arguments
                push_fstring(bytes, "a");
                bytes.push(4); // Text
                nested(bytes, inner, text);
            }
        }
        let long = "text".repeat(256);
        for (repeats, text, fits) in [
            (&[8][..], "text", true),
            (&[8; 3], "text", true),
            (&[8; 5], "text", false),
            (&[8; 12], "text", false),
            // The history keeps what every format in it rendered.
            (&[1; 12], &long, true),
            (&[32, 1], &long, true),
            (&[32, 1, 1, 1, 1], &long, false),
        ] {
            let mut bytes = Vec::new();
            nested(&mut bytes, repeats, text);
            assert!(bytes.len() < 2048);
            match read_saved_text(&mut Reader::new(&bytes), "Pin", saved_text(false)) {
                Ok(read) => {
                    assert!(fits, "{repeats:?}");
                    assert_eq!(read.source, text.repeat(repeats.iter().product()));
                }
                Err(error) => {
                    assert!(!fits, "{repeats:?}");
                    assert_eq!(error.kind(), AssetErrorKind::ResourceLimit);
                }
            }
        }
    }

    #[test]
    fn reads_direct_and_enveloped_blueprint_pin_strings() {
        let mut bytes = Vec::new();
        push_fstring(&mut bytes, "Direct");
        push_i32(&mut bytes, -1); // encoding envelope
        push_fstring(&mut bytes, "Enveloped");
        push_i32(&mut bytes, -2); // direct UTF-16 FString
        for unit in "猫\0".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }

        let mut reader = Reader::new(&bytes);
        assert_eq!(
            read_blueprint_pin_string(&mut reader, "Direct").unwrap(),
            "Direct"
        );
        assert_eq!(
            read_blueprint_pin_string(&mut reader, "Enveloped").unwrap(),
            "Enveloped"
        );
        assert_eq!(
            read_blueprint_pin_string(&mut reader, "Wide").unwrap(),
            "猫"
        );
        assert_eq!(reader.remaining(), 0);
    }

    #[test]
    fn recognizes_blueprint_k2_and_comment_node_classes() {
        assert!(is_blueprint_graph_node_class(
            "/Script/BlueprintGraph.K2Node_CallFunction"
        ));
        assert!(is_blueprint_graph_node_class(
            "/Script/Engine.EdGraphNode_Comment"
        ));
        assert!(!is_blueprint_graph_node_class("/Script/Engine.Blueprint"));
    }

    #[test]
    fn accepts_only_the_verified_blueprint_saved_revisions() {
        for ue5 in BLUEPRINT_PACKAGE_VERSIONS {
            let versions = crate::version::VersionContext {
                ue4: crate::version::VersionContext::LATEST_SUPPORTED_UE4,
                ue5,
                ..crate::version::VersionContext::default()
            };
            assert!(supports_blueprint_graph_package_version(&versions));
        }

        for (ue4, ue5) in [(521, 1018), (522, 999), (522, 1019)] {
            let versions = crate::version::VersionContext {
                ue4,
                ue5,
                ..crate::version::VersionContext::default()
            };
            assert!(!supports_blueprint_graph_package_version(&versions));
        }
    }

    #[test]
    fn rejects_absurd_datatable_row_count_before_allocating_rows() {
        let mut export_bytes = write_datatable_export(0, &[], &[]);
        const DATATABLE_ROW_COUNT_OFFSET: usize = 1 + 8 + 4;
        export_bytes[DATATABLE_ROW_COUNT_OFFSET..DATATABLE_ROW_COUNT_OFFSET + 4]
            .copy_from_slice(&i32::MAX.to_le_bytes());

        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/DT_Test.DT_Test",
            "/Script/Engine.DataTable",
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let error = DataTableDecoder
            .decode(&export, &context)
            .expect_err("absurd row count");

        assert_eq!(error.kind(), AssetErrorKind::MalformedData);
        assert!(error.message().contains("Rows.Count"));
        assert!(error.message().contains("exceeds element limit"));

        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let generated_error = decode_modeled_export(&export, &generated_context)
            .expect_err("generated path rejects absurd row count");
        assert_eq!(generated_error.kind(), error.kind());
        assert_eq!(generated_error.message(), error.message());
    }

    fn decode_datatable(
        export_bytes: Vec<u8>,
        package: Package,
        export: Export,
    ) -> DecodedDataTable {
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };
        let DecodedAsset::DataTable(datatable) = DataTableDecoder
            .decode(&export, &context)
            .expect("decode datatable")
        else {
            panic!("expected DataTable decode");
        };
        datatable
    }

    fn write_curvetable_export(
        none_name_index: i32,
        root_properties: &[u8],
        mode: u8,
        rows: &[(i32, &[u8])],
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.push(0); // class serialization-control extensions
        bytes.extend_from_slice(root_properties);
        write_property_terminator(&mut bytes, none_name_index);
        push_i32(&mut bytes, 0); // UObject export footer
        push_i32(&mut bytes, i32::try_from(rows.len()).expect("fits in i32"));
        bytes.push(mode);
        for (name_index, row_properties) in rows {
            push_i32(&mut bytes, *name_index);
            push_i32(&mut bytes, 0);
            bytes.extend_from_slice(row_properties);
            write_property_terminator(&mut bytes, none_name_index);
        }
        bytes
    }

    fn decode_curve_table(
        export_bytes: &[u8],
        package: &Package,
        export: &Export,
        schemas: &dyn SchemaProvider,
    ) -> DecodedCurveTable {
        let context = AssetDecodeContext {
            property_filter: None,
            source: export_bytes,
            package,
            schemas,
        };
        let DecodedAsset::CurveTable(curve_table) = CurveTableDecoder
            .decode(export, &context)
            .expect("decode curve table")
        else {
            panic!("expected CurveTable decode");
        };
        curve_table
    }

    fn write_stringtable_export(
        none_name_index: i32,
        namespace: &str,
        entries: &[(&str, &str)],
        metadata_count: i32,
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.push(0); // class serialization-control extensions
        write_property_terminator(&mut bytes, none_name_index);
        push_i32(&mut bytes, 0); // UObject export footer
        push_fstring(&mut bytes, namespace);
        push_i32(
            &mut bytes,
            i32::try_from(entries.len()).expect("fits in i32"),
        );
        for (key, source) in entries {
            push_fstring(&mut bytes, key);
            push_fstring(&mut bytes, source);
        }
        push_i32(&mut bytes, metadata_count);
        bytes
    }

    fn decode_string_table(
        export_bytes: Vec<u8>,
        package: Package,
        export: Export,
    ) -> DecodedStringTable {
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };
        let DecodedAsset::StringTable(string_table) = StringTableDecoder
            .decode(&export, &context)
            .expect("decode string table")
        else {
            panic!("expected StringTable decode");
        };
        string_table
    }

    /// Builds a `DisplayNameMap` (`TMap<FName, FText>`) tagged property whose
    /// keys are qualified enum-entry FNames and values are display strings.
    fn write_display_name_map_property(
        bytes: &mut Vec<u8>,
        name_index: i32,
        map_type_index: i32,
        name_type_index: i32,
        text_type_index: i32,
        entries: &[(i32, &str)],
    ) {
        let mut payload = Vec::new();
        push_i32(&mut payload, 0); // KeysToRemove
        push_i32(
            &mut payload,
            i32::try_from(entries.len()).expect("fits in i32"),
        );
        for (entry_name_index, display_name) in entries {
            push_i32(&mut payload, *entry_name_index); // FName index
            push_i32(&mut payload, 0); // FName number
            push_i32(&mut payload, 0); // FText flags
            payload.push(0); // FText history type (Base)
            push_fstring(&mut payload, ""); // namespace
            push_fstring(&mut payload, ""); // key
            push_fstring(&mut payload, display_name); // source string
        }
        write_property_tag(
            bytes,
            name_index,
            &TypeParam {
                type_index: map_type_index,
                parameters: vec![
                    TypeParam {
                        type_index: name_type_index,
                        parameters: Vec::new(),
                    },
                    TypeParam {
                        type_index: text_type_index,
                        parameters: Vec::new(),
                    },
                ],
            },
            0,
            &payload,
        );
    }

    /// Builds a synthetic `UUserDefinedEnum` export: extensions byte, optional
    /// tagged properties, terminator, zero UObject footer, then the `UEnum` tail
    /// (`int32 Num`, `Num` × (`FName`, `int64`), `uint8 CppForm`).
    fn write_userdefinedenum_export(
        none_name_index: i32,
        properties: &[u8],
        entries: &[(i32, i64)],
        cpp_form: u8,
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.push(0); // class serialization-control extensions
        bytes.extend_from_slice(properties);
        write_property_terminator(&mut bytes, none_name_index);
        push_i32(&mut bytes, 0); // UObject export footer
        push_i32(
            &mut bytes,
            i32::try_from(entries.len()).expect("fits in i32"),
        );
        for (name_index, value) in entries {
            push_i32(&mut bytes, *name_index); // FName index
            push_i32(&mut bytes, 0); // FName number
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.push(cpp_form);
        bytes
    }

    fn decode_enum(
        export_bytes: &[u8],
        package: &Package,
        export: &Export,
        schemas: &dyn SchemaProvider,
    ) -> DecodedEnum {
        let context = AssetDecodeContext {
            property_filter: None,
            source: export_bytes,
            package,
            schemas,
        };
        let Some(DecodedAsset::Enum(decoded_enum)) =
            decode_export(export, &context).expect("decode enum")
        else {
            panic!("expected Enum decode");
        };
        decoded_enum
    }

    #[test]
    fn decodes_minimal_datatable_with_one_scalar_row() {
        let mut row_properties = Vec::new();
        write_int_property_tag(&mut row_properties, 2, 1, 4243);
        let export_bytes = write_datatable_export(0, &[], &[(3, row_properties.as_slice())]);
        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/DT_Test.DT_Test",
            "/Script/Engine.DataTable",
        );

        let datatable = decode_datatable(export_bytes, package, export);

        assert_eq!(datatable.kind, DataTableKind::Plain);
        assert!(datatable.parent_tables.is_empty());
        assert_eq!(datatable.rows.len(), 1);
        assert_eq!(datatable.object_path.as_str(), "/Game/Test/DT_Test.DT_Test");
        assert!(datatable.row_struct.is_none());
        let row = &datatable.rows[0];
        assert_eq!(row.name, name_ref(3, 0));
        let value = &row.properties.records[0].value;
        assert_eq!(value, &PropertyValue::Int(4243));
    }

    #[test]
    fn generic_uobject_retains_binary_tail_instead_of_failing() {
        // A class with a binary tail after its tagged properties (e.g. StaticMesh)
        // must still decode: properties surfaced, tail retained as a raw span.
        let mut properties = Vec::new();
        write_int_property_tag(&mut properties, 2, 1, 7);
        let mut export_bytes = write_uobject_export(0, &properties);
        let tail = [0xAB_u8; 94];
        export_bytes.extend_from_slice(&tail);

        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/SM_Test.SM_Test",
            "/Script/Engine.StaticMesh",
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let Some(DecodedAsset::UObject(object)) =
            decode_export(&export, &context).expect("decode should not fail on a binary tail")
        else {
            panic!("expected a generic UObject decode");
        };
        assert_eq!(object.tail.len(), 94);
        assert!(object.object_guid.is_none());
        assert_eq!(object.class_path.as_str(), "/Script/Engine.StaticMesh");
        assert_eq!(object.properties.records[0].value, PropertyValue::Int(7));
    }

    #[test]
    fn generic_decode_rejects_k2_nodes_outside_the_graph_revision_window() {
        let export_bytes = write_uobject_export(0, &[]);
        let mut package = test_package(vec!["None".into()]);
        package.summary.versions.ue5 = 1019;
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/BP_Test.BP_Test:EventGraph.K2Node_CallFunction_0",
            "/Script/BlueprintGraph.K2Node_CallFunction",
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let error = decode_export(&export, &context).expect_err("unsupported graph revision");
        assert_eq!(error.kind(), AssetErrorKind::UnsupportedVersion);
    }

    #[test]
    fn binary_only_exports_are_skipped_instead_of_failing_the_tagged_stream() {
        // The saved head of a landscape edge-fixup snapshot: no tag, a negative "name index".
        let mut export_bytes = vec![0x00, 0x02, 0x00, 0x00, 0xb0, 0x0f, 0x00, 0x00];
        export_bytes.extend_from_slice(&[0x7f, 0xec, 0x86, 0x7f].repeat(8));
        let package = test_package(vec!["None".into()]);
        let fixup_class = "/Script/Landscape.LandscapeHeightmapTextureEdgeFixup";
        let path =
            "/Game/L.L:PersistentLevel.Proxy.Heightmap_0.LandscapeHeightmapTextureEdgeFixup_0";
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        assert!(is_binary_only_export_class(fixup_class));
        assert!(!is_generic_uobject_class(fixup_class));
        let export = test_export(export_bytes.len() as u64, path, fixup_class);
        assert!(decode_export(&export, &context).expect("skipped").is_none());
        assert!(
            decode_modeled_export(&export, &context)
                .expect("skipped")
                .is_none()
        );

        // The same bytes under an ordinary class still report the broken stream.
        let export = test_export(
            export_bytes.len() as u64,
            path,
            "/Script/Landscape.LandscapeComponent",
        );
        assert!(decode_export(&export, &context).is_err());
    }

    fn write_anim_sequence_export(raw_track_count: i32, serialize_compressed_data: u32) -> Vec<u8> {
        let mut bytes = write_uobject_export(0, &[]);
        push_i32(&mut bytes, 0); // UObject object-guid footer
        for word in [0x1122_3344_u32, 0x5566_7788, 0x99aa_bbcc, 0xddee_ff00] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.push(0); // FStripDataFlags.GlobalStripFlags
        bytes.push(0); // FStripDataFlags.ClassStripFlags
        push_i32(&mut bytes, raw_track_count);
        bytes.extend_from_slice(&serialize_compressed_data.to_le_bytes());
        bytes
    }

    #[test]
    fn anim_sequence_decoder_consumes_the_uncooked_ue57_native_trailer() {
        let export_bytes = write_anim_sequence_export(0, 0);
        let package = test_package(vec!["None".into()]);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/A_Test.A_Test",
            ANIM_SEQUENCE_CLASS,
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let Some(DecodedAsset::AnimSequence(sequence)) =
            decode_export(&export, &context).expect("AnimSequence should decode")
        else {
            panic!("expected an AnimSequence decode");
        };
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let Some(DecodedAsset::AnimSequence(generated)) =
            decode_modeled_export(&export, &generated_context)
                .expect("source-modeled AnimSequence should decode")
        else {
            panic!("expected a source-modeled AnimSequence decode");
        };
        assert_eq!(generated, sequence);

        assert_eq!(sequence.object_path.as_str(), "/Game/Test/A_Test.A_Test");
        assert_eq!(sequence.skeleton_guid.a, 0x1122_3344);
        assert_eq!(sequence.skeleton_guid.d, 0xddee_ff00);
        assert_eq!(sequence.global_strip_flags, 0);
        assert_eq!(sequence.class_strip_flags, 0);
        assert_eq!(sequence.legacy_raw_track_count, 0);
        assert!(!sequence.serialized_compressed_data);
        assert!(sequence.object_guid.is_none());
    }

    #[test]
    fn anim_sequence_decoder_rejects_compressed_payloads_at_the_uncooked_boundary() {
        let export_bytes = write_anim_sequence_export(0, 1);
        let package = test_package(vec!["None".into()]);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/A_Test.A_Test",
            ANIM_SEQUENCE_CLASS,
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let error = decode_export(&export, &context).expect_err("compressed data is unsupported");
        assert_eq!(error.kind(), AssetErrorKind::UnsupportedCapability);
        assert!(error.message().contains("compressed animation data"));

        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let generated = decode_modeled_export(&export, &generated_context)
            .expect_err("source-modeled compressed data is unsupported");
        assert_eq!(generated.kind(), error.kind());
        assert_eq!(generated.message(), error.message());
    }

    #[test]
    fn source_modeled_anim_sequence_preserves_supported_error_boundaries() {
        let mut trailing = write_anim_sequence_export(0, 0);
        trailing.push(0xff);
        let cases = [
            write_anim_sequence_export(-1, 0),
            write_anim_sequence_export(1, 0),
            write_anim_sequence_export(0, 2),
            trailing,
        ];
        for export_bytes in cases {
            let package = test_package(vec!["None".into()]);
            let export = test_export(
                export_bytes.len() as u64,
                "/Game/Test/A_Test.A_Test",
                ANIM_SEQUENCE_CLASS,
            );
            let legacy_schemas = EmptySchemas;
            let legacy_context = AssetDecodeContext {
                property_filter: None,
                source: &export_bytes,
                package: &package,
                schemas: &legacy_schemas,
            };
            let generated_context = AssetDecodeContext {
                property_filter: None,
                source: &export_bytes,
                package: &package,
                schemas: embedded_source_model(),
            };

            let legacy = AnimSequenceDecoder
                .decode(&export, &legacy_context)
                .expect_err("legacy path rejects unsupported animation data");
            let generated = decode_modeled_export(&export, &generated_context)
                .expect_err("source-modeled path rejects unsupported animation data");
            assert_eq!(generated.kind(), legacy.kind());
            assert_eq!(generated.message(), legacy.message());
        }
    }

    #[test]
    fn decodes_the_real_ue57_anim_sequence_fixture() {
        let bytes = include_bytes!(
            "../../../fixtures/unreal-project/Content/Fixture/Animation/A_FixtureMotion.uasset"
        );
        let package = Package::parse(bytes).expect("parse animation fixture package");
        let export = package
            .exports
            .iter()
            .find(|export| {
                export.class_path.as_ref().map(ObjectPath::as_str) == Some(ANIM_SEQUENCE_CLASS)
            })
            .expect("AnimSequence export");
        let context = AssetDecodeContext {
            property_filter: None,
            source: bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let Some(DecodedAsset::AnimSequence(sequence)) =
            decode_export(export, &context).expect("decode real AnimSequence")
        else {
            panic!("expected an AnimSequence decode");
        };
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let Some(DecodedAsset::AnimSequence(generated)) =
            decode_modeled_export(export, &generated_context)
                .expect("source-modeled real AnimSequence decode")
        else {
            panic!("expected a source-modeled AnimSequence decode");
        };
        assert_eq!(generated, sequence);

        assert!(!sequence.skeleton_guid.is_zero());
        assert_eq!(sequence.global_strip_flags, 0);
        assert_eq!(sequence.class_strip_flags, 0);
        assert_eq!(sequence.legacy_raw_track_count, 0);
        assert!(!sequence.serialized_compressed_data);
        assert!(sequence.object_guid.is_none());
        assert!(sequence.properties.records.iter().any(|record| {
            package.resolve_name_str(record.name) == Some("SequenceLength")
                && record.value == PropertyValue::Float(2.0)
        }));
    }

    #[test]
    fn skeleton_decoder_parses_reference_skeleton_bones() {
        // USkeleton tail = object-guid footer, then FReferenceSkeleton:
        // i32 count, then per bone (FName Name, i32 ParentIndex, FString ExportName).
        let bone_names = vec!["None".to_string(), "root".to_string(), "child".to_string()];
        let mut export_bytes = write_uobject_export(0, &[]);
        push_i32(&mut export_bytes, 0); // object-guid footer (no guid)
        push_i32(&mut export_bytes, 2); // bone count
        push_i32(&mut export_bytes, 1); // bone[0].Name -> "root"
        push_i32(&mut export_bytes, 0); // bone[0].Name.Number
        push_i32(&mut export_bytes, -1); // bone[0].ParentIndex (root)
        push_fstring(&mut export_bytes, "root");
        push_i32(&mut export_bytes, 2); // bone[1].Name -> "child"
        push_i32(&mut export_bytes, 0);
        push_i32(&mut export_bytes, 0); // bone[1].ParentIndex -> root
        push_fstring(&mut export_bytes, "child");
        let pose_offset = export_bytes.len();
        push_i32(&mut export_bytes, 2); // reference pose count
        for _ in 0..2 {
            for component in [0_f64, 0., 0., 1., 0., 0., 0., 1., 1., 1.] {
                export_bytes.extend_from_slice(&component.to_le_bytes());
            }
        }
        push_i32(&mut export_bytes, 2); // raw name-to-index map
        for (name, index) in [(1, 0), (2, 1)] {
            push_i32(&mut export_bytes, name);
            push_i32(&mut export_bytes, 0);
            push_i32(&mut export_bytes, index);
        }
        export_bytes.extend_from_slice(&[1, 2, 3, 4]); // later native tail

        let package = test_package(bone_names);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/SKEL_Test.SKEL_Test",
            SKELETON_CLASS,
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let Some(DecodedAsset::Skeleton(skeleton)) =
            decode_export(&export, &context).expect("skeleton should decode")
        else {
            panic!("expected a Skeleton decode");
        };
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let Some(DecodedAsset::Skeleton(generated)) =
            decode_modeled_export(&export, &generated_context)
                .expect("generated Skeleton should decode")
        else {
            panic!("expected a generated Skeleton decode");
        };
        assert_eq!(generated, skeleton);
        assert!(skeleton.reference_pose.is_some());
        assert_eq!(skeleton.tail.len(), 4);
        for (offset, value) in [(pose_offset, 1_i32), (export_bytes.len() - 8, 99)] {
            let mut malformed = export_bytes.clone();
            malformed[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            let context = AssetDecodeContext {
                property_filter: None,
                source: &malformed,
                package: &package,
                schemas: embedded_source_model(),
            };
            assert!(decode_export(&export, &context).is_err());
        }
        for end in [pose_offset, pose_offset + 4, pose_offset + 80] {
            let mut truncated_export = export.clone();
            truncated_export.serial_size = end as u64;
            let context = AssetDecodeContext {
                property_filter: None,
                source: &export_bytes[..end],
                package: &package,
                schemas: embedded_source_model(),
            };
            assert!(decode_export(&truncated_export, &context).is_err());
        }
        assert_eq!(skeleton.bones.len(), 2);
        assert_eq!(skeleton.bones[0].parent_index, -1);
        assert_eq!(skeleton.bones[1].parent_index, 0);
        assert_eq!(
            package.resolve_name(skeleton.bones[0].name).as_deref(),
            Some("root")
        );
        assert_eq!(
            package.resolve_name(skeleton.bones[1].name).as_deref(),
            Some("child")
        );
    }

    #[test]
    fn generated_and_legacy_real_skeleton_semantics_are_identical() {
        let bytes = include_bytes!(
            "../../../fixtures/unreal-project/Content/Fixture/Animation/SK_Fixture.uasset"
        );
        let package = Package::parse(bytes).expect("parse skeleton fixture package");
        let export = package
            .exports
            .iter()
            .find(|export| {
                export.class_path.as_ref().map(ObjectPath::as_str) == Some(SKELETON_CLASS)
            })
            .expect("Skeleton export");
        let legacy_schemas = EmptySchemas;
        let legacy_context = AssetDecodeContext {
            property_filter: None,
            source: bytes,
            package: &package,
            schemas: &legacy_schemas,
        };
        let Some(DecodedAsset::Skeleton(legacy)) =
            decode_export(export, &legacy_context).expect("legacy Skeleton decode")
        else {
            panic!("expected legacy Skeleton decode");
        };
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let Some(DecodedAsset::Skeleton(generated)) =
            decode_modeled_export(export, &generated_context)
                .expect("source-modeled Skeleton decode")
        else {
            panic!("expected source-modeled Skeleton decode");
        };

        assert_eq!(generated, legacy);
        assert!(!generated.bones.is_empty());
    }

    #[test]
    fn source_modeled_skeleton_preserves_negative_bone_count_error() {
        let mut export_bytes = write_uobject_export(0, &[]);
        push_i32(&mut export_bytes, 0); // object-guid footer
        push_i32(&mut export_bytes, -1); // invalid bone count
        let package = test_package(vec!["None".into()]);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/SKEL_Test.SKEL_Test",
            SKELETON_CLASS,
        );
        let legacy_schemas = EmptySchemas;
        let legacy_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &legacy_schemas,
        };
        let legacy = SkeletonDecoder
            .decode(&export, &legacy_context)
            .expect_err("legacy path rejects negative bone count");
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let generated = decode_modeled_export(&export, &generated_context)
            .expect_err("generated path rejects negative bone count");
        assert_eq!(generated.kind(), legacy.kind());
        assert_eq!(generated.message(), legacy.message());
    }

    #[test]
    fn asset_import_data_skips_leading_json_before_property_stream() {
        // UAssetImportData subclasses serialize a JSON FString before their tagged
        // properties. The decoder must consume it so the property stream aligns.
        let mut properties = Vec::new();
        write_int_property_tag(&mut properties, 2, 1, 9);
        let mut export_bytes = Vec::new();
        push_fstring(&mut export_bytes, "{\"SourceData\":[]}");
        export_bytes.extend_from_slice(&write_uobject_export(0, &properties));

        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/SM_Test.SM_Test.FbxStaticMeshImportData_0",
            "/Script/UnrealEd.FbxStaticMeshImportData",
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let Some(DecodedAsset::UObject(object)) = decode_export(&export, &context)
            .expect("import-data export with a leading JSON blob should decode")
        else {
            panic!("expected a generic UObject decode");
        };
        assert_eq!(object.properties.records[0].value, PropertyValue::Int(9));
    }

    #[test]
    fn generic_uobject_consumes_zero_footer_without_tail() {
        // A plain property object (no class tail) still consumes its canonical
        // zero object-guid footer and reports an empty tail.
        let mut properties = Vec::new();
        write_int_property_tag(&mut properties, 2, 1, 7);
        let mut export_bytes = write_uobject_export(0, &properties);
        push_i32(&mut export_bytes, 0); // canonical zero object-guid footer

        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/O_Test.O_Test",
            "/Script/Engine.SomePlainObject",
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let Some(DecodedAsset::UObject(object)) = decode_export(&export, &context).expect("decode")
        else {
            panic!("expected a generic UObject decode");
        };
        assert_eq!(object.tail.len(), 0);
        assert!(object.object_guid.is_none());
    }

    #[test]
    fn decodes_datatable_row_struct_from_root_object_ref() {
        let mut root_properties = Vec::new();
        // Import index 0 serializes as package index -1.
        write_object_property_tag(&mut root_properties, 5, 4, -1);

        let mut package = test_package(names());
        package.imports.push(test_import(
            "/Script/E2EFixtures.E2EFixtureScalarsRow",
            "/Script/CoreUObject.ScriptStruct",
            6,
            Some(7),
        ));

        let export_bytes = write_datatable_export(0, &root_properties, &[]);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/DT_Test.DT_Test",
            "/Script/Engine.DataTable",
        );

        let datatable = decode_datatable(export_bytes, package, export);

        assert_eq!(
            datatable.row_struct.as_ref().map(ObjectPath::as_str),
            Some("/Script/E2EFixtures.E2EFixtureScalarsRow")
        );
        assert!(datatable.rows.is_empty());
    }

    #[test]
    fn rejects_invalid_datatable_object_guid_marker() {
        let mut export_bytes = write_datatable_export(0, &[], &[]);
        // Layout: u8 extensions, None terminator (8 bytes), then i32 object-guid marker.
        let marker_offset = 1 + 8;
        export_bytes[marker_offset] = 2;

        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/DT_Test.DT_Test",
            "/Script/Engine.DataTable",
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let error = DataTableDecoder
            .decode(&export, &context)
            .expect_err("invalid marker");
        assert_eq!(error.kind(), AssetErrorKind::MalformedData);
        assert!(error.message().contains("object-guid footer marker"));
    }

    #[test]
    fn decodes_datatable_object_guid_before_rows() {
        let mut export_bytes = write_datatable_export(0, &[], &[]);
        let marker_offset = 1 + 8;
        export_bytes[marker_offset] = 1;
        export_bytes.splice(marker_offset + 4..marker_offset + 4, 1_u8..=16);

        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/DT_Test.DT_Test",
            "/Script/Engine.DataTable",
        );

        let datatable = decode_datatable(export_bytes, package, export);

        assert!(datatable.object_guid.is_some());
        assert!(datatable.rows.is_empty());
    }

    #[test]
    fn rejects_trailing_datatable_export_bytes() {
        let mut export_bytes = write_datatable_export(0, &[], &[]);
        export_bytes.push(0xFF);

        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/DT_Test.DT_Test",
            "/Script/Engine.DataTable",
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let error = DataTableDecoder
            .decode(&export, &context)
            .expect_err("trailing bytes");
        assert_eq!(error.kind(), AssetErrorKind::MalformedData);
        assert!(error.message().contains("trailing bytes"));
    }

    #[test]
    fn decodes_composite_datatable_parent_tables() {
        let mut root_properties = Vec::new();
        write_object_property_tag(&mut root_properties, 5, 4, -1);
        write_object_array_property_tag(&mut root_properties, 9, 8, 4, &[-2, -3]);

        let mut package = test_package(names());
        package.imports.push(test_import(
            "/Script/E2EFixtures.E2EFixtureScalarsRow",
            "/Script/CoreUObject.ScriptStruct",
            6,
            Some(7),
        ));
        package.imports.push(test_import(
            "/Game/E2EFixture/Data/DT_Scalars.DT_Scalars",
            "/Script/Engine.DataTable",
            10,
            Some(12),
        ));
        package.imports.push(test_import(
            "/Game/E2EFixture/Data/DT_Scalars2.DT_Scalars2",
            "/Script/Engine.DataTable",
            11,
            Some(12),
        ));

        let export_bytes = write_datatable_export(0, &root_properties, &[]);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/E2EFixture/Data/CDT_E2EFixture.CDT_E2EFixture",
            "/Script/Engine.CompositeDataTable",
        );

        let datatable = decode_datatable(export_bytes, package, export);

        assert_eq!(datatable.kind, DataTableKind::Composite);
        assert_eq!(datatable.parent_tables.len(), 2);
        assert!(
            datatable
                .parent_tables
                .iter()
                .any(|path| path.as_str().contains("DT_Scalars")),
            "expected DT_Scalars parent, got {:?}",
            datatable.parent_tables
        );
        assert!(
            datatable
                .parent_tables
                .iter()
                .any(|path| path.as_str().contains("DT_Scalars2")),
            "expected DT_Scalars2 parent, got {:?}",
            datatable.parent_tables
        );
    }

    #[test]
    fn decodes_rich_curve_table_keys() {
        let mut keys_payload = Vec::new();
        push_i32(&mut keys_payload, 1);
        keys_payload.push(3); // RCIM_Cubic
        keys_payload.push(2); // RCTM_Break
        keys_payload.push(3); // RCTWM_WeightedBoth
        push_f32(&mut keys_payload, 1.5);
        push_f32(&mut keys_payload, 42.25);
        push_f32(&mut keys_payload, -0.5);
        push_f32(&mut keys_payload, 0.25);
        push_f32(&mut keys_payload, 0.75);
        push_f32(&mut keys_payload, 0.5);

        let mut curve_properties = Vec::new();
        write_property_tag(
            &mut curve_properties,
            14,
            &TypeParam {
                type_index: 13,
                parameters: Vec::new(),
            },
            0,
            &keys_payload,
        );

        let export_bytes = write_curvetable_export(0, &[], 2, &[(3, curve_properties.as_slice())]);
        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/CT_Test.CT_Test",
            CURVETABLE_CLASS,
        );

        let empty_schemas = EmptySchemas;
        let legacy = decode_curve_table(&export_bytes, &package, &export, &empty_schemas);
        let generated =
            decode_curve_table(&export_bytes, &package, &export, embedded_source_model());
        assert_eq!(generated, legacy);
        let curve_table = generated;

        assert_eq!(curve_table.mode, CurveTableMode::RichCurves);
        assert_eq!(curve_table.rows.len(), 1);
        assert_eq!(curve_table.rows[0].name, name_ref(3, 0));
        assert_eq!(
            curve_table.rows[0].keys,
            vec![CurveKey::Rich(RichCurveKey {
                interp_mode: 3,
                tangent_mode: 2,
                tangent_weight_mode: 3,
                time: 1.5,
                value: 42.25,
                arrive_tangent: -0.5,
                arrive_tangent_weight: 0.25,
                leave_tangent: 0.75,
                leave_tangent_weight: 0.5,
            })]
        );
    }

    /// Before UE 5.4 an array of structs saves a tag between its count and its first element.
    #[test]
    fn decodes_curve_keys_saved_with_legacy_property_tags() {
        let keys = |bytes: &[u8]| {
            let package = Package::parse(bytes).unwrap();
            let export = package
                .exports
                .iter()
                .find(|export| {
                    export
                        .class_path
                        .as_ref()
                        .is_some_and(|class| class.as_str() == CURVETABLE_CLASS)
                })
                .unwrap();
            let decode = |schemas| {
                let context = AssetDecodeContext {
                    property_filter: None,
                    source: bytes,
                    package: &package,
                    schemas,
                };
                match decode_export(export, &context).unwrap() {
                    Some(DecodedAsset::CurveTable(table)) => table,
                    _ => panic!("curve table"),
                }
            };
            let table = decode(embedded_source_model());
            assert_eq!(table, decode(&EmptySchemas));
            table
                .rows
                .into_iter()
                .map(|row| (package.resolve_name(row.name).unwrap(), row.keys))
                .collect::<Vec<_>>()
        };
        let expected = [
            ("Health", [100.0, 110.5, 125.0, 200.0]),
            ("Speed", [1.0, 1.5, 2.0, 4.0]),
            ("Empty_1", [0.0; 4]),
        ];
        let times = [0.0, 1.0, 2.5, 10.0];

        let simple = keys(include_bytes!(
            "../../../fixtures/curve-tables/4.27/CT_Simple.uasset"
        ));
        let rich = keys(include_bytes!(
            "../../../fixtures/curve-tables/4.27/CT_Rich.uasset"
        ));
        assert_eq!((simple.len(), rich.len()), (3, 3));
        for (row, (name, values)) in expected.into_iter().enumerate() {
            let points = times.into_iter().zip(values);
            assert_eq!(simple[row].0, name);
            assert_eq!(
                simple[row].1,
                points
                    .clone()
                    .map(|(time, value)| CurveKey::Simple(SimpleCurveKey { time, value }))
                    .collect::<Vec<_>>()
            );
            assert_eq!(rich[row].0, name);
            assert_eq!(
                rich[row]
                    .1
                    .iter()
                    .map(|key| match key {
                        CurveKey::Rich(key) => (key.interp_mode, key.time, key.value),
                        CurveKey::Simple(_) => panic!("rich key"),
                    })
                    .collect::<Vec<_>>(),
                points
                    .map(|(time, value)| (2, time, value))
                    .collect::<Vec<_>>()
            );
        }
        // Unreal's own tangents, from the last fields of a key.
        let CurveKey::Rich(key) = &rich[1].1[2] else {
            panic!("rich key");
        };
        assert_eq!(key.arrive_tangent, key.leave_tangent);
        assert!((key.leave_tangent - 0.277_777_8).abs() < 1e-6);
    }

    /// Replaces the first `old` in the UE 4.27 table with simple curves and checks that it no longer
    /// decodes.
    fn assert_damaged_curve_table_is_malformed(old: &[u8], new: &[u8]) {
        let mut bytes =
            include_bytes!("../../../fixtures/curve-tables/4.27/CT_Simple.uasset").to_vec();
        let at = bytes
            .windows(old.len())
            .position(|window| window == old)
            .unwrap();
        bytes[at..at + new.len()].copy_from_slice(new);
        let package = Package::parse(&bytes).unwrap();
        for schemas in [
            embedded_source_model() as &dyn SchemaProvider,
            &EmptySchemas,
        ] {
            let context = AssetDecodeContext {
                property_filter: None,
                source: &bytes,
                package: &package,
                schemas,
            };
            let errors = package
                .exports
                .iter()
                .filter_map(|export| decode_export(export, &context).err())
                .collect::<Vec<_>>();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].kind(), AssetErrorKind::MalformedData);
        }
    }

    #[test]
    fn curve_keys_of_another_struct_are_not_read_as_curve_keys() {
        assert_damaged_curve_table_is_malformed(b"SimpleCurveKey\0", b"Strang");
    }

    #[test]
    fn curve_keys_in_an_array_of_another_type_are_not_read() {
        let package = Package::parse(include_bytes!(
            "../../../fixtures/curve-tables/4.27/CT_Simple.uasset"
        ))
        .unwrap();
        let name = |text: &str| {
            let index = package.names.iter().position(|name| name == text).unwrap();
            [i32::try_from(index).unwrap().to_le_bytes(), [0; 4]].concat()
        };
        let array = name("ArrayProperty");
        // The size of four keys with their count and tag, the array index and the element type.
        let size = 4 + 49 + 4 * 8_i32;
        let tag = [&array[..], &size.to_le_bytes(), &[0; 4]].concat();
        assert_damaged_curve_table_is_malformed(
            &[&tag[..], &name("StructProperty")].concat(),
            &[&tag[..], &array].concat(),
        );
    }

    #[test]
    fn source_modeled_curve_table_preserves_malformed_row_checks() {
        let mut export_bytes = write_curvetable_export(0, &[], 0, &[]);
        const ROW_COUNT_OFFSET: usize = 1 + 8 + 4;
        export_bytes[ROW_COUNT_OFFSET..ROW_COUNT_OFFSET + 4]
            .copy_from_slice(&(-1_i32).to_le_bytes());
        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/CT_Bad.CT_Bad",
            CURVETABLE_CLASS,
        );
        let legacy_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };
        let legacy = CurveTableDecoder
            .decode(&export, &legacy_context)
            .expect_err("legacy path rejects negative rows");
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let generated = decode_modeled_export(&export, &generated_context)
            .expect_err("generated path rejects negative rows");

        assert_eq!(generated.kind(), legacy.kind());
        assert_eq!(generated.message(), legacy.message());
    }

    #[test]
    fn decodes_string_table_entries() {
        let export_bytes = write_stringtable_export(
            0,
            "ST_Simple",
            &[
                ("HELLO", "Hello from string table"),
                ("FAREWELL", "Goodbye from string table"),
            ],
            0,
        );
        let package = test_package(vec!["None".into()]);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/ST_Simple.ST_Simple",
            STRINGTABLE_CLASS,
        );

        let string_table = decode_string_table(export_bytes, package, export);

        assert_eq!(
            string_table.object_path.as_str(),
            "/Game/Test/ST_Simple.ST_Simple"
        );
        assert_eq!(string_table.namespace, "ST_Simple");
        assert_eq!(
            string_table.entries,
            vec![
                StringTableEntry {
                    key: "HELLO".to_owned(),
                    source: "Hello from string table".to_owned(),
                    dev_notes: String::new(),
                },
                StringTableEntry {
                    key: "FAREWELL".to_owned(),
                    source: "Goodbye from string table".to_owned(),
                    dev_notes: String::new(),
                },
            ]
        );
    }

    #[test]
    fn embedded_and_legacy_string_table_semantics_are_identical() {
        let export_bytes =
            write_stringtable_export(0, "ST_Simple", &[("HELLO", "Hello from string table")], 0);
        let package = test_package(vec!["None".into()]);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/ST_Simple.ST_Simple",
            STRINGTABLE_CLASS,
        );
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let legacy_schemas = EmptySchemas;
        let legacy_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &legacy_schemas,
        };

        let Some(DecodedAsset::StringTable(generated)) =
            decode_modeled_export(&export, &generated_context).expect("generated decode")
        else {
            panic!("expected generated StringTable");
        };
        let Some(DecodedAsset::StringTable(legacy)) =
            decode_export(&export, &legacy_context).expect("legacy decode")
        else {
            panic!("expected legacy StringTable");
        };
        assert_eq!(generated, legacy);
    }

    #[test]
    fn metadata_maps_preserve_names_empty_values_and_unattached_keys() {
        let mut bytes = write_stringtable_export(0, "Test", &[], 2);
        push_fstring(&mut bytes, "OnlyMetadata");
        push_i32(&mut bytes, 1);
        push_i32(&mut bytes, 1);
        push_i32(&mut bytes, 0);
        push_fstring(&mut bytes, "");
        push_fstring(&mut bytes, "EmptyMap");
        push_i32(&mut bytes, 0);
        let package = test_package(vec!["None".into(), "Comment".into()]);
        let export = test_export(
            bytes.len() as u64,
            "/Game/Test/ST_Test.ST_Test",
            STRINGTABLE_CLASS,
        );
        let decode = |schemas: &dyn SchemaProvider| {
            let context = AssetDecodeContext {
                property_filter: None,
                source: &bytes,
                package: &package,
                schemas,
            };
            let Some(DecodedAsset::StringTable(table)) = decode_export(&export, &context).unwrap()
            else {
                panic!("StringTable");
            };
            table
        };
        let generated = decode(embedded_source_model());
        assert_eq!(generated, decode(&EmptySchemas));
        assert_eq!(generated.metadata["OnlyMetadata"]["Comment"], "");
        assert!(generated.metadata["EmptyMap"].is_empty());
        assert!(generated.entries.is_empty());

        for end in 0..bytes.len() {
            let export = test_export(end as u64, "/Game/Test/ST_Test.ST_Test", STRINGTABLE_CLASS);
            for schemas in [
                &EmptySchemas as &dyn SchemaProvider,
                embedded_source_model(),
            ] {
                let context = AssetDecodeContext {
                    property_filter: None,
                    source: &bytes[..end],
                    package: &package,
                    schemas,
                };
                assert!(
                    !matches!(decode_export(&export, &context), Ok(Some(_))),
                    "decoded a truncated export at {end}"
                );
            }
        }
        let no_metadata_name = test_package(vec!["None".into()]);
        let context = AssetDecodeContext {
            property_filter: None,
            source: &bytes,
            package: &no_metadata_name,
            schemas: embedded_source_model(),
        };
        assert_eq!(
            decode_export(&export, &context).unwrap_err().kind(),
            AssetErrorKind::MalformedData
        );
    }

    #[test]
    fn string_table_dev_notes_match_in_generated_and_legacy_decoders() {
        for (version, flags, notes) in [
            (None, 0, None),
            (Some(259), 0, None),
            (Some(260), 0, Some("Use an informal greeting")),
            (Some(261), 0, Some("")),
            (
                Some(260),
                crate::version::PackageFlags::FILTER_EDITOR_ONLY,
                None,
            ),
        ] {
            let mut package = test_package(vec!["None".into(), "Comment".into()]);
            crate::test_support::text_version(&mut package, version, flags);
            let mut bytes = write_stringtable_export(0, "Fixture", &[], 0);
            bytes.truncate(bytes.len() - 8); // replace entry and metadata counts
            push_i32(&mut bytes, 2);
            for key in ["Greeting", "Farewell"] {
                push_fstring(&mut bytes, key);
                push_fstring(&mut bytes, "Hello");
                if let Some(notes) = notes {
                    push_fstring(&mut bytes, notes);
                }
            }
            push_i32(&mut bytes, 1); // metadata map (must remain aligned)
            push_fstring(&mut bytes, "Greeting");
            push_i32(&mut bytes, 1);
            push_i32(&mut bytes, 1);
            push_i32(&mut bytes, 0); // FName Comment
            push_fstring(&mut bytes, "Existing metadata");
            for schemas in [
                &EmptySchemas as &dyn SchemaProvider,
                embedded_source_model(),
            ] {
                let export = test_export(
                    bytes.len() as u64,
                    "/Game/Test/ST_Test.ST_Test",
                    STRINGTABLE_CLASS,
                );
                let context = AssetDecodeContext {
                    property_filter: None,
                    source: &bytes,
                    package: &package,
                    schemas,
                };
                let Some(DecodedAsset::StringTable(table)) =
                    decode_export(&export, &context).unwrap()
                else {
                    panic!("StringTable");
                };
                assert_eq!(table.entries.len(), 2);
                assert_eq!(table.entries[0].dev_notes, notes.unwrap_or_default());
                assert_eq!(table.entries[1].dev_notes, notes.unwrap_or_default());
                assert_eq!(table.metadata["Greeting"]["Comment"], "Existing metadata");
                for end in 0..bytes.len() {
                    let export =
                        test_export(end as u64, "/Game/Test/ST_Test.ST_Test", STRINGTABLE_CLASS);
                    let context = AssetDecodeContext {
                        property_filter: None,
                        source: &bytes[..end],
                        package: &package,
                        schemas,
                    };
                    assert!(
                        !matches!(decode_export(&export, &context), Ok(Some(_))),
                        "accepted truncation at {end}"
                    );
                }
            }
        }
    }

    #[test]
    fn reads_dev_notes_in_nested_blueprint_text() {
        let mut bytes = vec![0, 0, 0, 0, 1]; // NamedFormat
        bytes.extend_from_slice(&[0, 0, 0, 0, 0]); // Base format
        for value in ["Fixture", "Format", "{Name}!", "Keep punctuation"] {
            push_fstring(&mut bytes, value);
        }
        push_i32(&mut bytes, 1);
        push_fstring(&mut bytes, "Name");
        bytes.push(4);
        bytes.extend_from_slice(&[0, 0, 0, 0, 0]); // Base argument
        for value in ["Fixture", "Name", "Hello", "Greeting"] {
            push_fstring(&mut bytes, value);
        }
        let mut reader = Reader::new(&bytes);
        let text = read_saved_text(&mut reader, "FriendlyName", saved_text(true)).unwrap();
        assert_eq!(text.source, "Hello!");
        assert_eq!(text.dev_notes(), Some("Keep punctuation"));
        assert_eq!(reader.remaining(), 0);
        let TextHistory::NamedFormat { arguments, .. } = text.history else {
            panic!("NamedFormat");
        };
        let TextFormatArgumentValue::Text(value) = &arguments[0].value else {
            panic!("Text");
        };
        assert_eq!(value.dev_notes(), Some("Greeting"));
    }

    #[test]
    fn rejects_truncated_string_table_metadata() {
        let export_bytes = write_stringtable_export(0, "ST_Simple", &[], 1);
        let package = test_package(vec!["None".into()]);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/ST_Simple.ST_Simple",
            STRINGTABLE_CLASS,
        );
        let legacy_schemas = EmptySchemas;
        let legacy_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &legacy_schemas,
        };
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };

        let legacy = StringTableDecoder
            .decode(&export, &legacy_context)
            .expect_err("truncated metadata");
        let generated = decode_modeled_export(&export, &generated_context)
            .expect_err("generated truncated metadata");
        assert_eq!(legacy.kind(), AssetErrorKind::MalformedData);
        assert!(legacy.message().contains("MetaData"));
        assert_eq!(generated.kind(), legacy.kind());
    }

    fn enum_names() -> Vec<String> {
        vec![
            "None".into(),                 // 0
            "E_Color::Red".into(),         // 1
            "E_Color::Green".into(),       // 2
            "E_Color::E_Color_MAX".into(), // 3
            "DisplayNameMap".into(),       // 4
            "MapProperty".into(),          // 5
            "NameProperty".into(),         // 6
            "TextProperty".into(),         // 7
            // The display name map leaves the enum's own name out.
            "Red".into(),            // 8
            "green".into(),          // 9
            "E_Color::Shade".into(), // 10
            "Shade".into(),          // 11
        ]
    }

    #[test]
    fn source_modeled_enum_obeys_record_layout_order() {
        use crate::native::NativeLayout;
        let mut model = embedded_source_model().clone();
        let NativeLayout::Record { fields } = model.native_layouts.get_mut("UEnum").unwrap() else {
            panic!("enum record");
        };
        let NativeLayout::Array { element } = &mut fields[0].layout else {
            panic!("names array");
        };
        let NativeLayout::Record { fields } = element.as_mut() else {
            panic!("name/value record");
        };
        fields.swap(0, 1);
        let mut bytes = write_uobject_export(0, &[]);
        push_i32(&mut bytes, 0);
        push_i32(&mut bytes, 1);
        bytes.extend_from_slice(&42_i64.to_le_bytes());
        push_i32(&mut bytes, 1);
        push_i32(&mut bytes, 0);
        bytes.push(2);
        let package = test_package(enum_names());
        let export = test_export(
            bytes.len() as u64,
            "/Game/Test/E_Color.E_Color",
            USERDEFINEDENUM_CLASS,
        );
        let decoded = decode_enum(&bytes, &package, &export, &model);
        assert_eq!(decoded.entries[0].name, name_ref(1, 0));
        assert_eq!(decoded.entries[0].value, 42);
    }

    #[test]
    fn decodes_user_defined_enum_entries() {
        let export_bytes = write_userdefinedenum_export(0, &[], &[(1, 0), (2, 1), (3, 2)], 2);
        let package = test_package(enum_names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/E_Color.E_Color",
            USERDEFINEDENUM_CLASS,
        );

        let legacy_schemas = EmptySchemas;
        let legacy = decode_enum(&export_bytes, &package, &export, &legacy_schemas);
        let decoded = decode_enum(&export_bytes, &package, &export, embedded_source_model());
        assert_eq!(decoded, legacy);

        assert_eq!(decoded.object_path.as_str(), "/Game/Test/E_Color.E_Color");
        assert_eq!(decoded.cpp_form, EnumCppForm::EnumClass);
        assert_eq!(
            decoded.entries,
            vec![
                EnumEntry {
                    name: name_ref(1, 0),
                    value: 0,
                    display_name: None,
                },
                EnumEntry {
                    name: name_ref(2, 0),
                    value: 1,
                    display_name: None,
                },
                EnumEntry {
                    name: name_ref(3, 0),
                    value: 2,
                    display_name: None,
                },
            ]
        );
    }

    #[test]
    fn resolves_user_defined_enum_display_names() {
        let decode = |names: &[(i32, &str)], entries: &[(i32, i64)], cpp_form: u8| {
            let mut properties = Vec::new();
            write_display_name_map_property(&mut properties, 4, 5, 6, 7, names);
            let bytes = write_userdefinedenum_export(0, &properties, entries, cpp_form);
            let package = test_package(enum_names());
            let export = test_export(
                bytes.len() as u64,
                "/Game/Test/E_Color.E_Color",
                USERDEFINEDENUM_CLASS,
            );
            let decoded = decode_enum(&bytes, &package, &export, embedded_source_model());
            assert_eq!(
                decoded,
                decode_enum(&bytes, &package, &export, &EmptySchemas)
            );
            decoded
                .entries
                .into_iter()
                .map(|entry| entry.display_name)
                .collect::<Vec<_>>()
        };
        let some = |text: &str| Some(text.to_owned());

        // `E_Color::Green` finds `green`: names compare without case.
        let names = [(8, "Rot"), (9, "Leaf"), (8, "Second Red")];
        assert_eq!(
            decode(&names, &[(1, 0), (2, 1), (3, 2)], 2),
            vec![some("Rot"), some("Leaf"), None]
        );
        // Unreal never saves the qualified name here, so it isn't one of the entries.
        assert_eq!(decode(&[(1, "Rot")], &[(1, 0)], 2), vec![None]);
        // A regular enum's entries are short names already, and nothing is cut from them.
        assert_eq!(
            decode(&names, &[(8, 0), (9, 1), (1, 2)], 0),
            vec![some("Rot"), some("Leaf"), None]
        );
        // Unreal finds no name in an entry that should be qualified and isn't.
        assert_eq!(decode(&names, &[(8, 0)], 2), vec![None]);
    }

    #[test]
    fn enum_display_names_tell_numbered_entries_apart() {
        let package = test_package(enum_names());
        let text = |source: &str| {
            PropertyValue::Text(Box::new(TextValue {
                source: source.to_owned(),
                history: TextHistory::None,
            }))
        };
        let properties = PropertyStream {
            class_extensions: None,
            records: vec![PropertyRecord {
                name: name_ref(4, 0),
                type_name: crate::property::PropertyTypeName {
                    name: name_ref(5, 0),
                    parameters: Vec::new().into(),
                },
                array_index: 0,
                flags: Default::default(),
                property_guid: None,
                struct_guid: None,
                extensions: None,
                payload: Span::new(0, 0).unwrap(),
                value: PropertyValue::Map(
                    (0..12)
                        .map(|number| crate::property::MapEntry {
                            key: PropertyValue::Name(name_ref(11, number)),
                            value: text(&format!("Shade {number}")),
                        })
                        .collect(),
                ),
            }],
            terminator: Span::new(0, 0).unwrap(),
        };
        let entries = enum_entries(
            &package,
            &properties,
            EnumCppForm::EnumClass,
            (0..13)
                .rev()
                .map(|number| (name_ref(10, number), i64::from(number)))
                .collect(),
        );
        for entry in entries {
            let expected = (entry.value < 12).then(|| format!("Shade {}", entry.value));
            assert_eq!(entry.display_name, expected);
        }
        // However many numbers a name has, it is kept once.
        let names = DisplayNames::of(&package, &properties);
        assert_eq!((names.ids.len(), names.texts.len()), (1, 12));
    }

    /// UE 5.8 saves a `uint8 UnderlyingType` after `CppForm` (FortniteMain `EnumUnderlyingType`);
    /// without it every 5.8 UserDefinedEnum left one trailing byte and failed to decode.
    #[test]
    fn reads_the_ue58_enum_underlying_type() {
        let mut package = test_package(enum_names());
        package
            .summary
            .custom_versions
            .push(crate::package::CustomVersion {
                key: crate::archive::Guid {
                    a: 0x601D_1886,
                    b: 0xAC64_4F84,
                    c: 0xAA16_D3DE,
                    d: 0x0DEA_C7D6,
                },
                version: 255,
                friendly_name: None,
            });
        for (underlying, valid) in [(0_u8, true), (7, true), (8, false)] {
            let mut export_bytes = write_userdefinedenum_export(0, &[], &[(1, 0), (2, 1)], 2);
            export_bytes.push(underlying);
            let export = test_export(
                export_bytes.len() as u64,
                "/Game/Test/E_Color.E_Color",
                USERDEFINEDENUM_CLASS,
            );
            for schemas in [
                &EmptySchemas as &dyn SchemaProvider,
                embedded_source_model(),
            ] {
                let context = AssetDecodeContext {
                    property_filter: None,
                    source: &export_bytes,
                    package: &package,
                    schemas,
                };
                let decoded = decode_export(&export, &context);
                if valid {
                    let Ok(Some(DecodedAsset::Enum(decoded))) = decoded else {
                        panic!("UnderlyingType {underlying}: {decoded:?}");
                    };
                    assert_eq!(decoded.cpp_form, EnumCppForm::EnumClass);
                    assert_eq!(decoded.entries.len(), 2);
                } else {
                    let error = decoded.expect_err("out-of-range UnderlyingType");
                    assert!(error.message().contains("UnderlyingType"), "{error}");
                }
            }
        }
    }

    #[test]
    fn rejects_unsupported_enum_cpp_form() {
        let export_bytes = write_userdefinedenum_export(0, &[], &[(1, 0)], 7);
        let package = test_package(enum_names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/E_Color.E_Color",
            USERDEFINEDENUM_CLASS,
        );
        let legacy_schemas = EmptySchemas;
        let legacy_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &legacy_schemas,
        };
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };

        let legacy = EnumDecoder
            .decode(&export, &legacy_context)
            .expect_err("unsupported cpp form");
        let generated = decode_modeled_export(&export, &generated_context)
            .expect_err("generated unsupported cpp form");
        assert_eq!(legacy.kind(), AssetErrorKind::MalformedData);
        assert!(legacy.message().contains("CppForm"));
        assert_eq!(generated.kind(), legacy.kind());
        assert_eq!(generated.message(), legacy.message());
    }

    /// Writes one `FProperty` as `UStruct::SerializeProperties` does: type FName,
    /// `FField` (name + flags + empty metadata), `FProperty` base, plus an
    /// optional type-specific tail. Field widths mirror the real `S_E2EFixture`.
    fn write_struct_field(
        bytes: &mut Vec<u8>,
        type_index: i32,
        name_index: i32,
        element_size: i32,
        tail: &[u8],
    ) {
        push_i32(bytes, type_index); // PropertyTypeName FName index
        push_i32(bytes, 0); // ... number
        push_i32(bytes, name_index); // FField NamePrivate index
        push_i32(bytes, 0); // ... number
        push_i32(bytes, 0); // FlagsPrivate (u32)
        push_i32(bytes, 0); // bHasMetaData (archive bool = u32) -> 0
        push_i32(bytes, 1); // ArrayDim
        push_i32(bytes, element_size); // ElementSize
        push_i32(bytes, 0); // PropertyFlags low 32
        push_i32(bytes, 0); // PropertyFlags high 32
        bytes.extend_from_slice(&0u16.to_le_bytes()); // RepIndex (u16)
        push_i32(bytes, 0); // RepNotifyFunc FName index (None)
        push_i32(bytes, 0); // ... number
        bytes.push(0); // BlueprintReplicationCondition (u8)
        bytes.extend_from_slice(tail);
    }

    fn write_userdefinedstruct_export(
        none_name_index: i32,
        fields: &[u8],
        field_count: i32,
        struct_flags: u32,
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.push(0); // class serialization-control extensions
        write_property_terminator(&mut bytes, none_name_index); // struct object tagged props
        push_i32(&mut bytes, 0); // UObject export footer
        push_i32(&mut bytes, 0); // SuperStruct (null)
        push_i32(&mut bytes, 0); // Children count
        push_i32(&mut bytes, field_count); // ChildProperties count
        bytes.extend_from_slice(fields);
        push_i32(&mut bytes, 0); // ScriptBytecodeSize
        push_i32(&mut bytes, 0); // ScriptStorageSize
        bytes.extend_from_slice(&struct_flags.to_le_bytes()); // StructFlags (u32)
        write_property_terminator(&mut bytes, none_name_index); // empty default instance
        bytes
    }

    fn decode_struct(export_bytes: Vec<u8>, package: Package, export: Export) -> DecodedStruct {
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };
        let DecodedAsset::Struct(decoded) = StructDecoder
            .decode(&export, &context)
            .expect("decode struct")
        else {
            panic!("expected Struct decode");
        };
        decoded
    }

    #[test]
    fn decodes_user_defined_struct_fields() {
        // names: 0 None, 1 IntProperty, 2 IntValue, 3 BoolProperty, 4 BoolValue
        let package = test_package(vec![
            "None".into(),
            "IntProperty".into(),
            "IntValue".into(),
            "BoolProperty".into(),
            "BoolValue".into(),
        ]);
        let mut fields = Vec::new();
        write_struct_field(&mut fields, 1, 2, 4, &[]);
        // BoolProperty tail: FieldSize, ByteOffset, ByteMask, FieldMask, BoolSize, NativeBool.
        write_struct_field(&mut fields, 3, 4, 1, &[1, 0, 1, 1, 1, 0]);
        let export_bytes = write_userdefinedstruct_export(0, &fields, 2, 0);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/S_Test.S_Test",
            USERDEFINEDSTRUCT_CLASS,
        );

        let decoded = decode_struct(export_bytes.clone(), package.clone(), export.clone());
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let Some(DecodedAsset::Struct(generated)) =
            decode_modeled_export(&export, &generated_context).expect("generated Struct decode")
        else {
            panic!("expected generated Struct decode");
        };
        assert_eq!(generated, decoded);

        assert_eq!(decoded.object_path.as_str(), "/Game/Test/S_Test.S_Test");
        assert_eq!(decoded.struct_flags, 0);
        assert_eq!(decoded.fields.len(), 2);
        assert_eq!(decoded.fields[0].name, name_ref(2, 0));
        assert_eq!(decoded.fields[0].type_name, name_ref(1, 0));
        assert_eq!(decoded.fields[1].name, name_ref(4, 0));
        assert_eq!(decoded.fields[1].type_name, name_ref(3, 0));
        assert!(decoded.default_values.records.is_empty());
    }

    #[test]
    fn rejects_unsupported_struct_field_type() {
        let package = test_package(vec![
            "None".into(),
            "VerseStringProperty".into(),
            "OnFire".into(),
        ]);
        let mut fields = Vec::new();
        write_struct_field(&mut fields, 1, 2, 16, &[]);
        let export_bytes = write_userdefinedstruct_export(0, &fields, 1, 0);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/S_Test.S_Test",
            USERDEFINEDSTRUCT_CLASS,
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let error = StructDecoder
            .decode(&export, &context)
            .expect_err("unsupported field type");
        assert_eq!(error.kind(), AssetErrorKind::UnsupportedCapability);
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let generated = decode_modeled_export(&export, &generated_context)
            .expect_err("generated path rejects unsupported field type");
        assert_eq!(generated.kind(), error.kind());
        assert_eq!(generated.message(), error.message());
    }

    #[test]
    fn rejects_overly_deep_struct_field_nesting() {
        fn write_nested_array_field(bytes: &mut Vec<u8>, depth: usize) {
            if depth == 0 {
                write_struct_field(bytes, 3, 2, 4, &[]);
                return;
            }

            let mut inner = Vec::new();
            write_nested_array_field(&mut inner, depth - 1);
            write_struct_field(bytes, 1, 2, 16, &inner);
        }

        let package = test_package(vec![
            "None".into(),
            "ArrayProperty".into(),
            "Value".into(),
            "IntProperty".into(),
        ]);
        let mut fields = Vec::new();
        write_nested_array_field(&mut fields, MAX_FIELD_DEPTH);
        let export_bytes = write_userdefinedstruct_export(0, &fields, 1, 0);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/S_Test.S_Test",
            USERDEFINEDSTRUCT_CLASS,
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let error = StructDecoder
            .decode(&export, &context)
            .expect_err("field depth limit should reject nested array fields");

        assert_eq!(error.kind(), AssetErrorKind::MalformedData);
        assert!(error.message().contains("depth limit"));
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let generated = decode_modeled_export(&export, &generated_context)
            .expect_err("generated path rejects excessive field nesting");
        assert_eq!(generated.kind(), error.kind());
        assert_eq!(generated.message(), error.message());
    }

    #[test]
    fn rejects_unsupported_asset_class() {
        let export_bytes = write_datatable_export(0, &[], &[]);
        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/BP_Test.BP_Test",
            "/Script/Engine.Blueprint",
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let error = DataTableDecoder
            .decode(&export, &context)
            .expect_err("unsupported class");
        assert_eq!(error.kind(), AssetErrorKind::UnsupportedFormat);
    }

    #[test]
    fn recognizes_data_asset_class_paths() {
        assert!(is_data_asset_class(DATA_ASSET_CLASS));
        assert!(is_data_asset_class(PRIMARY_DATA_ASSET_CLASS));
        assert!(is_data_asset_class(
            "/Script/E2EFixtures.E2EFixtureScalarsDataAsset"
        ));
        assert!(!is_data_asset_class(DATATABLE_CLASS));
        assert!(!is_data_asset_class("/Script/Engine.Blueprint"));
    }

    #[test]
    fn recognizes_generic_uobject_class_paths() {
        assert!(is_generic_uobject_class("/Script/Engine.Blueprint"));
        assert!(is_generic_uobject_class(
            "/Script/BlueprintGraph.K2Node_CallFunction"
        ));
        assert!(is_generic_uobject_class(
            "/Script/SWAG_RemoteControlDataTable.SWAG_RemoteControlDataTableLibrary"
        ));
        assert!(!is_generic_uobject_class(DATATABLE_CLASS));
        assert!(!is_generic_uobject_class(
            "/Script/E2EFixtures.E2EFixtureScalarsDataAsset"
        ));
        assert!(!is_generic_uobject_class("/Script/CoreUObject.Package"));
    }

    fn decode_uobject(export_bytes: Vec<u8>, package: Package, export: Export) -> DecodedUObject {
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };
        let DecodedAsset::UObject(object) = UObjectDecoder
            .decode(&export, &context)
            .expect("decode uobject")
        else {
            panic!("expected UObject decode");
        };
        object
    }

    fn assert_source_modeled_uobject_parity(
        export_bytes: &[u8],
        package: &Package,
        export: &Export,
    ) -> DecodedUObject {
        let legacy_schemas = EmptySchemas;
        let legacy_context = AssetDecodeContext {
            property_filter: None,
            source: export_bytes,
            package,
            schemas: &legacy_schemas,
        };
        let DecodedAsset::UObject(legacy) = UObjectDecoder
            .decode(export, &legacy_context)
            .expect("legacy UObject decode")
        else {
            panic!("expected legacy UObject decode");
        };
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: export_bytes,
            package,
            schemas: embedded_source_model(),
        };
        let Some(DecodedAsset::UObject(generated)) =
            decode_modeled_export(export, &generated_context)
                .expect("source-modeled UObject decode")
        else {
            panic!("expected source-modeled UObject decode");
        };
        assert_eq!(generated, legacy);
        generated
    }

    #[test]
    fn decodes_generic_uobject_with_scalar_properties() {
        let mut properties = Vec::new();
        write_int_property_tag(&mut properties, 2, 1, 4243);
        let export_bytes = write_uobject_export(0, &properties);
        let package = test_package(vec!["None".into(), "IntProperty".into(), "IntValue".into()]);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/BP_Test.Default__BP_Test_C",
            "/Script/Engine.BlueprintGeneratedClass",
        );

        let object = decode_uobject(export_bytes, package, export);

        assert_eq!(
            object.object_path.as_str(),
            "/Game/Test/BP_Test.Default__BP_Test_C"
        );
        assert_eq!(
            object.class_path.as_str(),
            "/Script/Engine.BlueprintGeneratedClass"
        );
        assert_eq!(object.properties.records.len(), 1);
        assert_eq!(object.properties.records[0].value, PropertyValue::Int(4243));
    }

    #[test]
    fn source_modeled_uobject_matches_properties_guid_and_opaque_tail() {
        let mut properties = Vec::new();
        write_int_property_tag(&mut properties, 2, 1, 4243);
        let package = test_package(vec!["None".into(), "IntProperty".into(), "IntValue".into()]);

        let mut guid_bytes = write_uobject_export(0, &properties);
        push_i32(&mut guid_bytes, 1);
        for word in [0x1122_3344_u32, 0x5566_7788, 0x99aa_bbcc, 0xddee_ff00] {
            guid_bytes.extend_from_slice(&word.to_le_bytes());
        }
        let guid_export = test_export(
            guid_bytes.len() as u64,
            "/Game/Test/O_Guid.O_Guid",
            "/Script/CoreUObject.Object",
        );
        let guid_object = assert_source_modeled_uobject_parity(&guid_bytes, &package, &guid_export);
        assert_eq!(guid_object.object_guid.expect("object guid").a, 0x1122_3344);
        assert_eq!(guid_object.tail.len(), 0);
        assert_eq!(
            guid_object.properties.records[0].value,
            PropertyValue::Int(4243)
        );

        let mut tail_bytes = write_uobject_export(0, &properties);
        tail_bytes.extend_from_slice(&[0xab; 94]);
        let tail_export = test_export(
            tail_bytes.len() as u64,
            "/Game/Test/O_Tail.O_Tail",
            "/Script/CoreUObject.Object",
        );
        let tail_object = assert_source_modeled_uobject_parity(&tail_bytes, &package, &tail_export);
        assert!(tail_object.object_guid.is_none());
        assert_eq!(tail_object.tail.len(), 94);
    }

    #[test]
    fn source_modeled_uobject_keeps_recognized_subclass_native_data_opaque() {
        let package = test_package(vec!["None".into()]);
        let mut export_bytes = write_uobject_export(0, &[]);
        push_i32(&mut export_bytes, 0); // UObject footer before UAnimationAsset native data
        for word in [1_u32, 2, 3, 4] {
            export_bytes.extend_from_slice(&word.to_le_bytes()); // SkeletonGuid remains opaque
        }
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/A_Base.A_Base",
            "/Script/Engine.AnimationAsset",
        );

        let object = assert_source_modeled_uobject_parity(&export_bytes, &package, &export);
        assert!(object.object_guid.is_none());
        assert_eq!(object.tail.len(), 20);
    }

    #[test]
    fn decode_export_prefers_datatable_over_uobject() {
        let export_bytes = write_datatable_export(0, &[], &[]);
        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/DT_Test.DT_Test",
            "/Script/Engine.DataTable",
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let decoded = decode_export(&export, &context)
            .expect("decode export")
            .expect("matched decoder");
        assert!(matches!(decoded, DecodedAsset::DataTable(_)));
    }

    #[test]
    fn embedded_source_model_strictly_decodes_datatable_and_primary_data_asset() {
        let table_bytes = write_datatable_export(0, &[], &[]);
        let table_package = test_package(names());
        let table_export = test_export(
            table_bytes.len() as u64,
            "/Game/Test/DT_Test.DT_Test",
            DATATABLE_CLASS,
        );
        let table_context = AssetDecodeContext {
            property_filter: None,
            source: &table_bytes,
            package: &table_package,
            schemas: embedded_source_model(),
        };
        assert!(matches!(
            decode_modeled_export(&table_export, &table_context).expect("generated DataTable"),
            Some(DecodedAsset::DataTable(_))
        ));

        let data_asset_bytes = write_uobject_export(0, &[]);
        let data_asset_package = test_package(vec!["None".into()]);
        let data_asset_export = test_export(
            data_asset_bytes.len() as u64,
            "/Game/Test/PDA_Test.PDA_Test",
            PRIMARY_DATA_ASSET_CLASS,
        );
        let data_asset_context = AssetDecodeContext {
            property_filter: None,
            source: &data_asset_bytes,
            package: &data_asset_package,
            schemas: embedded_source_model(),
        };
        assert!(matches!(
            decode_modeled_export(&data_asset_export, &data_asset_context)
                .expect("generated PrimaryDataAsset"),
            Some(DecodedAsset::DataAsset(_))
        ));
    }

    #[test]
    fn embedded_and_legacy_primary_data_asset_semantics_are_identical() {
        let mut properties = Vec::new();
        write_int_property_tag(&mut properties, 2, 1, 4243);
        let export_bytes = write_uobject_export(0, &properties);
        let package = test_package(vec!["None".into(), "IntProperty".into(), "IntValue".into()]);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/PDA_Test.PDA_Test",
            PRIMARY_DATA_ASSET_CLASS,
        );
        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let legacy_schemas = EmptySchemas;
        let legacy_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &legacy_schemas,
        };

        let Some(DecodedAsset::DataAsset(generated)) =
            decode_modeled_export(&export, &generated_context).expect("generated decode")
        else {
            panic!("expected generated DataAsset");
        };
        let Some(DecodedAsset::DataAsset(legacy)) =
            decode_export(&export, &legacy_context).expect("legacy decode")
        else {
            panic!("expected legacy DataAsset");
        };
        assert_eq!(generated, legacy);
    }

    #[test]
    fn source_modeled_datatable_preserves_malformed_input_checks() {
        let mut export_bytes = write_datatable_export(0, &[], &[]);
        export_bytes[1 + 8] = 2;
        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/DT_Test.DT_Test",
            DATATABLE_CLASS,
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };

        let error = decode_modeled_export(&export, &context).expect_err("invalid GUID marker");
        assert_eq!(error.kind(), AssetErrorKind::MalformedData);
        assert!(error.message().contains("object-guid footer marker"));
    }

    #[test]
    fn source_modeled_dispatch_rejects_an_unrecognized_serialization_plan() {
        let export_bytes = write_datatable_export(0, &[], &[]);
        let package = test_package(names());
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/DT_Test.DT_Test",
            DATATABLE_CLASS,
        );
        let model = SourceModel {
            schema_version: crate::schema::SOURCE_MODEL_SCHEMA_VERSION,
            engine_version: "test".to_owned(),
            classes: vec![ClassSchema {
                path: ObjectPath::new(DATATABLE_CLASS),
                cpp_name: "UDataTable".to_owned(),
                super_path: Some(ObjectPath::new("/Script/CoreUObject.Object")),
                fields: Vec::new(),
                serialization: vec![
                    SerializationOperation::TaggedProperties,
                    SerializationOperation::ObjectGuid,
                ],
            }],
            structs: Vec::new(),
            native_layouts: std::collections::BTreeMap::new(),
        };
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &model,
        };

        let error = decode_modeled_export(&export, &context).expect_err("unsupported plan");
        assert_eq!(error.kind(), AssetErrorKind::UnsupportedCapability);
        assert!(error.message().contains("generated serialization layout"));
    }

    fn decode_data_asset(
        export_bytes: Vec<u8>,
        package: Package,
        export: Export,
    ) -> DecodedDataAsset {
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };
        let DecodedAsset::DataAsset(data_asset) = DataAssetDecoder
            .decode(&export, &context)
            .expect("decode data asset")
        else {
            panic!("expected DataAsset decode");
        };
        data_asset
    }

    #[test]
    fn decodes_minimal_primary_data_asset_with_scalar_properties() {
        let mut properties = Vec::new();
        write_int_property_tag(&mut properties, 2, 1, 4243);
        let export_bytes = write_uobject_export(0, &properties);
        let package = test_package(vec!["None".into(), "IntProperty".into(), "IntValue".into()]);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/DA_Test.DA_Test",
            "/Script/E2EFixtures.E2EFixtureScalarsDataAsset",
        );

        let data_asset = decode_data_asset(export_bytes, package, export);

        assert_eq!(
            data_asset.object_path.as_str(),
            "/Game/Test/DA_Test.DA_Test"
        );
        assert_eq!(
            data_asset.class_path.as_str(),
            "/Script/E2EFixtures.E2EFixtureScalarsDataAsset"
        );
        assert_eq!(data_asset.properties.records.len(), 1);
        assert_eq!(
            data_asset.properties.records[0].value,
            PropertyValue::Int(4243)
        );
    }

    #[test]
    fn rejects_trailing_data_asset_export_bytes() {
        let mut export_bytes = write_uobject_export(0, &[]);
        export_bytes.push(0xFF);

        let package = test_package(vec!["None".into()]);
        let export = test_export(
            export_bytes.len() as u64,
            "/Game/Test/DA_Test.DA_Test",
            PRIMARY_DATA_ASSET_CLASS,
        );
        let context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: &EmptySchemas,
        };

        let error = DataAssetDecoder
            .decode(&export, &context)
            .expect_err("trailing bytes");
        assert_eq!(error.kind(), AssetErrorKind::MalformedData);
        assert!(error.message().contains("trailing bytes"));

        let generated_context = AssetDecodeContext {
            property_filter: None,
            source: &export_bytes,
            package: &package,
            schemas: embedded_source_model(),
        };
        let generated_error = decode_modeled_export(&export, &generated_context)
            .expect_err("generated path rejects trailing bytes");
        assert_eq!(generated_error.kind(), error.kind());
        assert_eq!(generated_error.message(), error.message());
    }

    #[test]
    fn synthetic_legacy_text_decodes_at_each_legacy_version_boundary() {
        for ue5 in [0, 1000, 1004, 1009, 1010, 1011] {
            let (bytes, package) = crate::test_support::legacy_text_package(ue5);
            let context = AssetDecodeContext {
                property_filter: None,
                source: &bytes,
                package: &package,
                schemas: crate::schema::embedded_source_model(),
            };
            let Some(DecodedAsset::DataAsset(asset)) =
                decode_export(&package.exports[0], &context).expect("legacy decode")
            else {
                panic!("expected a data asset at UE5 {ue5}");
            };
            let texts: Vec<_> = asset
                .properties
                .records
                .iter()
                .filter_map(|record| match &record.value {
                    PropertyValue::Text(text) => Some(text.source.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(texts, ["Hello"], "UE5 {ue5}");
        }
    }

    #[test]
    fn asset_errors_keep_the_field_and_byte_offset_of_their_cause() {
        let mut reader = Reader::new(&[0, 0]);
        let error = AssetError::from(
            reader
                .read_u32("Exports[2].Properties.Count")
                .expect_err("two bytes cannot hold a u32"),
        );
        assert_eq!(error.kind(), AssetErrorKind::MalformedData);
        assert_eq!(error.offset(), Some(0));
        assert_eq!(error.field(), Some("Exports[2].Properties.Count"));
        let unsupported = AssetError::new(AssetErrorKind::UnsupportedCapability, "layout");
        assert_eq!((unsupported.offset(), unsupported.field()), (None, None));
        assert_eq!(
            AssetErrorKind::from(PackageErrorKind::UnsupportedVersion),
            AssetErrorKind::UnsupportedVersion
        );
    }
}
