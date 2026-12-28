//! Classic Unreal package summary parsing.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::archive::{ArchiveError, ArchiveErrorKind, Guid, IoHash, Reader, Span};
use crate::version::{PackageFlags, VersionContext};

mod header_index;

pub use header_index::HeaderIndex;

pub const PACKAGE_FILE_TAG: u32 = 0x9E2A_83C1;
pub const PACKAGE_FILE_TAG_SWAPPED: u32 = 0xC183_2A9E;

const UE5_NAMES_REFERENCED_FROM_EXPORT_DATA: i32 = 1001;
const UE5_PAYLOAD_TOC: i32 = 1002;
const UE5_OPTIONAL_RESOURCES: i32 = 1003;
const UE5_REMOVE_OBJECT_EXPORT_PACKAGE_GUID: i32 = 1005;
const UE5_TRACK_OBJECT_EXPORT_IS_INHERITED: i32 = 1006;
const UE5_ADD_SOFT_OBJECT_PATH_LIST: i32 = 1008;
const UE5_DATA_RESOURCES: i32 = 1009;
const UE5_SCRIPT_SERIALIZATION_OFFSET: i32 = 1010;
const UE5_METADATA_SERIALIZATION_OFFSET: i32 = 1014;
const UE5_VERSE_CELLS: i32 = 1015;
const UE5_PACKAGE_SAVED_HASH: i32 = 1016;
const UE5_IMPORT_TYPE_HIERARCHIES: i32 = 1018;

const UE4_WORLD_LEVEL_INFO: i32 = 224;
const UE4_CHANGED_CHUNK_ID_TO_ARRAY: i32 = 326;
const UE4_ENGINE_VERSION_OBJECT: i32 = 336;
const UE4_LOAD_FOR_EDITOR_GAME: i32 = 365;
const UE4_ADD_STRING_ASSET_REFERENCES_MAP: i32 = 384;
const UE4_PACKAGE_SUMMARY_HAS_COMPATIBLE_ENGINE_VERSION: i32 = 444;
const UE4_SERIALIZE_TEXT_IN_PACKAGES: i32 = 459;
const UE4_COOKED_ASSETS_IN_EDITOR_SUPPORT: i32 = 485;
const UE4_NAME_HASHES_SERIALIZED: i32 = 504;
const UE4_PRELOAD_DEPENDENCIES_IN_COOKED_EXPORTS: i32 = 507;
const UE4_TEMPLATE_INDEX_IN_COOKED_EXPORTS: i32 = 508;
const UE4_ADDED_SEARCHABLE_NAMES: i32 = 510;
const UE4_64BIT_EXPORTMAP_SERIALSIZES: i32 = 511;
const UE4_ADDED_PACKAGE_SUMMARY_LOCALIZATION_ID: i32 = 516;
const UE4_ADDED_PACKAGE_OWNER: i32 = 518;
const UE4_NON_OUTER_PACKAGE_IMPORT: i32 = 520;

const MAX_OBJECT_PATH_DEPTH: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageErrorKind {
    MalformedData,
    ResourceLimit,
    UnsupportedFormat,
    UnsupportedVersion,
    UnsupportedCapability,
}

pub struct PackageError {
    inner: Box<PackageErrorData>,
}

struct PackageErrorData {
    kind: PackageErrorKind,
    offset: Option<u64>,
    path: String,
    detail: String,
    source: Option<ArchiveError>,
}

impl PackageError {
    #[cold]
    pub(crate) fn new(
        kind: PackageErrorKind,
        offset: Option<u64>,
        path: impl fmt::Display,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            inner: Box::new(PackageErrorData {
                kind,
                offset,
                path: path.to_string(),
                detail: detail.into(),
                source: None,
            }),
        }
    }

    #[must_use]
    pub const fn kind(&self) -> PackageErrorKind {
        self.inner.kind
    }

    #[must_use]
    pub const fn offset(&self) -> Option<u64> {
        self.inner.offset
    }

    #[must_use]
    pub fn path(&self) -> &str {
        &self.inner.path
    }

    #[must_use]
    pub fn detail(&self) -> &str {
        &self.inner.detail
    }
}

impl fmt::Display for PackageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.inner.offset {
            Some(offset) => write!(
                formatter,
                "{:?} at byte {offset} while reading {}: {}",
                self.inner.kind, self.inner.path, self.inner.detail
            ),
            None => write!(
                formatter,
                "{:?} while reading {}: {}",
                self.inner.kind, self.inner.path, self.inner.detail
            ),
        }
    }
}

impl std::error::Error for PackageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.inner
            .source
            .as_ref()
            .map(|source| source as &(dyn std::error::Error + 'static))
    }
}

impl From<ArchiveError> for PackageError {
    fn from(source: ArchiveError) -> Self {
        let kind = match source.kind() {
            ArchiveErrorKind::OutOfBounds
            | ArchiveErrorKind::InvalidSeek
            | ArchiveErrorKind::InvalidCount
            | ArchiveErrorKind::InvalidBoolean
            | ArchiveErrorKind::MissingNullTerminator
            | ArchiveErrorKind::InvalidString
            | ArchiveErrorKind::InvalidNameReference
            | ArchiveErrorKind::IntegerOverflow => PackageErrorKind::MalformedData,
            ArchiveErrorKind::AllocationLimit => PackageErrorKind::ResourceLimit,
        };
        Self {
            inner: Box::new(PackageErrorData {
                kind,
                offset: Some(source.offset()),
                path: source.path().to_owned(),
                detail: source.detail().to_owned(),
                source: Some(source),
            }),
        }
    }
}

impl fmt::Debug for PackageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PackageError")
            .field("kind", &self.inner.kind)
            .field("offset", &self.inner.offset)
            .field("path", &self.inner.path)
            .field("detail", &self.inner.detail)
            .field("source", &self.inner.source)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct FileOffset(u64);

impl FileOffset {
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TableLocation {
    pub count: u32,
    pub offset: FileOffset,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CustomVersion {
    pub key: Guid,
    pub version: i32,
    pub friendly_name: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenerationInfo {
    pub export_count: u32,
    pub name_count: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EngineVersion {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
    pub changelist: u32,
    pub branch: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageSummary {
    pub span: Span,
    pub versions: VersionContext,
    pub custom_versions: Vec<CustomVersion>,
    pub saved_hash: IoHash,
    pub total_header_size: u32,
    pub package_name: String,
    pub names: TableLocation,
    pub soft_object_paths: Option<TableLocation>,
    pub localization_id: Option<String>,
    pub gatherable_text_data: Option<TableLocation>,
    pub exports: TableLocation,
    pub imports: TableLocation,
    pub cell_exports: Option<TableLocation>,
    pub cell_imports: Option<TableLocation>,
    pub metadata_offset: Option<FileOffset>,
    pub depends_offset: FileOffset,
    pub soft_package_references: Option<TableLocation>,
    pub searchable_names_offset: Option<FileOffset>,
    pub thumbnail_table_offset: FileOffset,
    pub import_type_hierarchies: Option<TableLocation>,
    pub persistent_guid: Option<Guid>,
    pub generations: Vec<GenerationInfo>,
    pub saved_by_engine_version: EngineVersion,
    pub compatible_with_engine_version: EngineVersion,
    pub compression_flags: u32,
    pub package_source: u32,
    pub asset_registry_data_offset: FileOffset,
    pub bulk_data_start_offset: u64,
    pub world_tile_info_data_offset: Option<FileOffset>,
    pub chunk_ids: Vec<i32>,
    pub preload_dependencies: Option<TableLocation>,
    pub names_referenced_from_export_data_count: u32,
    pub payload_toc_offset: Option<FileOffset>,
    pub data_resource_offset: Option<FileOffset>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PackageIndex {
    Null,
    Import(u32),
    Export(u32),
}

impl PackageIndex {
    fn parse(value: i32) -> Self {
        match value.cmp(&0) {
            std::cmp::Ordering::Greater => {
                Self::Export(crate::convert::u32_from_checked(value - 1))
            }
            std::cmp::Ordering::Less => Self::Import(value.unsigned_abs() - 1),
            std::cmp::Ordering::Equal => Self::Null,
        }
    }

    #[must_use]
    pub const fn from_raw(value: i32) -> Self {
        if value > 0 {
            Self::Export((value as u32) - 1)
        } else if value < 0 {
            Self::Import(value.unsigned_abs() - 1)
        } else {
            Self::Null
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ObjectPath(String);

impl ObjectPath {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// A path copied from borrowed text.
    pub(crate) fn from_str_ref(value: &str) -> Self {
        Self(value.to_owned())
    }

    /// The empty path, which does not allocate.
    const fn empty() -> Self {
        Self(String::new())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Display for ObjectPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Import {
    pub class_package: crate::archive::NameRef,
    pub class_name: crate::archive::NameRef,
    pub outer_index: PackageIndex,
    pub object_name: crate::archive::NameRef,
    pub package_name: Option<crate::archive::NameRef>,
    pub import_optional: Option<bool>,
    pub object_path: ObjectPath,
    pub class_path: ObjectPath,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Export {
    pub class_index: PackageIndex,
    pub super_index: PackageIndex,
    pub template_index: Option<PackageIndex>,
    pub outer_index: PackageIndex,
    pub object_name: crate::archive::NameRef,
    pub object_flags: u32,
    pub serial_size: u64,
    pub serial_offset: FileOffset,
    pub forced_export: bool,
    pub not_for_client: bool,
    pub not_for_server: bool,
    pub inherited_instance: Option<bool>,
    pub package_flags: u32,
    pub not_always_loaded_for_editor_game: Option<bool>,
    pub is_asset: Option<bool>,
    pub generate_public_hash: Option<bool>,
    pub script_serialization_start_offset: Option<u64>,
    pub script_serialization_end_offset: Option<u64>,
    pub object_path: ObjectPath,
    pub class_path: Option<ObjectPath>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Package {
    pub summary: PackageSummary,
    pub names: Vec<String>,
    /// Package-level soft object path table used by indexed `SoftObjectProperty` payloads.
    pub soft_object_paths: Vec<String>,
    pub imports: Vec<Import>,
    pub exports: Vec<Export>,
    /// Facts derived while decoding this package's exports, kept so each is computed once.
    pub(crate) decode_memo: DecodeMemo,
}

pub(crate) type GraphNodeSlot =
    once_cell::sync::OnceCell<Option<std::collections::HashSet<String>>>;

/// Per-package memo of decode facts that several exports ask for. It never changes what a
/// decode returns, only how often the underlying payload is read; it is not part of a
/// package's identity, so clones start empty and comparisons ignore it.
#[derive(Default)]
pub(crate) struct DecodeMemo {
    /// For an outer export: the object paths its saved `Nodes` array references, or `None`
    /// when its properties cannot be decoded. Stored in lock-free `OnceCell` slots indexed by
    /// export index so a parsed package can be shared across threads without OS locks.
    pub(crate) graph_nodes: once_cell::sync::OnceCell<Box<[GraphNodeSlot]>>,
}

impl Clone for DecodeMemo {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl fmt::Debug for DecodeMemo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DecodeMemo")
    }
}

impl PartialEq for DecodeMemo {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for DecodeMemo {}

impl Package {
    /// Parses the package summary plus name, import, and export maps.
    ///
    /// # Errors
    ///
    /// Returns an error if any table is malformed, unsupported, or points
    /// outside the package.
    pub fn parse(source: &[u8]) -> Result<Self, PackageError> {
        Self::parse_header(source, source.len())
    }

    /// Parses package metadata from a header prefix while validating export payload spans against
    /// the complete file length.
    ///
    /// `source` must contain the complete serialized package header through
    /// `summary.total_header_size`; export payload bytes are not required.
    ///
    /// # Errors
    ///
    /// Returns an error if the header is incomplete or malformed, or if metadata points outside
    /// `file_len`.
    pub fn parse_header(source: &[u8], file_len: usize) -> Result<Self, PackageError> {
        let summary = PackageSummary::parse_with_file_len(source, file_len)?;
        Self::parse_header_with_summary(source, file_len, summary)
    }

    /// [`Package::parse_header`] with the summary a caller already read from a prefix of
    /// `source` (with the same `file_len`), so the summary is parsed once.
    ///
    /// # Errors
    ///
    /// Returns the error [`Package::parse_header`] would for the same bytes.
    pub fn parse_header_with_summary(
        source: &[u8],
        file_len: usize,
        summary: PackageSummary,
    ) -> Result<Self, PackageError> {
        summary_fits(&summary, source)?;
        let mut reader = Reader::new(source);
        let names = read_name_map(&mut reader, &summary, Cow::into_owned)?;
        let soft_object_paths = read_soft_object_path_list(source, &summary, &names)?;
        let mut imports = read_import_map(&mut reader, &summary, names.len())?;
        let mut exports = read_export_map(&mut reader, &summary, names.len(), file_len)?;

        let resolved_paths =
            resolve_package_paths(&summary.package_name, &names, &imports, &exports)?;

        for (import, object_path) in imports.iter_mut().zip(resolved_paths.imports) {
            import.object_path = normalize_object_path(object_path);
            import.class_path = resolve_import_class_path(import, &names)?;
        }

        for ((export, object_path), class_path) in exports
            .iter_mut()
            .zip(resolved_paths.exports)
            .zip(resolved_paths.export_classes)
        {
            export.object_path = normalize_object_path(object_path);
            export.class_path = class_path;
        }

        Ok(Self {
            summary,
            names,
            soft_object_paths,
            imports,
            exports,
            decode_memo: DecodeMemo::default(),
        })
    }

    #[must_use]
    pub fn resolve_name(&self, name: crate::archive::NameRef) -> Option<String> {
        resolve_name_ref(&self.names, name).ok()
    }

    /// Resolves a name reference to a borrowed slice of the package name map.
    ///
    /// The name map owns its strings for the whole decode, so unnumbered
    /// references (the common case) borrow with zero allocation. Returns
    /// `None` for numbered references — whose display form needs the numeric
    /// suffix — and for indices outside the name map. Callers that must render
    /// numbered names should use [`Package::resolve_name_cow`].
    #[must_use]
    pub fn resolve_name_str(&self, name: crate::archive::NameRef) -> Option<&str> {
        if name.number() != 0 {
            return None;
        }
        self.names
            .get(usize::try_from(name.index().get()).ok()?)
            .map(String::as_str)
    }

    /// The name map entry a reference points to, whatever its number. Two references are the same
    /// `FName` when their numbers and, without case, these are equal.
    pub(crate) fn name_base(&self, name: crate::archive::NameRef) -> Option<&str> {
        self.names
            .get(usize::try_from(name.index().get()).ok()?)
            .map(String::as_str)
    }

    /// Resolves a name reference, borrowing from the name map when possible.
    ///
    /// Unnumbered references (the common case) borrow directly with no
    /// allocation; numbered references allocate their suffixed display form.
    /// Returns `None` only when the index is outside the name map.
    #[must_use]
    pub fn resolve_name_cow(
        &self,
        name: crate::archive::NameRef,
    ) -> Option<std::borrow::Cow<'_, str>> {
        let base = self.names.get(usize::try_from(name.index().get()).ok()?)?;
        if name.number() == 0 {
            Some(std::borrow::Cow::Borrowed(base.as_str()))
        } else {
            Some(std::borrow::Cow::Owned(format_numbered_name(
                base.as_str(),
                name.number() - 1,
            )))
        }
    }

    /// Resolves a name reference to its base table entry and Unreal instance number without
    /// allocating a numbered string. A `number` of `0` means unsuffixed; `n > 0` renders as
    /// `{base}_{n - 1}`.
    #[inline]
    #[must_use]
    pub fn resolve_name_parts(&self, name: crate::archive::NameRef) -> Option<(&str, u32)> {
        let base = self.names.get(usize::try_from(name.index().get()).ok()?)?;
        Some((base.as_str(), name.number()))
    }

    /// Whether a name reference resolves (`resolve_name(name).is_some()`), without rendering it.
    #[must_use]
    pub(crate) fn has_name(&self, name: crate::archive::NameRef) -> bool {
        usize::try_from(name.index().get()).is_ok_and(|index| index < self.names.len())
    }

    #[must_use]
    pub fn resolve_index(&self, index: PackageIndex) -> Option<ObjectPath> {
        self.resolve_index_str(index).map(ObjectPath::from_str_ref)
    }

    /// Borrows a package index's path after package parsing has resolved the import and export maps.
    #[must_use]
    pub fn resolve_index_str(&self, index: PackageIndex) -> Option<&str> {
        match index {
            PackageIndex::Null => Some(self.summary.package_name.as_str()),
            PackageIndex::Import(index) => self
                .imports
                .get(usize::try_from(index).ok()?)
                .map(|import| import.object_path.as_str()),
            PackageIndex::Export(index) => self
                .exports
                .get(usize::try_from(index).ok()?)
                .map(|export| export.object_path.as_str()),
        }
    }

    pub fn export_reader<'a>(
        &self,
        source: &'a [u8],
        export: &Export,
    ) -> Result<Reader<'a>, PackageError> {
        let reader = Reader::new(source);
        Ok(reader.bounded(
            Span::new(export.serial_offset.get(), export.serial_size)?,
            export.object_path.as_str(),
        )?)
    }
}

impl PackageSummary {
    /// The header bytes that [`HeaderIndex::parse_around`] leaves unread: from the first section
    /// after the tables an index reads, up to the asset registry data. Unreal saves each asset's
    /// thumbnail images there, often most of the header. `None` when nothing lies between them.
    ///
    /// This follows the order Unreal writes sections in. A header in another order gives a span
    /// that `parse_around` rejects, never one it misreads.
    #[must_use]
    pub fn unindexed_span(&self) -> Option<std::ops::Range<usize>> {
        let start_of = |table: &TableLocation| (table.count > 0).then(|| table.offset.get());
        let last_table = [&self.names, &self.imports, &self.exports]
            .into_iter()
            .chain(&self.soft_object_paths)
            .chain(&self.soft_package_references)
            .filter_map(start_of)
            .max()?;
        let end = self.asset_registry_data_offset.get();
        let start = [self.depends_offset, self.thumbnail_table_offset]
            .into_iter()
            .chain(self.searchable_names_offset)
            .chain(self.metadata_offset)
            .chain(self.gatherable_text_data.map(|table| table.offset))
            .map(FileOffset::get)
            .filter(|offset| *offset > last_table)
            .min()?;
        let span = usize::try_from(start).ok()?..usize::try_from(end).ok()?;
        (!span.is_empty() && end < u64::from(self.total_header_size)).then_some(span)
    }
}

/// A summary read from a longer prefix of `source` is the one a parse of `source` itself reads
/// exactly when it lies inside `source`; otherwise that parse runs out of bytes.
fn summary_fits(summary: &PackageSummary, source: &[u8]) -> Result<(), PackageError> {
    if summary.span.end() > crate::convert::u64_from_usize(source.len()) {
        return Err(PackageError::new(
            PackageErrorKind::MalformedData,
            Some(crate::convert::u64_from_usize(source.len())),
            "Summary",
            "the package summary extends past the header bytes",
        ));
    }
    Ok(())
}

struct ResolvedPackagePaths {
    imports: Vec<ObjectPath>,
    exports: Vec<ObjectPath>,
    export_classes: Vec<Option<ObjectPath>>,
}

fn resolve_package_paths(
    package_name: &str,
    names: &[String],
    imports: &[Import],
    exports: &[Export],
) -> Result<ResolvedPackagePaths, PackageError> {
    let mut resolver = IndexPathResolver::new(package_name, names, imports, exports);
    let mut export_class_paths = Vec::with_capacity(exports.len());
    resolve_every_index(&mut resolver, |resolver, class_index| {
        let class_path = match class_index {
            PackageIndex::Null => None,
            class_index => {
                let class_path = resolver.resolved_path(class_index).ok_or_else(|| {
                    PackageError::new(
                        PackageErrorKind::MalformedData,
                        None,
                        "Exports.ClassIndex",
                        "export class index did not resolve to an object path",
                    )
                })?;
                // Copy the normalized text once instead of cloning, then normalizing, the path.
                Some(ObjectPath::from_str_ref(normalized_object_path(
                    class_path.as_str(),
                )))
            }
        };
        export_class_paths.push(class_path);
        Ok(())
    })?;

    let (import_object_paths, export_object_paths) = resolver.into_paths();
    Ok(ResolvedPackagePaths {
        imports: import_object_paths,
        exports: export_object_paths,
        export_classes: export_class_paths,
    })
}

/// Resolves every import, then every export and its class, in the order `Package::parse_header`
/// has always resolved them, so both path builders reject the same headers with the same error.
/// `on_export` sees each export's class index, resolved unless `Null`, in export order.
fn resolve_every_index<B: PathBuilder, I: ImportLinks, E: ExportLinks>(
    resolver: &mut IndexPathResolver<'_, B, I, E>,
    mut on_export: impl FnMut(&IndexPathResolver<'_, B, I, E>, PackageIndex) -> Result<(), PackageError>,
) -> Result<(), PackageError> {
    for index in 0..resolver.imports.len() {
        resolver.ensure_resolved(
            PackageIndex::Import(crate::convert::u32_from_table_index(index)),
            "Imports",
        )?;
    }
    for index in 0..resolver.exports.len() {
        resolver.ensure_resolved(
            PackageIndex::Export(crate::convert::u32_from_table_index(index)),
            "Exports",
        )?;
        let class_index = resolver.exports[index].class_index();
        if class_index != PackageIndex::Null {
            resolver.ensure_resolved(class_index, "Exports.ClassIndex")?;
        }
        on_export(resolver, class_index)?;
    }
    Ok(())
}

impl PackageSummary {
    #[must_use]
    pub fn has_culture_invariant_text(&self) -> bool {
        // UE 4.27/5.3 Text.cpp, FEditorObjectVersion::CultureInvariantTextSerializationKeyStability.
        const EDITOR: Guid = Guid {
            a: 0xE4B0_68ED,
            b: 0xF494_42E9,
            c: 0xA231_DA0B,
            d: 0x2E46_BB41,
        };
        self.custom_versions
            .iter()
            .any(|version| version.key == EDITOR && version.version >= 32)
    }

    /// UE 5.8 FText/StringTable translator notes are editor-only package data.
    /// Saved packages are not network archives (TextHistory_Base's third gate).
    #[must_use]
    pub fn has_text_dev_notes(&self) -> bool {
        // UE 5.8 TextHistory.cpp, FortniteMain AddDevNotesToFText (260).
        const FORTNITE_MAIN: Guid = Guid {
            a: 0x601D_1886,
            b: 0xAC64_4F84,
            c: 0xAA16_D3DE,
            d: 0x0DEA_C7D6,
        };
        !self
            .versions
            .package_flags
            .contains(PackageFlags::FILTER_EDITOR_ONLY)
            && self
                .custom_versions
                .iter()
                .any(|version| version.key == FORTNITE_MAIN && version.version >= 260)
    }

    /// UE 5.8 `UEnum::Serialize` writes a `uint8 UnderlyingType` after `CppForm`.
    #[must_use]
    pub fn has_enum_underlying_type(&self) -> bool {
        // UE 5.8 FortniteMainBranchObjectVersions.inl, EnumUnderlyingType (255).
        const FORTNITE_MAIN: Guid = Guid {
            a: 0x601D_1886,
            b: 0xAC64_4F84,
            c: 0xAA16_D3DE,
            d: 0x0DEA_C7D6,
        };
        self.custom_versions
            .iter()
            .any(|version| version.key == FORTNITE_MAIN && version.version >= 255)
    }

    /// Parses and validates a classic package summary.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed data, unsupported versions, swapped
    /// endianness, cooked packages, unversioned properties, or invalid table
    /// ranges.
    pub fn parse(source: &[u8]) -> Result<Self, PackageError> {
        Self::parse_with_file_len(source, source.len())
    }

    /// Parses a summary from a file prefix while validating its offsets against the complete file
    /// length.
    ///
    /// # Errors
    ///
    /// Returns an error when the summary prefix is incomplete or malformed, or when its declared
    /// tables point outside `file_len`.
    pub fn parse_with_file_len(source: &[u8], file_len: usize) -> Result<Self, PackageError> {
        let mut reader = Reader::new(source);
        let start = reader.tell();

        let tag = reader.read_u32("Summary.Tag")?;
        match tag {
            PACKAGE_FILE_TAG => {}
            PACKAGE_FILE_TAG_SWAPPED => {
                return Err(PackageError::new(
                    PackageErrorKind::UnsupportedCapability,
                    Some(0),
                    "Summary.Tag",
                    "big-endian package byte swapping is not implemented",
                ));
            }
            _ => {
                return Err(PackageError::new(
                    PackageErrorKind::UnsupportedFormat,
                    Some(0),
                    "Summary.Tag",
                    format!("expected package tag 0x{PACKAGE_FILE_TAG:08X}, got 0x{tag:08X}"),
                ));
            }
        }

        let legacy_file_version = reader.read_i32("Summary.LegacyFileVersion")?;
        validate_legacy_version(legacy_file_version, reader.tell() - 4)?;
        let legacy_ue3 = if legacy_file_version != -4 {
            Some(reader.read_i32("Summary.LegacyUE3Version")?)
        } else {
            None
        };
        let ue4 = reader.read_i32("Summary.FileVersionUE4")?;
        let ue5 = if legacy_file_version <= -8 {
            reader.read_i32("Summary.FileVersionUE5")?
        } else {
            0
        };
        let licensee = reader.read_i32("Summary.FileVersionLicenseeUE")?;

        let mut versions = VersionContext {
            legacy_file_version,
            legacy_ue3,
            ue4,
            ue5,
            licensee,
            package_flags: PackageFlags::default(),
        };
        validate_package_versions(&versions, reader.tell())?;

        let (saved_hash, total_header_size) = if versions.is_at_least_ue5(UE5_PACKAGE_SAVED_HASH) {
            (
                reader.read_io_hash("Summary.SavedHash")?,
                read_non_negative_u32(&mut reader, "Summary.TotalHeaderSize")?,
            )
        } else {
            (IoHash::default(), 0)
        };

        let custom_versions = read_custom_versions(&mut reader, legacy_file_version)?;
        let total_header_size = if versions.is_at_least_ue5(UE5_PACKAGE_SAVED_HASH) {
            total_header_size
        } else {
            read_non_negative_u32(&mut reader, "Summary.TotalHeaderSize")?
        };
        let package_name = reader.read_fstring("Summary.PackageName")?;
        let package_flags = PackageFlags::from_bits(reader.read_u32("Summary.PackageFlags")?);
        versions.package_flags = package_flags;

        reject_unsupported_flags(package_flags, reader.tell() - 4)?;

        let names = read_table(&mut reader, "Summary.Names")?;
        let soft_object_paths = versions
            .is_at_least_ue5(UE5_ADD_SOFT_OBJECT_PATH_LIST)
            .then(|| read_table(&mut reader, "Summary.SoftObjectPaths"))
            .transpose()?;
        let filter_editor_only = package_flags.contains(PackageFlags::FILTER_EDITOR_ONLY);
        let localization_id = (!filter_editor_only
            && versions.is_at_least_ue4(UE4_ADDED_PACKAGE_SUMMARY_LOCALIZATION_ID))
        .then(|| reader.read_fstring("Summary.LocalizationId"))
        .transpose()?;
        let gatherable_text_data = versions
            .is_at_least_ue4(UE4_SERIALIZE_TEXT_IN_PACKAGES)
            .then(|| read_table(&mut reader, "Summary.GatherableTextData"))
            .transpose()?;
        let exports = read_table(&mut reader, "Summary.Exports")?;
        let imports = read_table(&mut reader, "Summary.Imports")?;
        let cell_exports = versions
            .is_at_least_ue5(UE5_VERSE_CELLS)
            .then(|| read_table(&mut reader, "Summary.CellExports"))
            .transpose()?;
        let cell_imports = versions
            .is_at_least_ue5(UE5_VERSE_CELLS)
            .then(|| read_table(&mut reader, "Summary.CellImports"))
            .transpose()?;
        let metadata_offset = versions
            .is_at_least_ue5(UE5_METADATA_SERIALIZATION_OFFSET)
            .then(|| read_offset(&mut reader, "Summary.MetaDataOffset"))
            .transpose()?;
        let depends_offset = read_offset(&mut reader, "Summary.DependsOffset")?;
        let soft_package_references = versions
            .is_at_least_ue4(UE4_ADD_STRING_ASSET_REFERENCES_MAP)
            .then(|| read_table(&mut reader, "Summary.SoftPackageReferences"))
            .transpose()?;
        let searchable_names_offset = versions
            .is_at_least_ue4(UE4_ADDED_SEARCHABLE_NAMES)
            .then(|| read_offset(&mut reader, "Summary.SearchableNamesOffset"))
            .transpose()?;
        let thumbnail_table_offset = read_offset(&mut reader, "Summary.ThumbnailTableOffset")?;
        let import_type_hierarchies = versions
            .is_at_least_ue5(UE5_IMPORT_TYPE_HIERARCHIES)
            .then(|| read_table(&mut reader, "Summary.ImportTypeHierarchies"))
            .transpose()?;

        let legacy_guid = (!versions.is_at_least_ue5(UE5_PACKAGE_SAVED_HASH))
            .then(|| reader.read_guid("Summary.LegacyGuid"))
            .transpose()?;
        let saved_hash = legacy_guid.map_or(saved_hash, io_hash_from_guid);
        let persistent_guid = (!filter_editor_only
            && versions.is_at_least_ue4(UE4_ADDED_PACKAGE_OWNER))
        .then(|| reader.read_guid("Summary.PersistentGuid"))
        .transpose()?;
        if !filter_editor_only
            && versions.is_at_least_ue4(UE4_ADDED_PACKAGE_OWNER)
            && !versions.is_at_least_ue4(UE4_NON_OUTER_PACKAGE_IMPORT)
        {
            reader.read_guid("Summary.OwnerPersistentGuid")?;
        }

        let raw_generations = reader.read_tarray("Summary.Generations", 8, |reader, index| {
            Ok((
                reader.read_i32(&format_args!("Summary.Generations[{index}].ExportCount"))?,
                reader.read_i32(&format_args!("Summary.Generations[{index}].NameCount"))?,
            ))
        })?;
        let generations = raw_generations
            .into_iter()
            .enumerate()
            .map(|(index, (export_count, name_count))| {
                Ok(GenerationInfo {
                    export_count: checked_non_negative_i32(
                        export_count,
                        &format_args!("Summary.Generations[{index}].ExportCount"),
                    )?,
                    name_count: checked_non_negative_i32(
                        name_count,
                        &format_args!("Summary.Generations[{index}].NameCount"),
                    )?,
                })
            })
            .collect::<Result<Vec<_>, PackageError>>()?;

        let saved_by_engine_version = if versions.is_at_least_ue4(UE4_ENGINE_VERSION_OBJECT) {
            read_engine_version(&mut reader, "Summary.SavedByEngineVersion")?
        } else {
            let changelist = reader.read_u32("Summary.EngineChangelist")?;
            EngineVersion {
                major: 4,
                minor: 0,
                patch: 0,
                changelist,
                branch: String::new(),
            }
        };
        let compatible_with_engine_version =
            if versions.is_at_least_ue4(UE4_PACKAGE_SUMMARY_HAS_COMPATIBLE_ENGINE_VERSION) {
                read_engine_version(&mut reader, "Summary.CompatibleWithEngineVersion")?
            } else {
                saved_by_engine_version.clone()
            };

        let compression_flags = reader.read_u32("Summary.CompressionFlags")?;
        let compressed_chunks =
            reader.read_tarray("Summary.CompressedChunks", 16, |reader, index| {
                reader.skip(16, &format_args!("Summary.CompressedChunks[{index}]"))?;
                Ok(())
            })?;
        if !compressed_chunks.is_empty() {
            return Err(PackageError::new(
                PackageErrorKind::UnsupportedCapability,
                Some(reader.tell()),
                "Summary.CompressedChunks",
                "package-level compression is not supported",
            ));
        }

        let package_source = reader.read_u32("Summary.PackageSource")?;
        let _: Vec<String> =
            reader.read_tarray("Summary.AdditionalPackagesToCook", 4, |reader, index| {
                reader.read_fstring(&format_args!("Summary.AdditionalPackagesToCook[{index}]"))
            })?;
        if legacy_file_version > -7 {
            let allocation_count =
                read_non_negative_u32(&mut reader, "Summary.NumTextureAllocations")?;
            if allocation_count != 0 {
                return Err(PackageError::new(
                    PackageErrorKind::UnsupportedCapability,
                    Some(reader.tell() - 4),
                    "Summary.NumTextureAllocations",
                    "legacy texture allocation data is not supported",
                ));
            }
        }

        let asset_registry_data_offset =
            read_offset(&mut reader, "Summary.AssetRegistryDataOffset")?;
        let bulk_data_start_offset =
            read_non_negative_u64(&mut reader, "Summary.BulkDataStartOffset")?;
        let world_tile_info_data_offset = versions
            .is_at_least_ue4(UE4_WORLD_LEVEL_INFO)
            .then(|| read_offset(&mut reader, "Summary.WorldTileInfoDataOffset"))
            .transpose()?;
        let chunk_ids = if versions.is_at_least_ue4(UE4_CHANGED_CHUNK_ID_TO_ARRAY) {
            reader.read_tarray("Summary.ChunkIDs", 4, |reader, index| {
                reader.read_i32(&format_args!("Summary.ChunkIDs[{index}]"))
            })?
        } else {
            Vec::new()
        };
        let preload_dependencies = versions
            .is_at_least_ue4(UE4_PRELOAD_DEPENDENCIES_IN_COOKED_EXPORTS)
            .then(|| read_optional_table(&mut reader, "Summary.PreloadDependencies"))
            .transpose()?;
        let preload_dependencies = preload_dependencies.flatten();
        let names_referenced_from_export_data_count =
            if versions.is_at_least_ue5(UE5_NAMES_REFERENCED_FROM_EXPORT_DATA) {
                read_non_negative_u32(&mut reader, "Summary.NamesReferencedFromExportDataCount")?
            } else {
                names.count
            };
        let payload_toc_offset = if versions.is_at_least_ue5(UE5_PAYLOAD_TOC) {
            read_optional_offset(&mut reader, "Summary.PayloadTocOffset")?
        } else {
            None
        };
        let data_resource_offset = if versions.is_at_least_ue5(UE5_DATA_RESOURCES) {
            read_optional_i32_offset(&mut reader, "Summary.DataResourceOffset")?
        } else {
            None
        };

        let span = Span::new(start, reader.tell() - start)?;
        let summary = Self {
            span,
            versions,
            custom_versions,
            saved_hash,
            total_header_size,
            package_name,
            names,
            soft_object_paths,
            localization_id,
            gatherable_text_data,
            exports,
            imports,
            cell_exports,
            cell_imports,
            metadata_offset,
            depends_offset,
            soft_package_references,
            searchable_names_offset,
            thumbnail_table_offset,
            import_type_hierarchies,
            persistent_guid,
            generations,
            saved_by_engine_version,
            compatible_with_engine_version,
            compression_flags,
            package_source,
            asset_registry_data_offset,
            bulk_data_start_offset,
            world_tile_info_data_offset,
            chunk_ids,
            preload_dependencies,
            names_referenced_from_export_data_count,
            payload_toc_offset,
            data_resource_offset,
        };
        summary.validate(file_len)?;
        Ok(summary)
    }

    fn validate(&self, file_len: usize) -> Result<(), PackageError> {
        let file_len = crate::convert::u64_from_usize(file_len);
        if self.total_header_size == 0 || u64::from(self.total_header_size) > file_len {
            return Err(PackageError::new(
                PackageErrorKind::MalformedData,
                Some(0),
                "Summary.TotalHeaderSize",
                format!(
                    "header size {} is outside file length {file_len}",
                    self.total_header_size
                ),
            ));
        }
        for (path, table) in [
            ("Summary.Names", Some(self.names)),
            ("Summary.Exports", Some(self.exports)),
            ("Summary.Imports", Some(self.imports)),
            ("Summary.SoftObjectPaths", self.soft_object_paths),
            ("Summary.GatherableTextData", self.gatherable_text_data),
            ("Summary.CellExports", self.cell_exports),
            ("Summary.CellImports", self.cell_imports),
            (
                "Summary.SoftPackageReferences",
                self.soft_package_references,
            ),
            (
                "Summary.ImportTypeHierarchies",
                self.import_type_hierarchies,
            ),
            ("Summary.PreloadDependencies", self.preload_dependencies),
        ] {
            if let Some(table) = table {
                validate_table_location(path, table, file_len)?;
            }
        }
        Ok(())
    }
}

fn validate_legacy_version(version: i32, offset: u64) -> Result<(), PackageError> {
    if version >= 0 {
        return Err(PackageError::new(
            PackageErrorKind::UnsupportedFormat,
            Some(offset),
            "Summary.LegacyFileVersion",
            "UE3-style package versions are not supported",
        ));
    }
    if version < VersionContext::CURRENT_LEGACY_FILE_VERSION {
        return Err(PackageError::new(
            PackageErrorKind::UnsupportedVersion,
            Some(offset),
            "Summary.LegacyFileVersion",
            format!("future legacy package version {version} is not safely parseable"),
        ));
    }
    if version > VersionContext::OLDEST_SUPPORTED_LEGACY_FILE_VERSION {
        return Err(PackageError::new(
            PackageErrorKind::UnsupportedVersion,
            Some(offset),
            "Summary.LegacyFileVersion",
            format!("legacy package version {version} predates custom-version support"),
        ));
    }
    Ok(())
}

fn validate_package_versions(versions: &VersionContext, offset: u64) -> Result<(), PackageError> {
    if versions.is_unversioned() {
        return Err(PackageError::new(
            PackageErrorKind::UnsupportedCapability,
            Some(offset),
            "Summary.Version",
            "unversioned package summaries cannot be interpreted safely",
        ));
    }
    if versions.ue4 < VersionContext::OLDEST_LOADABLE_UE4 {
        return Err(PackageError::new(
            PackageErrorKind::UnsupportedVersion,
            Some(offset),
            "Summary.FileVersionUE4",
            format!("UE4 version {} is too old", versions.ue4),
        ));
    }
    if versions.ue4 > VersionContext::LATEST_SUPPORTED_UE4
        || versions.ue5 > VersionContext::LATEST_SUPPORTED_UE5
        || (versions.ue5 != 0 && versions.ue5 < 1000)
    {
        return Err(PackageError::new(
            PackageErrorKind::UnsupportedVersion,
            Some(offset),
            "Summary.Version",
            format!(
                "package version UE4={} UE5={} is outside supported UE4={} UE5=0 or 1000..={}",
                versions.ue4,
                versions.ue5,
                VersionContext::LATEST_SUPPORTED_UE4,
                VersionContext::LATEST_SUPPORTED_UE5
            ),
        ));
    }
    Ok(())
}

fn reject_unsupported_flags(flags: PackageFlags, offset: u64) -> Result<(), PackageError> {
    if flags.contains(PackageFlags::COOKED) {
        return Err(PackageError::new(
            PackageErrorKind::UnsupportedCapability,
            Some(offset),
            "Summary.PackageFlags",
            "cooked packages are outside the current parser contract",
        ));
    }
    if flags.contains(PackageFlags::UNVERSIONED_PROPERTIES) {
        return Err(PackageError::new(
            PackageErrorKind::UnsupportedCapability,
            Some(offset),
            "Summary.PackageFlags",
            "unversioned property serialization is outside the current parser contract",
        ));
    }
    Ok(())
}

fn read_custom_versions(
    reader: &mut Reader<'_>,
    legacy_file_version: i32,
) -> Result<Vec<CustomVersion>, PackageError> {
    let mut seen = BTreeMap::new();
    let count = reader.read_count("Summary.CustomVersions.Count")?;
    let capacity =
        reader.checked_vec_capacity::<CustomVersion>(count, 8, "Summary.CustomVersions.Count")?;
    let mut versions = Vec::with_capacity(capacity);
    for index in 0..count {
        let path = IndexedPath::new("Summary.CustomVersions", index);
        let version = match legacy_file_version {
            -2 => CustomVersion {
                key: Guid {
                    a: 0,
                    b: 0,
                    c: 0,
                    d: reader.read_u32(&format_args!("{path}.Tag"))?,
                },
                version: reader.read_i32(&format_args!("{path}.Version"))?,
                friendly_name: None,
            },
            -5..=-3 => CustomVersion {
                key: reader.read_guid(&format_args!("{path}.Key"))?,
                version: reader.read_i32(&format_args!("{path}.Version"))?,
                friendly_name: Some(reader.read_fstring(&format_args!("{path}.FriendlyName"))?),
            },
            -9..=-6 => CustomVersion {
                key: reader.read_guid(&format_args!("{path}.Key"))?,
                version: reader.read_i32(&format_args!("{path}.Version"))?,
                friendly_name: None,
            },
            _ => {
                return Err(PackageError::new(
                    PackageErrorKind::UnsupportedVersion,
                    Some(reader.tell()),
                    "Summary.CustomVersions",
                    format!(
                        "custom-version layout for legacy file version {legacy_file_version} is not supported"
                    ),
                ));
            }
        };
        versions.push(version);
    }
    for version in &versions {
        if seen.insert(version.key, version.version).is_some() {
            return Err(PackageError::new(
                PackageErrorKind::MalformedData,
                Some(reader.tell()),
                "Summary.CustomVersions",
                "duplicate custom-version GUID",
            ));
        }
    }
    Ok(versions)
}

fn read_table(reader: &mut Reader<'_>, path: &str) -> Result<TableLocation, PackageError> {
    Ok(TableLocation {
        count: read_non_negative_u32(reader, &format_args!("{path}.Count"))?,
        offset: read_offset(reader, &format_args!("{path}.Offset"))?,
    })
}

fn read_soft_object_path_list(
    source: &[u8],
    summary: &PackageSummary,
    names: &[String],
) -> Result<Vec<String>, PackageError> {
    let mut paths = Vec::new();
    walk_soft_object_path_list(source, summary, |entry| match entry {
        SoftObjectPathEntry::Count(capacity) => paths.reserve_exact(capacity),
        SoftObjectPathEntry::Path {
            package,
            asset,
            sub_path,
        } => {
            let formatted = format_top_level_asset_path(names, package, asset, &sub_path);
            paths.push(sanitize_soft_object_path_table_entry(formatted));
        }
    })?;
    Ok(paths)
}

/// What `walk_soft_object_path_list` reads: the checked capacity, then each entry.
enum SoftObjectPathEntry<'a> {
    Count(usize),
    Path {
        package: crate::archive::NameRef,
        asset: crate::archive::NameRef,
        sub_path: Cow<'a, str>,
    },
}

/// Reads the summary's soft object path table, as `read_soft_object_path_list` does, handing each
/// entry's name references and subpath to `on_entry` (ASCII subpaths borrow `source`). Every
/// entry is read and checked even when `on_entry` keeps nothing.
fn walk_soft_object_path_list<'a>(
    source: &'a [u8],
    summary: &PackageSummary,
    mut on_entry: impl FnMut(SoftObjectPathEntry<'a>),
) -> Result<(), PackageError> {
    let Some(table) = summary.soft_object_paths.as_ref() else {
        return Ok(());
    };
    if table.count == 0 {
        return Ok(());
    }

    let count = usize::try_from(table.count).map_err(|error| {
        PackageError::new(
            PackageErrorKind::MalformedData,
            Some(table.offset.get()),
            "Summary.SoftObjectPaths.Count",
            format!("soft object path count does not fit in usize: {error}"),
        )
    })?;

    // Each entry is an `FSoftObjectPath`: an `FTopLevelAssetPath`
    // (`FName` PackageName + `FName` AssetName, each a name-map index pair)
    // followed by the `FString` SubPathString.
    let mut reader = Reader::new(source);
    reader.seek(table.offset.get(), "Summary.SoftObjectPaths")?;
    let capacity =
        reader.checked_vec_capacity::<String>(count, 20, "Summary.SoftObjectPaths.Count")?;
    on_entry(SoftObjectPathEntry::Count(capacity));
    for index in 0..count {
        let entry_path = IndexedPath::new("Summary.SoftObjectPaths", index);
        let package = reader.read_name_ref(&format_args!("{entry_path}.PackageName"))?;
        let asset = reader.read_name_ref(&format_args!("{entry_path}.AssetName"))?;
        let sub_path =
            reader.read_soft_object_subpath_cow(&format_args!("{entry_path}.SubPath"))?;
        on_entry(SoftObjectPathEntry::Path {
            package,
            asset,
            sub_path,
        });
    }
    Ok(())
}

/// Formats an `FSoftObjectPath` from its `FTopLevelAssetPath` name parts and
/// subpath. An unset/`None` package yields the empty string (an unset ref);
/// otherwise the result is `PackageName.AssetName[:SubPath]`. Name references
/// that fail to resolve degrade to empty rather than failing the package parse,
/// matching the header table's tolerance for placeholder entries.
fn format_top_level_asset_path<S: AsRef<str>>(
    names: &[S],
    package: crate::archive::NameRef,
    asset: crate::archive::NameRef,
    sub_path: &str,
) -> String {
    let resolve = |name| match resolve_name_ref_cow(names, name) {
        Ok(name) if name != "None" => name,
        _ => Cow::Borrowed(""),
    };
    let package = resolve(package);
    if package.is_empty() {
        return String::new();
    }
    let asset = resolve(asset);
    let mut path = String::with_capacity(package.len() + 1 + asset.len() + 1 + sub_path.len());
    path.push_str(&package);
    if !asset.is_empty() {
        path.push('.');
        path.push_str(&asset);
    }
    if !sub_path.is_empty() {
        path.push(':');
        path.push_str(sub_path);
    }
    path
}

/// Editor packages should only store `/Package/Asset` literals (or empty) in the
/// header table. Reject malformed spans that overlap adjacent header sections.
fn sanitize_soft_object_path_table_entry(path: String) -> String {
    if is_plausible_soft_object_path(&path) {
        path
    } else {
        String::new()
    }
}

fn is_plausible_soft_object_path(path: &str) -> bool {
    if path.is_empty() {
        return true;
    }
    if !path.starts_with('/') {
        return false;
    }
    path.chars().all(|ch| {
        ch == ':' || ch == '.' || ch == '_' || ch == '-' || ch.is_ascii_alphanumeric() || ch == '/'
    })
}

fn read_optional_table(
    reader: &mut Reader<'_>,
    path: &str,
) -> Result<Option<TableLocation>, PackageError> {
    let count_offset = reader.tell();
    let count = reader.read_i32(&format_args!("{path}.Count"))?;
    let offset = read_offset(reader, &format_args!("{path}.Offset"))?;
    match count {
        -1 => Ok(None),
        0.. => Ok(Some(TableLocation {
            count: crate::convert::u32_from_checked(count),
            offset,
        })),
        _ => Err(PackageError::new(
            PackageErrorKind::MalformedData,
            Some(count_offset),
            format!("{path}.Count"),
            format!("optional table count must be -1 or non-negative, got {count}"),
        )),
    }
}

/// The name map, each name kept as `keep` makes it: owned, or borrowed from the source when ASCII.
fn read_name_map<'a, T>(
    reader: &mut Reader<'a>,
    summary: &PackageSummary,
    keep: impl Fn(Cow<'a, str>) -> T,
) -> Result<Vec<T>, PackageError> {
    reader.seek(summary.names.offset.get(), "Names")?;
    let count = usize::try_from(summary.names.count).map_err(|_| {
        PackageError::new(
            PackageErrorKind::MalformedData,
            Some(summary.names.offset.get()),
            "Names.Count",
            "name count does not fit in usize",
        )
    })?;
    let capacity = reader.checked_vec_capacity::<String>(count, 4, "Names.Count")?;
    let mut names = Vec::with_capacity(capacity);
    let has_hashes = summary.versions.is_at_least_ue4(UE4_NAME_HASHES_SERIALIZED);

    for index in 0..count {
        // ASCII names borrow the source until `keep` copies them once, at their exact length.
        names.push(keep(
            reader.read_fstring_cow(&format_args!("Names[{index}]"))?,
        ));
        if has_hashes {
            reader.skip(4, &format_args!("Names[{index}].Hashes"))?;
        }
    }
    Ok(names)
}

struct IndexedPath<'a> {
    collection: &'a str,
    index: usize,
}

impl<'a> IndexedPath<'a> {
    const fn new(collection: &'a str, index: usize) -> Self {
        Self { collection, index }
    }
}

impl fmt::Display for IndexedPath<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}[{}]", self.collection, self.index)
    }
}

fn read_import_map(
    reader: &mut Reader<'_>,
    summary: &PackageSummary,
    names: usize,
) -> Result<Vec<Import>, PackageError> {
    let mut imports = Vec::new();
    read_import_map_into(reader, summary, names, &mut imports, |import| import)?;
    Ok(imports)
}

/// Reads and checks the import map as [`read_import_map`] does, appending what `keep` makes of
/// each import to `imports`.
fn read_import_map_into<T>(
    reader: &mut Reader<'_>,
    summary: &PackageSummary,
    names: usize,
    imports: &mut Vec<T>,
    keep: impl Fn(Import) -> T,
) -> Result<(), PackageError> {
    reader.seek(summary.imports.offset.get(), "Imports")?;
    let count = usize::try_from(summary.imports.count).map_err(|_| {
        PackageError::new(
            PackageErrorKind::MalformedData,
            Some(summary.imports.offset.get()),
            "Imports.Count",
            "import count does not fit in usize",
        )
    })?;
    // The bound is the full import's, whatever `keep` makes, so both reads reject the same counts.
    let capacity = reader.checked_vec_capacity::<Import>(count, 28, "Imports.Count")?;
    imports.reserve(capacity);

    let has_package_name = !summary
        .versions
        .package_flags
        .contains(PackageFlags::FILTER_EDITOR_ONLY)
        && summary
            .versions
            .is_at_least_ue4(UE4_NON_OUTER_PACKAGE_IMPORT);
    let has_import_optional = summary.versions.is_at_least_ue5(UE5_OPTIONAL_RESOURCES);

    for index in 0..count {
        let path = IndexedPath::new("Imports", index);
        let class_package = reader.read_name_ref(&format_args!("{path}.ClassPackage"))?;
        validate_name_ref(names, class_package, &format_args!("{path}.ClassPackage"))?;
        let class_name = reader.read_name_ref(&format_args!("{path}.ClassName"))?;
        validate_name_ref(names, class_name, &format_args!("{path}.ClassName"))?;
        let outer_index = PackageIndex::parse(reader.read_i32(&format_args!("{path}.OuterIndex"))?);
        let object_name = reader.read_name_ref(&format_args!("{path}.ObjectName"))?;
        validate_name_ref(names, object_name, &format_args!("{path}.ObjectName"))?;
        let package_name = if has_package_name {
            let name = reader.read_name_ref(&format_args!("{path}.PackageName"))?;
            validate_name_ref(names, name, &format_args!("{path}.PackageName"))?;
            Some(name)
        } else {
            None
        };
        let import_optional = if has_import_optional {
            Some(read_archive_bool(
                reader,
                &format_args!("{path}.bImportOptional"),
            )?)
        } else {
            None
        };

        imports.push(keep(Import {
            class_package,
            class_name,
            outer_index,
            object_name,
            package_name,
            import_optional,
            object_path: ObjectPath::empty(),
            class_path: ObjectPath::empty(),
        }));
    }
    Ok(())
}

fn read_export_map(
    reader: &mut Reader<'_>,
    summary: &PackageSummary,
    names: usize,
    file_len: usize,
) -> Result<Vec<Export>, PackageError> {
    let mut exports = Vec::new();
    read_export_map_into(reader, summary, names, file_len, &mut exports, |export| {
        export
    })?;
    Ok(exports)
}

/// Reads and checks the export map as [`read_export_map`] does, appending what `keep` makes of
/// each export to `exports`.
fn read_export_map_into<T>(
    reader: &mut Reader<'_>,
    summary: &PackageSummary,
    names: usize,
    file_len: usize,
    exports: &mut Vec<T>,
    keep: impl Fn(Export) -> T,
) -> Result<(), PackageError> {
    reader.seek(summary.exports.offset.get(), "Exports")?;
    let count = usize::try_from(summary.exports.count).map_err(|_| {
        PackageError::new(
            PackageErrorKind::MalformedData,
            Some(summary.exports.offset.get()),
            "Exports.Count",
            "export count does not fit in usize",
        )
    })?;
    // The bound is the full export's, whatever `keep` makes, so both reads reject the same counts.
    let capacity = reader.checked_vec_capacity::<Export>(count, 64, "Exports.Count")?;
    exports.reserve(capacity);

    let versions = &summary.versions;
    let has_template_index = versions.is_at_least_ue4(UE4_TEMPLATE_INDEX_IN_COOKED_EXPORTS);
    let has_64bit_serial = versions.is_at_least_ue4(UE4_64BIT_EXPORTMAP_SERIALSIZES);
    let has_package_guid = !versions.is_at_least_ue5(UE5_REMOVE_OBJECT_EXPORT_PACKAGE_GUID);
    let has_inherited = versions.is_at_least_ue5(UE5_TRACK_OBJECT_EXPORT_IS_INHERITED);
    let has_not_always_loaded = versions.is_at_least_ue4(UE4_LOAD_FOR_EDITOR_GAME);
    let has_is_asset = versions.is_at_least_ue4(UE4_COOKED_ASSETS_IN_EDITOR_SUPPORT);
    let has_generate_public_hash = versions.is_at_least_ue5(UE5_OPTIONAL_RESOURCES);
    let has_preload_deps = versions.is_at_least_ue4(UE4_PRELOAD_DEPENDENCIES_IN_COOKED_EXPORTS);
    let has_script_offsets = versions.is_at_least_ue5(UE5_SCRIPT_SERIALIZATION_OFFSET);
    let file_len_u64 = crate::convert::u64_from_usize(file_len);

    let mut start_index = 0_usize;
    const UE5_MODERN_EXPORT_BYTES: usize = 112;
    let is_modern_ue5 = has_template_index
        && has_64bit_serial
        && !has_package_guid
        && has_inherited
        && has_not_always_loaded
        && has_is_asset
        && has_generate_public_hash
        && has_preload_deps
        && has_script_offsets;

    if is_modern_ue5
        && let Some(total_bytes) = count.checked_mul(UE5_MODERN_EXPORT_BYTES)
        && reader.remaining_usize() >= total_bytes
    {
        let slice = &reader.remaining_slice()[..total_bytes];
        let mut parsed = 0_usize;
        for chunk in slice.as_chunks::<UE5_MODERN_EXPORT_BYTES>().0 {
            let class_index =
                PackageIndex::parse(i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
            let super_index =
                PackageIndex::parse(i32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
            let template_index = PackageIndex::parse(i32::from_le_bytes([
                chunk[8], chunk[9], chunk[10], chunk[11],
            ]));
            let outer_index = PackageIndex::parse(i32::from_le_bytes([
                chunk[12], chunk[13], chunk[14], chunk[15],
            ]));
            let name_index = u32::from_le_bytes([chunk[16], chunk[17], chunk[18], chunk[19]]);
            let name_number = u32::from_le_bytes([chunk[20], chunk[21], chunk[22], chunk[23]]);
            let object_flags = u32::from_le_bytes([chunk[24], chunk[25], chunk[26], chunk[27]]);
            let serial_size = i64::from_le_bytes([
                chunk[28], chunk[29], chunk[30], chunk[31], chunk[32], chunk[33], chunk[34],
                chunk[35],
            ]);
            let serial_offset = i64::from_le_bytes([
                chunk[36], chunk[37], chunk[38], chunk[39], chunk[40], chunk[41], chunk[42],
                chunk[43],
            ]);
            let b_forced = u32::from_le_bytes([chunk[44], chunk[45], chunk[46], chunk[47]]);
            let b_not_client = u32::from_le_bytes([chunk[48], chunk[49], chunk[50], chunk[51]]);
            let b_not_server = u32::from_le_bytes([chunk[52], chunk[53], chunk[54], chunk[55]]);
            let b_inherited = u32::from_le_bytes([chunk[56], chunk[57], chunk[58], chunk[59]]);
            let package_flags = u32::from_le_bytes([chunk[60], chunk[61], chunk[62], chunk[63]]);
            let b_not_always = u32::from_le_bytes([chunk[64], chunk[65], chunk[66], chunk[67]]);
            let b_is_asset = u32::from_le_bytes([chunk[68], chunk[69], chunk[70], chunk[71]]);
            let b_gen_hash = u32::from_le_bytes([chunk[72], chunk[73], chunk[74], chunk[75]]);
            // bytes 76..96: PreloadDependencies (5 * i32 = 20 bytes skipped)
            let script_start = i64::from_le_bytes([
                chunk[96], chunk[97], chunk[98], chunk[99], chunk[100], chunk[101], chunk[102],
                chunk[103],
            ]);
            let script_end = i64::from_le_bytes([
                chunk[104], chunk[105], chunk[106], chunk[107], chunk[108], chunk[109], chunk[110],
                chunk[111],
            ]);

            let valid_name = (name_index | name_number) & 0x8000_0000 == 0
                && usize::try_from(name_index).is_ok_and(|index| index < names);
            let valid_bools = (b_forced
                | b_not_client
                | b_not_server
                | b_inherited
                | b_not_always
                | b_is_asset
                | b_gen_hash)
                & !1
                == 0;
            let valid_non_neg = (serial_size | serial_offset | script_start | script_end) >= 0;
            let valid_span = valid_non_neg
                && (serial_offset as u64)
                    .checked_add(serial_size as u64)
                    .is_some_and(|end| end <= file_len_u64);

            if !(valid_name && valid_bools && valid_span) {
                break;
            }

            exports.push(keep(Export {
                class_index,
                super_index,
                template_index: Some(template_index),
                outer_index,
                object_name: crate::archive::NameRef::from_parts(name_index, name_number),
                object_flags,
                serial_size: serial_size as u64,
                serial_offset: FileOffset(serial_offset as u64),
                forced_export: b_forced != 0,
                not_for_client: b_not_client != 0,
                not_for_server: b_not_server != 0,
                inherited_instance: Some(b_inherited != 0),
                package_flags,
                not_always_loaded_for_editor_game: Some(b_not_always != 0),
                is_asset: Some(b_is_asset != 0),
                generate_public_hash: Some(b_gen_hash != 0),
                script_serialization_start_offset: Some(script_start as u64),
                script_serialization_end_offset: Some(script_end as u64),
                object_path: ObjectPath::empty(),
                class_path: None,
            }));
            parsed += 1;
        }
        reader.advance_unchecked_bounded(parsed * UE5_MODERN_EXPORT_BYTES);
        start_index = parsed;
    }

    for index in start_index..count {
        let path = IndexedPath::new("Exports", index);
        let class_index = PackageIndex::parse(reader.read_i32(&format_args!("{path}.ClassIndex"))?);
        let super_index = PackageIndex::parse(reader.read_i32(&format_args!("{path}.SuperIndex"))?);
        let template_index = if has_template_index {
            Some(PackageIndex::parse(
                reader.read_i32(&format_args!("{path}.TemplateIndex"))?,
            ))
        } else {
            None
        };
        let outer_index = PackageIndex::parse(reader.read_i32(&format_args!("{path}.OuterIndex"))?);
        let object_name = reader.read_name_ref(&format_args!("{path}.ObjectName"))?;
        validate_name_ref(names, object_name, &format_args!("{path}.ObjectName"))?;
        let object_flags = reader.read_u32(&format_args!("{path}.ObjectFlags"))?;
        let (serial_size, serial_offset) = if has_64bit_serial {
            let serial_size = read_non_negative_u64(reader, &format_args!("{path}.SerialSize"))?;
            let serial_offset =
                read_non_negative_u64(reader, &format_args!("{path}.SerialOffset"))?;
            (serial_size, FileOffset(serial_offset))
        } else {
            let serial_size = read_non_negative_u32(reader, &format_args!("{path}.SerialSize"))?;
            let serial_offset =
                read_non_negative_u32(reader, &format_args!("{path}.SerialOffset"))?;
            (u64::from(serial_size), FileOffset(u64::from(serial_offset)))
        };
        let forced_export = read_archive_bool(reader, &format_args!("{path}.bForcedExport"))?;
        let not_for_client = read_archive_bool(reader, &format_args!("{path}.bNotForClient"))?;
        let not_for_server = read_archive_bool(reader, &format_args!("{path}.bNotForServer"))?;
        if has_package_guid {
            reader.read_guid(&format_args!("{path}.PackageGuid"))?;
        }
        let inherited_instance = if has_inherited {
            Some(read_archive_bool(
                reader,
                &format_args!("{path}.bIsInheritedInstance"),
            )?)
        } else {
            None
        };
        let package_flags = reader.read_u32(&format_args!("{path}.PackageFlags"))?;
        let not_always_loaded_for_editor_game = if has_not_always_loaded {
            Some(read_archive_bool(
                reader,
                &format_args!("{path}.bNotAlwaysLoadedForEditorGame"),
            )?)
        } else {
            None
        };
        let is_asset = if has_is_asset {
            Some(read_archive_bool(reader, &format_args!("{path}.bIsAsset"))?)
        } else {
            None
        };
        let generate_public_hash = if has_generate_public_hash {
            Some(read_archive_bool(
                reader,
                &format_args!("{path}.bGeneratePublicHash"),
            )?)
        } else {
            None
        };
        if has_preload_deps {
            reader.skip(20, &format_args!("{path}.PreloadDependencies"))?;
        }
        let (script_serialization_start_offset, script_serialization_end_offset) =
            if has_script_offsets {
                (
                    Some(read_non_negative_u64(
                        reader,
                        &format_args!("{path}.ScriptSerializationStartOffset"),
                    )?),
                    Some(read_non_negative_u64(
                        reader,
                        &format_args!("{path}.ScriptSerializationEndOffset"),
                    )?),
                )
            } else {
                (None, None)
            };

        validate_export_span(serial_offset, serial_size, file_len_u64, &path)?;

        exports.push(keep(Export {
            class_index,
            super_index,
            template_index,
            outer_index,
            object_name,
            object_flags,
            serial_size,
            serial_offset,
            forced_export,
            not_for_client,
            not_for_server,
            inherited_instance,
            package_flags,
            not_always_loaded_for_editor_game,
            is_asset,
            generate_public_hash,
            script_serialization_start_offset,
            script_serialization_end_offset,
            object_path: ObjectPath::empty(),
            class_path: None,
        }));
    }
    Ok(())
}

#[inline]
fn read_archive_bool(
    reader: &mut Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<bool, PackageError> {
    let offset = reader.tell();
    match reader.read_u32(path)? {
        0 => Ok(false),
        1 => Ok(true),
        value => Err(PackageError::new(
            PackageErrorKind::MalformedData,
            Some(offset),
            path,
            format!("serialized bool must be 0 or 1, got {value}"),
        )),
    }
}

fn validate_name_ref(
    names: usize,
    name: crate::archive::NameRef,
    path: &(impl fmt::Display + ?Sized),
) -> Result<(), PackageError> {
    if usize::try_from(name.index().get())
        .ok()
        .is_some_and(|index| index < names)
    {
        Ok(())
    } else {
        Err(PackageError::new(
            PackageErrorKind::MalformedData,
            None,
            path,
            format!("name index {} is outside name map", name.index().get()),
        ))
    }
}

fn resolve_name_ref<S: AsRef<str>>(
    names: &[S],
    name: crate::archive::NameRef,
) -> Result<String, PackageError> {
    resolve_name_ref_cow(names, name).map(Cow::into_owned)
}

fn format_u32_decimal(mut value: u32, buf: &mut [u8; 10]) -> &str {
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    std::str::from_utf8(&buf[pos..]).unwrap_or("")
}

fn format_numbered_name(base: &str, suffix: u32) -> String {
    let mut digits = [0u8; 10];
    let digits = format_u32_decimal(suffix, &mut digits);
    let mut out = String::with_capacity(base.len() + 1 + digits.len());
    out.push_str(base);
    out.push('_');
    out.push_str(digits);
    out
}

fn resolve_name_ref_cow<S: AsRef<str>>(
    names: &[S],
    name: crate::archive::NameRef,
) -> Result<Cow<'_, str>, PackageError> {
    validate_name_ref(names.len(), name, "NameRef")?;
    let base = names[crate::convert::usize_from_u32(name.index().get())].as_ref();
    if name.number() == 0 {
        Ok(Cow::Borrowed(base))
    } else {
        Ok(Cow::Owned(format_numbered_name(base, name.number() - 1)))
    }
}

fn join_object_path_name_ref(outer: &str, base: &str, number: u32) -> ObjectPath {
    if number == 0 {
        return join_object_path(outer, base);
    }
    let mut digits = [0u8; 10];
    let digits = format_u32_decimal(number - 1, &mut digits);
    let mut path = String::with_capacity(outer.len() + 1 + base.len() + 1 + digits.len());
    path.push_str(outer);
    path.push('.');
    path.push_str(base);
    path.push('_');
    path.push_str(digits);
    ObjectPath(path)
}

fn resolve_import_class_path(
    import: &Import,
    names: &[String],
) -> Result<ObjectPath, PackageError> {
    let package = resolve_name_ref_cow(names, import.class_package)?;
    let class = resolve_name_ref_cow(names, import.class_name)?;
    let mut path = String::with_capacity(1 + package.len() + 1 + class.len());
    path.push('/');
    path.push_str(&package);
    path.push('.');
    path.push_str(&class);
    Ok(ObjectPath(normalize_object_path_string(path)))
}

/// `path` without the `/None.` or `None.` prefix an unset package leaves.
fn normalized_object_path(path: &str) -> &str {
    path.strip_prefix("/None.")
        .or_else(|| path.strip_prefix("None."))
        .unwrap_or(path)
}

fn normalize_object_path(path: ObjectPath) -> ObjectPath {
    ObjectPath(normalize_object_path_string(path.0))
}

/// [`normalize_object_path`] over an owned string, stripping any prefix in place.
pub(crate) fn normalize_object_path_string(mut path: String) -> String {
    let stripped = path.len() - normalized_object_path(&path).len();
    if stripped != 0 {
        path.replace_range(..stripped, "");
    }
    path
}

fn join_object_path(outer: &str, name: &str) -> ObjectPath {
    let mut path = String::with_capacity(outer.len() + 1 + name.len());
    path.push_str(outer);
    path.push('.');
    path.push_str(name);
    ObjectPath(path)
}

enum PathResolution<P> {
    Unresolved,
    Resolving,
    Resolved { path: P, outer_depth: usize },
}

/// The fields of an import that its object path and outer chain are made of.
pub(crate) trait ImportLinks {
    fn outer_index(&self) -> PackageIndex;
    fn object_name(&self) -> crate::archive::NameRef;
    fn package_name(&self) -> Option<crate::archive::NameRef>;
}

/// The fields of an export that its object path, outer chain and class are made of.
pub(crate) trait ExportLinks {
    fn outer_index(&self) -> PackageIndex;
    fn object_name(&self) -> crate::archive::NameRef;
    fn class_index(&self) -> PackageIndex;
}

impl ImportLinks for Import {
    fn outer_index(&self) -> PackageIndex {
        self.outer_index
    }
    fn object_name(&self) -> crate::archive::NameRef {
        self.object_name
    }
    fn package_name(&self) -> Option<crate::archive::NameRef> {
        self.package_name
    }
}

impl ExportLinks for Export {
    fn outer_index(&self) -> PackageIndex {
        self.outer_index
    }
    fn object_name(&self) -> crate::archive::NameRef {
        self.object_name
    }
    fn class_index(&self) -> PackageIndex {
        self.class_index
    }
}

/// What a resolved package index records. Every builder sees the same walk, so the outer-chain
/// checks (bounds, cycles, depth) reject the same headers whatever a builder keeps.
trait PathBuilder {
    type Path;
    /// An import's path, given its outer's path (`None` when its outer is `Null`).
    fn import_path<I: ImportLinks>(
        &self,
        import: &I,
        outer: Option<&Self::Path>,
    ) -> Result<Self::Path, PackageError>;
    /// An export's path, given its outer's path (`None` when its outer is `Null`).
    fn export_path<E: ExportLinks>(
        &self,
        export: &E,
        outer: Option<&Self::Path>,
    ) -> Result<Self::Path, PackageError>;
}

/// Builds each index's object path, as `Package` records them.
struct ObjectPaths<'a, S> {
    package_name: &'a str,
    names: &'a [S],
}

impl<S: AsRef<str>> PathBuilder for ObjectPaths<'_, S> {
    type Path = ObjectPath;

    fn import_path<I: ImportLinks>(
        &self,
        import: &I,
        outer: Option<&ObjectPath>,
    ) -> Result<ObjectPath, PackageError> {
        let object_name = resolve_name_ref_cow(self.names, import.object_name())?;
        Ok(match outer {
            None => {
                if object_name == "None" {
                    ObjectPath::empty()
                } else if let Some(package_name_ref) = import.package_name() {
                    let package = resolve_name_ref_cow(self.names, package_name_ref)?;
                    let mut path = String::with_capacity(1 + package.len() + 1 + object_name.len());
                    path.push('/');
                    path.push_str(&package);
                    path.push('.');
                    path.push_str(&object_name);
                    ObjectPath(path)
                } else if object_name.starts_with('/') {
                    ObjectPath(object_name.into_owned())
                } else {
                    let mut path = String::with_capacity(1 + object_name.len());
                    path.push('/');
                    path.push_str(&object_name);
                    ObjectPath(path)
                }
            }
            Some(outer) if outer.as_str().is_empty() || outer.as_str() == "/None" => {
                ObjectPath(object_name.into_owned())
            }
            Some(outer) => join_object_path(outer.as_str(), &object_name),
        })
    }

    fn export_path<E: ExportLinks>(
        &self,
        export: &E,
        outer: Option<&ObjectPath>,
    ) -> Result<ObjectPath, PackageError> {
        let name = export.object_name();
        validate_name_ref(self.names.len(), name, "NameRef")?;
        let base = self.names[crate::convert::usize_from_u32(name.index().get())].as_ref();
        Ok(join_object_path_name_ref(
            outer.map_or(self.package_name, ObjectPath::as_str),
            base,
            name.number(),
        ))
    }
}

/// Records only that an index resolved: the outer-chain checks without building any path.
struct ChainsOnly;

impl PathBuilder for ChainsOnly {
    type Path = ();

    fn import_path<I: ImportLinks>(&self, _: &I, _: Option<&()>) -> Result<(), PackageError> {
        Ok(())
    }

    fn export_path<E: ExportLinks>(&self, _: &E, _: Option<&()>) -> Result<(), PackageError> {
        Ok(())
    }
}

struct IndexPathResolver<'a, B: PathBuilder, I = Import, E = Export> {
    builder: B,
    imports: &'a [I],
    exports: &'a [E],
    import_paths: Vec<PathResolution<B::Path>>,
    export_paths: Vec<PathResolution<B::Path>>,
    /// Deepest unresolved descent seen, so tests can prove the walk stays bounded (P2).
    #[cfg(test)]
    max_descent: usize,
}

impl<'a, S: AsRef<str>> IndexPathResolver<'a, ObjectPaths<'a, S>> {
    fn new(
        package_name: &'a str,
        names: &'a [S],
        imports: &'a [Import],
        exports: &'a [Export],
    ) -> Self {
        Self::with_builder(
            ObjectPaths {
                package_name,
                names,
            },
            imports,
            exports,
        )
    }
}

impl<'a, B: PathBuilder, I: ImportLinks, E: ExportLinks> IndexPathResolver<'a, B, I, E> {
    fn with_builder(builder: B, imports: &'a [I], exports: &'a [E]) -> Self {
        Self {
            builder,
            imports,
            exports,
            import_paths: (0..imports.len())
                .map(|_| PathResolution::Unresolved)
                .collect(),
            export_paths: (0..exports.len())
                .map(|_| PathResolution::Unresolved)
                .collect(),
            #[cfg(test)]
            max_descent: 0,
        }
    }

    fn ensure_resolved(&mut self, index: PackageIndex, path: &str) -> Result<(), PackageError> {
        self.ensure_resolved_at(index, path, 0)
    }

    /// `descent` counts the unresolved entries already on the call stack below this one. The
    /// entry being resolved sits at least `descent` levels under its root, so the depth limit is
    /// enforced before recursing instead of after the whole chain has been walked (P2).
    fn ensure_resolved_at(
        &mut self,
        index: PackageIndex,
        path: &str,
        descent: usize,
    ) -> Result<(), PackageError> {
        match index {
            PackageIndex::Null => Ok(()),
            PackageIndex::Import(import_index) => self.resolve_import(import_index, path, descent),
            PackageIndex::Export(export_index) => self.resolve_export(export_index, path, descent),
        }
    }

    /// Resolves `outer` for an entry at `descent`. A fresh outer sits one level deeper, so a
    /// descent past the limit already proves the starting entry's chain is too deep.
    fn resolve_outer(
        &mut self,
        outer: PackageIndex,
        path: &str,
        descent: usize,
    ) -> Result<(), PackageError> {
        let outer_descent = descent + 1;
        self.validate_outer_depth(outer_descent, path)?;
        #[cfg(test)]
        {
            self.max_descent = self.max_descent.max(outer_descent);
        }
        self.ensure_resolved_at(outer, path, outer_descent)
    }

    fn resolve_import(
        &mut self,
        import_index: u32,
        path: &str,
        descent: usize,
    ) -> Result<(), PackageError> {
        let slot = crate::convert::usize_from_u32(import_index);
        let Some(state) = self.import_paths.get(slot) else {
            return Err(PackageError::new(
                PackageErrorKind::MalformedData,
                None,
                path,
                format!("import index {import_index} is outside import map"),
            ));
        };
        match state {
            PathResolution::Resolved { .. } => return Ok(()),
            PathResolution::Resolving => {
                return Err(PackageError::new(
                    PackageErrorKind::MalformedData,
                    None,
                    path,
                    format!("package index outer chain contains a cycle at import {import_index}"),
                ));
            }
            PathResolution::Unresolved => {}
        }
        self.import_paths[slot] = PathResolution::Resolving;
        let import = self.imports.get(slot).ok_or_else(|| {
            PackageError::new(
                PackageErrorKind::MalformedData,
                None,
                path,
                format!("import index {import_index} is outside import map"),
            )
        })?;
        let (resolved, outer_depth) = match import.outer_index() {
            PackageIndex::Null => (self.builder.import_path(import, None)?, 0),
            outer => {
                self.resolve_outer(outer, path, descent)?;
                let (outer, outer_depth) = self.resolved(outer).ok_or_else(|| {
                    PackageError::new(
                        PackageErrorKind::MalformedData,
                        None,
                        path,
                        format!("import {import_index} outer did not resolve to an object path"),
                    )
                })?;
                let depth = outer_depth + 1;
                self.validate_outer_depth(depth, path)?;
                (self.builder.import_path(import, Some(outer))?, depth)
            }
        };
        self.import_paths[slot] = PathResolution::Resolved {
            path: resolved,
            outer_depth,
        };
        Ok(())
    }

    fn resolve_export(
        &mut self,
        export_index: u32,
        path: &str,
        descent: usize,
    ) -> Result<(), PackageError> {
        let slot = crate::convert::usize_from_u32(export_index);
        let Some(state) = self.export_paths.get(slot) else {
            return Err(PackageError::new(
                PackageErrorKind::MalformedData,
                None,
                path,
                format!("export index {export_index} is outside export map"),
            ));
        };
        match state {
            PathResolution::Resolved { .. } => return Ok(()),
            PathResolution::Resolving => {
                return Err(PackageError::new(
                    PackageErrorKind::MalformedData,
                    None,
                    path,
                    format!("package index outer chain contains a cycle at export {export_index}"),
                ));
            }
            PathResolution::Unresolved => {}
        }
        self.export_paths[slot] = PathResolution::Resolving;
        let export = self.exports.get(slot).ok_or_else(|| {
            PackageError::new(
                PackageErrorKind::MalformedData,
                None,
                path,
                format!("export index {export_index} is outside export map"),
            )
        })?;
        let (resolved, outer_depth) = match export.outer_index() {
            PackageIndex::Null => (self.builder.export_path(export, None)?, 0),
            outer => {
                self.resolve_outer(outer, path, descent)?;
                let (outer, outer_depth) = self.resolved(outer).ok_or_else(|| {
                    PackageError::new(
                        PackageErrorKind::MalformedData,
                        None,
                        path,
                        format!("export {export_index} outer did not resolve to an object path"),
                    )
                })?;
                let depth = outer_depth + 1;
                self.validate_outer_depth(depth, path)?;
                (self.builder.export_path(export, Some(outer))?, depth)
            }
        };
        self.export_paths[slot] = PathResolution::Resolved {
            path: resolved,
            outer_depth,
        };
        Ok(())
    }

    fn validate_outer_depth(&self, depth: usize, path: &str) -> Result<(), PackageError> {
        if depth <= MAX_OBJECT_PATH_DEPTH {
            return Ok(());
        }
        Err(PackageError::new(
            PackageErrorKind::MalformedData,
            None,
            path,
            format!("package index outer chain exceeds depth limit {MAX_OBJECT_PATH_DEPTH}"),
        ))
    }

    fn resolved(&self, index: PackageIndex) -> Option<(&B::Path, usize)> {
        let state = match index {
            PackageIndex::Null => return None,
            PackageIndex::Import(index) => self.import_paths.get(index as usize)?,
            PackageIndex::Export(index) => self.export_paths.get(index as usize)?,
        };
        match state {
            PathResolution::Resolved { path, outer_depth } => Some((path, *outer_depth)),
            PathResolution::Unresolved | PathResolution::Resolving => None,
        }
    }

    fn resolved_path(&self, index: PackageIndex) -> Option<&B::Path> {
        self.resolved(index).map(|(path, _)| path)
    }

    fn into_paths(self) -> (Vec<B::Path>, Vec<B::Path>) {
        let finish = |states: Vec<PathResolution<B::Path>>| {
            states
                .into_iter()
                .map(|state| match state {
                    PathResolution::Resolved { path, .. } => path,
                    PathResolution::Unresolved | PathResolution::Resolving => {
                        unreachable!("all package paths were resolved before collection")
                    }
                })
                .collect()
        };
        (finish(self.import_paths), finish(self.export_paths))
    }
}

fn validate_export_span(
    serial_offset: FileOffset,
    serial_size: u64,
    file_len: u64,
    path: &(impl fmt::Display + ?Sized),
) -> Result<(), PackageError> {
    let end = serial_offset
        .get()
        .checked_add(serial_size)
        .ok_or_else(|| {
            PackageError::new(
                PackageErrorKind::MalformedData,
                Some(serial_offset.get()),
                format_args!("{path}.SerialOffset"),
                format!(
                    "serial size {serial_size} overflows offset {}",
                    serial_offset.get()
                ),
            )
        })?;
    if end > file_len {
        return Err(PackageError::new(
            PackageErrorKind::MalformedData,
            Some(serial_offset.get()),
            format_args!("{path}.SerialOffset"),
            format!("export span ends at {end}, outside file length {file_len}"),
        ));
    }
    Ok(())
}

fn read_offset(
    reader: &mut Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<FileOffset, PackageError> {
    let offset = reader.tell();
    let value = reader.read_i32(path)?;
    if value < 0 {
        return Err(PackageError::new(
            PackageErrorKind::MalformedData,
            Some(offset),
            path,
            format!("offset must be non-negative, got {value}"),
        ));
    }
    Ok(FileOffset(u64::from(crate::convert::u32_from_checked(
        value,
    ))))
}

fn read_optional_i32_offset(
    reader: &mut Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<Option<FileOffset>, PackageError> {
    let offset = reader.tell();
    let value = reader.read_i32(path)?;
    match value {
        -1 => Ok(None),
        0.. => Ok(Some(FileOffset(u64::from(
            crate::convert::u32_from_checked(value),
        )))),
        _ => Err(PackageError::new(
            PackageErrorKind::MalformedData,
            Some(offset),
            path,
            format!("optional offset must be -1 or non-negative, got {value}"),
        )),
    }
}

fn read_optional_offset(
    reader: &mut Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<Option<FileOffset>, PackageError> {
    let offset = reader.tell();
    let value = reader.read_i64(path)?;
    match value {
        -1 => Ok(None),
        0.. => Ok(Some(FileOffset(crate::convert::u64_from_checked(value)))),
        _ => Err(PackageError::new(
            PackageErrorKind::MalformedData,
            Some(offset),
            path,
            format!("optional offset must be -1 or non-negative, got {value}"),
        )),
    }
}

fn read_non_negative_u32(
    reader: &mut Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<u32, PackageError> {
    let offset = reader.tell();
    let value = reader.read_i32(path)?;
    u32::try_from(value).map_err(|_| {
        PackageError::new(
            PackageErrorKind::MalformedData,
            Some(offset),
            path,
            format!("value must be non-negative, got {value}"),
        )
    })
}

fn checked_non_negative_i32(
    value: i32,
    path: &(impl fmt::Display + ?Sized),
) -> Result<u32, PackageError> {
    u32::try_from(value).map_err(|_| {
        PackageError::new(
            PackageErrorKind::MalformedData,
            None,
            path,
            format!("value must be non-negative, got {value}"),
        )
    })
}

#[inline]
fn read_non_negative_u64(
    reader: &mut Reader<'_>,
    path: &(impl fmt::Display + ?Sized),
) -> Result<u64, PackageError> {
    let offset = reader.tell();
    let value = reader.read_i64(path)?;
    u64::try_from(value).map_err(|_| {
        PackageError::new(
            PackageErrorKind::MalformedData,
            Some(offset),
            path,
            format!("value must be non-negative, got {value}"),
        )
    })
}

fn read_engine_version(reader: &mut Reader<'_>, path: &str) -> Result<EngineVersion, PackageError> {
    Ok(EngineVersion {
        major: reader.read_u16(&format_args!("{path}.Major"))?,
        minor: reader.read_u16(&format_args!("{path}.Minor"))?,
        patch: reader.read_u16(&format_args!("{path}.Patch"))?,
        changelist: reader.read_u32(&format_args!("{path}.Changelist"))?,
        branch: reader.read_fstring(&format_args!("{path}.Branch"))?,
    })
}

fn io_hash_from_guid(guid: Guid) -> IoHash {
    let mut bytes = [0; IoHash::BYTE_LEN];
    bytes[0..4].copy_from_slice(&guid.a.to_le_bytes());
    bytes[4..8].copy_from_slice(&guid.b.to_le_bytes());
    bytes[8..12].copy_from_slice(&guid.c.to_le_bytes());
    bytes[12..16].copy_from_slice(&guid.d.to_le_bytes());
    IoHash::from_bytes(bytes)
}

fn validate_table_location(
    path: &str,
    table: TableLocation,
    file_len: u64,
) -> Result<(), PackageError> {
    if table.count > 0 && table.offset.get() >= file_len {
        return Err(PackageError::new(
            PackageErrorKind::MalformedData,
            Some(table.offset.get()),
            path,
            format!(
                "non-empty table starts at {}, outside file length {file_len}",
                table.offset.get()
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn test_package(names: Vec<String>) -> Package {
    use crate::archive::{IoHash, Span};

    let engine = EngineVersion {
        major: 5,
        minor: 7,
        patch: 2,
        changelist: 0,
        branch: String::new(),
    };
    Package {
        summary: PackageSummary {
            span: Span::new(0, 0).expect("empty span"),
            versions: crate::test_support::ue5_versions(),
            custom_versions: vec![CustomVersion {
                key: Guid {
                    a: 0xE4B0_68ED,
                    b: 0xF494_42E9,
                    c: 0xA231_DA0B,
                    d: 0x2E46_BB41,
                },
                version: 32,
                friendly_name: None,
            }],
            saved_hash: IoHash::default(),
            total_header_size: 0,
            package_name: "/Game/Test/Test".to_owned(),
            names: TableLocation {
                count: u32::try_from(names.len()).expect("fits in u32"),
                offset: FileOffset(0),
            },
            soft_object_paths: None,
            localization_id: None,
            gatherable_text_data: None,
            exports: TableLocation {
                count: 0,
                offset: FileOffset(0),
            },
            imports: TableLocation {
                count: 0,
                offset: FileOffset(0),
            },
            cell_exports: None,
            cell_imports: None,
            metadata_offset: None,
            depends_offset: FileOffset(0),
            soft_package_references: None,
            searchable_names_offset: None,
            thumbnail_table_offset: FileOffset(0),
            import_type_hierarchies: None,
            persistent_guid: None,
            generations: vec![GenerationInfo {
                export_count: 0,
                name_count: 0,
            }],
            saved_by_engine_version: engine.clone(),
            compatible_with_engine_version: engine,
            compression_flags: 0,
            package_source: 0,
            asset_registry_data_offset: FileOffset(0),
            bulk_data_start_offset: 0,
            world_tile_info_data_offset: None,
            chunk_ids: Vec::new(),
            preload_dependencies: None,
            names_referenced_from_export_data_count: 0,
            payload_toc_offset: None,
            data_resource_offset: None,
        },
        names,
        soft_object_paths: Vec::new(),
        imports: Vec::new(),
        exports: Vec::new(),
        decode_memo: DecodeMemo::default(),
    }
}

#[cfg(test)]
pub(crate) fn test_object_path(path: &str) -> ObjectPath {
    ObjectPath::from_str_ref(path)
}

#[cfg(test)]
pub(crate) fn test_import(
    object_path: &str,
    class_path: &str,
    object_name_index: i32,
    package_name_index: Option<i32>,
) -> Import {
    Import {
        class_package: crate::test_support::name_ref(0, 0),
        class_name: crate::test_support::name_ref(0, 0),
        outer_index: PackageIndex::Null,
        object_name: crate::test_support::name_ref(object_name_index, 0),
        package_name: package_name_index.map(|index| crate::test_support::name_ref(index, 0)),
        import_optional: None,
        object_path: test_object_path(object_path),
        class_path: test_object_path(class_path),
    }
}

#[cfg(test)]
pub(crate) fn test_export(serial_size: u64, object_path: &str, class_path: &str) -> Export {
    Export {
        class_index: PackageIndex::Null,
        super_index: PackageIndex::Null,
        template_index: None,
        outer_index: PackageIndex::Null,
        object_name: crate::test_support::name_ref(0, 0),
        object_flags: 0,
        serial_size,
        serial_offset: FileOffset(0),
        forced_export: false,
        not_for_client: false,
        not_for_server: false,
        inherited_instance: None,
        package_flags: 0,
        not_always_loaded_for_editor_game: None,
        is_asset: Some(true),
        generate_public_hash: None,
        script_serialization_start_offset: None,
        script_serialization_end_offset: None,
        object_path: ObjectPath::from_str_ref(object_path),
        class_path: Some(ObjectPath::from_str_ref(class_path)),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::archive::ArchiveLimits;

    use super::*;

    #[test]
    fn borrowed_names_preserve_numbered_unicode_and_invalid_index_behavior() {
        let names = vec!["名前".to_owned()];
        assert_eq!(
            resolve_name_ref(&names, crate::test_support::name_ref(0, 0)).unwrap(),
            "名前"
        );
        assert_eq!(
            resolve_name_ref(&names, crate::test_support::name_ref(0, 1)).unwrap(),
            "名前_0"
        );
        assert_eq!(
            resolve_name_ref(&names, crate::test_support::name_ref(0, 42)).unwrap(),
            "名前_41"
        );
        let error = resolve_name_ref(&names, crate::test_support::name_ref(1, 0)).unwrap_err();
        assert_eq!(error.kind(), PackageErrorKind::MalformedData);
        assert_eq!(error.path(), "NameRef");
        assert_eq!(error.detail(), "name index 1 is outside name map");
    }

    fn push_i32(bytes: &mut Vec<u8>, value: i32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn push_u32(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn push_i64(bytes: &mut Vec<u8>, value: i64) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn push_engine_version(bytes: &mut Vec<u8>) {
        bytes.extend_from_slice(&5_u16.to_le_bytes());
        bytes.extend_from_slice(&7_u16.to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        push_u32(bytes, 123_456);
        push_i32(bytes, 0);
    }

    fn current_summary_fixture(package_flags: u32) -> Vec<u8> {
        summary_fixture(VersionContext::LATEST_SUPPORTED_UE5, package_flags)
    }

    #[test]
    fn custom_version_errors_preserve_field_paths_and_duplicate_validation() {
        let mut bytes = Vec::new();
        push_i32(&mut bytes, 1);
        bytes.extend_from_slice(&[0; 16]);
        bytes.push(0); // A truncated version after a complete GUID.
        let error = read_custom_versions(&mut Reader::new(&bytes), -9).unwrap_err();
        assert_eq!(error.kind(), PackageErrorKind::MalformedData);
        assert_eq!(error.path(), "Summary.CustomVersions[0].Version");
        assert_eq!(error.offset(), Some(20));

        bytes.clear();
        push_i32(&mut bytes, 2);
        bytes.extend_from_slice(&[0; 40]);
        let error = read_custom_versions(&mut Reader::new(&bytes), -9).unwrap_err();
        assert_eq!(error.kind(), PackageErrorKind::MalformedData);
        assert_eq!(error.path(), "Summary.CustomVersions");
        assert_eq!(error.detail(), "duplicate custom-version GUID");
    }

    fn summary_fixture(ue5: i32, package_flags: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        push_u32(&mut bytes, PACKAGE_FILE_TAG);
        push_i32(&mut bytes, -9);
        push_i32(&mut bytes, 864);
        push_i32(&mut bytes, VersionContext::LATEST_SUPPORTED_UE4);
        push_i32(&mut bytes, ue5);
        push_i32(&mut bytes, 0);
        let mut total_header_size_offset = None;
        if ue5 >= UE5_PACKAGE_SAVED_HASH {
            bytes.extend_from_slice(&[0xAB; IoHash::BYTE_LEN]);
            total_header_size_offset = Some(bytes.len());
            push_i32(&mut bytes, 0);
        }

        push_i32(&mut bytes, 0); // CustomVersions
        if ue5 < UE5_PACKAGE_SAVED_HASH {
            total_header_size_offset = Some(bytes.len());
            push_i32(&mut bytes, 0);
        }
        push_i32(&mut bytes, 0); // PackageName
        push_u32(&mut bytes, package_flags);

        for _ in 0..2 {
            push_i32(&mut bytes, 0); // Names
        }
        if ue5 >= UE5_ADD_SOFT_OBJECT_PATH_LIST {
            for _ in 0..2 {
                push_i32(&mut bytes, 0); // SoftObjectPaths
            }
        }
        push_i32(&mut bytes, 0); // LocalizationId
        for _ in 0..2 {
            push_i32(&mut bytes, 0); // GatherableTextData
        }
        for _ in 0..2 {
            push_i32(&mut bytes, 0); // Exports
        }
        for _ in 0..2 {
            push_i32(&mut bytes, 0); // Imports
        }
        if ue5 >= UE5_VERSE_CELLS {
            for _ in 0..2 {
                push_i32(&mut bytes, 0); // CellExports
            }
            for _ in 0..2 {
                push_i32(&mut bytes, 0); // CellImports
            }
        }
        if ue5 >= UE5_METADATA_SERIALIZATION_OFFSET {
            push_i32(&mut bytes, 0); // MetaDataOffset
        }
        push_i32(&mut bytes, 0); // DependsOffset
        for _ in 0..2 {
            push_i32(&mut bytes, 0); // SoftPackageReferences
        }
        push_i32(&mut bytes, 0); // SearchableNamesOffset
        push_i32(&mut bytes, 0); // ThumbnailTableOffset
        if ue5 >= UE5_IMPORT_TYPE_HIERARCHIES {
            for _ in 0..2 {
                push_i32(&mut bytes, 0); // ImportTypeHierarchies
            }
        }
        if ue5 < UE5_PACKAGE_SAVED_HASH {
            bytes.extend_from_slice(&[0xCD; 16]); // LegacyGuid
        }
        bytes.extend_from_slice(&[0; 16]); // PersistentGuid
        push_i32(&mut bytes, 0); // Generations
        push_engine_version(&mut bytes);
        push_engine_version(&mut bytes);
        push_u32(&mut bytes, 0); // CompressionFlags
        push_i32(&mut bytes, 0); // CompressedChunks
        push_u32(&mut bytes, 0); // PackageSource
        push_i32(&mut bytes, 0); // AdditionalPackagesToCook
        push_i32(&mut bytes, 0); // AssetRegistryDataOffset
        push_i64(&mut bytes, 0); // BulkDataStartOffset
        push_i32(&mut bytes, 0); // WorldTileInfoDataOffset
        push_i32(&mut bytes, 0); // ChunkIDs
        push_i32(&mut bytes, -1); // PreloadDependencyCount
        push_i32(&mut bytes, 0); // PreloadDependencyOffset
        if ue5 >= UE5_NAMES_REFERENCED_FROM_EXPORT_DATA {
            push_i32(&mut bytes, 0); // NamesReferencedFromExportDataCount
        }
        if ue5 >= UE5_PAYLOAD_TOC {
            push_i64(&mut bytes, -1); // PayloadTocOffset
        }
        if ue5 >= UE5_DATA_RESOURCES {
            push_i32(&mut bytes, -1); // DataResourceOffset
        }

        let header_size = i32::try_from(bytes.len()).unwrap();
        let total_header_size_offset = total_header_size_offset.expect("header size offset");
        bytes[total_header_size_offset..total_header_size_offset + 4]
            .copy_from_slice(&header_size.to_le_bytes());
        bytes
    }

    fn write_i32_at(bytes: &mut [u8], offset: usize, value: i32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn legacy_summaries_cover_the_version_window_and_soft_path_table_gate() {
        for ue5 in [
            0, 1000, 1001, 1006, 1007, 1008, 1009, 1010, 1011, 1012, 1013,
        ] {
            let mut bytes = summary_fixture(ue5, 0);
            if ue5 == 0 {
                write_i32_at(&mut bytes, 4, -7);
                drop(bytes.drain(16..20));
                let length = bytes.len() as i32;
                write_i32_at(&mut bytes, 24, length);
            }
            let package = Package::parse(&bytes).unwrap();
            assert_eq!(package.summary.versions.ue5, ue5);
            assert_eq!(
                package.summary.versions.uses_legacy_property_tags(),
                ue5 < 1012
            );
            assert_eq!(package.summary.soft_object_paths.is_some(), ue5 >= 1008);
            assert_eq!(package.summary.span.len(), bytes.len() as u64);
        }
        // Header parsing keeps the loadable floor; the 522 floor belongs to tagged properties.
        for ue4 in [521, 522, 523] {
            let mut bytes = summary_fixture(1009, 0);
            write_i32_at(&mut bytes, 12, ue4);
            let result = Package::parse(&bytes);
            if ue4 <= 522 {
                assert!(result.is_ok());
            } else {
                assert_eq!(
                    result.unwrap_err().kind(),
                    PackageErrorKind::UnsupportedVersion
                );
            }
        }
    }

    #[test]
    fn parses_current_ue5_summary_contract() {
        let bytes = current_summary_fixture(0);

        let summary = PackageSummary::parse(&bytes).unwrap();

        assert_eq!(summary.versions.legacy_file_version, -9);
        assert_eq!(summary.versions.ue5, 1018);
        assert_eq!(summary.total_header_size as usize, bytes.len());
        assert_eq!(summary.span.len() as usize, bytes.len());
        assert!(summary.soft_object_paths.is_some());
        assert!(summary.cell_exports.is_some());
        assert!(summary.import_type_hierarchies.is_some());
        assert_eq!(summary.payload_toc_offset, None);
        assert_eq!(summary.data_resource_offset, None);
    }

    #[test]
    fn normalizes_none_outer_object_paths_for_exports_and_references() {
        assert_eq!(
            normalize_object_path(ObjectPath::new(
                "/None./Game/Maps/L_Example.Actor.Component"
            )),
            ObjectPath::new("/Game/Maps/L_Example.Actor.Component")
        );
        assert_eq!(
            normalize_object_path(ObjectPath::new("None./Game/Maps/L_Example.Actor")),
            ObjectPath::new("/Game/Maps/L_Example.Actor")
        );
        for unchanged in ["", "/None", "None", "/Game/None.Actor", "/NoneX.Actor"] {
            assert_eq!(
                normalize_object_path_string(unchanged.to_owned()),
                unchanged
            );
        }
        // A stripped prefix is removed in place, keeping the string's buffer.
        let path = String::from("/None./Game/Maps/L_Example.Actor");
        let buffer = path.as_ptr();
        let normalized = normalize_object_path_string(path);
        assert_eq!(normalized, "/Game/Maps/L_Example.Actor");
        assert_eq!(normalized.as_ptr(), buffer);
    }

    /// Children are joined to their outer's unnormalized path and normalized once at the end;
    /// export classes copy their class's normalized path.
    #[test]
    fn resolved_paths_and_export_classes_normalize_none_prefixes_once() {
        let names: Vec<String> = ["None", "Obj", "/Script/Engine", "Class", "Child"]
            .map(str::to_owned)
            .to_vec();
        let name = |index| crate::test_support::name_ref(index, 0);
        let import = |object_name, package_name, outer_index| Import {
            outer_index,
            ..test_import("", "", object_name, package_name)
        };
        let imports = vec![
            import(0, None, PackageIndex::Null),
            import(2, None, PackageIndex::Null),
            import(3, None, PackageIndex::Import(1)),
            import(1, Some(0), PackageIndex::Null),
            import(4, None, PackageIndex::Import(3)),
        ];
        let export = |object_name, class_index, outer_index| Export {
            object_name: name(object_name),
            class_index,
            outer_index,
            ..test_export(1, "", "")
        };
        let exports = vec![
            export(1, PackageIndex::Import(2), PackageIndex::Null),
            export(4, PackageIndex::Import(4), PackageIndex::Import(3)),
            export(1, PackageIndex::Import(3), PackageIndex::Export(1)),
            export(4, PackageIndex::Null, PackageIndex::Import(0)),
        ];
        let resolved = resolve_package_paths("/Game/Test", &names, &imports, &exports).unwrap();
        let normalized = |paths: Vec<ObjectPath>| {
            paths
                .into_iter()
                .map(|path| normalize_object_path(path).into_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            normalized(resolved.imports),
            [
                "",
                "/Script/Engine",
                "/Script/Engine.Class",
                "Obj",
                "Obj.Child"
            ]
        );
        assert_eq!(
            normalized(resolved.exports),
            ["/Game/Test.Obj", "Obj.Child", "Obj.Child.Obj", ".Child"]
        );
        assert_eq!(
            resolved.export_classes,
            [
                Some(ObjectPath::new("/Script/Engine.Class")),
                Some(ObjectPath::new("Obj.Child")),
                Some(ObjectPath::new("Obj")),
                None,
            ]
        );
    }

    #[test]
    fn parses_package_metadata_against_a_larger_complete_file_length() {
        let header = current_summary_fixture(0);
        let package = Package::parse_header(&header, header.len() + 1024).unwrap();
        assert_eq!(package.summary.total_header_size as usize, header.len());
        assert!(package.exports.is_empty());
    }

    #[test]
    fn parses_both_sides_of_package_saved_hash_boundary() {
        let legacy_bytes = summary_fixture(UE5_PACKAGE_SAVED_HASH - 1, 0);
        let current_bytes = summary_fixture(UE5_PACKAGE_SAVED_HASH, 0);

        let legacy = PackageSummary::parse(&legacy_bytes).expect("legacy hash layout");
        let current = PackageSummary::parse(&current_bytes).expect("saved hash layout");

        assert_eq!(legacy.versions.ue5, UE5_PACKAGE_SAVED_HASH - 1);
        assert_eq!(current.versions.ue5, UE5_PACKAGE_SAVED_HASH);
        assert_eq!(legacy.total_header_size as usize, legacy_bytes.len());
        assert_eq!(current.total_header_size as usize, current_bytes.len());
        assert_ne!(legacy.saved_hash, IoHash::default());
        assert_eq!(current.saved_hash.as_bytes(), &[0xAB; IoHash::BYTE_LEN]);
        assert!(legacy.import_type_hierarchies.is_none());
    }

    #[test]
    fn rejects_out_of_contract_package_flags() {
        for flag in [PackageFlags::COOKED, PackageFlags::UNVERSIONED_PROPERTIES] {
            let error = PackageSummary::parse(&current_summary_fixture(flag)).unwrap_err();
            assert_eq!(error.kind(), PackageErrorKind::UnsupportedCapability);
            assert_eq!(error.path(), "Summary.PackageFlags");
        }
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

        let error = PackageError::from(archive_error);

        assert_eq!(error.kind(), PackageErrorKind::ResourceLimit);
        assert_eq!(error.path(), "Values.Count");
    }

    #[test]
    fn rejects_absurd_name_count_before_allocating_name_map() {
        let mut bytes = current_summary_fixture(0);
        const NAMES_COUNT_OFFSET: usize = 60;
        write_i32_at(&mut bytes, NAMES_COUNT_OFFSET, i32::MAX);

        let error = Package::parse(&bytes).expect_err("absurd name count should fail");

        assert_eq!(error.kind(), PackageErrorKind::MalformedData);
        assert_eq!(error.path(), "Names.Count");
        assert!(error.detail().contains("exceeds element limit"));
    }

    #[test]
    #[ignore = "requires StarterContent Floor_400x400.uasset; set UASSET_STARTER_SAMPLE"]
    fn parses_existing_classic_ue5_asset_summary() {
        // The StarterContent sample lived alongside the old in-engine project
        // location. Resolution order mirrors the fixture tests: an explicit
        // override, then the historical relative default.
        let path = std::env::var_os("UASSET_STARTER_SAMPLE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
                    "../Samples/StarterContent/Content/StarterContent/Architecture/Floor_400x400.uasset",
                )
            });
        if !path.is_file() {
            panic!(
                "StarterContent sample not found at {}; set UASSET_STARTER_SAMPLE",
                path.display()
            );
        }
        let bytes = std::fs::read(path).unwrap();

        let summary = PackageSummary::parse(&bytes).unwrap();

        assert_eq!(summary.versions.legacy_file_version, -8);
        assert_eq!(summary.versions.ue4, 522);
        assert_eq!(summary.versions.ue5, 1006);
        assert!(summary.total_header_size > summary.span.len() as u32);
        assert!(summary.names.count > 0);
        assert!(summary.exports.count > 0);
        assert!(summary.names.offset.get() < bytes.len() as u64);
    }

    #[test]
    fn sanitizes_malformed_soft_object_path_table_entries() {
        assert!(is_plausible_soft_object_path(""));
        assert!(is_plausible_soft_object_path(
            "/Engine/EngineResources/DefaultTexture.DefaultTexture"
        ));
        assert!(!is_plausible_soft_object_path("\0\0\0\0\u{c}\0\0\0\0\0\0"));
        assert_eq!(
            sanitize_soft_object_path_table_entry("\0\0\0\0\u{c}\0\0\0\0\0\0".into()),
            ""
        );
    }

    #[test]
    fn rejects_cyclic_package_index_outer_chain() {
        let names: Vec<String> = vec!["None".into(), "Self".into()];
        let mut import = test_import("/Self.Self", "/Script/CoreUObject.Object", 1, None);
        import.outer_index = PackageIndex::Import(0);
        let imports = vec![import];

        let mut resolver = IndexPathResolver::new("/Game/Test/Test", &names, &imports, &[]);
        let error = resolver
            .ensure_resolved(PackageIndex::Import(0), "Imports")
            .expect_err("self-referential import outer should be rejected");

        assert_eq!(error.kind(), PackageErrorKind::MalformedData);
        assert!(error.detail().contains("cycle"));
    }

    #[test]
    fn rejects_deep_cached_package_index_outer_chain() {
        let names: Vec<String> = vec!["None".into(), "Node".into()];
        let mut imports = Vec::with_capacity(MAX_OBJECT_PATH_DEPTH + 2);
        for index in 0..=MAX_OBJECT_PATH_DEPTH + 1 {
            let mut import = test_import("/Node", "/Script/CoreUObject.Object", 1, None);
            if index > 0 {
                import.outer_index = PackageIndex::Import(
                    u32::try_from(index - 1).expect("test import index fits in u32"),
                );
            }
            imports.push(import);
        }

        let mut resolver = IndexPathResolver::new("/Game/Test/Test", &names, &imports, &[]);
        for index in 0..=MAX_OBJECT_PATH_DEPTH {
            resolver
                .ensure_resolved(
                    PackageIndex::Import(u32::try_from(index).expect("test index fits in u32")),
                    "Imports",
                )
                .expect("chains through the depth limit should be accepted");
        }
        let error = resolver
            .ensure_resolved(
                PackageIndex::Import(
                    u32::try_from(MAX_OBJECT_PATH_DEPTH + 1)
                        .expect("test import index fits in u32"),
                ),
                "Imports",
            )
            .expect_err("a cached chain past the depth limit should be rejected");

        assert_eq!(error.kind(), PackageErrorKind::MalformedData);
        assert!(error.detail().contains("depth limit"));
    }

    /// Imports where entry `i` has entry `i + 1` as its outer, so resolving entry 0 first walks
    /// the whole unresolved chain forward. The last entry is the root.
    fn forward_import_chain(len: usize) -> Vec<Import> {
        (0..len)
            .map(|index| {
                let mut import = test_import("/Node", "/Script/CoreUObject.Object", 1, None);
                if index + 1 < len {
                    import.outer_index = PackageIndex::Import(
                        u32::try_from(index + 1).expect("test import index fits in u32"),
                    );
                }
                import
            })
            .collect()
    }

    fn forward_export_chain(len: usize) -> Vec<Export> {
        (0..len)
            .map(|index| {
                let mut export = test_export(1, "/Game/Test/Test.Node", "/Script/Engine.Actor");
                export.object_name = crate::test_support::name_ref(1, 0);
                if index + 1 < len {
                    export.outer_index = PackageIndex::Export(
                        u32::try_from(index + 1).expect("test export index fits in u32"),
                    );
                }
                export
            })
            .collect()
    }

    #[test]
    fn accepts_forward_unresolved_chain_at_the_depth_limit() {
        let names: Vec<String> = vec!["None".into(), "Node".into()];
        let imports = forward_import_chain(MAX_OBJECT_PATH_DEPTH + 1);
        let mut resolver = IndexPathResolver::new("/Game/Test/Test", &names, &imports, &[]);

        resolver
            .ensure_resolved(PackageIndex::Import(0), "Imports")
            .expect("a chain exactly at the depth limit should resolve");

        assert_eq!(
            resolver
                .resolved(PackageIndex::Import(0))
                .map(|(_, depth)| depth),
            Some(MAX_OBJECT_PATH_DEPTH)
        );
        assert_eq!(resolver.max_descent, MAX_OBJECT_PATH_DEPTH);
    }

    #[test]
    fn rejects_forward_unresolved_import_chain_before_descending_past_the_limit() {
        let names: Vec<String> = vec!["None".into(), "Node".into()];
        let imports = forward_import_chain(MAX_OBJECT_PATH_DEPTH + 500);
        let mut resolver = IndexPathResolver::new("/Game/Test/Test", &names, &imports, &[]);

        let error = resolver
            .ensure_resolved(PackageIndex::Import(0), "Imports")
            .expect_err("a forward chain past the depth limit should be rejected");

        assert_eq!(error.kind(), PackageErrorKind::MalformedData);
        assert!(error.detail().contains("depth limit"));
        assert!(
            resolver.max_descent <= MAX_OBJECT_PATH_DEPTH,
            "descended {} levels before rejecting",
            resolver.max_descent
        );
    }

    #[test]
    fn rejects_forward_unresolved_export_chain_before_descending_past_the_limit() {
        let names: Vec<String> = vec!["None".into(), "Node".into()];
        let exports = forward_export_chain(MAX_OBJECT_PATH_DEPTH + 500);
        let mut resolver = IndexPathResolver::new("/Game/Test/Test", &names, &[], &exports);

        let error = resolver
            .ensure_resolved(PackageIndex::Export(0), "Exports")
            .expect_err("a forward export chain past the depth limit should be rejected");

        assert_eq!(error.kind(), PackageErrorKind::MalformedData);
        assert!(error.detail().contains("depth limit"));
        assert!(resolver.max_descent <= MAX_OBJECT_PATH_DEPTH);
    }

    #[test]
    fn rejects_mixed_export_import_chain_before_descending_past_the_limit() {
        let names: Vec<String> = vec!["None".into(), "Node".into()];
        let half = MAX_OBJECT_PATH_DEPTH;
        let mut exports = forward_export_chain(half);
        exports
            .last_mut()
            .expect("export chain is not empty")
            .outer_index = PackageIndex::Import(0);
        let imports = forward_import_chain(half);
        let mut resolver = IndexPathResolver::new("/Game/Test/Test", &names, &imports, &exports);

        let error = resolver
            .ensure_resolved(PackageIndex::Export(0), "Exports")
            .expect_err("a mixed chain past the depth limit should be rejected");

        assert_eq!(error.kind(), PackageErrorKind::MalformedData);
        assert!(error.detail().contains("depth limit"));
        assert!(resolver.max_descent <= MAX_OBJECT_PATH_DEPTH);
    }

    #[test]
    fn rejects_unresolved_chain_ending_at_a_deep_cached_parent() {
        let names: Vec<String> = vec!["None".into(), "Node".into()];
        let cached_depth = MAX_OBJECT_PATH_DEPTH - 4;
        let fresh = 10;
        // Entries 0..fresh are fresh, entries fresh.. form a chain whose head sits at cached_depth.
        let imports = forward_import_chain(fresh + cached_depth + 1);
        let mut resolver = IndexPathResolver::new("/Game/Test/Test", &names, &imports, &[]);
        let cached_head =
            PackageIndex::Import(u32::try_from(fresh).expect("test import index fits in u32"));
        resolver
            .ensure_resolved(cached_head, "Imports")
            .expect("the cached part is within the limit");
        assert_eq!(
            resolver.resolved(cached_head).map(|(_, depth)| depth),
            Some(cached_depth)
        );

        let error = resolver
            .ensure_resolved(PackageIndex::Import(0), "Imports")
            .expect_err("fresh entries above a deep cached parent should be rejected");

        assert_eq!(error.kind(), PackageErrorKind::MalformedData);
        assert!(error.detail().contains("depth limit"));
    }

    #[test]
    fn rejects_export_spans_past_eof_and_integer_overflow() {
        let past_eof =
            validate_export_span(FileOffset(90), 11, 100, "Exports[0]").expect_err("span past EOF");
        assert_eq!(past_eof.kind(), PackageErrorKind::MalformedData);
        assert_eq!(past_eof.path(), "Exports[0].SerialOffset");
        assert!(past_eof.detail().contains("outside file length"));

        let overflow = validate_export_span(FileOffset(u64::MAX), 1, u64::MAX, "Exports[1]")
            .expect_err("span overflow");
        assert_eq!(overflow.kind(), PackageErrorKind::MalformedData);
        assert_eq!(overflow.path(), "Exports[1].SerialOffset");
        assert!(overflow.detail().contains("overflows"));

        validate_export_span(FileOffset(90), 10, 100, "Exports[2]")
            .expect("span ending at EOF is valid");
    }

    #[test]
    fn rejects_nonempty_table_at_or_past_eof() {
        for offset in [100, 101] {
            let error = validate_table_location(
                "Summary.Names",
                TableLocation {
                    count: 1,
                    offset: FileOffset(offset),
                },
                100,
            )
            .unwrap_err();
            assert_eq!(error.kind(), PackageErrorKind::MalformedData);
            assert_eq!(error.path(), "Summary.Names");
        }

        validate_table_location(
            "Summary.Names",
            TableLocation {
                count: 0,
                offset: FileOffset(100),
            },
            100,
        )
        .expect("empty table offset is not dereferenced");
    }

    #[test]
    #[ignore = "requires the electroswag fixture project; set UASSET_FIXTURE_DIR"]
    fn parses_soft_object_path_list_from_fixture_when_available() {
        let path = std::env::var_os("UASSET_FIXTURE_DIR")
            .map(PathBuf::from)
            .map(|dir| dir.join("Content/E2EFixture/Data/DT_AssetRefs.uasset"));
        let Some(path) = path.filter(|path| path.is_file()) else {
            panic!("set UASSET_FIXTURE_DIR with Content/E2EFixture/Data/DT_AssetRefs.uasset");
        };

        let bytes = std::fs::read(path).unwrap();
        let package = Package::parse(&bytes).unwrap();
        let table = package
            .summary
            .soft_object_paths
            .as_ref()
            .expect("fixture has soft object path table");
        assert_eq!(package.soft_object_paths.len(), table.count as usize);
        assert_eq!(
            package.soft_object_paths[0],
            "/Engine/EngineResources/DefaultTexture.DefaultTexture"
        );
    }

    #[test]
    fn rejects_invalid_and_swapped_tags_distinctly() {
        let invalid = PackageSummary::parse(&0_u32.to_le_bytes()).unwrap_err();
        assert_eq!(invalid.kind(), PackageErrorKind::UnsupportedFormat);

        let swapped = PackageSummary::parse(&PACKAGE_FILE_TAG_SWAPPED.to_le_bytes()).unwrap_err();
        assert_eq!(swapped.kind(), PackageErrorKind::UnsupportedCapability);
    }

    #[test]
    fn rejects_future_legacy_version_before_parsing_changed_layout() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&PACKAGE_FILE_TAG.to_le_bytes());
        bytes.extend_from_slice(&(-10_i32).to_le_bytes());

        let error = PackageSummary::parse(&bytes).unwrap_err();
        assert_eq!(error.kind(), PackageErrorKind::UnsupportedVersion);
        assert_eq!(error.path(), "Summary.LegacyFileVersion");
    }

    #[test]
    fn truncated_summary_keeps_logical_field_context() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&PACKAGE_FILE_TAG.to_le_bytes());
        bytes.extend_from_slice(&(-8_i32).to_le_bytes());
        bytes.extend_from_slice(&864_i32.to_le_bytes());

        let error = PackageSummary::parse(&bytes).unwrap_err();
        assert_eq!(error.kind(), PackageErrorKind::MalformedData);
        assert_eq!(error.path(), "Summary.FileVersionUE4");
        assert_eq!(error.offset(), Some(12));
    }
}
