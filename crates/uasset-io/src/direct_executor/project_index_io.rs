//! Protocol-facing Project Index execution.
//!
//! Opens the production Catalog adapter, drives the storage-neutral coordinator, and converts
//! Catalog values into protocol result frames. Storage details stay inside the Catalog adapter.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::cancellation::CancellationToken;
use crate::protocol::{
    ProjectIndexHeaderField as ProtocolHeaderField,
    ProjectIndexHeaderFilter as ProtocolHeaderFilter, ProjectIndexQuery as ProtocolQuery,
};
use crate::protocol_result::{
    ProjectIndexChanges, ProjectIndexCompleteness, ProjectIndexDependency, ProjectIndexDiagnostic,
    ProjectIndexDictionaryItem, ProjectIndexDictionaryPage, ProjectIndexItem, ProjectIndexMount,
    ProjectIndexPage, ProjectIndexStatusPayload, ProjectIndexSummary,
};

use super::Failure;
use super::catalog::{
    Catalog, CatalogError, CatalogStatus, Completeness, EdgeFilter, Generation, HeaderFields,
    IndexScope, NameField, ProjectId, QueryItem, QueryKind, QueryRequest, RefreshChanges,
    RefreshSummary, SharedStringItem, project_id_for,
};
use super::catalog_binary::{BinaryCatalog, JournalPlan, VerifiedSnapshots};
use super::change_journal;
use super::project_import::{ChangedPathSet, Vouching};
use super::project_index::{
    self, CoordinatorError, ProjectScanner, RefreshEvent, RefreshPhase, RefreshProgress,
    RefreshReach,
};
use super::scanner::FilesystemProjectScanner;

pub(crate) struct ProjectIndexRefreshOutput {
    pub(crate) summary: ProjectIndexSummary,
    pub(crate) diagnostics: Vec<ProjectIndexDiagnostic>,
    pub(crate) write_counts: CatalogWriteEvidence,
    pub(crate) phase_timings: ProjectIndexPhaseTimings,
    pub(crate) duration_ms: u64,
    pub(crate) storage_bytes: u64,
    pub(crate) rebuild: bool,
    /// The seed an import installed before its refresh.
    pub(crate) seeded: Option<super::catalog_binary::SnapshotSeedReport>,
    /// Whether the refresh looked only at the host's changed paths or the change journal's
    /// changed directories.
    pub(crate) targeted: bool,
    /// Whether the volume change journal said what changed.
    pub(crate) journal: bool,
    /// Why a refresh walked the project instead: the host's changed paths could not be trusted
    /// alone, or, given none, the change journal could not say what changed.
    pub(crate) walked_because: Option<&'static str>,
}

#[derive(Default)]
pub(crate) struct ProjectIndexQuerySession {
    pub(crate) game_text: game_text_index::builder::BuildSession,
    /// The last `disk_changes` check, for its later pages.
    pub(crate) disk_checks: super::DiskChecks,
    /// Snapshots this session has verified byte for byte, so its refreshes and status reads do
    /// not reread unchanged ones.
    pub(crate) verified_snapshots: VerifiedSnapshots,
    active: Option<ActiveQueryCatalog>,
}

struct ActiveQueryCatalog {
    cache_root: String,
    expected_generation: u64,
    project_id: String,
    catalog: BinaryCatalog,
}

impl ProjectIndexQuerySession {
    fn catalog(
        &mut self,
        cache_root: &str,
        project_id: &str,
        expected_generation: u64,
    ) -> Result<&BinaryCatalog, Failure> {
        open_active(
            &mut self.active,
            cache_root,
            project_id,
            expected_generation,
        )
    }

    /// Plans a package-text refresh from the last recorded plan, reading only the Catalog
    /// entries that changed since; `None` when the plan needs the whole inventory.
    pub(crate) fn try_plan_packages_delta(
        &mut self,
        configuration: &game_text_index::store::Configuration,
        request: &game_text_index::package_text_contract::PackageTextPlanRequest,
        catalog_digest: &str,
    ) -> game_text_index::Result<Option<game_text_index::builder::BuildOutcome>> {
        // A Catalog that cannot open now fails the same way in the full plan that follows.
        let Ok(catalog) = open_active(
            &mut self.active,
            &request.cache_root,
            &request.project_id,
            request.generation,
        ) else {
            return Ok(None);
        };
        self.game_text.try_plan_packages_delta(
            configuration,
            request,
            catalog_digest,
            &mut PlanCatalogView {
                catalog,
                project_id: ProjectId::new(&request.project_id),
                generation: Generation::new(request.generation),
            },
        )
    }

    pub(crate) fn count(
        &mut self,
        cache_root: &str,
        request: &crate::protocol::ProjectIndexCount,
    ) -> Result<crate::protocol_result::ProjectIndexCountResult, Failure> {
        use super::catalog::{Catalog, CountRequest};
        use crate::protocol::ProjectIndexFilter;
        let catalog = self.catalog(cache_root, &request.project_id, request.expected_generation)?;
        let result = catalog
            .count(&CountRequest {
                project_id: ProjectId::new(&request.project_id),
                expected_generation: Generation::new(request.expected_generation),
                filters: request
                    .filters
                    .iter()
                    .map(|filter| match filter {
                        ProjectIndexFilter::Maps => QueryKind::Maps,
                        ProjectIndexFilter::ExactClasses { values } => QueryKind::ExactClasses {
                            values: values.clone(),
                        },
                        ProjectIndexFilter::ClassPrefixes { values } => QueryKind::ClassPrefixes {
                            values: values.clone(),
                        },
                        ProjectIndexFilter::ClassNameSuffixes { values } => {
                            QueryKind::ClassNameSuffixes {
                                values: values.clone(),
                            }
                        }
                        ProjectIndexFilter::SerializedNames { values } => {
                            QueryKind::SerializedNames {
                                values: values.clone(),
                            }
                        }
                    })
                    .collect(),
            })
            .map_err(catalog_to_failure)?;
        Ok(crate::protocol_result::ProjectIndexCountResult {
            project_id: result.project_id.to_string(),
            generation: result.generation.get(),
            count: result.count,
        })
    }

    /// The Catalog generation's complete inventory digest, read from its manifest without decoding
    /// any snapshot chunks.
    pub(crate) fn package_text_inventory_digest(
        &mut self,
        request: &game_text_index::package_text_contract::PackageTextPlanRequest,
    ) -> Result<Option<String>, Failure> {
        let catalog = self.catalog(&request.cache_root, &request.project_id, request.generation)?;
        catalog
            .inventory_digest(
                &ProjectId::new(&request.project_id),
                Generation::new(request.generation),
            )
            .map_err(catalog_to_failure)
    }

    /// The Catalog generation's packages for a package-text plan: each path, bundle signature,
    /// and whether Unreal's gatherer reads it, from its header.
    pub(crate) fn package_text_inventory(
        &mut self,
        request: &game_text_index::package_text_contract::PackageTextPlanRequest,
    ) -> Result<Vec<game_text_index::package_text_contract::PackageTextExpected>, Failure> {
        let catalog = self.catalog(&request.cache_root, &request.project_id, request.generation)?;
        catalog
            .all_package_text_inventory(
                &ProjectId::new(&request.project_id),
                Generation::new(request.generation),
                gathered,
            )
            .map_err(catalog_to_failure)
    }

    pub(crate) fn query(
        &mut self,
        cache_root: &str,
        query: &ProtocolQuery,
    ) -> Result<ProjectIndexPage, Failure> {
        let project_id = query_project_id(query);
        let expected_generation = query_expected_generation(query);
        query_catalog(
            self.catalog(cache_root, project_id, expected_generation)?,
            query,
        )
    }

    /// [`ProjectIndexQuerySession::query`] as a dictionary page.
    pub(crate) fn query_dictionary(
        &mut self,
        cache_root: &str,
        query: &ProtocolQuery,
    ) -> Result<ProjectIndexDictionaryPage, Failure> {
        let project_id = query_project_id(query);
        let expected_generation = query_expected_generation(query);
        query_dictionary(
            self.catalog(cache_root, project_id, expected_generation)?,
            query,
        )
    }
}

/// `PKG_RequiresLocalizationGather`.
const REQUIRES_LOCALIZATION_GATHER: u32 = 0x0004_0000;

/// Whether Unreal's gatherer reads a package (`isPackageTextCandidate`): flagged as needing a
/// gather, or holding a current gather table. A package without header evidence is read, as one
/// that failed its header is.
/// Whether Unreal's gatherer reads a package, from its header: the Catalog's selection.
fn open_active<'a>(
    active: &'a mut Option<ActiveQueryCatalog>,
    cache_root: &str,
    project_id: &str,
    expected_generation: u64,
) -> Result<&'a BinaryCatalog, Failure> {
    let requires_open = active.as_ref().is_none_or(|active| {
        active.cache_root != cache_root
            || active.project_id != project_id
            || active.expected_generation != expected_generation
    });
    if requires_open {
        *active = None;
    }
    let opened = match active.take() {
        Some(opened) => opened,
        None => ActiveQueryCatalog {
            cache_root: cache_root.to_owned(),
            expected_generation,
            project_id: project_id.to_owned(),
            catalog: open_catalog_for_project_id(cache_root, project_id)?,
        },
    };
    Ok(&active.insert(opened).catalog)
}

/// A committed Catalog generation as a delta plan reads it. A read that fails answers `None`,
/// so the full plan that follows reports the failure.
struct PlanCatalogView<'a> {
    catalog: &'a BinaryCatalog,
    project_id: ProjectId,
    generation: Generation,
}

impl game_text_index::package_text_plan::PlanCatalog for PlanCatalogView<'_> {
    fn changes_since(&mut self, since: &str) -> Option<std::collections::BTreeSet<String>> {
        self.catalog
            .changes_since(
                &self.project_id,
                self.generation,
                since,
                Some(game_text_index::package_text_plan::MAXIMUM_DELTA_SHARDS),
            )
            .ok()
            .flatten()
    }

    fn entries(
        &mut self,
        paths: &std::collections::BTreeSet<String>,
    ) -> Option<Vec<game_text_index::package_text_contract::PackageTextExpected>> {
        self.catalog
            .package_text_entries(&self.project_id, self.generation, paths, gathered)
            .ok()
    }
}

pub(crate) fn gathered(
    header: Option<&uasset_inspection::package_header::PackageHeaderData>,
) -> bool {
    header.is_none_or(|header| {
        header.package_flags & REQUIRES_LOCALIZATION_GATHER != 0
            || (header.gatherable_text_data_count > 0 && header.gatherable_text_data_offset > 0)
    })
}

/// Aggregate refresh phase timings for benchmark attribution. These values are intentionally
/// path-free and describe the coordinator's observable phases rather than Catalog internals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProjectIndexPhaseTimings {
    pub(crate) enumerating_ms: u64,
    pub(crate) comparing_ms: u64,
    pub(crate) reading_headers_ms: u64,
    pub(crate) committing_ms: u64,
}

#[derive(Clone, Copy, Debug, Default)]
struct ProjectIndexPhaseDurations {
    enumerating: Duration,
    comparing: Duration,
    reading_headers: Duration,
    committing: Duration,
}

impl ProjectIndexPhaseDurations {
    fn add(&mut self, phase: RefreshPhase, elapsed: Duration) {
        match phase {
            RefreshPhase::Enumerating => self.enumerating += elapsed,
            RefreshPhase::Comparing => self.comparing += elapsed,
            RefreshPhase::ReadingHeaders => self.reading_headers += elapsed,
            RefreshPhase::Committing => self.committing += elapsed,
        }
    }

    fn into_millis(self) -> ProjectIndexPhaseTimings {
        ProjectIndexPhaseTimings {
            enumerating_ms: self.enumerating.as_millis() as u64,
            comparing_ms: self.comparing.as_millis() as u64,
            reading_headers_ms: self.reading_headers.as_millis() as u64,
            committing_ms: self.committing.as_millis() as u64,
        }
    }
}

/// Bounded Catalog write evidence for telemetry. Never includes paths or asset identities.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CatalogWriteEvidence {
    pub(crate) staged_evidence_rows: u64,
    pub(crate) committed_evidence_rows: u64,
    pub(crate) removed_evidence_rows: u64,
    pub(crate) staging_ms: u64,
    pub(crate) evidence_write_ms: u64,
    /// Bytes of the snapshot file the commit wrote.
    pub(crate) written_bytes: u64,
    /// Whether the commit wrote a delta over the committed base.
    pub(crate) delta: bool,
}

pub(crate) fn open_catalog(
    cache_root: &str,
    project_root: &str,
    scope: IndexScope,
) -> Result<BinaryCatalog, Failure> {
    open_catalog_for_id(cache_root, &project_id_for(project_root, scope))
}

/// [`open_catalog`] in a long-lived process that keeps a record of verified snapshots; take it
/// back from the catalog when it is done.
pub(crate) fn open_catalog_with_verified(
    cache_root: &str,
    project_root: &str,
    scope: IndexScope,
    verified: VerifiedSnapshots,
) -> Result<BinaryCatalog, Failure> {
    BinaryCatalog::open_with_verified(
        Path::new(cache_root),
        &project_id_for(project_root, scope),
        verified,
    )
    .map_err(catalog_to_failure)
}

/// The catalog as status reports it: the last committed generation, read without the writer
/// lock and without creating or repairing anything on disk.
pub(crate) fn open_catalog_for_status(
    cache_root: &str,
    project_root: &str,
    scope: IndexScope,
    verified: Option<&mut VerifiedSnapshots>,
) -> Result<BinaryCatalog, Failure> {
    BinaryCatalog::open_for_status(
        Path::new(cache_root),
        &project_id_for(project_root, scope),
        verified,
    )
    .map_err(catalog_to_failure)
}

pub(crate) fn open_catalog_for_id(
    cache_root: &str,
    project_id: &ProjectId,
) -> Result<BinaryCatalog, Failure> {
    BinaryCatalog::open(Path::new(cache_root), project_id).map_err(catalog_to_failure)
}

pub(crate) fn open_catalog_for_project_id(
    cache_root: &str,
    project_id: &str,
) -> Result<BinaryCatalog, Failure> {
    // Query pages are bounded reads; avoid a full integrity scan for every page-sized worker.
    // Refresh/status opens retain the checked path above and recover corrupted catalogs.
    BinaryCatalog::open_for_query(Path::new(cache_root), &ProjectId::new(project_id))
        .map_err(catalog_to_failure)
}

pub(crate) fn catalog_was_quarantined(catalog: &BinaryCatalog) -> bool {
    catalog.quarantined_from().is_some()
}

pub(crate) fn query_project_id(query: &ProtocolQuery) -> &str {
    match query {
        ProtocolQuery::Maps { project_id, .. }
        | ProtocolQuery::Inventory { project_id, .. }
        | ProtocolQuery::ExactClasses { project_id, .. }
        | ProtocolQuery::ClassPrefixes { project_id, .. }
        | ProtocolQuery::ClassNameSuffixes { project_id, .. }
        | ProtocolQuery::SerializedNames { project_id, .. }
        | ProtocolQuery::Union { project_id, .. }
        | ProtocolQuery::Dependencies { project_id, .. }
        | ProtocolQuery::Dependents { project_id, .. } => project_id,
    }
}

fn query_expected_generation(query: &ProtocolQuery) -> u64 {
    match query {
        ProtocolQuery::Inventory {
            expected_generation,
            ..
        } => *expected_generation,
        ProtocolQuery::Maps {
            expected_generation,
            ..
        }
        | ProtocolQuery::ExactClasses {
            expected_generation,
            ..
        }
        | ProtocolQuery::ClassPrefixes {
            expected_generation,
            ..
        }
        | ProtocolQuery::ClassNameSuffixes {
            expected_generation,
            ..
        }
        | ProtocolQuery::SerializedNames {
            expected_generation,
            ..
        }
        | ProtocolQuery::Union {
            expected_generation,
            ..
        }
        | ProtocolQuery::Dependencies {
            expected_generation,
            ..
        }
        | ProtocolQuery::Dependents {
            expected_generation,
            ..
        } => *expected_generation,
    }
}

pub(crate) fn status(catalog: &BinaryCatalog) -> ProjectIndexStatusPayload {
    match project_index::status(catalog) {
        CatalogStatus::Absent => ProjectIndexStatusPayload::Absent,
        CatalogStatus::Ready { summary } => ProjectIndexStatusPayload::Ready {
            summary: to_protocol_summary(summary),
        },
    }
}

/// A query page with its strings shared page-wide. Header pages name each distinct class and
/// serialized name once, by the Catalog's own string ids; dependency pages share their strings
/// once they are built.
pub(crate) fn query_dictionary(
    catalog: &BinaryCatalog,
    query: &ProtocolQuery,
) -> Result<ProjectIndexDictionaryPage, Failure> {
    let request = to_catalog_query(query)?;
    if matches!(
        request.kind,
        QueryKind::Dependencies { .. } | QueryKind::Dependents { .. }
    ) {
        return query_catalog(catalog, query).map(Into::into);
    }
    let page = catalog
        .query_shared_strings(&request)
        .map_err(catalog_to_failure)?;
    let fields = request.fields;
    Ok(ProjectIndexDictionaryPage {
        generation: page.generation.get(),
        items: page
            .items
            .into_iter()
            .map(|item| match item {
                SharedStringItem::Inventory {
                    package_path,
                    signature,
                    header_data,
                } => ProjectIndexDictionaryItem::Inventory {
                    package_path,
                    signature,
                    header_data,
                },
                SharedStringItem::Map {
                    map_path,
                    package_name,
                } => ProjectIndexDictionaryItem::Map {
                    map_path,
                    package_name,
                },
                SharedStringItem::Header {
                    header_data,
                    package_path,
                    package_name,
                    classes,
                    serialized_names,
                } => ProjectIndexDictionaryItem::Header {
                    header_data,
                    classes: fields.classes.then_some(classes),
                    package_name,
                    package_path,
                    serialized_names: (fields.serialized_names != NameField::Omitted)
                        .then_some(serialized_names),
                },
            })
            .collect(),
        next_cursor: page.next_cursor,
        project_id: page.project_id.to_string(),
        strings: page.strings,
    })
}

fn query_catalog(
    catalog: &BinaryCatalog,
    query: &ProtocolQuery,
) -> Result<ProjectIndexPage, Failure> {
    let request = to_catalog_query(query)?;
    let page = project_index::query(catalog, &request).map_err(coordinator_to_failure)?;
    Ok(ProjectIndexPage {
        generation: page.generation.get(),
        items: page
            .items
            .into_iter()
            .map(|item| to_protocol_item(item, request.fields))
            .collect(),
        next_cursor: page.next_cursor,
        project_id: page.project_id.to_string(),
    })
}

pub(crate) struct RefreshOptions {
    pub(crate) scope: IndexScope,
    pub(crate) rebuild: bool,
    /// Report the paths that changed on disk since the previous generation.
    pub(crate) changes: bool,
    /// The most changed and removed paths the report lists before it only counts them.
    pub(crate) maximum_changes: usize,
    /// The files a watcher saw change; empty to walk the project.
    pub(crate) changed_paths: Vec<String>,
    /// Seed the index from another workspace's snapshot first, then walk carrying what the host
    /// vouches for; see [`ImportOptions`]. Not with `rebuild` or `changed_paths`.
    pub(crate) import: Option<ImportOptions>,
}

/// An import: install another workspace's exported snapshot (block format or compact transfer
/// file) and refresh it in one step, so the committed generation is the verified local index. The
/// host says which files differ from the snapshot; every other file of the same path, kind and
/// size (and read-only, with `only_read_only`) keeps its seeded entry with the local modified
/// time instead of being read again. Nothing is published unless the refresh commits.
pub(crate) struct ImportOptions {
    pub(crate) snapshot_path: std::path::PathBuf,
    /// A UTF-8 file of project-relative paths, one per line, that differ from the snapshot.
    pub(crate) changed_paths_file: std::path::PathBuf,
    pub(crate) only_read_only: bool,
    /// Replace a committed generation instead of refusing.
    pub(crate) force: bool,
}

/// The failure code of an import refused because the project already has an index.
pub(crate) const PROJECT_INDEX_EXISTS: &str = "project_index_exists";

/// What an import's host vouches for, read before any other work; a malformed path fails here.
fn read_vouching(import: &ImportOptions) -> Result<Vouching, Failure> {
    let file = std::fs::File::open(&import.changed_paths_file).map_err(|error| {
        Failure::new(
            "invalid_request",
            format!("cannot open the changed-path list: {error}"),
            false,
        )
    })?;
    let changed = ChangedPathSet::from_lines(std::io::BufReader::new(file))
        .map_err(coordinator_to_failure)?;
    Ok(Vouching {
        changed,
        only_read_only: import.only_read_only,
    })
}

/// Stages `import`'s snapshot as `catalog`'s generation, unpublished. A snapshot that fails its
/// checks is a bad request, not a damaged Catalog.
fn stage_import_seed(
    catalog: &mut BinaryCatalog,
    mounts: &[super::catalog::MountPoint],
    import: &ImportOptions,
) -> Result<super::catalog_binary::SnapshotSeedReport, Failure> {
    if catalog.committed_generation().is_some() && !import.force {
        return Err(Failure::new(
            PROJECT_INDEX_EXISTS,
            "This project already has a Project Index. Refresh it instead, or import with force to replace it with the snapshot.",
            false,
        ));
    }
    catalog
        .stage_seed(mounts, &import.snapshot_path, import.force)
        .map_err(|error| match error {
            CatalogError::Corrupt { message } => Failure::new(
                "invalid_request",
                format!("the snapshot is damaged or is not a Project Index snapshot: {message}"),
                false,
            ),
            error => catalog_to_failure(error),
        })
}

pub(crate) fn refresh(
    catalog: &mut BinaryCatalog,
    project_root: &str,
    options: &RefreshOptions,
    cancellation: &CancellationToken,
    mut on_progress: impl FnMut(RefreshProgress),
) -> Result<ProjectIndexRefreshOutput, Failure> {
    let rebuild = options.rebuild;
    let scanner = FilesystemProjectScanner::new(project_root, options.scope, cancellation)?;
    let started = Instant::now();
    let mut phase_durations = ProjectIndexPhaseDurations::default();
    let mut current_phase = RefreshPhase::Enumerating;
    let mut phase_started = Instant::now();
    let mut record_progress = |progress: RefreshProgress| {
        phase_durations.add(current_phase, phase_started.elapsed());
        current_phase = progress.phase;
        phase_started = Instant::now();
        on_progress(progress);
    };
    // A walk keeps the change journal position taken before it lists the content roots.
    let mounts = scanner.mount_points();
    let mut seeded = None;
    let plan_walk = |catalog: &mut BinaryCatalog| {
        catalog.plan_change_journal(JournalPlan {
            walked: change_journal::capture(project_root, &mounts),
            targeted: None,
        });
    };
    let (events, reach) = if let Some(import) = &options.import {
        if rebuild || !options.changed_paths.is_empty() {
            return Err(Failure::new(
                "invalid_request",
                "an import walks the project; it takes neither rebuild nor changedPaths",
                false,
            ));
        }
        let vouching = read_vouching(import)?;
        crate::direct_executor::checkpoint(cancellation, "import")?;
        seeded = Some(stage_import_seed(catalog, &mounts, import)?);
        plan_walk(catalog);
        let imported = project_index::import_listing_changes(
            catalog,
            &scanner,
            project_root,
            &vouching,
            options.maximum_changes,
            cancellation,
            &mut record_progress,
        );
        if imported.is_err() {
            // Nothing was published: the generation the import replaced, or none, stays.
            catalog.abandon_seed();
        }
        imported.map(|events| (events, RefreshReach::Walked(Some("import"))))
    } else if rebuild {
        plan_walk(catalog);
        project_index::rebuild_listing_changes(
            catalog,
            &scanner,
            project_root,
            options.maximum_changes,
            cancellation,
            &mut record_progress,
        )
        .map(|events| (events, RefreshReach::Walked(None)))
    } else if options.changed_paths.is_empty() {
        let changed = match catalog.committed_change_journal() {
            None if catalog.committed_generation().is_none() => Err("no_committed_generation"),
            None => Err("no_change_journal"),
            Some(since) => change_journal::changed_directories(project_root, &mounts, since),
        };
        match changed {
            Ok((directories, next)) => {
                // `next` was taken before the changed directories are listed, and so before any
                // walk this refresh falls back to.
                catalog.plan_change_journal(JournalPlan {
                    walked: Some(next.clone()),
                    targeted: Some(next),
                });
                project_index::refresh_changed_directories(
                    catalog,
                    &scanner,
                    project_root,
                    &directories,
                    options.maximum_changes,
                    cancellation,
                    &mut record_progress,
                )
            }
            Err(reason) => {
                plan_walk(catalog);
                project_index::refresh_changed_paths(
                    catalog,
                    &scanner,
                    project_root,
                    &[],
                    options.maximum_changes,
                    cancellation,
                    &mut record_progress,
                )
                .map(|(events, _)| (events, RefreshReach::Walked(Some(reason))))
            }
        }
    } else {
        plan_walk(catalog);
        project_index::refresh_changed_paths(
            catalog,
            &scanner,
            project_root,
            &options.changed_paths,
            options.maximum_changes,
            cancellation,
            &mut record_progress,
        )
    }
    .map_err(coordinator_to_failure)?;
    phase_durations.add(current_phase, phase_started.elapsed());
    let phase_timings = phase_durations.into_millis();
    let (summary, changes) = events
        .into_iter()
        .rev()
        .find_map(|event| match event {
            RefreshEvent::Completed { summary, changes } => Some((summary, changes)),
            _ => None,
        })
        .ok_or_else(|| {
            Failure::new(
                "unavailable",
                "Project Index refresh completed without a summary",
                true,
            )
        })?;
    let writes = catalog.write_counts();
    let diagnostics = summary
        .diagnostics
        .iter()
        .map(to_protocol_diagnostic)
        .collect();
    let mut summary = to_protocol_summary(summary);
    if options.changes {
        summary.changes = Some(Box::new(to_protocol_changes(changes)));
    }
    Ok(ProjectIndexRefreshOutput {
        diagnostics,
        summary,
        write_counts: CatalogWriteEvidence {
            staged_evidence_rows: writes.staged_evidence_rows,
            committed_evidence_rows: writes.committed_evidence_rows,
            removed_evidence_rows: writes.removed_evidence_rows,
            staging_ms: writes.staging_duration.as_millis() as u64,
            evidence_write_ms: (writes.staging_duration + writes.snapshot_write_duration)
                .as_millis() as u64,
            written_bytes: writes.written_bytes,
            delta: writes.delta,
        },
        phase_timings,
        duration_ms: started.elapsed().as_millis() as u64,
        storage_bytes: catalog.storage_bytes(),
        rebuild,
        seeded,
        targeted: matches!(reach, RefreshReach::Targeted | RefreshReach::Journal),
        journal: reach == RefreshReach::Journal,
        walked_because: match reach {
            RefreshReach::Walked(reason) => reason,
            RefreshReach::Targeted | RefreshReach::Journal => None,
        },
    })
}

pub(crate) fn progress_phase(phase: RefreshPhase) -> &'static str {
    match phase {
        RefreshPhase::Enumerating => "enumerating",
        RefreshPhase::Comparing => "comparing",
        RefreshPhase::ReadingHeaders => "reading_headers",
        RefreshPhase::Committing => "committing",
    }
}

fn to_catalog_query(query: &ProtocolQuery) -> Result<QueryRequest, Failure> {
    let (project_id, expected_generation, limit, cursor, kind) = match query {
        ProtocolQuery::Inventory {
            cursor,
            expected_generation,
            limit,
            project_id,
        } => (
            project_id,
            *expected_generation,
            *limit,
            cursor.clone(),
            QueryKind::Inventory,
        ),
        ProtocolQuery::Maps {
            cursor,
            expected_generation,
            limit,
            project_id,
        } => (
            project_id,
            *expected_generation,
            *limit,
            cursor.clone(),
            QueryKind::Maps,
        ),
        ProtocolQuery::ExactClasses {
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
            cursor.clone(),
            QueryKind::ExactClasses {
                values: values.clone(),
            },
        ),
        ProtocolQuery::ClassPrefixes {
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
            cursor.clone(),
            QueryKind::ClassPrefixes {
                values: values.clone(),
            },
        ),
        ProtocolQuery::ClassNameSuffixes {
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
            cursor.clone(),
            QueryKind::ClassNameSuffixes {
                values: values.clone(),
            },
        ),
        ProtocolQuery::SerializedNames {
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
            cursor.clone(),
            QueryKind::SerializedNames {
                values: values.clone(),
            },
        ),
        ProtocolQuery::Union {
            cursor,
            expected_generation,
            limit,
            project_id,
            filters,
            ..
        } => (
            project_id,
            *expected_generation,
            *limit,
            cursor.clone(),
            QueryKind::Union {
                filters: filters.iter().map(to_header_filter).collect(),
            },
        ),
        ProtocolQuery::Dependencies {
            cursor,
            expected_generation,
            limit,
            project_id,
            paths,
            transitive,
            edges,
        } => (
            project_id,
            *expected_generation,
            *limit,
            cursor.clone(),
            QueryKind::Dependencies {
                paths: paths.clone(),
                transitive: *transitive,
                edges: to_edge_filter(edges),
            },
        ),
        ProtocolQuery::Dependents {
            cursor,
            expected_generation,
            limit,
            project_id,
            paths,
            transitive,
            edges,
            classes,
        } => (
            project_id,
            *expected_generation,
            *limit,
            cursor.clone(),
            QueryKind::Dependents {
                paths: paths.clone(),
                transitive: *transitive,
                edges: to_edge_filter(edges),
                classes: classes.clone(),
            },
        ),
    };
    Ok(QueryRequest {
        project_id: ProjectId::new(project_id.clone()),
        expected_generation: Generation::new(expected_generation),
        kind,
        limit: limit as usize,
        cursor,
        fields: query.fields().map_or(HeaderFields::ALL, to_header_fields),
    })
}

fn to_header_filter(filter: &ProtocolHeaderFilter) -> QueryKind {
    match filter {
        ProtocolHeaderFilter::ExactClasses { values } => QueryKind::ExactClasses {
            values: values.clone(),
        },
        ProtocolHeaderFilter::ClassPrefixes { values } => QueryKind::ClassPrefixes {
            values: values.clone(),
        },
        ProtocolHeaderFilter::ClassNameSuffixes { values } => QueryKind::ClassNameSuffixes {
            values: values.clone(),
        },
        ProtocolHeaderFilter::SerializedNames { values } => QueryKind::SerializedNames {
            values: values.clone(),
        },
    }
}

/// The Catalog projection for a v1.27 `fields` list: exactly the named fields.
fn to_header_fields(fields: &[ProtocolHeaderField]) -> HeaderFields {
    HeaderFields {
        classes: fields.contains(&ProtocolHeaderField::Classes),
        serialized_names: if fields.contains(&ProtocolHeaderField::SerializedNames) {
            NameField::All
        } else if fields.contains(&ProtocolHeaderField::MatchedSerializedNames) {
            NameField::Matched
        } else {
            NameField::Omitted
        },
        header_data: fields.contains(&ProtocolHeaderField::HeaderData),
    }
}

fn to_edge_filter(edges: &crate::protocol::ProjectIndexEdges) -> EdgeFilter {
    EdgeFilter {
        hard: edges.hard,
        game: edges.game,
        build: edges.build,
    }
}

fn to_protocol_changes(changes: RefreshChanges) -> ProjectIndexChanges {
    ProjectIndexChanges {
        base_generation: changes.base_generation.map(Generation::get),
        changed: changes.changed,
        removed: changes.removed,
        complete: changes.complete,
        total: (!changes.complete).then_some(changes.total),
    }
}

fn to_protocol_summary(summary: RefreshSummary) -> ProjectIndexSummary {
    ProjectIndexSummary {
        changed_packages: summary.changed_packages,
        completeness: match summary.completeness {
            Completeness::Complete => ProjectIndexCompleteness::Complete,
            Completeness::Partial => ProjectIndexCompleteness::Partial,
        },
        diagnostics: summary
            .diagnostics
            .into_iter()
            .map(|diagnostic| to_protocol_diagnostic(&diagnostic))
            .collect(),
        omitted_diagnostics: summary.omitted_diagnostics,
        generation: summary.generation.get(),
        map_count: summary.map_count,
        package_count: summary.package_count,
        project_id: summary.project_id.to_string(),
        removed_packages: summary.removed_packages,
        mounts: summary
            .mounts
            .into_iter()
            .map(|mount| ProjectIndexMount {
                name: mount.name,
                path: mount.path,
            })
            .collect(),
        changes: None,
        inventory_digest: summary.inventory_digest,
    }
}

fn to_protocol_diagnostic(
    diagnostic: &super::catalog::CatalogDiagnostic,
) -> ProjectIndexDiagnostic {
    ProjectIndexDiagnostic {
        code: diagnostic.code.clone(),
        message: diagnostic.message.clone(),
        retry_safe: diagnostic.retry_safe,
    }
}

fn to_protocol_item(item: QueryItem, fields: HeaderFields) -> ProjectIndexItem {
    match item {
        QueryItem::Inventory {
            package_path,
            signature,
            header_data,
        } => ProjectIndexItem::Inventory {
            package_path,
            signature,
            header_data,
        },
        QueryItem::Map {
            map_path,
            package_name,
        } => ProjectIndexItem::Map {
            map_path,
            package_name,
        },
        QueryItem::Header {
            header_data,
            package_path,
            package_name,
            classes,
            serialized_names,
        } => ProjectIndexItem::Header {
            header_data,
            classes: fields.classes.then_some(classes),
            package_name,
            package_path,
            serialized_names: (fields.serialized_names != NameField::Omitted)
                .then_some(serialized_names),
        },
        QueryItem::Package {
            package_path,
            package_name,
            classes,
            dependencies,
            failure_code,
        } => ProjectIndexItem::Package {
            classes,
            dependencies: dependencies
                .into_iter()
                .map(|resolved| ProjectIndexDependency {
                    package: resolved.dependency.package,
                    package_path: resolved.package_path,
                    hard: resolved.dependency.hard,
                    game: resolved.dependency.game,
                    build: resolved.dependency.build,
                })
                .collect(),
            failure: failure_code,
            package_name,
            package_path,
        },
    }
}

fn catalog_to_failure(error: CatalogError) -> Failure {
    match error {
        CatalogError::StaleGeneration { expected, actual } => Failure::stale_generation(
            format!(
                "The Project Index generation changed since this query started (expected {}, actual {}).",
                expected.get(),
                actual.get()
            ),
            expected.get(),
            actual.get(),
        ),
        CatalogError::Corrupt { message } => Failure::new("corrupt_catalog", message, true),
        CatalogError::InvalidRequest { message } => Failure::new("invalid_request", message, false),
        CatalogError::Unavailable { message } => Failure::new("unavailable", message, true),
    }
}

fn coordinator_to_failure(error: CoordinatorError) -> Failure {
    match error {
        CoordinatorError::Catalog(error) => catalog_to_failure(error),
        CoordinatorError::Cancelled { message } => Failure::new("cancelled", message, true),
        CoordinatorError::Unavailable { message } => Failure::new("unavailable", message, true),
        CoordinatorError::InvalidRequest { message } => {
            Failure::new("invalid_request", message, false)
        }
    }
}
