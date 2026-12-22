//! Rust-side validation for the versioned UAsset IO process contract.
//!
//! This module deliberately contains only wire decoding and boundary validation. Filesystem
//! access, scheduling, and inspection belong to the IO and inspection crates introduced later in
//! the migration.

use serde::{Deserialize, Serialize};

use crate::protocol_result::{PackageHeaderOutcome, ProjectIndexStatusPayload};
pub use crate::protocol_result::{ResultFrame, SavedAssetInspection};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub name: String,
    pub version: ContractVersion,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ContractVersion {
    pub major: u32,
    pub minor: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ResourceLimits {
    pub concurrency: Option<u32>,
    #[serde(rename = "maximumInFlightPackageBytes")]
    pub maximum_in_flight_package_bytes: Option<u64>,
    #[serde(rename = "maximumAssets")]
    pub maximum_assets: Option<u64>,
    #[serde(rename = "maximumOutputBytes")]
    pub maximum_output_bytes: Option<u64>,
    #[serde(rename = "timeoutMs")]
    pub timeout_ms: Option<u64>,
}

/// The most classes one v1.28 `extract_assets` request names.
pub const MAX_EXTRACT_ASSET_CLASSES: usize = 64;
/// The most property names one v1.28 `extract_assets` request may keep.
pub const MAX_EXTRACT_ASSET_PROPERTIES: usize = 256;

/// The most paths a v1.26 refresh's `changedPaths` may list.
pub const MAX_CHANGED_PATHS: usize = 65_536;

/// Upper bound on staging groups a package-text request may name.
/// Most entries one `compare_blueprints` page returns.
pub const MAX_BLUEPRINT_COMPARISON_PAGE: u32 = 1000;

pub const MAX_PACKAGE_TEXT_STAGING_GROUPS: u32 = 4096;

/// v1.19 package-text staging: the reader writes each requested package's record as one JSON
/// line to `<directory>/<group>.ndjson` and streams a small `staged_text_package` result instead
/// of the record. `groups[i]` is the group of `paths[i]`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PackageTextStaging {
    pub directory: String,
    pub groups: Vec<u32>,
    #[serde(default)]
    pub snapshots: Option<crate::package_text_columns::SnapshotRequest>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectSelection {
    pub paths: Option<Vec<String>>,
    #[serde(rename = "projectRoot")]
    pub project_root: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ScanFilters {
    #[serde(rename = "classNameSuffixes")]
    pub class_name_suffixes: Option<Vec<String>>,
    #[serde(rename = "classPrefixes")]
    pub class_prefixes: Option<Vec<String>>,
    pub classes: Option<Vec<String>>,
    pub names: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    GameTextIndex {
        request: game_text_index::builder::BuildRequest,
    },
    Inspect {
        asset_path: String,
    },
    Blueprint {
        asset_path: String,
    },
    LevelSequence {
        asset_path: String,
    },
    /// v1.21: two saved revisions of one Blueprint compared, and one page of what changed. A side
    /// is absent for an asset the change adds or deletes.
    CompareBlueprints {
        before: Option<String>,
        after: Option<String>,
        offset: u32,
        limit: u32,
    },
    Authoring {
        asset_path: String,
    },
    /// v1.24: one package's header read from a file of its leading bytes and the declared size
    /// of the whole package. `packagePath` names the package in the header's `path`.
    PackageHeader {
        asset_path: String,
        file_bytes: u64,
        package_path: Option<String>,
    },
    Scan {
        cache_path: Option<String>,
        depth: ScanDepth,
        selection: ProjectSelection,
        filters: ScanFilters,
        inventory: Option<bool>,
    },
    ExtractText {
        selection: ProjectSelection,
    },
    ExtractTextPackages {
        selection: ProjectSelection,
        staging: Option<PackageTextStaging>,
    },
    ExtractTexture {
        selection: ProjectSelection,
    },
    /// v1.28: every export of `classes` (matched as scan `classes` filters match) in the selected
    /// packages, decoded as an inspection asset, one package per result.
    ExtractAssets {
        selection: ProjectSelection,
        classes: Vec<String>,
        /// The tagged properties to keep, by name at any depth (a struct and the fields read in
        /// it); every property when absent.
        properties: Option<Vec<String>>,
    },
    SavedWorld {
        map_path: String,
        project_root: String,
    },
    ProjectIndexStatus {
        cache_root: String,
        project_root: String,
        /// v1.23: the index that also holds project plugin content.
        plugins: bool,
    },
    ProjectIndexRefresh {
        cache_root: String,
        project_root: String,
        /// v1.23: also index the content of every project plugin that can contain content, as a
        /// separate index with its own project identity.
        plugins: bool,
        /// v1.23: report the paths that changed on disk since the previous generation.
        changes: bool,
        /// v1.25: the most changed and removed paths the change report lists, 1 to 1,048,576;
        /// 65,536 when absent. Past it the report lists none and counts them in `total`.
        maximum_changes: Option<u32>,
        /// v1.26: the files that changed since the last refresh, as a file watcher reports them
        /// (project-relative or absolute). The refresh then looks only at those files' bundles
        /// instead of walking the project; it walks anyway when it cannot be sure that gives the
        /// same result. At most 65,536 paths.
        changed_paths: Option<Vec<String>>,
    },
    ProjectIndexRebuild {
        cache_root: String,
        project_root: String,
        plugins: bool,
        changes: bool,
        /// v1.25: as on `project_index_refresh`.
        maximum_changes: Option<u32>,
    },
    /// v1.29: seed the index from another workspace's exported snapshot (block format or compact
    /// transfer file) and refresh it in one step, streaming a refresh's events. Every file of the
    /// same path, kind and size that `changedPathsFile` does not list (and that is read-only, with
    /// `onlyReadOnly`) keeps its seeded entry with the local modified time instead of being read
    /// again. Nothing is published unless the refresh commits; a committed index is replaced only
    /// with `force`.
    ProjectIndexImport {
        cache_root: String,
        project_root: String,
        plugins: bool,
        changes: bool,
        maximum_changes: Option<u32>,
        snapshot_path: String,
        /// A UTF-8 file of project-relative paths, one per line, that differ from the snapshot.
        changed_paths_file: String,
        only_read_only: bool,
        force: bool,
    },
    ProjectIndexQuery {
        cache_root: String,
        page_encoding: Option<ProjectIndexPageEncoding>,
        query: ProjectIndexQuery,
    },
    ProjectIndexCount {
        cache_root: String,
        request: ProjectIndexCount,
    },
}

fn decode_buffered_value<T: serde::de::DeserializeOwned, E: serde::de::Error>(
    value: serde_json::Value,
) -> Result<T, E> {
    let bytes = serde_json::to_vec(&value).map_err(E::custom)?;
    serde_json::from_slice(&bytes).map_err(E::custom)
}

impl<'de> Deserialize<'de> for Operation {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{Error, MapAccess, Visitor};

        enum OpRequest {
            GameText(Box<game_text_index::builder::BuildRequest>),
            Count(ProjectIndexCount),
            Buffered(serde_json::Value),
        }

        #[derive(Default)]
        struct Slots {
            kind: Option<String>,
            request: Option<OpRequest>,
            asset_path: Option<String>,
            before: Option<Option<String>>,
            after: Option<Option<String>>,
            offset: Option<u32>,
            limit: Option<u32>,
            file_bytes: Option<u64>,
            package_path: Option<Option<String>>,
            cache_path: Option<Option<String>>,
            depth: Option<ScanDepth>,
            paths: Option<Option<Vec<String>>>,
            project_root: Option<String>,
            class_name_suffixes: Option<Option<Vec<String>>>,
            class_prefixes: Option<Option<Vec<String>>>,
            classes: Option<Option<Vec<String>>>,
            names: Option<Option<Vec<String>>>,
            properties: Option<Option<Vec<String>>>,
            inventory: Option<Option<bool>>,
            staging: Option<Option<PackageTextStaging>>,
            map_path: Option<String>,
            cache_root: Option<String>,
            plugins: Option<bool>,
            changes: Option<bool>,
            maximum_changes: Option<Option<u32>>,
            changed_paths: Option<Option<Vec<String>>>,
            snapshot_path: Option<String>,
            changed_paths_file: Option<String>,
            only_read_only: Option<bool>,
            force: Option<bool>,
            page_encoding: Option<Option<ProjectIndexPageEncoding>>,
            query: Option<ProjectIndexQuery>,
        }

        impl Slots {
            fn ensure_empty<E: Error>(&self) -> Result<(), E> {
                let extra = if self.request.is_some() {
                    Some("request")
                } else if self.asset_path.is_some() {
                    Some("assetPath")
                } else if self.before.is_some() {
                    Some("before")
                } else if self.after.is_some() {
                    Some("after")
                } else if self.offset.is_some() {
                    Some("offset")
                } else if self.limit.is_some() {
                    Some("limit")
                } else if self.file_bytes.is_some() {
                    Some("fileBytes")
                } else if self.package_path.is_some() {
                    Some("packagePath")
                } else if self.cache_path.is_some() {
                    Some("cachePath")
                } else if self.depth.is_some() {
                    Some("depth")
                } else if self.paths.is_some() {
                    Some("paths")
                } else if self.project_root.is_some() {
                    Some("projectRoot")
                } else if self.class_name_suffixes.is_some() {
                    Some("classNameSuffixes")
                } else if self.class_prefixes.is_some() {
                    Some("classPrefixes")
                } else if self.classes.is_some() {
                    Some("classes")
                } else if self.names.is_some() {
                    Some("names")
                } else if self.properties.is_some() {
                    Some("properties")
                } else if self.inventory.is_some() {
                    Some("inventory")
                } else if self.staging.is_some() {
                    Some("staging")
                } else if self.map_path.is_some() {
                    Some("mapPath")
                } else if self.cache_root.is_some() {
                    Some("cacheRoot")
                } else if self.plugins.is_some() {
                    Some("plugins")
                } else if self.changes.is_some() {
                    Some("changes")
                } else if self.maximum_changes.is_some() {
                    Some("maximumChanges")
                } else if self.changed_paths.is_some() {
                    Some("changedPaths")
                } else if self.snapshot_path.is_some() {
                    Some("snapshotPath")
                } else if self.changed_paths_file.is_some() {
                    Some("changedPathsFile")
                } else if self.only_read_only.is_some() {
                    Some("onlyReadOnly")
                } else if self.force.is_some() {
                    Some("force")
                } else if self.page_encoding.is_some() {
                    Some("pageEncoding")
                } else if self.query.is_some() {
                    Some("query")
                } else {
                    None
                };
                if let Some(field) = extra {
                    return Err(E::unknown_field(field, &[]));
                }
                Ok(())
            }
        }

        fn set_once<T, E: Error>(
            slot: &mut Option<T>,
            val: T,
            name: &'static str,
        ) -> Result<(), E> {
            if slot.is_some() {
                return Err(E::duplicate_field(name));
            }
            *slot = Some(val);
            Ok(())
        }

        struct OpVisitor;
        impl<'de> Visitor<'de> for OpVisitor {
            type Value = Operation;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an operation object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Operation, A::Error> {
                let mut s = Slots::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "kind" => set_once(&mut s.kind, map.next_value()?, "kind")?,
                        "request" => {
                            let val = match s.kind.as_deref() {
                                Some("game_text_index") => {
                                    OpRequest::GameText(Box::new(map.next_value()?))
                                }
                                Some("project_index_count") => OpRequest::Count(map.next_value()?),
                                _ => OpRequest::Buffered(map.next_value()?),
                            };
                            set_once(&mut s.request, val, "request")?;
                        }
                        "assetPath" => set_once(&mut s.asset_path, map.next_value()?, "assetPath")?,
                        "before" => set_once(&mut s.before, map.next_value()?, "before")?,
                        "after" => set_once(&mut s.after, map.next_value()?, "after")?,
                        "offset" => set_once(&mut s.offset, map.next_value()?, "offset")?,
                        "limit" => set_once(&mut s.limit, map.next_value()?, "limit")?,
                        "fileBytes" => set_once(&mut s.file_bytes, map.next_value()?, "fileBytes")?,
                        "packagePath" => {
                            set_once(&mut s.package_path, map.next_value()?, "packagePath")?
                        }
                        "cachePath" => set_once(&mut s.cache_path, map.next_value()?, "cachePath")?,
                        "depth" => set_once(&mut s.depth, map.next_value()?, "depth")?,
                        "paths" => set_once(&mut s.paths, map.next_value()?, "paths")?,
                        "projectRoot" => {
                            set_once(&mut s.project_root, map.next_value()?, "projectRoot")?
                        }
                        "classNameSuffixes" => set_once(
                            &mut s.class_name_suffixes,
                            map.next_value()?,
                            "classNameSuffixes",
                        )?,
                        "classPrefixes" => {
                            set_once(&mut s.class_prefixes, map.next_value()?, "classPrefixes")?
                        }
                        "classes" => set_once(&mut s.classes, map.next_value()?, "classes")?,
                        "names" => set_once(&mut s.names, map.next_value()?, "names")?,
                        "properties" => {
                            set_once(&mut s.properties, map.next_value()?, "properties")?
                        }
                        "inventory" => set_once(&mut s.inventory, map.next_value()?, "inventory")?,
                        "staging" => set_once(&mut s.staging, map.next_value()?, "staging")?,
                        "mapPath" => set_once(&mut s.map_path, map.next_value()?, "mapPath")?,
                        "cacheRoot" => set_once(&mut s.cache_root, map.next_value()?, "cacheRoot")?,
                        "plugins" => set_once(&mut s.plugins, map.next_value()?, "plugins")?,
                        "changes" => set_once(&mut s.changes, map.next_value()?, "changes")?,
                        "maximumChanges" => {
                            set_once(&mut s.maximum_changes, map.next_value()?, "maximumChanges")?
                        }
                        "changedPaths" => {
                            set_once(&mut s.changed_paths, map.next_value()?, "changedPaths")?
                        }
                        "snapshotPath" => {
                            set_once(&mut s.snapshot_path, map.next_value()?, "snapshotPath")?
                        }
                        "changedPathsFile" => set_once(
                            &mut s.changed_paths_file,
                            map.next_value()?,
                            "changedPathsFile",
                        )?,
                        "onlyReadOnly" => {
                            set_once(&mut s.only_read_only, map.next_value()?, "onlyReadOnly")?
                        }
                        "force" => set_once(&mut s.force, map.next_value()?, "force")?,
                        "pageEncoding" => {
                            set_once(&mut s.page_encoding, map.next_value()?, "pageEncoding")?
                        }
                        "query" => set_once(&mut s.query, map.next_value()?, "query")?,
                        other => return Err(A::Error::unknown_field(other, &[])),
                    }
                }
                let kind = s
                    .kind
                    .take()
                    .ok_or_else(|| A::Error::missing_field("kind"))?;
                let op = match kind.as_str() {
                    "game_text_index" => {
                        let req = match s
                            .request
                            .take()
                            .ok_or_else(|| A::Error::missing_field("request"))?
                        {
                            OpRequest::GameText(r) => *r,
                            OpRequest::Buffered(v) => decode_buffered_value(v)?,
                            OpRequest::Count(_) => {
                                return Err(A::Error::custom("unexpected request payload"));
                            }
                        };
                        Operation::GameTextIndex { request: req }
                    }
                    "inspect" => Operation::Inspect {
                        asset_path: s
                            .asset_path
                            .take()
                            .ok_or_else(|| A::Error::missing_field("assetPath"))?,
                    },
                    "blueprint" => Operation::Blueprint {
                        asset_path: s
                            .asset_path
                            .take()
                            .ok_or_else(|| A::Error::missing_field("assetPath"))?,
                    },
                    "level_sequence" => Operation::LevelSequence {
                        asset_path: s
                            .asset_path
                            .take()
                            .ok_or_else(|| A::Error::missing_field("assetPath"))?,
                    },
                    "compare_blueprints" => Operation::CompareBlueprints {
                        before: s.before.take().flatten(),
                        after: s.after.take().flatten(),
                        offset: s
                            .offset
                            .take()
                            .ok_or_else(|| A::Error::missing_field("offset"))?,
                        limit: s
                            .limit
                            .take()
                            .ok_or_else(|| A::Error::missing_field("limit"))?,
                    },
                    "authoring" => Operation::Authoring {
                        asset_path: s
                            .asset_path
                            .take()
                            .ok_or_else(|| A::Error::missing_field("assetPath"))?,
                    },
                    "package_header" => Operation::PackageHeader {
                        asset_path: s
                            .asset_path
                            .take()
                            .ok_or_else(|| A::Error::missing_field("assetPath"))?,
                        file_bytes: s
                            .file_bytes
                            .take()
                            .ok_or_else(|| A::Error::missing_field("fileBytes"))?,
                        package_path: s.package_path.take().flatten(),
                    },
                    "scan" => Operation::Scan {
                        cache_path: s.cache_path.take().flatten(),
                        depth: s
                            .depth
                            .take()
                            .ok_or_else(|| A::Error::missing_field("depth"))?,
                        selection: ProjectSelection {
                            paths: s.paths.take().flatten(),
                            project_root: s
                                .project_root
                                .take()
                                .ok_or_else(|| A::Error::missing_field("projectRoot"))?,
                        },
                        filters: ScanFilters {
                            class_name_suffixes: s.class_name_suffixes.take().flatten(),
                            class_prefixes: s.class_prefixes.take().flatten(),
                            classes: s.classes.take().flatten(),
                            names: s.names.take().flatten(),
                        },
                        inventory: s.inventory.take().flatten(),
                    },
                    "extract_text" => Operation::ExtractText {
                        selection: ProjectSelection {
                            paths: s.paths.take().flatten(),
                            project_root: s
                                .project_root
                                .take()
                                .ok_or_else(|| A::Error::missing_field("projectRoot"))?,
                        },
                    },
                    "extract_text_packages" => Operation::ExtractTextPackages {
                        selection: ProjectSelection {
                            paths: s.paths.take().flatten(),
                            project_root: s
                                .project_root
                                .take()
                                .ok_or_else(|| A::Error::missing_field("projectRoot"))?,
                        },
                        staging: s.staging.take().flatten(),
                    },
                    "extract_texture" => Operation::ExtractTexture {
                        selection: ProjectSelection {
                            paths: s.paths.take().flatten(),
                            project_root: s
                                .project_root
                                .take()
                                .ok_or_else(|| A::Error::missing_field("projectRoot"))?,
                        },
                    },
                    "extract_assets" => Operation::ExtractAssets {
                        selection: ProjectSelection {
                            paths: s.paths.take().flatten(),
                            project_root: s
                                .project_root
                                .take()
                                .ok_or_else(|| A::Error::missing_field("projectRoot"))?,
                        },
                        classes: s
                            .classes
                            .take()
                            .flatten()
                            .ok_or_else(|| A::Error::missing_field("classes"))?,
                        properties: s.properties.take().flatten(),
                    },
                    "saved_world" => Operation::SavedWorld {
                        map_path: s
                            .map_path
                            .take()
                            .ok_or_else(|| A::Error::missing_field("mapPath"))?,
                        project_root: s
                            .project_root
                            .take()
                            .ok_or_else(|| A::Error::missing_field("projectRoot"))?,
                    },
                    "project_index_status" => Operation::ProjectIndexStatus {
                        cache_root: s
                            .cache_root
                            .take()
                            .ok_or_else(|| A::Error::missing_field("cacheRoot"))?,
                        project_root: s
                            .project_root
                            .take()
                            .ok_or_else(|| A::Error::missing_field("projectRoot"))?,
                        plugins: s.plugins.take().unwrap_or(false),
                    },
                    "project_index_refresh" => Operation::ProjectIndexRefresh {
                        cache_root: s
                            .cache_root
                            .take()
                            .ok_or_else(|| A::Error::missing_field("cacheRoot"))?,
                        project_root: s
                            .project_root
                            .take()
                            .ok_or_else(|| A::Error::missing_field("projectRoot"))?,
                        plugins: s.plugins.take().unwrap_or(false),
                        changes: s.changes.take().unwrap_or(false),
                        maximum_changes: s.maximum_changes.take().flatten(),
                        changed_paths: s.changed_paths.take().flatten(),
                    },
                    "project_index_rebuild" => Operation::ProjectIndexRebuild {
                        cache_root: s
                            .cache_root
                            .take()
                            .ok_or_else(|| A::Error::missing_field("cacheRoot"))?,
                        project_root: s
                            .project_root
                            .take()
                            .ok_or_else(|| A::Error::missing_field("projectRoot"))?,
                        plugins: s.plugins.take().unwrap_or(false),
                        changes: s.changes.take().unwrap_or(false),
                        maximum_changes: s.maximum_changes.take().flatten(),
                    },
                    "project_index_import" => Operation::ProjectIndexImport {
                        cache_root: s
                            .cache_root
                            .take()
                            .ok_or_else(|| A::Error::missing_field("cacheRoot"))?,
                        project_root: s
                            .project_root
                            .take()
                            .ok_or_else(|| A::Error::missing_field("projectRoot"))?,
                        plugins: s.plugins.take().unwrap_or(false),
                        changes: s.changes.take().unwrap_or(false),
                        maximum_changes: s.maximum_changes.take().flatten(),
                        snapshot_path: s
                            .snapshot_path
                            .take()
                            .ok_or_else(|| A::Error::missing_field("snapshotPath"))?,
                        changed_paths_file: s
                            .changed_paths_file
                            .take()
                            .ok_or_else(|| A::Error::missing_field("changedPathsFile"))?,
                        only_read_only: s.only_read_only.take().unwrap_or(false),
                        force: s.force.take().unwrap_or(false),
                    },
                    "project_index_query" => Operation::ProjectIndexQuery {
                        cache_root: s
                            .cache_root
                            .take()
                            .ok_or_else(|| A::Error::missing_field("cacheRoot"))?,
                        page_encoding: s.page_encoding.take().flatten(),
                        query: s
                            .query
                            .take()
                            .ok_or_else(|| A::Error::missing_field("query"))?,
                    },
                    "project_index_count" => {
                        let req = match s
                            .request
                            .take()
                            .ok_or_else(|| A::Error::missing_field("request"))?
                        {
                            OpRequest::Count(r) => r,
                            OpRequest::Buffered(v) => decode_buffered_value(v)?,
                            OpRequest::GameText(_) => {
                                return Err(A::Error::custom("unexpected request payload"));
                            }
                        };
                        Operation::ProjectIndexCount {
                            cache_root: s
                                .cache_root
                                .take()
                                .ok_or_else(|| A::Error::missing_field("cacheRoot"))?,
                            request: req,
                        }
                    }
                    other => {
                        return Err(A::Error::unknown_variant(
                            other,
                            &[
                                "game_text_index",
                                "inspect",
                                "blueprint",
                                "level_sequence",
                                "compare_blueprints",
                                "authoring",
                                "package_header",
                                "scan",
                                "extract_text",
                                "extract_text_packages",
                                "extract_texture",
                                "extract_assets",
                                "saved_world",
                                "project_index_status",
                                "project_index_refresh",
                                "project_index_rebuild",
                                "project_index_import",
                                "project_index_query",
                                "project_index_count",
                            ],
                        ));
                    }
                };
                s.ensure_empty::<A::Error>()?;
                Ok(op)
            }
        }

        deserializer.deserialize_map(OpVisitor)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectIndexCount {
    pub project_id: String,
    pub expected_generation: u64,
    pub filters: Vec<ProjectIndexFilter>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectIndexFilter {
    Maps,
    ExactClasses { values: Vec<String> },
    ClassPrefixes { values: Vec<String> },
    ClassNameSuffixes { values: Vec<String> },
    SerializedNames { values: Vec<String> },
}

impl<'de> Deserialize<'de> for ProjectIndexFilter {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            kind: String,
            values: Option<Vec<String>>,
        }
        let raw = Raw::deserialize(deserializer)?;
        match raw.kind.as_str() {
            "maps" => {
                if raw.values.is_some() {
                    return Err(D::Error::unknown_field("values", &["kind"]));
                }
                Ok(Self::Maps)
            }
            "exact_classes" => Ok(Self::ExactClasses {
                values: raw
                    .values
                    .ok_or_else(|| D::Error::missing_field("values"))?,
            }),
            "class_prefixes" => Ok(Self::ClassPrefixes {
                values: raw
                    .values
                    .ok_or_else(|| D::Error::missing_field("values"))?,
            }),
            "class_name_suffixes" => Ok(Self::ClassNameSuffixes {
                values: raw
                    .values
                    .ok_or_else(|| D::Error::missing_field("values"))?,
            }),
            "serialized_names" => Ok(Self::SerializedNames {
                values: raw
                    .values
                    .ok_or_else(|| D::Error::missing_field("values"))?,
            }),
            other => Err(D::Error::unknown_variant(
                other,
                &[
                    "maps",
                    "exact_classes",
                    "class_prefixes",
                    "class_name_suffixes",
                    "serialized_names",
                ],
            )),
        }
    }
}

/// v1.27: one filter of a union query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectIndexHeaderFilter {
    ExactClasses { values: Vec<String> },
    ClassPrefixes { values: Vec<String> },
    ClassNameSuffixes { values: Vec<String> },
    SerializedNames { values: Vec<String> },
}

impl<'de> Deserialize<'de> for ProjectIndexHeaderFilter {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            kind: String,
            values: Vec<String>,
        }
        let raw = Raw::deserialize(deserializer)?;
        match raw.kind.as_str() {
            "exact_classes" => Ok(Self::ExactClasses { values: raw.values }),
            "class_prefixes" => Ok(Self::ClassPrefixes { values: raw.values }),
            "class_name_suffixes" => Ok(Self::ClassNameSuffixes { values: raw.values }),
            "serialized_names" => Ok(Self::SerializedNames { values: raw.values }),
            other => Err(D::Error::unknown_variant(
                other,
                &[
                    "exact_classes",
                    "class_prefixes",
                    "class_name_suffixes",
                    "serialized_names",
                ],
            )),
        }
    }
}

impl ProjectIndexHeaderFilter {
    pub fn values(&self) -> &[String] {
        match self {
            Self::ExactClasses { values }
            | Self::ClassPrefixes { values }
            | Self::ClassNameSuffixes { values }
            | Self::SerializedNames { values } => values,
        }
    }
}

/// v1.27: a header field a header query's items carry. `matchedSerializedNames` keeps only the
/// serialized names the query's serialized-name filters ask for.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub enum ProjectIndexHeaderField {
    #[serde(rename = "classes")]
    Classes,
    #[serde(rename = "serializedNames")]
    SerializedNames,
    #[serde(rename = "matchedSerializedNames")]
    MatchedSerializedNames,
    #[serde(rename = "headerData")]
    HeaderData,
}

/// The most filters one v1.27 union query takes.
pub const PROJECT_INDEX_MAX_UNION_FILTERS: usize = 16;

impl ProjectIndexQuery {
    /// The header fields a v1.27 query names; `None` when it names none (every field).
    pub fn fields(&self) -> Option<&[ProjectIndexHeaderField]> {
        match self {
            Self::ExactClasses { fields, .. }
            | Self::ClassPrefixes { fields, .. }
            | Self::ClassNameSuffixes { fields, .. }
            | Self::SerializedNames { fields, .. }
            | Self::Union { fields, .. } => fields.as_deref(),
            Self::Inventory { .. }
            | Self::Maps { .. }
            | Self::Dependencies { .. }
            | Self::Dependents { .. } => None,
        }
    }

    /// Whether the query uses a v1.27 shape: a union, or header fields.
    pub fn needs_minor_27(&self) -> bool {
        matches!(self, Self::Union { .. }) || self.fields().is_some()
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub enum ProjectIndexPageEncoding {
    #[serde(rename = "dictionary")]
    Dictionary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectIndexQuery {
    Inventory {
        cursor: Option<String>,
        expected_generation: u64,
        limit: u32,
        project_id: String,
    },
    Maps {
        cursor: Option<String>,
        expected_generation: u64,
        limit: u32,
        project_id: String,
    },
    ExactClasses {
        cursor: Option<String>,
        expected_generation: u64,
        limit: u32,
        project_id: String,
        values: Vec<String>,
        /// v1.27: the header fields each item carries; absent for all of them.
        fields: Option<Vec<ProjectIndexHeaderField>>,
    },
    ClassPrefixes {
        cursor: Option<String>,
        expected_generation: u64,
        limit: u32,
        project_id: String,
        values: Vec<String>,
        /// v1.27: the header fields each item carries; absent for all of them.
        fields: Option<Vec<ProjectIndexHeaderField>>,
    },
    ClassNameSuffixes {
        cursor: Option<String>,
        expected_generation: u64,
        limit: u32,
        project_id: String,
        values: Vec<String>,
        /// v1.27: the header fields each item carries; absent for all of them.
        fields: Option<Vec<ProjectIndexHeaderField>>,
    },
    SerializedNames {
        cursor: Option<String>,
        expected_generation: u64,
        limit: u32,
        project_id: String,
        values: Vec<String>,
        /// v1.27: the header fields each item carries; absent for all of them.
        fields: Option<Vec<ProjectIndexHeaderField>>,
    },
    /// v1.27: header items for the packages any of `filters` matches, each once, in path order.
    Union {
        cursor: Option<String>,
        expected_generation: u64,
        limit: u32,
        project_id: String,
        filters: Vec<ProjectIndexHeaderFilter>,
        fields: Option<Vec<ProjectIndexHeaderField>>,
    },
    /// v1.23: the packages at `paths` with their dependencies; with `transitive`, also every
    /// indexed package they reach through dependencies `edges` accepts.
    Dependencies {
        cursor: Option<String>,
        expected_generation: u64,
        limit: u32,
        project_id: String,
        paths: Vec<String>,
        transitive: bool,
        edges: ProjectIndexEdges,
    },
    /// v1.23: indexed packages that depend on the packages at `paths`; with `transitive`, also
    /// their dependents. `classes` keeps results with one of those exact export classes.
    Dependents {
        cursor: Option<String>,
        expected_generation: u64,
        limit: u32,
        project_id: String,
        paths: Vec<String>,
        transitive: bool,
        edges: ProjectIndexEdges,
        classes: Vec<String>,
    },
}

impl<'de> Deserialize<'de> for ProjectIndexQuery {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            kind: String,
            cursor: Option<String>,
            #[serde(rename = "expectedGeneration")]
            expected_generation: u64,
            limit: u32,
            #[serde(rename = "projectId")]
            project_id: String,
            values: Option<Vec<String>>,
            fields: Option<Vec<ProjectIndexHeaderField>>,
            filters: Option<Vec<ProjectIndexHeaderFilter>>,
            paths: Option<Vec<String>>,
            transitive: Option<bool>,
            edges: Option<ProjectIndexEdges>,
            classes: Option<Vec<String>>,
        }
        let mut r = Raw::deserialize(deserializer)?;
        let query = match r.kind.as_str() {
            "inventory" => Self::Inventory {
                cursor: r.cursor,
                expected_generation: r.expected_generation,
                limit: r.limit,
                project_id: r.project_id,
            },
            "maps" => Self::Maps {
                cursor: r.cursor,
                expected_generation: r.expected_generation,
                limit: r.limit,
                project_id: r.project_id,
            },
            "exact_classes" => Self::ExactClasses {
                cursor: r.cursor,
                expected_generation: r.expected_generation,
                limit: r.limit,
                project_id: r.project_id,
                values: r
                    .values
                    .take()
                    .ok_or_else(|| D::Error::missing_field("values"))?,
                fields: r.fields.take(),
            },
            "class_prefixes" => Self::ClassPrefixes {
                cursor: r.cursor,
                expected_generation: r.expected_generation,
                limit: r.limit,
                project_id: r.project_id,
                values: r
                    .values
                    .take()
                    .ok_or_else(|| D::Error::missing_field("values"))?,
                fields: r.fields.take(),
            },
            "class_name_suffixes" => Self::ClassNameSuffixes {
                cursor: r.cursor,
                expected_generation: r.expected_generation,
                limit: r.limit,
                project_id: r.project_id,
                values: r
                    .values
                    .take()
                    .ok_or_else(|| D::Error::missing_field("values"))?,
                fields: r.fields.take(),
            },
            "serialized_names" => Self::SerializedNames {
                cursor: r.cursor,
                expected_generation: r.expected_generation,
                limit: r.limit,
                project_id: r.project_id,
                values: r
                    .values
                    .take()
                    .ok_or_else(|| D::Error::missing_field("values"))?,
                fields: r.fields.take(),
            },
            "union" => Self::Union {
                cursor: r.cursor,
                expected_generation: r.expected_generation,
                limit: r.limit,
                project_id: r.project_id,
                filters: r
                    .filters
                    .take()
                    .ok_or_else(|| D::Error::missing_field("filters"))?,
                fields: r.fields.take(),
            },
            "dependencies" => Self::Dependencies {
                cursor: r.cursor,
                expected_generation: r.expected_generation,
                limit: r.limit,
                project_id: r.project_id,
                paths: r
                    .paths
                    .take()
                    .ok_or_else(|| D::Error::missing_field("paths"))?,
                transitive: r.transitive.take().unwrap_or(false),
                edges: r.edges.take().unwrap_or_default(),
            },
            "dependents" => Self::Dependents {
                cursor: r.cursor,
                expected_generation: r.expected_generation,
                limit: r.limit,
                project_id: r.project_id,
                paths: r
                    .paths
                    .take()
                    .ok_or_else(|| D::Error::missing_field("paths"))?,
                transitive: r.transitive.take().unwrap_or(false),
                edges: r.edges.take().unwrap_or_default(),
                classes: r.classes.take().unwrap_or_default(),
            },
            other => {
                return Err(D::Error::unknown_variant(
                    other,
                    &[
                        "inventory",
                        "maps",
                        "exact_classes",
                        "class_prefixes",
                        "class_name_suffixes",
                        "serialized_names",
                        "union",
                        "dependencies",
                        "dependents",
                    ],
                ));
            }
        };
        let extra = if r.values.is_some() {
            Some("values")
        } else if r.fields.is_some() {
            Some("fields")
        } else if r.filters.is_some() {
            Some("filters")
        } else if r.paths.is_some() {
            Some("paths")
        } else if r.transitive.is_some() {
            Some("transitive")
        } else if r.edges.is_some() {
            Some("edges")
        } else if r.classes.is_some() {
            Some("classes")
        } else {
            None
        };
        if let Some(field) = extra {
            return Err(D::Error::unknown_field(field, &[]));
        }
        Ok(query)
    }
}

/// Which dependencies a dependency walk follows, by Unreal's `EDependencyProperty`. A set field
/// requires that value; an absent one accepts either.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectIndexEdges {
    pub hard: Option<bool>,
    pub game: Option<bool>,
    pub build: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ScanDepth {
    Header,
    Full,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub contract: Contract,
    pub limits: ResourceLimits,
    pub operation: Operation,
    #[serde(rename = "requestId")]
    pub request_id: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OperationKind {
    #[serde(rename = "game_text_index")]
    GameTextIndex,
    #[serde(rename = "project_index_count")]
    ProjectIndexCount,
    Inspect,
    Blueprint,
    #[serde(rename = "level_sequence")]
    LevelSequence,
    #[serde(rename = "compare_blueprints")]
    CompareBlueprints,
    Authoring,
    #[serde(rename = "package_header")]
    PackageHeader,
    Scan,
    #[serde(rename = "extract_text")]
    ExtractText,
    #[serde(rename = "extract_text_packages")]
    ExtractTextPackages,
    #[serde(rename = "extract_texture")]
    ExtractTexture,
    #[serde(rename = "extract_assets")]
    ExtractAssets,
    #[serde(rename = "saved_world")]
    SavedWorld,
    #[serde(rename = "project_index_status")]
    ProjectIndexStatus,
    #[serde(rename = "project_index_refresh")]
    ProjectIndexRefresh,
    #[serde(rename = "project_index_rebuild")]
    ProjectIndexRebuild,
    #[serde(rename = "project_index_import")]
    ProjectIndexImport,
    #[serde(rename = "project_index_query")]
    ProjectIndexQuery,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProgressPhase {
    Starting,
    Discovering,
    Reading,
    Inspecting,
    Emitting,
    Enumerating,
    Comparing,
    #[serde(rename = "reading_headers")]
    ReadingHeaders,
    Committing,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticSeverity {
    Info,
    Warning,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CompletionOutcome {
    Complete,
    Partial,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EventFields {
    pub contract: Contract,
    #[serde(rename = "requestId")]
    pub request_id: String,
    pub sequence: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Event {
    #[serde(rename = "accepted")]
    Accepted {
        #[serde(flatten)]
        fields: EventFields,
        operation: OperationKind,
    },
    #[serde(rename = "progress")]
    Progress {
        #[serde(flatten)]
        fields: EventFields,
        #[serde(rename = "completedItems")]
        completed_items: u64,
        phase: ProgressPhase,
        #[serde(rename = "totalItems")]
        total_items: Option<u64>,
    },
    #[serde(rename = "diagnostic")]
    Diagnostic {
        #[serde(flatten)]
        fields: EventFields,
        code: String,
        message: String,
        severity: DiagnosticSeverity,
    },
    #[serde(rename = "completed")]
    Completed {
        #[serde(flatten)]
        fields: EventFields,
        outcome: CompletionOutcome,
    },
    #[serde(rename = "failed")]
    Failed {
        #[serde(flatten)]
        fields: EventFields,
        #[serde(rename = "actualGeneration")]
        actual_generation: Option<u64>,
        code: String,
        #[serde(rename = "expectedGeneration")]
        expected_generation: Option<u64>,
        message: String,
        #[serde(rename = "retrySafe")]
        retry_safe: bool,
    },
    #[serde(rename = "rejected")]
    Rejected {
        #[serde(flatten)]
        fields: EventFields,
        problems: Vec<String>,
    },
    #[serde(rename = "result")]
    Result {
        #[serde(flatten)]
        fields: EventFields,
        result: Box<ResultFrame>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolError(String);

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ProtocolError {}

pub fn decode_request(input: &[u8]) -> Result<Request, ProtocolError> {
    let request = serde_json::from_slice::<Request>(input)
        .map_err(|error| ProtocolError(format!("invalid request: {error}")))?;
    validate_contract(&request.contract)?;
    validate_request(&request)?;
    Ok(request)
}

/// Decodes exactly one bounded request frame.
pub fn decode_request_frame(input: &[u8], maximum_bytes: usize) -> Result<Request, ProtocolError> {
    if input.len() > maximum_bytes {
        return Err(ProtocolError(format!(
            "request frame exceeds configured limit of {maximum_bytes} bytes"
        )));
    }
    decode_request(input)
}

pub fn decode_event(input: &[u8]) -> Result<Event, ProtocolError> {
    let event = serde_json::from_slice::<Event>(input)
        .map_err(|error| ProtocolError(format!("invalid event: {error}")))?;
    validate_event(&event)?;
    Ok(event)
}

/// Decodes one newline-delimited event frame with a per-frame bound.
pub fn decode_event_frame(input: &[u8], maximum_bytes: usize) -> Result<Event, ProtocolError> {
    if input.is_empty() {
        return Err(ProtocolError("event frame must not be empty".to_owned()));
    }
    if input.len() > maximum_bytes {
        return Err(ProtocolError(format!(
            "event frame exceeds configured limit of {maximum_bytes} bytes"
        )));
    }
    decode_event(input)
}

/// Decodes and validates a complete NDJSON event stream.
pub fn decode_event_stream(
    input: &[u8],
    maximum_frame_bytes: usize,
) -> Result<Vec<Event>, ProtocolError> {
    let lines = input.split(|byte| *byte == b'\n').collect::<Vec<_>>();
    let mut events = Vec::with_capacity(lines.len());
    for (index, line) in lines.iter().enumerate() {
        if index + 1 == lines.len() && line.is_empty() {
            continue;
        }
        if line.is_empty() {
            return Err(ProtocolError(format!(
                "event stream contains an empty frame at line {}",
                index + 1
            )));
        }
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        events.push(decode_event_frame(line, maximum_frame_bytes)?);
    }
    validate_event_sequence(&events)?;
    Ok(events)
}

#[derive(Debug, Default)]
pub struct EventSequenceValidator {
    contract: Option<Contract>,
    request_id: Option<String>,
    previous_sequence: Option<u64>,
    terminal_seen: bool,
}

impl EventSequenceValidator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, event: &Event) -> Result<(), ProtocolError> {
        validate_event(event)?;
        if self.terminal_seen {
            return Err(ProtocolError(
                "event stream contains a frame after its terminal event".to_owned(),
            ));
        }
        let fields = event_fields(event);
        if self.previous_sequence.is_none() {
            if !matches!(event, Event::Accepted { .. }) {
                return Err(ProtocolError(
                    "event stream must begin with an accepted event".to_owned(),
                ));
            }
            if fields.sequence != 0 {
                return Err(ProtocolError(
                    "event stream sequence must begin at zero".to_owned(),
                ));
            }
            self.contract = Some(fields.contract.clone());
            self.request_id = Some(fields.request_id.clone());
        } else {
            if matches!(event, Event::Accepted { .. }) {
                return Err(ProtocolError(
                    "event stream contains more than one accepted event".to_owned(),
                ));
            }
            if self.contract.as_ref() != Some(&fields.contract) {
                return Err(ProtocolError(
                    "event stream changes contract between frames".to_owned(),
                ));
            }
            if self.request_id.as_deref() != Some(fields.request_id.as_str()) {
                return Err(ProtocolError(
                    "event stream changes requestId between frames".to_owned(),
                ));
            }
            if self
                .previous_sequence
                .is_some_and(|previous| previous.checked_add(1) != Some(fields.sequence))
            {
                return Err(ProtocolError(
                    "event stream sequence must be contiguous".to_owned(),
                ));
            }
        }
        self.previous_sequence = Some(fields.sequence);
        self.terminal_seen = is_terminal_event(event);
        Ok(())
    }

    pub fn finish(&self) -> Result<(), ProtocolError> {
        if self.previous_sequence.is_none() {
            return Err(ProtocolError("event stream must not be empty".to_owned()));
        }
        if !self.terminal_seen {
            return Err(ProtocolError(
                "event stream must end with a terminal event".to_owned(),
            ));
        }
        Ok(())
    }
}

pub fn validate_event_sequence(events: &[Event]) -> Result<(), ProtocolError> {
    let mut validator = EventSequenceValidator::new();
    for event in events {
        validator.push(event)?;
    }
    validator.finish()
}

fn event_fields(event: &Event) -> &EventFields {
    match event {
        Event::Accepted { fields, .. }
        | Event::Progress { fields, .. }
        | Event::Diagnostic { fields, .. }
        | Event::Completed { fields, .. }
        | Event::Failed { fields, .. }
        | Event::Rejected { fields, .. }
        | Event::Result { fields, .. } => fields,
    }
}

fn is_terminal_event(event: &Event) -> bool {
    matches!(
        event,
        Event::Completed { .. } | Event::Failed { .. } | Event::Rejected { .. }
    )
}

fn validate_contract(contract: &Contract) -> Result<(), ProtocolError> {
    if contract.name != "uasset-io" {
        return Err(ProtocolError(format!(
            "unsupported contract name {:?}",
            contract.name
        )));
    }
    if contract.version.major != 1 {
        return Err(ProtocolError(format!(
            "unsupported contract major {}",
            contract.version.major
        )));
    }
    Ok(())
}

fn validate_non_empty(value: &str, field: &str) -> Result<(), ProtocolError> {
    if value.trim().is_empty() {
        return Err(ProtocolError(format!("{field} must not be empty")));
    }
    Ok(())
}

fn validate_optional_paths(paths: &Option<Vec<String>>) -> Result<(), ProtocolError> {
    if let Some(paths) = paths {
        for path in paths {
            validate_non_empty(path, "path")?;
        }
    }
    Ok(())
}

fn validate_request(request: &Request) -> Result<(), ProtocolError> {
    validate_non_empty(&request.request_id, "requestId")?;
    if request.limits.concurrency == Some(0)
        || request.limits.maximum_in_flight_package_bytes == Some(0)
        || request.limits.maximum_output_bytes == Some(0)
        || request.limits.timeout_ms == Some(0)
    {
        return Err(ProtocolError(
            "positive resource limits must be greater than zero".to_owned(),
        ));
    }
    match &request.operation {
        Operation::GameTextIndex { request: build } => {
            if matches!(
                build,
                game_text_index::builder::BuildRequest::PublishPackages { .. }
            ) && request.contract.version.minor < 16
            {
                return Err(ProtocolError(
                    "publish_packages requires uasset-io v1.16".into(),
                ));
            }
            if matches!(
                build,
                game_text_index::builder::BuildRequest::ComparePackages { .. }
            ) && request.contract.version.minor < 22
            {
                return Err(ProtocolError(
                    "compare_packages requires uasset-io v1.22".into(),
                ));
            }
            if let game_text_index::builder::BuildRequest::PublishPackages { inputs, .. } = build
                && inputs
                    .iter()
                    .any(|input| input.previous_key.is_none() || input.rows_file.is_some())
                && request.contract.version.minor < 22
            {
                return Err(ProtocolError(
                    "publish_packages without previousKey or with rowsFile requires uasset-io v1.22"
                        .into(),
                ));
            }
            if request.contract.version.minor < 13 {
                return Err(ProtocolError(
                    "game_text_index requires uasset-io v1.13".into(),
                ));
            }
            build
                .validate()
                .map_err(|error| ProtocolError(error.to_string()))
        }
        Operation::Inspect { asset_path }
        | Operation::Blueprint { asset_path }
        | Operation::LevelSequence { asset_path }
        | Operation::Authoring { asset_path } => validate_non_empty(asset_path, "assetPath"),
        Operation::PackageHeader {
            asset_path,
            file_bytes,
            package_path,
        } => {
            if request.contract.version.minor < 24 {
                return Err(ProtocolError(
                    "package_header requires uasset-io v1.24".into(),
                ));
            }
            validate_non_empty(asset_path, "assetPath")?;
            if *file_bytes == 0 {
                return Err(ProtocolError(
                    "package_header fileBytes must be greater than zero".into(),
                ));
            }
            if let Some(path) = package_path {
                validate_non_empty(path, "packagePath")?;
            }
            Ok(())
        }
        Operation::CompareBlueprints {
            before,
            after,
            limit,
            ..
        } => {
            if request.contract.version.minor < 21 {
                return Err(ProtocolError(
                    "compare_blueprints requires uasset-io v1.21".into(),
                ));
            }
            if before.is_none() && after.is_none() {
                return Err(ProtocolError(
                    "compare_blueprints needs a before or an after asset".into(),
                ));
            }
            for path in [before, after].into_iter().flatten() {
                validate_non_empty(path, "before and after")?;
            }
            if *limit == 0 || *limit > MAX_BLUEPRINT_COMPARISON_PAGE {
                return Err(ProtocolError(format!(
                    "compare_blueprints limit must be 1 to {MAX_BLUEPRINT_COMPARISON_PAGE}"
                )));
            }
            Ok(())
        }
        Operation::Scan {
            cache_path,
            selection,
            filters,
            ..
        } => {
            validate_non_empty(&selection.project_root, "projectRoot")?;
            validate_optional_paths(&selection.paths)?;
            if let Some(path) = cache_path {
                validate_non_empty(path, "cachePath")?;
            }
            for values in [
                &filters.class_name_suffixes,
                &filters.class_prefixes,
                &filters.classes,
                &filters.names,
            ] {
                validate_optional_paths(values)?;
            }
            Ok(())
        }
        Operation::ExtractAssets {
            selection,
            classes,
            properties,
        } => {
            if request.contract.version.minor < 28 {
                return Err(ProtocolError(
                    "extract_assets requires uasset-io v1.28".into(),
                ));
            }
            validate_non_empty(&selection.project_root, "projectRoot")?;
            validate_optional_paths(&selection.paths)?;
            if classes.is_empty() || classes.len() > MAX_EXTRACT_ASSET_CLASSES {
                return Err(ProtocolError(format!(
                    "extract_assets classes must name 1 to {MAX_EXTRACT_ASSET_CLASSES} classes"
                )));
            }
            for class in classes {
                validate_non_empty(class, "classes")?;
            }
            if let Some(properties) = properties {
                if properties.is_empty() || properties.len() > MAX_EXTRACT_ASSET_PROPERTIES {
                    return Err(ProtocolError(format!(
                        "extract_assets properties must name 1 to {MAX_EXTRACT_ASSET_PROPERTIES} properties"
                    )));
                }
                for property in properties {
                    validate_non_empty(property, "properties")?;
                }
            }
            Ok(())
        }
        Operation::ExtractText { selection }
        | Operation::ExtractTexture { selection }
        | Operation::ExtractTextPackages { selection, .. } => {
            if matches!(request.operation, Operation::ExtractTextPackages { .. })
                && request.contract.version.minor < 8
            {
                return Err(ProtocolError(
                    "extract_text_packages requires uasset-io v1.8".to_owned(),
                ));
            }
            if let Operation::ExtractTextPackages {
                staging: Some(staging),
                ..
            } = &request.operation
            {
                if request.contract.version.minor < 19 {
                    return Err(ProtocolError(
                        "package-text staging requires uasset-io v1.19".to_owned(),
                    ));
                }
                validate_non_empty(&staging.directory, "staging.directory")?;
                if let Some(snapshots) = &staging.snapshots {
                    if request.contract.version.minor < 20 {
                        return Err(ProtocolError(
                            "package-text snapshots require uasset-io v1.20".into(),
                        ));
                    }
                    // A plan file names its shards by group; the reader reads their entries.
                    let (count, groups) = if snapshots.plan_file.is_some() {
                        if !snapshots.shards.is_empty()
                            || !staging.groups.is_empty()
                            || selection
                                .paths
                                .as_ref()
                                .is_none_or(|paths| !paths.is_empty())
                        {
                            return Err(ProtocolError(
                                "a package-text plan file stages its own packages".into(),
                            ));
                        }
                        (snapshots.groups.len(), snapshots.groups.clone())
                    } else {
                        (
                            snapshots.shards.len(),
                            snapshots.shards.iter().map(|shard| shard.group).collect(),
                        )
                    };
                    if count == 0
                        || count > MAX_PACKAGE_TEXT_STAGING_GROUPS as usize
                        || groups
                            .iter()
                            .any(|group| *group >= MAX_PACKAGE_TEXT_STAGING_GROUPS)
                    {
                        return Err(ProtocolError("invalid package-text snapshot shards".into()));
                    }
                    for shard in &snapshots.shards {
                        for entry in &shard.expected {
                            validate_non_empty(&entry.path, "package-text inventory path")?;
                        }
                    }
                }
                if selection
                    .paths
                    .as_ref()
                    .is_none_or(|paths| paths.len() != staging.groups.len())
                    || staging
                        .groups
                        .iter()
                        .any(|group| *group >= MAX_PACKAGE_TEXT_STAGING_GROUPS)
                {
                    return Err(ProtocolError(
                        "package-text staging needs one group below 4096 for each requested path"
                            .to_owned(),
                    ));
                }
            }
            validate_non_empty(&selection.project_root, "projectRoot")?;
            validate_optional_paths(&selection.paths)
        }
        Operation::SavedWorld {
            map_path,
            project_root,
        } => {
            validate_non_empty(map_path, "mapPath")?;
            validate_non_empty(project_root, "projectRoot")
        }
        Operation::ProjectIndexStatus {
            cache_root,
            project_root,
            plugins,
        } => {
            if *plugins && request.contract.version.minor < 23 {
                return Err(ProtocolError(
                    "a plugin-inclusive Project Index requires uasset-io v1.23".into(),
                ));
            }
            validate_non_empty(cache_root, "cacheRoot")?;
            validate_non_empty(project_root, "projectRoot")
        }
        Operation::ProjectIndexRefresh {
            cache_root,
            project_root,
            plugins,
            changes,
            maximum_changes,
            ..
        }
        | Operation::ProjectIndexRebuild {
            cache_root,
            project_root,
            plugins,
            changes,
            maximum_changes,
        } => {
            if (*plugins || *changes) && request.contract.version.minor < 23 {
                return Err(ProtocolError(
                    "plugin-inclusive indexes and change reports require uasset-io v1.23".into(),
                ));
            }
            if let Operation::ProjectIndexRefresh {
                changed_paths: Some(paths),
                ..
            } = &request.operation
            {
                if request.contract.version.minor < 26 {
                    return Err(ProtocolError(
                        "changedPaths requires uasset-io v1.26".into(),
                    ));
                }
                if paths.len() > MAX_CHANGED_PATHS {
                    return Err(ProtocolError(format!(
                        "changedPaths lists at most {MAX_CHANGED_PATHS} paths"
                    )));
                }
                for path in paths {
                    validate_non_empty(path, "changedPaths")?;
                }
            }
            if let Some(maximum) = maximum_changes {
                if request.contract.version.minor < 25 {
                    return Err(ProtocolError(
                        "maximumChanges requires uasset-io v1.25".into(),
                    ));
                }
                if *maximum == 0
                    || *maximum as usize
                        > crate::direct_executor::PROJECT_INDEX_MAX_REPORTED_CHANGES_LIMIT
                {
                    return Err(ProtocolError(
                        "maximumChanges must be between 1 and 1048576".into(),
                    ));
                }
            }
            validate_non_empty(cache_root, "cacheRoot")?;
            validate_non_empty(project_root, "projectRoot")
        }
        Operation::ProjectIndexImport {
            cache_root,
            project_root,
            maximum_changes,
            snapshot_path,
            changed_paths_file,
            ..
        } => {
            if request.contract.version.minor < 29 {
                return Err(ProtocolError(
                    "project_index_import requires uasset-io v1.29".into(),
                ));
            }
            if let Some(maximum) = maximum_changes
                && (*maximum == 0
                    || *maximum as usize
                        > crate::direct_executor::PROJECT_INDEX_MAX_REPORTED_CHANGES_LIMIT)
            {
                return Err(ProtocolError(
                    "maximumChanges must be between 1 and 1048576".into(),
                ));
            }
            validate_non_empty(cache_root, "cacheRoot")?;
            validate_non_empty(project_root, "projectRoot")?;
            validate_non_empty(snapshot_path, "snapshotPath")?;
            validate_non_empty(changed_paths_file, "changedPathsFile")
        }
        Operation::ProjectIndexQuery {
            cache_root, query, ..
        } => {
            if matches!(
                query,
                ProjectIndexQuery::Dependencies { .. } | ProjectIndexQuery::Dependents { .. }
            ) && request.contract.version.minor < 23
            {
                return Err(ProtocolError(
                    "dependency queries require uasset-io v1.23".into(),
                ));
            }
            if query.needs_minor_27() && request.contract.version.minor < 27 {
                return Err(ProtocolError(
                    "union queries and header fields require uasset-io v1.27".into(),
                ));
            }
            validate_non_empty(cache_root, "cacheRoot")?;
            validate_project_index_query(query)
        }
        Operation::ProjectIndexCount {
            cache_root,
            request,
        } => {
            validate_non_empty(cache_root, "cacheRoot")?;
            validate_non_empty(&request.project_id, "projectId")?;
            if request.expected_generation == 0
                || request.filters.is_empty()
                || request.filters.len() > 16
            {
                return Err(ProtocolError(
                    "counts require a positive generation and between 1 and 16 filters".into(),
                ));
            }
            for filter in &request.filters {
                let values = match filter {
                    ProjectIndexFilter::Maps => continue,
                    ProjectIndexFilter::ExactClasses { values }
                    | ProjectIndexFilter::ClassPrefixes { values }
                    | ProjectIndexFilter::ClassNameSuffixes { values }
                    | ProjectIndexFilter::SerializedNames { values } => values,
                };
                if values.is_empty() || values.len() > 64 {
                    return Err(ProtocolError(
                        "count filter values require between 1 and 64 entries".into(),
                    ));
                }
                for value in values {
                    validate_non_empty(value, "filter value")?;
                }
            }
            Ok(())
        }
    }
}

const PROJECT_INDEX_MAX_PAGE_SIZE: u32 = 1024;
const PROJECT_INDEX_MAX_DEPENDENCY_PATHS: usize = 1024;

fn validate_query_values(values: &[String]) -> Result<(), ProtocolError> {
    if values.is_empty() || values.len() > 64 {
        return Err(ProtocolError(
            "Project Index query values must contain between 1 and 64 entries".to_owned(),
        ));
    }
    for value in values {
        validate_non_empty(value, "query value")?;
    }
    Ok(())
}

fn validate_header_fields(fields: &[ProjectIndexHeaderField]) -> Result<(), ProtocolError> {
    for (index, field) in fields.iter().enumerate() {
        if fields[..index].contains(field) {
            return Err(ProtocolError(
                "Project Index header fields must not repeat".to_owned(),
            ));
        }
    }
    if fields.contains(&ProjectIndexHeaderField::SerializedNames)
        && fields.contains(&ProjectIndexHeaderField::MatchedSerializedNames)
    {
        return Err(ProtocolError(
            "Project Index header fields take serializedNames or matchedSerializedNames, not both"
                .to_owned(),
        ));
    }
    Ok(())
}

fn validate_project_index_query(query: &ProjectIndexQuery) -> Result<(), ProtocolError> {
    if let Some(fields) = query.fields() {
        validate_header_fields(fields)?;
    }
    if let ProjectIndexQuery::Union { filters, .. } = query {
        if filters.is_empty() || filters.len() > PROJECT_INDEX_MAX_UNION_FILTERS {
            return Err(ProtocolError(format!(
                "union queries take between 1 and {PROJECT_INDEX_MAX_UNION_FILTERS} filters"
            )));
        }
        for filter in filters {
            validate_query_values(filter.values())?;
        }
    }
    if let ProjectIndexQuery::Dependencies { paths, .. }
    | ProjectIndexQuery::Dependents { paths, .. } = query
    {
        if paths.is_empty() || paths.len() > PROJECT_INDEX_MAX_DEPENDENCY_PATHS {
            return Err(ProtocolError(format!(
                "dependency queries start from 1 to {PROJECT_INDEX_MAX_DEPENDENCY_PATHS} paths"
            )));
        }
        for path in paths {
            validate_non_empty(path, "path")?;
        }
    }
    let (project_id, expected_generation, limit, cursor, values) = match query {
        ProjectIndexQuery::Maps {
            cursor,
            expected_generation,
            limit,
            project_id,
        }
        | ProjectIndexQuery::Inventory {
            cursor,
            expected_generation,
            limit,
            project_id,
        } => (project_id, *expected_generation, *limit, cursor, None),
        ProjectIndexQuery::ExactClasses {
            cursor,
            expected_generation,
            limit,
            project_id,
            values,
            ..
        }
        | ProjectIndexQuery::ClassPrefixes {
            cursor,
            expected_generation,
            limit,
            project_id,
            values,
            ..
        }
        | ProjectIndexQuery::ClassNameSuffixes {
            cursor,
            expected_generation,
            limit,
            project_id,
            values,
            ..
        }
        | ProjectIndexQuery::SerializedNames {
            cursor,
            expected_generation,
            limit,
            project_id,
            values,
            ..
        } => (
            project_id,
            *expected_generation,
            *limit,
            cursor,
            Some(values.as_slice()),
        ),
        ProjectIndexQuery::Dependencies {
            cursor,
            expected_generation,
            limit,
            project_id,
            ..
        }
        | ProjectIndexQuery::Union {
            cursor,
            expected_generation,
            limit,
            project_id,
            ..
        } => (project_id, *expected_generation, *limit, cursor, None),
        ProjectIndexQuery::Dependents {
            cursor,
            expected_generation,
            limit,
            project_id,
            classes,
            ..
        } => (
            project_id,
            *expected_generation,
            *limit,
            cursor,
            (!classes.is_empty()).then_some(classes.as_slice()),
        ),
    };
    validate_non_empty(project_id, "projectId")?;
    if expected_generation == 0 {
        return Err(ProtocolError(
            "expectedGeneration must be greater than zero".to_owned(),
        ));
    }
    if limit == 0 || limit > PROJECT_INDEX_MAX_PAGE_SIZE {
        return Err(ProtocolError(format!(
            "Project Index query limit must be between 1 and {PROJECT_INDEX_MAX_PAGE_SIZE}"
        )));
    }
    if let Some(cursor) = cursor {
        validate_non_empty(cursor, "cursor")?;
    }
    if let Some(values) = values {
        validate_query_values(values)?;
    }
    Ok(())
}

fn validate_event(event: &Event) -> Result<(), ProtocolError> {
    let fields = match event {
        Event::Accepted { fields, .. }
        | Event::Progress { fields, .. }
        | Event::Diagnostic { fields, .. }
        | Event::Completed { fields, .. }
        | Event::Failed { fields, .. }
        | Event::Rejected { fields, .. }
        | Event::Result { fields, .. } => fields,
    };
    validate_contract(&fields.contract)?;
    validate_non_empty(&fields.request_id, "requestId")?;
    match event {
        Event::Diagnostic { code, message, .. } | Event::Failed { code, message, .. } => {
            validate_non_empty(code, "code")?;
            validate_non_empty(message, "message")
        }
        Event::Rejected { problems, .. } if problems.is_empty() => Err(ProtocolError(
            "rejected must contain at least one problem".to_owned(),
        )),
        Event::Rejected { problems, .. } => {
            for problem in problems {
                validate_non_empty(problem, "problem")?;
            }
            Ok(())
        }
        Event::Result { result, .. } => validate_result_frame(result),
        _ => Ok(()),
    }
}

fn validate_result_frame(result: &ResultFrame) -> Result<(), ProtocolError> {
    match result {
        ResultFrame::GameTextIndex { outcome } => {
            if outcome
                .stage_seconds
                .values()
                .any(|v| !v.is_finite() || *v < 0.0)
                || outcome
                    .capabilities
                    .iter()
                    .any(|v| v != "game_text_index_v1")
            {
                return Err(ProtocolError("invalid native index outcome".into()));
            }
            Ok(())
        }
        ResultFrame::ExtractTextPackages {
            event: crate::protocol_result::SavedAssetPackageTextEvent::Package { record },
        } => {
            if record.schema_version != 1
                || record.gap_samples.len() > 3
                || record.gather_coverage.as_ref().is_some_and(|gather| {
                    gather.missing_samples.len()
                        > uasset_inspection::text_wire::MAX_MISSING_GATHERABLE_TEXT_SAMPLES
                })
            {
                return Err(ProtocolError(
                    "invalid package-text version or sample bound".into(),
                ));
            }
            Ok(())
        }
        ResultFrame::Blueprint { blueprint } => {
            if blueprint.schema_version != 2 {
                return Err(ProtocolError(
                    "expected Blueprint schema version 2".to_owned(),
                ));
            }
            Ok(())
        }
        ResultFrame::LevelSequence { sequence } => {
            if sequence.schema_version != 6 {
                return Err(ProtocolError(
                    "expected Level Sequence schema version 6".to_owned(),
                ));
            }
            if sequence
                .tick_resolution
                .iter()
                .chain(sequence.display_rate.iter())
                .any(|rate| rate.denominator < 1)
            {
                return Err(ProtocolError(
                    "sequence frame rate denominator must be positive".to_owned(),
                ));
            }
            Ok(())
        }
        ResultFrame::ProjectIndexCount { result } => {
            validate_non_empty(&result.project_id, "projectId")?;
            if result.generation == 0 {
                return Err(ProtocolError("count generation must be positive".into()));
            }
            Ok(())
        }
        ResultFrame::ProjectIndexDictionaryPage { page } => {
            use crate::protocol_result::ProjectIndexDictionaryItem;
            if page.items.len() > PROJECT_INDEX_MAX_PAGE_SIZE as usize
                || page.strings.len() > PROJECT_INDEX_MAX_PAGE_SIZE as usize * 128
                || page.generation == 0
            {
                return Err(ProtocolError(
                    "invalid Project Index dictionary page bounds".to_owned(),
                ));
            }
            validate_non_empty(&page.project_id, "projectId")?;
            if let Some(cursor) = &page.next_cursor {
                validate_non_empty(cursor, "nextCursor")?;
            }
            for value in &page.strings {
                validate_non_empty(value, "dictionary string")?;
            }
            for item in &page.items {
                match item {
                    ProjectIndexDictionaryItem::Inventory {
                        package_path,
                        signature,
                        ..
                    } => {
                        validate_non_empty(package_path, "packagePath")?;
                        validate_non_empty(signature, "signature")?;
                    }
                    ProjectIndexDictionaryItem::Map {
                        map_path,
                        package_name,
                    } => {
                        validate_non_empty(map_path, "mapPath")?;
                        validate_non_empty(package_name, "packageName")?;
                    }
                    ProjectIndexDictionaryItem::Header {
                        header_data: _,
                        classes,
                        package_name,
                        package_path,
                        serialized_names,
                    } => {
                        validate_non_empty(package_name, "packageName")?;
                        validate_non_empty(package_path, "packagePath")?;
                        for references in [classes, serialized_names].into_iter().flatten() {
                            if references.len() > 64
                                || references
                                    .iter()
                                    .any(|id| *id as usize >= page.strings.len())
                            {
                                return Err(ProtocolError(
                                    "invalid Project Index dictionary references".to_owned(),
                                ));
                            }
                        }
                    }
                    ProjectIndexDictionaryItem::Package {
                        classes,
                        dependencies,
                        package_name,
                        package_path,
                        ..
                    } => {
                        validate_non_empty(package_name, "packageName")?;
                        validate_non_empty(package_path, "packagePath")?;
                        let in_page = |id: &u32| (*id as usize) < page.strings.len();
                        if classes.len() > 64
                            || !classes.iter().all(in_page)
                            || !dependencies.iter().all(|dependency| {
                                in_page(&dependency.package)
                                    && dependency.package_path.as_ref().is_none_or(in_page)
                            })
                        {
                            return Err(ProtocolError(
                                "invalid Project Index dictionary references".to_owned(),
                            ));
                        }
                    }
                }
            }
            Ok(())
        }
        ResultFrame::ProjectIndexPage { page } => {
            if page.items.len() > PROJECT_INDEX_MAX_PAGE_SIZE as usize {
                return Err(ProtocolError(format!(
                    "Project Index page must contain at most {PROJECT_INDEX_MAX_PAGE_SIZE} items"
                )));
            }
            if page.generation == 0 {
                return Err(ProtocolError(
                    "Project Index page generation must be greater than zero".to_owned(),
                ));
            }
            validate_non_empty(&page.project_id, "projectId")?;
            if let Some(cursor) = &page.next_cursor {
                validate_non_empty(cursor, "nextCursor")?;
            }
            Ok(())
        }
        ResultFrame::ProjectIndexSummary { summary }
        | ResultFrame::ProjectIndexStatus {
            status: ProjectIndexStatusPayload::Ready { summary },
        } => validate_project_index_summary(summary),
        ResultFrame::ProjectIndexStatus {
            status: ProjectIndexStatusPayload::Absent,
        } => Ok(()),
        ResultFrame::PackageHeader { outcome } => match outcome {
            PackageHeaderOutcome::Header { header } if header.schema_version != 8 => Err(
                ProtocolError("expected package header schema version 8".to_owned()),
            ),
            PackageHeaderOutcome::NeedsBytes { required_bytes: 0 } => Err(ProtocolError(
                "a header that needs more bytes must name a positive count".to_owned(),
            )),
            _ => Ok(()),
        },
        _ => Ok(()),
    }
}

fn validate_project_index_summary(
    summary: &crate::protocol_result::ProjectIndexSummary,
) -> Result<(), ProtocolError> {
    validate_non_empty(&summary.project_id, "projectId")?;
    if summary.generation == 0 {
        return Err(ProtocolError(
            "Project Index generation must be greater than zero".to_owned(),
        ));
    }
    if summary.diagnostics.len() > 64 {
        return Err(ProtocolError(
            "Project Index diagnostics must contain at most 64 entries".to_owned(),
        ));
    }
    for diagnostic in &summary.diagnostics {
        validate_non_empty(&diagnostic.code, "diagnostic code")?;
        validate_non_empty(&diagnostic.message, "diagnostic message")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use serde_json::Value;

    use super::{
        EventSequenceValidator, decode_event, decode_event_stream, decode_request,
        decode_request_frame, validate_event_sequence,
    };

    const VALID_REQUEST: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/scan-request.json"
    );
    const VALID_ACCEPTED: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/accepted-event.json"
    );
    const VALID_COMPLETED: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/partial-completed-event.json"
    );
    const VALID_INSPECT_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/inspect-result-event.json"
    );
    const VALID_BLUEPRINT_REQUEST: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/blueprint-request.json"
    );
    const VALID_BLUEPRINT_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/blueprint-result-event.json"
    );
    const VALID_AUTHORING_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/authoring-result-event.json"
    );
    const VALID_SCAN_ASSET_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/scan-asset-result-event.json"
    );
    const VALID_SCAN_INVENTORY_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/scan-inventory-result-event.json"
    );
    const VALID_SCAN_SUMMARY_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/scan-summary-result-event.json"
    );
    const VALID_EXTRACT_TEXT_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-result-event.json"
    );
    const VALID_EXTRACT_TEXT_OCCURRENCE_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-occurrence-result-event.json"
    );
    const VALID_EXTRACT_TEXTURE_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-summary-result-event.json"
    );
    const VALID_EXTRACT_TEXTURE_RECORD_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-texture-record-result-event.json"
    );
    const VALID_SAVED_WORLD_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/saved-world-result-event.json"
    );
    const VALID_SAVED_WORLD_2_0_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/saved-world-2-0-result-event.json"
    );
    const VALID_PROJECT_INDEX_STATUS_REQUEST: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-status-request.json"
    );
    const VALID_PROJECT_INDEX_REFRESH_REQUEST: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-refresh-request.json"
    );
    const VALID_PROJECT_INDEX_REBUILD_REQUEST: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-rebuild-request.json"
    );
    const VALID_PROJECT_INDEX_QUERY_REQUEST: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-query-request.json"
    );
    const VALID_PROJECT_INDEX_ACCEPTED: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-accepted-event.json"
    );
    const VALID_PROJECT_INDEX_PROGRESS: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-progress-event.json"
    );
    const VALID_PROJECT_INDEX_STATUS_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-status-result-event.json"
    );
    const VALID_PROJECT_INDEX_SUMMARY_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-summary-result-event.json"
    );
    const VALID_PROJECT_INDEX_PAGE_RESULT: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-page-result-event.json"
    );
    const VALID_PROJECT_INDEX_STALE: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-stale-generation-failed-event.json"
    );
    const INVALID_MAJOR: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/request-wrong-major.json"
    );
    const INVALID_KIND: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/event-unknown-kind.json"
    );
    const INVALID_PROJECT_INDEX_OVERSIZE: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-query-oversize-limit.json"
    );
    const INVALID_PROJECT_INDEX_UNBOUNDED: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-page-unbounded.json"
    );

    #[test]
    fn accepts_shared_valid_fixtures() {
        decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-packages-text-capability-result-event.json")).unwrap();
        assert!(decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/extract-text-packages-request-old-minor.json")).is_err());
        decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-packages-request.json")).unwrap();
        decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-packages-staged-request.json")).unwrap();
        decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-packages-staged-result-event.json")).unwrap();
        assert!(decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/extract-text-packages-staged-request-old-minor.json")).is_err());
        assert!(decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/extract-text-packages-staged-request-group-limit.json")).is_err());
        decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-packages-result-event.json")).unwrap();
        assert!(decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/extract-text-packages-unbounded-samples.json")).is_err());
        decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-packages-gather-coverage-result-event.json")).unwrap();
        decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-packages-gather-audience-result-event.json")).unwrap();
        decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-packages-blueprint-classes-result-event.json")).unwrap();
        decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-packages-package-name-result-event.json")).unwrap();
        assert!(decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/extract-text-packages-unbounded-missing-samples.json")).is_err());
        decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/level-sequence-request.json")).unwrap();
        decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/level-sequence-result-event.json")).unwrap();
        decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-count-request.json")).unwrap();
        decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-count-result-event.json")).unwrap();
        decode_request(VALID_REQUEST.as_bytes()).expect("valid request");
        decode_request(VALID_BLUEPRINT_REQUEST.as_bytes()).expect("valid Blueprint request");
        decode_event(VALID_ACCEPTED.as_bytes()).expect("valid accepted event");
        decode_event(VALID_COMPLETED.as_bytes()).expect("valid completed event");
        decode_event(VALID_INSPECT_RESULT.as_bytes()).expect("valid inspect result event");
        for fixture in [
            VALID_AUTHORING_RESULT,
            VALID_BLUEPRINT_RESULT,
            VALID_SCAN_ASSET_RESULT,
            VALID_SCAN_INVENTORY_RESULT,
            VALID_SCAN_SUMMARY_RESULT,
            VALID_EXTRACT_TEXT_RESULT,
            VALID_EXTRACT_TEXT_OCCURRENCE_RESULT,
            VALID_EXTRACT_TEXTURE_RESULT,
            VALID_EXTRACT_TEXTURE_RECORD_RESULT,
            VALID_SAVED_WORLD_RESULT,
            VALID_SAVED_WORLD_2_0_RESULT,
            VALID_PROJECT_INDEX_ACCEPTED,
            VALID_PROJECT_INDEX_PROGRESS,
            VALID_PROJECT_INDEX_STATUS_RESULT,
            VALID_PROJECT_INDEX_SUMMARY_RESULT,
            VALID_PROJECT_INDEX_PAGE_RESULT,
            VALID_PROJECT_INDEX_STALE,
        ] {
            decode_event(fixture.as_bytes()).expect("valid typed result event");
        }
        for fixture in [
            VALID_PROJECT_INDEX_STATUS_REQUEST,
            VALID_PROJECT_INDEX_REFRESH_REQUEST,
            VALID_PROJECT_INDEX_REBUILD_REQUEST,
            VALID_PROJECT_INDEX_QUERY_REQUEST,
        ] {
            decode_request(fixture.as_bytes()).expect("valid project index request");
        }
    }

    #[test]
    fn active_package_byte_limit_is_optional_positive_and_additive() {
        let request = decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-text-packages-staged-request.json")).unwrap();
        assert_eq!(
            request.limits.maximum_in_flight_package_bytes,
            Some(268_435_456)
        );
        assert_eq!(
            decode_request(VALID_REQUEST.as_bytes())
                .unwrap()
                .limits
                .maximum_in_flight_package_bytes,
            None
        );
        assert!(decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/extract-text-packages-staged-request-zero-budget.json")).is_err());
    }

    #[test]
    fn rejects_shared_invalid_fixtures() {
        assert!(decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/extract-text-packages-text-capability-type.json")).is_err());
        assert!(decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/extract-text-packages-negative-text-gap-count.json")).is_err());
        assert!(decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/level-sequence-version.json")).is_err());
        assert!(decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/saved-world-unknown-actor-decode.json")).is_err());
        for fixture in [
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/saved-world-unsupported-minor.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/saved-world-unsupported-major.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/saved-world-negative-minor.json").as_slice(),
        ] {
            assert!(decode_event(fixture).is_err(), "saved-world version must be 2.0 or 2.1");
        }
        assert!(decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-count-empty-filters.json")).is_err());
        assert!(decode_request(INVALID_MAJOR.as_bytes()).is_err());
        assert!(decode_event(INVALID_KIND.as_bytes()).is_err());
        assert!(decode_request(INVALID_PROJECT_INDEX_OVERSIZE.as_bytes()).is_err());
        assert!(decode_event(INVALID_PROJECT_INDEX_UNBOUNDED.as_bytes()).is_err());
    }

    #[test]
    fn validates_a_complete_event_sequence() {
        let mut accepted = serde_json::from_str::<Value>(VALID_ACCEPTED).expect("accepted JSON");
        let mut completed = serde_json::from_str::<Value>(VALID_COMPLETED).expect("completed JSON");
        completed["sequence"] = Value::from(1_u64);
        accepted["requestId"] = Value::String("sequence-test".to_owned());
        completed["requestId"] = Value::String("sequence-test".to_owned());
        let stream = format!(
            "{}\n{}\n",
            serde_json::to_string(&accepted).expect("accepted serializes"),
            serde_json::to_string(&completed).expect("completed serializes")
        );
        let events = decode_event_stream(stream.as_bytes(), 4096).expect("valid event stream");
        validate_event_sequence(&events).expect("sequence validates twice");

        let mut validator = EventSequenceValidator::new();
        validator.push(&events[0]).expect("accepted event");
        validator.push(&events[1]).expect("completed event");
        validator.finish().expect("terminal event");
    }

    #[test]
    fn rejects_event_sequences_with_invalid_order_or_frames() {
        let mut accepted = serde_json::from_str::<Value>(VALID_ACCEPTED).expect("accepted JSON");
        let mut completed = serde_json::from_str::<Value>(VALID_COMPLETED).expect("completed JSON");
        accepted["requestId"] = Value::String("sequence-test".to_owned());
        completed["requestId"] = Value::String("sequence-test".to_owned());
        completed["sequence"] = Value::from(0_u64);
        let stream = format!(
            "{}\n{}\n",
            serde_json::to_string(&accepted).expect("accepted serializes"),
            serde_json::to_string(&completed).expect("completed serializes")
        );
        assert!(decode_event_stream(stream.as_bytes(), 4096).is_err());

        completed["sequence"] = Value::from(2_u64);
        let skipped_sequence = format!(
            "{}\n{}\n",
            serde_json::to_string(&accepted).expect("accepted serializes"),
            serde_json::to_string(&completed).expect("completed serializes")
        );
        assert!(decode_event_stream(skipped_sequence.as_bytes(), 4096).is_err());

        let only_accepted = format!(
            "{}\n",
            serde_json::to_string(&accepted).expect("accepted serializes")
        );
        assert!(decode_event_stream(only_accepted.as_bytes(), 4096).is_err());
        assert!(decode_event_stream(b"\n", 4096).is_err());
    }

    #[test]
    fn deterministic_mutations_never_panic_and_never_bypass_sequence_validation() {
        let mut accepted = serde_json::from_str::<Value>(VALID_ACCEPTED).expect("accepted JSON");
        let mut completed = serde_json::from_str::<Value>(VALID_COMPLETED).expect("completed JSON");
        accepted["requestId"] = Value::String("mutation-test".to_owned());
        completed["requestId"] = Value::String("mutation-test".to_owned());
        completed["sequence"] = Value::from(1_u64);
        let source = format!(
            "{}\n{}\n",
            serde_json::to_string(&accepted).expect("accepted serializes"),
            serde_json::to_string(&completed).expect("completed serializes")
        )
        .into_bytes();

        for seed in 0_u64..512 {
            let mut candidate = source.clone();
            let mut state = seed.wrapping_add(0x9e37_79b9);
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let index = (state as usize) % candidate.len();
            match seed % 4 {
                0 => candidate[index] ^= (state as u8).max(1),
                1 => candidate.truncate(index),
                2 => candidate.insert(index, b' '),
                _ => candidate.push(b'}'),
            }
            let result = catch_unwind(AssertUnwindSafe(|| {
                decode_event_stream(&candidate, source.len() + 8)
            }));
            let Ok(decoded) = result else {
                panic!("mutation {seed} panicked");
            };
            if let Ok(events) = decoded {
                validate_event_sequence(&events).expect("successful decode has valid sequence");
            }
        }

        let request = VALID_REQUEST.as_bytes();
        assert!(decode_request_frame(request, request.len()).is_ok());
        assert!(decode_request_frame(request, request.len() - 1).is_err());
    }
}

#[cfg(test)]
mod game_text_contract_tests {
    #[test]
    fn capabilities_require_the_additive_minor_and_validate_results() {
        assert!(super::decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/game-text-index-capabilities-request.json")).is_ok());
        assert!(super::decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/game-text-index-request-old-minor.json")).is_err());
        assert!(super::decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/game-text-index-result-event.json")).is_ok());
        assert!(super::decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/game-text-disk-changes-request.json")).is_ok());
    }

    #[test]
    fn dependency_queries_plugin_scopes_and_change_reports_need_minor_23() {
        use super::{
            Operation, ProjectIndexEdges, ProjectIndexQuery, decode_event, decode_request,
        };
        let request = decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-dependencies-request.json")).unwrap();
        let Operation::ProjectIndexQuery {
            query:
                ProjectIndexQuery::Dependencies {
                    paths,
                    transitive,
                    edges,
                    ..
                },
            ..
        } = request.operation
        else {
            panic!("dependencies query");
        };
        assert_eq!(paths, ["Content/VFX/NS_Impact.uasset"]);
        assert!(transitive);
        assert_eq!(
            edges,
            ProjectIndexEdges {
                game: Some(true),
                ..ProjectIndexEdges::default()
            }
        );
        let request = decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-dependents-request.json")).unwrap();
        assert!(matches!(
            request.operation,
            Operation::ProjectIndexQuery {
                query: ProjectIndexQuery::Dependents { .. },
                ..
            }
        ));
        let request = decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-plugins-refresh-request.json")).unwrap();
        assert!(matches!(
            request.operation,
            Operation::ProjectIndexRefresh {
                plugins: true,
                changes: true,
                ..
            }
        ));
        // Requests without the new fields keep decoding at every minor.
        let request = decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-refresh-request.json")).unwrap();
        assert!(matches!(
            request.operation,
            Operation::ProjectIndexRefresh {
                plugins: false,
                changes: false,
                ..
            }
        ));
        for invalid in [
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-dependencies-request-old-minor.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-dependencies-request-no-paths.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-plugins-refresh-request-old-minor.json").as_slice(),
        ] {
            assert!(decode_request(invalid).is_err());
        }
        for event in [
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-changes-summary-result-event.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-package-page-result-event.json").as_slice(),
        ] {
            decode_event(event).unwrap();
        }
    }

    #[test]
    fn a_change_limit_needs_minor_25_and_stays_within_its_bound() {
        use super::{Operation, decode_event, decode_request};
        let request = decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-change-limit-refresh-request.json")).unwrap();
        assert!(matches!(
            request.operation,
            Operation::ProjectIndexRefresh {
                changes: true,
                maximum_changes: Some(1_048_576),
                ..
            }
        ));
        for invalid in [
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-change-limit-request-old-minor.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-change-limit-request-over-bound.json").as_slice(),
        ] {
            assert!(decode_request(invalid).is_err());
        }
        let zero = String::from_utf8_lossy(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-change-limit-refresh-request.json"))
            .replace("1048576", "0");
        assert!(decode_request(zero.as_bytes()).is_err());
        decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-incomplete-changes-summary-result-event.json")).unwrap();
    }

    #[test]
    fn changed_paths_need_minor_26_a_refresh_and_a_bound() {
        use super::{MAX_CHANGED_PATHS, Operation, decode_event, decode_request};
        const VALID: &[u8] = include_bytes!(
            "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-changed-paths-refresh-request.json"
        );
        let request = decode_request(VALID).unwrap();
        assert!(matches!(
            request.operation,
            Operation::ProjectIndexRefresh {
                changed_paths: Some(ref paths),
                ..
            } if paths.len() == 3
        ));
        for invalid in [
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-changed-paths-request-old-minor.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-changed-paths-rebuild-request.json").as_slice(),
        ] {
            assert!(decode_request(invalid).is_err());
        }
        let text = String::from_utf8_lossy(VALID);
        let empty = text.replace("\"Content/Maps/L_World.umap\"", "\"  \"");
        assert!(decode_request(empty.as_bytes()).is_err());
        let mut value: serde_json::Value = serde_json::from_slice(VALID).unwrap();
        value["operation"]["changedPaths"] =
            serde_json::json!(vec!["Content/A.uasset"; MAX_CHANGED_PATHS + 1]);
        assert!(decode_request(&serde_json::to_vec(&value).unwrap()).is_err());
        decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-inventory-digest-summary-result-event.json")).unwrap();
    }

    #[test]
    fn imports_need_minor_29_a_changed_path_file_and_no_changed_paths() {
        use super::{Operation, decode_request};
        const VALID: &[u8] = include_bytes!(
            "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-import-request.json"
        );
        let request = decode_request(VALID).unwrap();
        assert_eq!(
            request.operation,
            Operation::ProjectIndexImport {
                cache_root: "C:/Caches/project-index".into(),
                project_root: "C:/project".into(),
                plugins: false,
                changes: true,
                maximum_changes: None,
                snapshot_path: "C:/Shared/project-index.ueshz".into(),
                changed_paths_file: "C:/Temp/project-index-import/changed.txt".into(),
                only_read_only: true,
                force: true,
            }
        );
        for invalid in [
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-import-request-old-minor.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-import-request-changed-paths.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-import-request-no-changed-paths-file.json").as_slice(),
        ] {
            assert!(decode_request(invalid).is_err());
        }
        let mut value: serde_json::Value = serde_json::from_slice(VALID).unwrap();
        value["operation"]["snapshotPath"] = serde_json::json!("  ");
        assert!(decode_request(&serde_json::to_vec(&value).unwrap()).is_err());
        let mut value: serde_json::Value = serde_json::from_slice(VALID).unwrap();
        value["operation"]["maximumChanges"] = serde_json::json!(0);
        assert!(decode_request(&serde_json::to_vec(&value).unwrap()).is_err());
        // Other operations take none of the import's fields.
        let mut value: serde_json::Value = serde_json::from_slice(VALID).unwrap();
        value["operation"]["kind"] = serde_json::json!("project_index_refresh");
        assert!(decode_request(&serde_json::to_vec(&value).unwrap()).is_err());
    }

    #[test]
    fn unions_and_header_fields_need_minor_27_and_valid_fields() {
        use super::{
            Event, Operation, ProjectIndexHeaderField, ProjectIndexHeaderFilter, ProjectIndexQuery,
            decode_event, decode_request,
        };
        use crate::protocol_result::{ProjectIndexDictionaryItem, ResultFrame};
        const UNION: &[u8] = include_bytes!(
            "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-union-query-request.json"
        );
        const PROJECTED: &[u8] = include_bytes!(
            "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-projected-query-request.json"
        );
        let Operation::ProjectIndexQuery { query, .. } = decode_request(UNION).unwrap().operation
        else {
            panic!("union query");
        };
        let ProjectIndexQuery::Union {
            ref filters,
            fields: Some(ref fields),
            ..
        } = query
        else {
            panic!("union query");
        };
        assert_eq!(filters.len(), 4);
        assert!(matches!(
            filters[3],
            ProjectIndexHeaderFilter::SerializedNames { .. }
        ));
        assert_eq!(
            fields.as_slice(),
            [
                ProjectIndexHeaderField::Classes,
                ProjectIndexHeaderField::MatchedSerializedNames
            ]
        );
        let Operation::ProjectIndexQuery { query, .. } =
            decode_request(PROJECTED).unwrap().operation
        else {
            panic!("projected query");
        };
        assert_eq!(
            query.fields(),
            Some([ProjectIndexHeaderField::Classes].as_slice())
        );
        for invalid in [
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-union-query-request-old-minor.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-projected-query-request-old-minor.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-union-query-request-maps-filter.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-union-query-request-no-filters.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/project-index-projected-query-request-repeated-field.json").as_slice(),
        ] {
            assert!(decode_request(invalid).is_err());
        }
        let mut value: serde_json::Value = serde_json::from_slice(UNION).unwrap();
        value["operation"]["query"]["fields"] =
            serde_json::json!(["serializedNames", "matchedSerializedNames"]);
        assert!(decode_request(&serde_json::to_vec(&value).unwrap()).is_err());
        value["operation"]["query"]["fields"] = serde_json::json!([]);
        assert!(decode_request(&serde_json::to_vec(&value).unwrap()).is_ok());
        value["operation"]["query"]["filters"] = serde_json::json!(vec![
            serde_json::json!({"kind": "exact_classes", "values": ["A"]});
            17
        ]);
        assert!(decode_request(&serde_json::to_vec(&value).unwrap()).is_err());
        // A plain query with no fields still decodes at every minor.
        let plain = String::from_utf8_lossy(PROJECTED)
            .replace("\"fields\": [\"classes\"],", "")
            .replace("\"minor\": 27", "\"minor\": 3");
        assert!(decode_request(plain.as_bytes()).is_ok());
        let Event::Result { result, .. } = decode_event(include_bytes!(
            "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-projected-dictionary-page-result-event.json"
        ))
        .unwrap() else {
            panic!("projected page");
        };
        let ResultFrame::ProjectIndexDictionaryPage { page } = *result else {
            panic!("projected page");
        };
        assert!(matches!(
            page.items[2],
            ProjectIndexDictionaryItem::Header {
                classes: None,
                serialized_names: None,
                header_data: None,
                ..
            }
        ));
    }

    #[test]
    fn package_rows_files_and_new_shards_need_minor_22() {
        const ROWS_FILE: &[u8] = include_bytes!(
            "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/game-text-package-delta-rows-file-request.json"
        );
        assert!(super::decode_request(ROWS_FILE).is_ok());
        let old = String::from_utf8_lossy(ROWS_FILE).replace("\"minor\": 22", "\"minor\": 16");
        assert!(super::decode_request(old.as_bytes()).is_err());
        // Inline rows with a previous key keep the 1.16 form.
        assert!(super::decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/game-text-package-delta-request.json")).is_ok());
        // An input names its rows once.
        let both = String::from_utf8_lossy(ROWS_FILE).replace(
            "\"rowsFile\": \"changes-0.rows\"",
            "\"rowsFile\": \"changes-0.rows\", \"rows\": [0]",
        );
        assert!(super::decode_request(both.as_bytes()).is_err());
    }

    #[test]
    fn asset_extraction_needs_minor_28_and_named_classes() {
        use crate::protocol_result::{ResultFrame, SavedAssetExtractionEvent};
        let request = super::decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-assets-request.json")).unwrap();
        assert_eq!(
            request.operation,
            super::Operation::ExtractAssets {
                selection: super::ProjectSelection {
                    paths: None,
                    project_root: "C:/Projects/Example".into(),
                },
                classes: vec!["/Script/Engine.Texture2D".into(), "PaperSprite".into()],
                properties: None,
            }
        );
        let kept = super::decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-assets-request-properties.json")).unwrap();
        let super::Operation::ExtractAssets { properties, .. } = kept.operation else {
            panic!("expected extract_assets");
        };
        assert_eq!(
            properties.as_deref(),
            Some(
                ["Source", "SizeX", "SizeY", "SourceTexture"]
                    .map(String::from)
                    .as_slice()
            )
        );
        for invalid in [
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/extract-assets-request-old-minor.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/extract-assets-request-no-classes.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/extract-assets-request-empty-properties.json").as_slice(),
        ] {
            assert!(super::decode_request(invalid).is_err());
        }
        let classless = String::from_utf8_lossy(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-assets-request.json"))
            .replace("\t\t\"classes\": [\"/Script/Engine.Texture2D\", \"PaperSprite\"],\n", "");
        assert!(super::decode_request(classless.as_bytes()).is_err());
        for (fixture, package) in [
            (include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-assets-package-result-event.json").as_slice(), true),
            (include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/extract-assets-summary-result-event.json").as_slice(), false),
        ] {
            let super::Event::Result { result, .. } = super::decode_event(fixture).unwrap() else {
                panic!("result event");
            };
            let ResultFrame::ExtractAssets { event } = *result else {
                panic!("extract_assets result");
            };
            assert_eq!(
                matches!(event, SavedAssetExtractionEvent::AssetPackage { .. }),
                package
            );
        }
    }

    #[test]
    fn a_leading_bytes_header_read_needs_minor_24_and_a_positive_size() {
        use crate::protocol_result::{PackageHeaderOutcome, ResultFrame};
        let request = super::decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/package-header-request.json")).unwrap();
        assert_eq!(
            request.operation,
            super::Operation::PackageHeader {
                asset_path: "C:/scratch/L_Example.leading".into(),
                file_bytes: 312_000_000,
                package_path: Some("Content/Maps/L_Example.umap".into()),
            }
        );
        let unnamed = String::from_utf8_lossy(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/package-header-request.json"))
            .replace(",\n\t\t\"packagePath\": \"Content/Maps/L_Example.umap\"", "");
        assert!(matches!(
            super::decode_request(unnamed.as_bytes()).unwrap().operation,
            super::Operation::PackageHeader {
                package_path: None,
                ..
            }
        ));
        for invalid in [
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/package-header-request-old-minor.json").as_slice(),
            include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/package-header-request-zero-size.json").as_slice(),
        ] {
            assert!(super::decode_request(invalid).is_err());
        }
        let header = super::decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/package-header-result-event.json")).unwrap();
        let super::Event::Result { result, .. } = header else {
            panic!("result event");
        };
        assert!(matches!(
            *result,
            ResultFrame::PackageHeader {
                outcome: PackageHeaderOutcome::Header { .. }
            }
        ));
        let needs = super::decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/package-header-needs-bytes-result-event.json")).unwrap();
        let super::Event::Result { result, .. } = needs else {
            panic!("result event");
        };
        assert_eq!(
            *result,
            ResultFrame::PackageHeader {
                outcome: PackageHeaderOutcome::NeedsBytes {
                    required_bytes: 65_536
                }
            }
        );
        assert!(super::decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/package-header-needs-zero-bytes.json")).is_err());
    }

    #[test]
    fn a_blueprint_comparison_needs_minor_21_a_side_and_a_bounded_page() {
        let request = super::decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/compare-blueprints-request.json")).unwrap();
        assert!(matches!(
            request.operation,
            super::Operation::CompareBlueprints {
                before: None,
                after: Some(_),
                offset: 0,
                limit: 2
            }
        ));
        assert!(super::decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/compare-blueprints-request-old-minor.json")).is_err());
        assert!(super::decode_request(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/invalid/compare-blueprints-request-zero-limit.json")).is_err());
        let neither = String::from_utf8_lossy(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/compare-blueprints-request.json"))
            .replace("\"after\": \"C:/project/Content/BP_Example.uasset\",", "");
        assert!(super::decode_request(neither.as_bytes()).is_err());
        assert!(super::decode_event(include_bytes!("../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/compare-blueprints-result-event.json")).is_ok());
    }
}
