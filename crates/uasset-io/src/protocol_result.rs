//! Typed result payloads for the versioned UAsset IO process contract.
//!
//! These models intentionally mirror the JSON wire shapes owned by `@ue-shed/protocol`.
//! They are boundary types, not parser internals: a decoder can accept a result frame without
//! pulling the Effect CLI or a filesystem implementation into the parser crate.

use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

mod project_index_dictionary;
pub use project_index_dictionary::{
    ProjectIndexDictionaryDependency, ProjectIndexDictionaryItem, ProjectIndexDictionaryPage,
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum ResultFrame {
    #[serde(rename = "game_text_index")]
    GameTextIndex {
        outcome: Box<game_text_index::builder::BuildOutcome>,
    },
    #[serde(rename = "project_index_count")]
    ProjectIndexCount { result: ProjectIndexCountResult },
    #[serde(rename = "inspect")]
    Inspect { inspection: SavedAssetInspection },
    #[serde(rename = "blueprint")]
    Blueprint {
        blueprint: uasset_inspection::BlueprintGraphProjection,
    },
    #[serde(rename = "level_sequence")]
    LevelSequence {
        sequence: uasset_inspection::level_sequence::LevelSequenceProjection,
    },
    /// v1.21: one page of a Blueprint comparison.
    #[serde(rename = "blueprint_comparison")]
    BlueprintComparison { comparison: BlueprintComparison },
    #[serde(rename = "authoring")]
    Authoring { snapshot: AuthoringTableSnapshot },
    /// v1.24: one package's header read from its leading bytes, or the bytes it needs.
    #[serde(rename = "package_header")]
    PackageHeader { outcome: PackageHeaderOutcome },
    #[serde(rename = "scan_asset")]
    ScanAsset { entry: SavedAssetScanEntry },
    #[serde(rename = "scan_inventory")]
    ScanInventory { entry: SavedAssetManifestEntry },
    #[serde(rename = "scan_summary")]
    ScanSummary { summary: SavedAssetScanSummary },
    #[serde(rename = "extract_text")]
    ExtractText {
        event: SavedAssetTextExtractionEvent,
    },
    #[serde(rename = "extract_text_packages")]
    ExtractTextPackages { event: SavedAssetPackageTextEvent },
    /// v1.19: a package's text record was written to its staging group's file.
    #[serde(rename = "staged_text_package")]
    StagedTextPackage {
        path: String,
        group: u32,
        bytes: u64,
    },
    #[serde(rename = "extract_texture")]
    ExtractTexture {
        event: SavedAssetTextureExtractionEvent,
    },
    /// v1.28: one package's exports of the requested classes, or the closing summary.
    #[serde(rename = "extract_assets")]
    ExtractAssets { event: SavedAssetExtractionEvent },
    #[serde(rename = "saved_world")]
    SavedWorld { world: SavedWorld },
    #[serde(rename = "project_index_status")]
    ProjectIndexStatus { status: ProjectIndexStatusPayload },
    #[serde(rename = "project_index_summary")]
    ProjectIndexSummary { summary: ProjectIndexSummary },
    #[serde(rename = "project_index_page")]
    ProjectIndexPage { page: ProjectIndexPage },
    #[serde(rename = "project_index_dictionary_page")]
    ProjectIndexDictionaryPage { page: ProjectIndexDictionaryPage },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectIndexCountResult {
    pub project_id: String,
    pub generation: u64,
    pub count: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectIndexDiagnostic {
    pub code: String,
    pub message: String,
    #[serde(rename = "retrySafe")]
    pub retry_safe: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectIndexSummary {
    #[serde(rename = "changedPackages")]
    pub changed_packages: u64,
    pub completeness: ProjectIndexCompleteness,
    /// The first 64 diagnostics the refresh recorded.
    pub diagnostics: Vec<ProjectIndexDiagnostic>,
    /// v1.25: diagnostics recorded past the first 64 and not listed; absent when none were.
    #[serde(
        default,
        rename = "omittedDiagnostics",
        skip_serializing_if = "is_zero"
    )]
    pub omitted_diagnostics: u64,
    pub generation: u64,
    #[serde(rename = "mapCount")]
    pub map_count: u64,
    #[serde(rename = "packageCount")]
    pub package_count: u64,
    #[serde(rename = "projectId")]
    pub project_id: String,
    #[serde(rename = "removedPackages")]
    pub removed_packages: u64,
    /// v1.23: where Unreal mounts each indexed content root, `/Game/` first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mounts: Vec<ProjectIndexMount>,
    /// v1.23: present when the refresh request asked for `changes`. Boxed: it is the largest
    /// part of a summary and most summaries carry none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Box<ProjectIndexChanges>>,
    /// v1.26: the generation's inventory digest, lowercase hex SHA-256 of every inventory fact
    /// (package paths, bundle stamps and header data); absent unless `completeness` is
    /// `complete`. Equal digests mean equal inventories, whichever refreshes wrote them.
    #[serde(
        default,
        rename = "inventoryDigest",
        skip_serializing_if = "Option::is_none"
    )]
    pub inventory_digest: Option<String>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Package names below `name` (`/Game/`) are files below the project-relative `path` (`Content/`).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectIndexMount {
    pub name: String,
    pub path: String,
}

/// What a refresh saw change on disk since `baseGeneration`: packages and sidecars that are new
/// or whose size or modified time changed, and those that are gone. Re-reading an entry for a newer
/// index profile is not a change. When `complete` is false there were more than the request's
/// `maximumChanges` (65,536 by default), both lists are empty and `total` counts the changes.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectIndexChanges {
    #[serde(
        default,
        rename = "baseGeneration",
        skip_serializing_if = "Option::is_none"
    )]
    pub base_generation: Option<u64>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
    pub complete: bool,
    /// v1.25: with `complete: false`, how many entries changed or were removed in all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

/// One package dependency with Unreal's `EDependencyProperty` bits, and the indexed package it
/// names when there is one.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectIndexDependency {
    pub package: String,
    #[serde(
        default,
        rename = "packagePath",
        skip_serializing_if = "Option::is_none"
    )]
    pub package_path: Option<String>,
    pub hard: bool,
    pub game: bool,
    pub build: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProjectIndexCompleteness {
    Complete,
    Partial,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "status", deny_unknown_fields)]
pub enum ProjectIndexStatusPayload {
    #[serde(rename = "absent")]
    Absent,
    #[serde(rename = "ready")]
    Ready { summary: ProjectIndexSummary },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum ProjectIndexItem {
    #[serde(rename = "inventory")]
    Inventory {
        #[serde(rename = "packagePath")]
        package_path: String,
        signature: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "headerData"
        )]
        header_data: Option<uasset_inspection::package_header::PackageHeaderData>,
    },
    #[serde(rename = "map")]
    Map {
        #[serde(rename = "mapPath")]
        map_path: String,
        #[serde(rename = "packageName")]
        package_name: String,
    },
    #[serde(rename = "header")]
    Header {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "headerData"
        )]
        header_data: Option<uasset_inspection::package_header::PackageHeaderData>,
        /// v1.27: absent when the query's `fields` leave the field out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        classes: Option<Vec<String>>,
        #[serde(rename = "packageName")]
        package_name: String,
        #[serde(rename = "packagePath")]
        package_path: String,
        /// v1.27: absent when the query's `fields` leave the field out.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "serializedNames"
        )]
        serialized_names: Option<Vec<String>>,
    },
    /// v1.23: a package from a `dependencies` or `dependents` query, named as Unreal mounts it.
    #[serde(rename = "package")]
    Package {
        classes: Vec<String>,
        dependencies: Vec<ProjectIndexDependency>,
        /// Set when the package header could not be read, so its dependencies are unknown.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<String>,
        #[serde(rename = "packageName")]
        package_name: String,
        #[serde(rename = "packagePath")]
        package_path: String,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectIndexPage {
    pub generation: u64,
    pub items: Vec<ProjectIndexItem>,
    #[serde(
        default,
        rename = "nextCursor",
        skip_serializing_if = "Option::is_none"
    )]
    pub next_cursor: Option<String>,
    #[serde(rename = "projectId")]
    pub project_id: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SavedAssetManifestEntry {
    pub kind: ManifestEntryKind,
    #[serde(rename = "modifiedMs")]
    pub modified_ms: f64,
    pub path: String,
    pub size: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ManifestEntryKind {
    Package,
    Sidecar,
}

pub use uasset_inspection::saved_inspection::{
    InspectionStatus, SavedAsset, SavedAssetDecodeError, SavedAssetDecodeErrorKind,
    SavedAssetInspection, SavedBone, SavedCurveKey, SavedCurveRow, SavedEnumEntry,
    SavedNativeField, SavedPackageSummary, SavedPackageVersion, SavedProperty,
    SavedPropertyMapEntry, SavedPropertyValue, SavedStringTableEntry, SavedStructField,
    SavedTableRow, TextHistory,
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SavedAssetHeader {
    #[serde(default)]
    pub exports: Vec<SavedAssetHeaderExport>,
    pub matched_names: Option<Vec<String>>,
    pub package: SavedAssetHeaderPackage,
    pub path: String,
    pub schema_version: u8,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SavedAssetHeaderExport {
    pub class_name: Option<String>,
    pub class_path: Option<String>,
    pub object_path: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SavedAssetHeaderPackage {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_data: Option<uasset_inspection::package_header::PackageHeaderData>,
}

/// v1.24: a header read from a package's leading bytes. `header` is the header a header-depth
/// scan gives for the whole file; `needs_bytes` says how many leading bytes to supply next.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "status", deny_unknown_fields)]
pub enum PackageHeaderOutcome {
    #[serde(rename = "header")]
    Header { header: SavedAssetHeader },
    #[serde(rename = "needs_bytes")]
    NeedsBytes {
        #[serde(rename = "requiredBytes")]
        required_bytes: u64,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "depth", deny_unknown_fields)]
pub enum SavedAssetScanEntry {
    #[serde(rename = "full")]
    Full {
        #[serde(rename = "fileBytes")]
        file_bytes: u64,
        inspection: SavedAssetInspection,
    },
    #[serde(rename = "header")]
    Header {
        #[serde(rename = "fileBytes")]
        file_bytes: u64,
        header: SavedAssetHeader,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SavedAssetScanFailure {
    pub code: String,
    pub message: String,
    pub path: String,
    #[serde(rename = "retrySafe")]
    pub retry_safe: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SavedAssetScanSummary {
    #[serde(rename = "cacheHits")]
    pub cache_hits: u64,
    pub depth: ScanSummaryDepth,
    pub diagnostics: Vec<SavedAssetScanDiagnostic>,
    #[serde(rename = "emittedAssets")]
    pub emitted_assets: u64,
    #[serde(rename = "failedAssets")]
    pub failed_assets: u64,
    #[serde(rename = "inventoryComplete", skip_serializing_if = "Option::is_none")]
    pub inventory_complete: Option<bool>,
    #[serde(rename = "inventoryFiles", skip_serializing_if = "Option::is_none")]
    pub inventory_files: Option<u64>,
    #[serde(rename = "partialAssets")]
    pub partial_assets: u64,
    #[serde(rename = "projectRoot")]
    pub project_root: String,
    pub roots: Vec<String>,
    #[serde(rename = "scannedAssets")]
    pub scanned_assets: u64,
    pub schema_version: u8,
    #[serde(rename = "skippedAssets")]
    pub skipped_assets: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ScanSummaryDepth {
    Header,
    Full,
    Text,
    Texture,
    Assets,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SavedAssetScanDiagnostic {
    pub code: String,
    pub message: String,
    pub path: String,
    #[serde(rename = "retrySafe")]
    pub retry_safe: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "event", deny_unknown_fields)]
pub enum SavedAssetTextExtractionEvent {
    #[serde(rename = "text_occurrence")]
    TextOccurrence {
        schema_version: u8,
        path: String,
        #[serde(rename = "fileBytes")]
        file_bytes: u64,
        occurrence: SavedAssetTextOccurrence,
    },
    #[serde(rename = "text_coverage_gap")]
    TextCoverageGap {
        schema_version: u8,
        path: String,
        coverage_gap: SavedAssetTextCoverageGap,
    },
    #[serde(rename = "text_package")]
    TextPackage {
        #[serde(rename = "fileBytes")]
        file_bytes: u64,
        path: String,
        schema_version: u8,
        status: ProjectionStatus,
        diagnostics: Vec<SavedAssetProjectionDiagnostic>,
        occurrences: u64,
        coverage_gaps: u64,
    },
    #[serde(rename = "text_summary")]
    TextSummary {
        #[serde(flatten)]
        summary: SavedAssetScanSummary,
    },
    #[serde(rename = "error")]
    Error {
        code: String,
        message: String,
        path: String,
        #[serde(rename = "retrySafe")]
        retry_safe: bool,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProjectionStatus {
    Complete,
    Partial,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TextGapCounts {
    pub unsupported_text_history: u64,
    pub legacy_container_element_without_type_information: u64,
    pub feature_unavailable_for_engine_version: u64,
    pub property_decoder_rejected: u64,
}

impl TextGapCounts {
    fn increment(&mut self, reason: &TextCoverageGapReason) {
        match reason {
            TextCoverageGapReason::UnsupportedTextHistory => self.unsupported_text_history += 1,
            TextCoverageGapReason::LegacyContainerElementWithoutTypeInformation => {
                self.legacy_container_element_without_type_information += 1
            }
            TextCoverageGapReason::FeatureUnavailableForEngineVersion => {
                self.feature_unavailable_for_engine_version += 1
            }
            TextCoverageGapReason::PropertyDecoderRejected => self.property_decoder_rejected += 1,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedAssetPackageTextRecord<O = SavedAssetTextOccurrence> {
    pub file_bytes: u64,
    pub path: String,
    /// The package name the summary serializes. A file moved or copied outside Unreal keeps its
    /// old name here, and in the object paths derived from it; Unreal names the package from the
    /// file's location. `None` from producers that predate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_name: Option<String>,
    /// v1.17: the class of the package's main asset, chosen as Unreal does: the export flagged as
    /// an asset and named after the package, else the first one. For an actor saved in its own
    /// package, the class of the world it belongs to. `None` when no export is an asset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_class: Option<String>,
    #[serde(rename = "schema_version")]
    pub schema_version: u8,
    pub status: ProjectionStatus,
    pub decode_errors: u64,
    pub occurrences: Vec<O>,
    pub gap_counts: TextGapCounts,
    /// v1.18: counts only gaps whose undecoded bytes may contain FText.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_gap_counts: Option<TextGapCounts>,
    pub gap_samples: Vec<SavedAssetTextCoverageGap>,
    /// v1.10: present when the package's gatherable text table was read. When present, status
    /// reflects missing runtime gatherable text, with undecoded graph pins always remaining partial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gather_coverage: Option<SavedAssetGatherCoverage>,
    /// v1.12: each Blueprint in the package with the generated class, default objects and saved
    /// skeleton class its compile wrote beside it. Text under them is a representation copy.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blueprint_classes: Vec<SavedAssetBlueprintClasses>,
}

impl SavedAssetPackageTextRecord {
    pub fn push_gap(&mut self, gap: SavedAssetTextCoverageGap) {
        self.gap_counts.increment(&gap.reason);
        if gap.may_contain_text.unwrap_or(true)
            && let Some(counts) = &mut self.text_gap_counts
        {
            counts.increment(&gap.reason);
        }
        if self.gap_samples.len() < 3 {
            self.gap_samples.push(gap);
        } else if (gap.reason == TextCoverageGapReason::UnsupportedTextHistory
            || gap.property_path == "Pins"
            || gap.property_path.starts_with("Pins["))
            && let Some(index) = self
                .gap_samples
                .iter()
                .enumerate()
                .position(|(index, sample)| {
                    index > 0
                        && (gap.property_path == "Pins"
                            || gap.property_path.starts_with("Pins[")
                            || sample.reason != TextCoverageGapReason::UnsupportedTextHistory)
                        && sample.property_path != "Pins"
                        && !sample.property_path.starts_with("Pins[")
                })
        {
            self.gap_samples[index] = gap;
        }
    }
}

impl SavedAssetScanSummary {
    fn serialize_fields_into_map<M: SerializeMap>(&self, map: &mut M) -> Result<(), M::Error> {
        map.serialize_entry("cacheHits", &self.cache_hits)?;
        map.serialize_entry("depth", &self.depth)?;
        map.serialize_entry("diagnostics", &self.diagnostics)?;
        map.serialize_entry("emittedAssets", &self.emitted_assets)?;
        map.serialize_entry("failedAssets", &self.failed_assets)?;
        if let Some(inventory_complete) = &self.inventory_complete {
            map.serialize_entry("inventoryComplete", inventory_complete)?;
        }
        if let Some(inventory_files) = &self.inventory_files {
            map.serialize_entry("inventoryFiles", inventory_files)?;
        }
        map.serialize_entry("partialAssets", &self.partial_assets)?;
        map.serialize_entry("projectRoot", &self.project_root)?;
        map.serialize_entry("roots", &self.roots)?;
        map.serialize_entry("scannedAssets", &self.scanned_assets)?;
        map.serialize_entry("schema_version", &self.schema_version)?;
        map.serialize_entry("skippedAssets", &self.skipped_assets)
    }

    fn field_count(&self) -> usize {
        11 + usize::from(self.inventory_complete.is_some())
            + usize::from(self.inventory_files.is_some())
    }
}

impl<O: Serialize> SavedAssetPackageTextRecord<O> {
    fn serialize_fields_into_map<M: SerializeMap>(&self, map: &mut M) -> Result<(), M::Error> {
        map.serialize_entry("fileBytes", &self.file_bytes)?;
        map.serialize_entry("path", &self.path)?;
        if let Some(package_name) = &self.package_name {
            map.serialize_entry("packageName", package_name)?;
        }
        if let Some(asset_class) = &self.asset_class {
            map.serialize_entry("assetClass", asset_class)?;
        }
        map.serialize_entry("schema_version", &self.schema_version)?;
        map.serialize_entry("status", &self.status)?;
        map.serialize_entry("decodeErrors", &self.decode_errors)?;
        map.serialize_entry("occurrences", &self.occurrences)?;
        map.serialize_entry("gapCounts", &self.gap_counts)?;
        if let Some(text_gap_counts) = &self.text_gap_counts {
            map.serialize_entry("textGapCounts", text_gap_counts)?;
        }
        map.serialize_entry("gapSamples", &self.gap_samples)?;
        if let Some(gather_coverage) = &self.gather_coverage {
            map.serialize_entry("gatherCoverage", gather_coverage)?;
        }
        if !self.blueprint_classes.is_empty() {
            map.serialize_entry("blueprintClasses", &self.blueprint_classes)?;
        }
        Ok(())
    }

    fn field_count(&self) -> usize {
        8 + usize::from(self.package_name.is_some())
            + usize::from(self.asset_class.is_some())
            + usize::from(self.text_gap_counts.is_some())
            + usize::from(self.gather_coverage.is_some())
            + usize::from(!self.blueprint_classes.is_empty())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "event", deny_unknown_fields)]
pub enum SavedAssetPackageTextEvent {
    #[serde(rename = "text_package_record")]
    Package {
        #[serde(flatten)]
        record: SavedAssetPackageTextRecord,
    },
    #[serde(rename = "text_summary")]
    Summary {
        #[serde(flatten)]
        summary: SavedAssetScanSummary,
    },
    #[serde(rename = "error")]
    Error {
        code: String,
        message: String,
        path: String,
        #[serde(rename = "retrySafe")]
        retry_safe: bool,
    },
}

impl Serialize for SavedAssetPackageTextEvent {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Package { record } => {
                let mut map = serializer.serialize_map(Some(1 + record.field_count()))?;
                map.serialize_entry("event", "text_package_record")?;
                record.serialize_fields_into_map(&mut map)?;
                map.end()
            }
            Self::Summary { summary } => {
                let mut map = serializer.serialize_map(Some(1 + summary.field_count()))?;
                map.serialize_entry("event", "text_summary")?;
                summary.serialize_fields_into_map(&mut map)?;
                map.end()
            }
            Self::Error {
                code,
                message,
                path,
                retry_safe,
            } => {
                let mut map = serializer.serialize_map(Some(5))?;
                map.serialize_entry("event", "error")?;
                map.serialize_entry("code", code)?;
                map.serialize_entry("message", message)?;
                map.serialize_entry("path", path)?;
                map.serialize_entry("retrySafe", retry_safe)?;
                map.end()
            }
        }
    }
}

pub use uasset_inspection::blueprint_classes::SavedAssetBlueprintClasses;
pub use uasset_inspection::text_wire::{
    EditCapability, SavedAssetGatherCoverage, SavedAssetMissingGatherableText,
    SavedAssetTextCoverageGap, SavedAssetTextOccurrence, TextCoverageGapReason,
    TextExtractionIdentity, TextExtractionLocation, TextUnresolvedReason,
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SavedAssetProjectionDiagnostic {
    pub object_path: String,
    pub class_path: Option<String>,
    pub code: SavedAssetDecodeErrorKind,
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "event", deny_unknown_fields)]
pub enum SavedAssetTextureExtractionEvent {
    #[serde(rename = "texture_record")]
    TextureRecord {
        schema_version: u8,
        path: String,
        record: SavedAssetTextureRecord,
    },
    #[serde(rename = "texture_package")]
    TexturePackage {
        #[serde(rename = "fileBytes")]
        file_bytes: u64,
        path: String,
        schema_version: u8,
        status: ProjectionStatus,
        diagnostics: Vec<SavedAssetProjectionDiagnostic>,
        records: u64,
    },
    #[serde(rename = "texture_summary")]
    TextureSummary {
        #[serde(flatten)]
        summary: SavedAssetScanSummary,
    },
    #[serde(rename = "error")]
    Error {
        code: String,
        message: String,
        path: String,
        #[serde(rename = "retrySafe")]
        retry_safe: bool,
    },
}

/// v1.28 `extract_assets` events. A package's `inspection` holds only the exports of the
/// requested classes and no package metadata; packages without one are not reported.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "event", deny_unknown_fields)]
pub enum SavedAssetExtractionEvent {
    #[serde(rename = "asset_package")]
    AssetPackage {
        #[serde(rename = "fileBytes")]
        file_bytes: u64,
        inspection: Box<SavedAssetInspection>,
    },
    #[serde(rename = "asset_summary")]
    AssetSummary {
        #[serde(flatten)]
        summary: SavedAssetScanSummary,
    },
}

pub use uasset_inspection::texture_wire::{
    SavedAssetTextureRecord, TextureDimensions, TextureEvidence, TextureEvidenceSource,
    TextureUnavailableReason,
};

pub use uasset_inspection::saved_world_wire::{
    ProjectFilesKind, SavedWorld, SavedWorldActor, SavedWorldActorDecode, SavedWorldAttachment,
    SavedWorldAuthority, SavedWorldContract, SavedWorldContractName, SavedWorldContractVersion,
    SavedWorldDiagnostic, SavedWorldPackageError, SavedWorldQuaternion, SavedWorldSourceKind,
    SavedWorldSummary, SavedWorldTransform, SavedWorldVector,
};

pub use uasset_inspection::authoring::{
    AuthoringAnnotations, AuthoringAuthority, AuthoringContractName, AuthoringContractV1,
    AuthoringContractV2, AuthoringContractVersionV1, AuthoringContractVersionV2,
    AuthoringDefaultValue, AuthoringDiagnostic, AuthoringEditability, AuthoringEnumOption,
    AuthoringFieldDescriptor, AuthoringFieldValue, AuthoringFingerprint,
    AuthoringFingerprintAlgorithm, AuthoringFloatValue, AuthoringMapEntry, AuthoringPresence,
    AuthoringProducer, AuthoringReferenceKind, AuthoringReferenceTarget, AuthoringRow,
    AuthoringRowReferenceAnnotation, AuthoringScalarKind, AuthoringSchemaSource,
    AuthoringSpecialFloat, AuthoringTableKind, AuthoringTableSchema, AuthoringTableSnapshot,
    AuthoringTableSnapshotV1, AuthoringTableSnapshotV2, AuthoringTableV1, AuthoringTableV2,
    AuthoringTypeDescriptor, AuthoringValue, Completeness,
};

#[cfg(test)]
mod package_text_tests {
    use super::*;

    #[test]
    fn counts_every_gap_but_keeps_first_and_two_preferred_history_samples() {
        let mut record = SavedAssetPackageTextRecord {
            file_bytes: 0,
            path: "Fixture.uasset".into(),
            package_name: None,
            asset_class: None,
            schema_version: 1,
            status: ProjectionStatus::Partial,
            decode_errors: 0,
            occurrences: Vec::new(),
            gap_counts: TextGapCounts::default(),
            text_gap_counts: Some(TextGapCounts::default()),
            gap_samples: Vec::new(),
            gather_coverage: None,
            blueprint_classes: Vec::new(),
        };
        for (index, reason) in [
            TextCoverageGapReason::PropertyDecoderRejected,
            TextCoverageGapReason::FeatureUnavailableForEngineVersion,
            TextCoverageGapReason::LegacyContainerElementWithoutTypeInformation,
            TextCoverageGapReason::UnsupportedTextHistory,
            TextCoverageGapReason::UnsupportedTextHistory,
            TextCoverageGapReason::UnsupportedTextHistory,
        ]
        .into_iter()
        .enumerate()
        {
            record.push_gap(SavedAssetTextCoverageGap {
                may_contain_text: Some(true),
                object_path: "Fixture".into(),
                property_path: index.to_string(),
                reason,
            });
        }
        assert_eq!(
            record
                .gap_samples
                .iter()
                .map(|gap| gap.property_path.as_str())
                .collect::<Vec<_>>(),
            vec!["0", "3", "4"]
        );
        assert_eq!(
            record.gap_counts,
            TextGapCounts {
                property_decoder_rejected: 1,
                feature_unavailable_for_engine_version: 1,
                legacy_container_element_without_type_information: 1,
                unsupported_text_history: 3,
            }
        );
        assert_eq!(record.text_gap_counts, Some(record.gap_counts.clone()));
        let mut text_free = record.gap_samples[0].clone();
        text_free.may_contain_text = Some(false);
        let previous_text_counts = record.text_gap_counts.clone();
        record.push_gap(text_free);
        assert_eq!(record.gap_counts.property_decoder_rejected, 2);
        assert_eq!(record.text_gap_counts, previous_text_counts);
    }
}

/// One page of what a change did to a Blueprint, and what the comparison could not see.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BlueprintComparison {
    pub page: uasset_inspection::blueprint_diff::BlueprintDiffPage,
    /// Sides some of whose graphs or definition could not be read; the page leaves those parts out.
    pub partial: BlueprintComparisonSides,
    /// What either side holds that the comparison does not read: `widget_layout`,
    /// `widget_animations` or `timelines`.
    pub not_compared: Vec<String>,
    /// Seconds spent reading both files, projecting their graphs and comparing them.
    pub stage_seconds: BlueprintComparisonStages,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BlueprintComparisonSides {
    pub before: bool,
    pub after: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BlueprintComparisonStages {
    pub read: f64,
    pub project: f64,
    pub diff: f64,
}
