//! Project Index refresh coordinator.
//!
//! Owns one-traversal refresh, signature comparison, header rebuild policy, Generation publication,
//! and bounded queries. Storage details stay behind the Catalog seam; filesystem details stay behind
//! the ProjectScanner seam so coordinator tests can inject deterministic fixtures.

use std::borrow::Cow;

use crate::cancellation::CancellationToken;

use super::catalog::{
    Catalog, CatalogDiagnostic, CatalogError, CatalogSnapshotEntry, CatalogStatus, CommittedEntry,
    Completeness, EntryKind, EvidencePreparer, HeaderEvidence, INDEX_PROFILE_VERSION, IndexScope,
    MountPoint, PROJECT_INDEX_MAX_CLASSES, PROJECT_INDEX_MAX_DIAGNOSTICS, PROJECT_INDEX_MAX_NAMES,
    PackageSignature, QueryPage, QueryRequest, RefreshChanges, RefreshSummary, StagingPlan,
    StagingToken, is_map_path, project_id_for,
};
use super::inventory_digest::bundle_stem;
use super::project_import::{Vouching, bundle_stem_hash};
use super::signature_arena::{SignatureArena, SplitPath};
use super::{Failure, checkpoint};

const MAX_SIGNATURE_REVALIDATION_ATTEMPTS: usize = 3;
const PROGRESS_PACKAGE_INTERVAL: u64 = 1_024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshPhase {
    Enumerating,
    Comparing,
    ReadingHeaders,
    Committing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefreshProgress {
    pub phase: RefreshPhase,
    pub completed_packages: u64,
    pub total_packages: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefreshEvent {
    Started {
        rebuild: bool,
    },
    Progress(RefreshProgress),
    Completed {
        summary: RefreshSummary,
        changes: RefreshChanges,
    },
}

/// Only a changed package needs to send a second owned path back to the coordinator.
#[derive(Debug, PartialEq, Eq)]
pub enum SignatureCheck {
    Unchanged,
    Changed(PackageSignature),
    Missing,
}

/// Evidence and the signature check immediately after reading it. Keep signature failures
/// separate: the coordinator propagates these, while header failures become partial evidence.
pub struct HeaderObservation<E = HeaderEvidence> {
    pub evidence: E,
    pub signature: Result<SignatureCheck, CoordinatorError>,
}

impl HeaderObservation {
    /// The observation with its evidence prepared on the calling thread.
    pub fn prepare<P: EvidencePreparer>(
        self,
        preparer: &P,
        worker: &mut P::Worker,
    ) -> HeaderObservation<P::Prepared> {
        HeaderObservation {
            evidence: preparer.prepare(worker, self.evidence),
            signature: self.signature,
        }
    }
}

pub type HeaderEvidenceSink<'a, E> = dyn FnMut(
        &PackageSignature,
        Result<HeaderObservation<E>, CoordinatorError>,
    ) -> Result<(), CoordinatorError>
    + 'a;

/// Filesystem/header probing boundary used by the coordinator.
pub trait ProjectScanner {
    /// The content roots this scanner indexes; each scope is its own Catalog identity.
    fn scope(&self) -> IndexScope {
        IndexScope::Content
    }

    /// Where Unreal mounts the content roots this scanner enumerates, `/Game/` first.
    fn mount_points(&self) -> Vec<MountPoint> {
        vec![MountPoint::game()]
    }

    fn enumerate(
        &self,
        project_root: &str,
        cancellation: &CancellationToken,
    ) -> Result<SignatureArena, CoordinatorError>;

    /// Read the header and verify the signature against the file that supplied its bytes.
    fn read_header_observation(
        &self,
        project_root: &str,
        signature: &PackageSignature,
        cancellation: &CancellationToken,
    ) -> Result<HeaderObservation, CoordinatorError>;

    /// Stream the headers of the `entries` of `signatures` (row ids, in path order) with their
    /// post-read signatures in that order, each prepared by `preparer` on the thread that read
    /// it. Each thread uses one preparer worker, and a worker's prepared values are delivered in
    /// the order it prepared them. The default preserves deterministic test scanners;
    /// filesystem adapters may read ahead with bounded parallelism.
    fn stream_header_evidence<P: EvidencePreparer>(
        &self,
        project_root: &str,
        signatures: &SignatureArena,
        entries: &[u32],
        cancellation: &CancellationToken,
        preparer: &P,
        on_header: &mut HeaderEvidenceSink<'_, P::Prepared>,
    ) -> Result<(), CoordinatorError> {
        let mut worker = preparer.worker();
        for &entry in entries {
            let signature = signatures.signature(entry as usize);
            let observed = self
                .read_header_observation(project_root, &signature, cancellation)
                .map(|observation| observation.prepare(preparer, &mut worker));
            on_header(&signature, observed)?;
        }
        Ok(())
    }

    /// The package and sidecar entries on disk whose bundle stem (path without its last
    /// extension) is one of `stems`, in path order, exactly as `enumerate` would list them; or
    /// why they cannot be listed without walking the project. `stems` are sorted and unique.
    fn list_bundles(
        &self,
        project_root: &str,
        stems: &[String],
        cancellation: &CancellationToken,
    ) -> Result<BundleListing, CoordinatorError> {
        let _ = (project_root, stems, cancellation);
        Ok(BundleListing::Walk("scanner_lists_whole_projects"))
    }

    /// The package and sidecar entries directly in each of `directories` (project-relative,
    /// `/`-separated, without a trailing `/`), in path order, exactly as `enumerate` would list
    /// them; or why they cannot be listed without walking the project.
    fn list_directories(
        &self,
        project_root: &str,
        directories: &[String],
        cancellation: &CancellationToken,
    ) -> Result<BundleListing, CoordinatorError> {
        let _ = (project_root, directories, cancellation);
        Ok(BundleListing::Walk("scanner_lists_whole_projects"))
    }

    /// Whether a project-relative path names a file `enumerate` ignores (neither a package nor
    /// a sidecar), as opposed to a directory or a path that is gone.
    fn is_ignored_file(&self, project_root: &str, relative_path: &str) -> bool {
        let _ = (project_root, relative_path);
        false
    }
}

/// What a targeted refresh found for its hinted bundles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BundleListing {
    /// The entries on disk, in path order.
    Entries(Vec<PackageSignature>),
    /// The bundles cannot be listed alone; the refresh walks the project instead.
    Walk(&'static str),
}

/// Snapshot helper used by the coordinator to compute deletions without exposing SQL.
pub trait CatalogSnapshot: Catalog {
    /// Has the committed inventory been reconciled with this workspace? A newly
    /// imported snapshot predates any local watcher and needs one complete listing.
    fn committed_inventory_is_local(&self) -> bool {
        true
    }

    fn committed_entries(&self) -> Result<Vec<CatalogSnapshotEntry>, CatalogError>;

    /// Calls `visit` with each committed entry in path order; an entry's position in this order
    /// is the index `Catalog::observe_unchanged_committed` receives. Adapters may decode entries
    /// as they visit them, so the committed inventory is never held whole; the default copies
    /// `committed_entries`.
    fn visit_committed_entries(
        &self,
        visit: &mut dyn FnMut(CommittedEntry<'_>) -> Result<(), CoordinatorError>,
    ) -> Result<(), CoordinatorError> {
        let mut entries = self.committed_entries()?;
        if !entries.is_sorted_by(|a, b| a.signature.relative_path <= b.signature.relative_path) {
            entries
                .sort_unstable_by(|a, b| a.signature.relative_path.cmp(&b.signature.relative_path));
        }
        for (handle, entry) in entries.iter().enumerate() {
            visit(CommittedEntry {
                handle: u32::try_from(handle).map_err(|_| CoordinatorError::Unavailable {
                    message: "the committed Project Index has more than u32::MAX entries"
                        .to_owned(),
                })?,
                relative_path: &entry.signature.relative_path,
                kind: entry.signature.kind,
                size: entry.signature.size,
                modified_nanos: entry.signature.modified_nanos,
                header_profile_version: entry.header_profile_version,
                header_failure: entry.header_failure,
            })?;
        }
        Ok(())
    }

    /// Calls `visit` with each committed entry whose path starts with `prefix`, in path order.
    /// The default visits every entry; adapters with an ordered index find the run directly.
    fn visit_committed_prefix(
        &self,
        prefix: &str,
        visit: &mut dyn FnMut(CommittedEntry<'_>) -> Result<(), CoordinatorError>,
    ) -> Result<(), CoordinatorError> {
        self.visit_committed_entries(&mut |entry| {
            if entry.relative_path.starts_with(prefix) {
                visit(entry)?;
            }
            Ok(())
        })
    }

    /// Observes every committed entry unchanged except those with the given `handles` (sorted),
    /// which the refresh replaces or removes. The default observes each entry it visits.
    fn observe_unchanged_except(
        &mut self,
        token: &StagingToken,
        handles: &[u32],
    ) -> Result<(), CoordinatorError> {
        let mut kept = Vec::new();
        self.visit_committed_entries(&mut |entry| {
            if handles.binary_search(&entry.handle).is_err() {
                kept.push((entry.relative_path.to_owned(), entry.handle));
            }
            Ok(())
        })?;
        for (path, handle) in kept {
            let path = SplitPath {
                head: "",
                tail: &path,
            };
            self.observe_unchanged_committed(token, path, handle as usize)?;
        }
        Ok(())
    }

    /// Whether every committed package holds evidence a full walk would keep: read with the
    /// current index profile, without a header failure. A targeted refresh rereads only what
    /// changed, so it needs this to give what a full walk gives.
    fn committed_evidence_is_current(&self) -> Result<bool, CoordinatorError> {
        let mut current = true;
        self.visit_committed_entries(&mut |entry| {
            if entry.kind == EntryKind::Package
                && (entry.header_failure
                    || entry.header_profile_version != Some(INDEX_PROFILE_VERSION))
            {
                current = false;
            }
            Ok(())
        })?;
        Ok(current)
    }

    #[allow(dead_code)]
    fn committed_relative_paths(&self) -> Result<Vec<String>, CatalogError> {
        Ok(self
            .committed_entries()?
            .into_iter()
            .map(|entry| entry.signature.relative_path)
            .collect())
    }
}

#[derive(Debug)]
pub enum CoordinatorError {
    Catalog(CatalogError),
    Cancelled { message: String },
    Unavailable { message: String },
    InvalidRequest { message: String },
}

impl From<CatalogError> for CoordinatorError {
    fn from(value: CatalogError) -> Self {
        Self::Catalog(value)
    }
}

impl From<Failure> for CoordinatorError {
    fn from(value: Failure) -> Self {
        if value.code == "cancelled" {
            Self::Cancelled {
                message: value.message,
            }
        } else if value.code == "invalid_request" {
            Self::InvalidRequest {
                message: value.message,
            }
        } else {
            Self::Unavailable {
                message: value.message,
            }
        }
    }
}

impl std::fmt::Display for CoordinatorError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Catalog(error) => write!(formatter, "{error}"),
            Self::Cancelled { message }
            | Self::Unavailable { message }
            | Self::InvalidRequest { message } => formatter.write_str(message),
        }
    }
}

impl std::error::Error for CoordinatorError {}

pub fn status<C: Catalog>(catalog: &C) -> CatalogStatus {
    catalog.status()
}

pub fn query<C: Catalog>(
    catalog: &C,
    request: &QueryRequest,
) -> Result<QueryPage, CoordinatorError> {
    Ok(catalog.query(request)?)
}

/// A refresh that lists at most `PROJECT_INDEX_MAX_REPORTED_CHANGES` changed and removed paths,
/// as the Catalog conformance suite runs it.
#[cfg(test)]
pub fn refresh<C: CatalogSnapshot, S: ProjectScanner>(
    catalog: &mut C,
    scanner: &S,
    project_root: &str,
    cancellation: &CancellationToken,
    on_progress: impl FnMut(RefreshProgress),
) -> Result<Vec<RefreshEvent>, CoordinatorError> {
    refresh_listing_changes(
        catalog,
        scanner,
        project_root,
        super::catalog::PROJECT_INDEX_MAX_REPORTED_CHANGES,
        cancellation,
        on_progress,
    )
}

/// A refresh that lists at most `maximum_changes` changed and removed paths. Past it the change
/// report is incomplete: both lists are empty and `total` counts the changes.
#[cfg(test)]
pub fn refresh_listing_changes<C: CatalogSnapshot, S: ProjectScanner>(
    catalog: &mut C,
    scanner: &S,
    project_root: &str,
    maximum_changes: usize,
    cancellation: &CancellationToken,
    mut on_progress: impl FnMut(RefreshProgress),
) -> Result<Vec<RefreshEvent>, CoordinatorError> {
    run_refresh(
        catalog,
        scanner,
        project_root,
        Walk::Refresh,
        maximum_changes,
        cancellation,
        &mut on_progress,
    )
}

/// A rebuild that lists at most `PROJECT_INDEX_MAX_REPORTED_CHANGES` changed and removed paths,
/// as the Catalog conformance suite runs it.
#[cfg(test)]
pub fn rebuild<C: CatalogSnapshot, S: ProjectScanner>(
    catalog: &mut C,
    scanner: &S,
    project_root: &str,
    cancellation: &CancellationToken,
    on_progress: impl FnMut(RefreshProgress),
) -> Result<Vec<RefreshEvent>, CoordinatorError> {
    rebuild_listing_changes(
        catalog,
        scanner,
        project_root,
        super::catalog::PROJECT_INDEX_MAX_REPORTED_CHANGES,
        cancellation,
        on_progress,
    )
}

/// A rebuild that lists at most `maximum_changes` changed and removed paths, as
/// `refresh_listing_changes` does.
pub fn rebuild_listing_changes<C: CatalogSnapshot, S: ProjectScanner>(
    catalog: &mut C,
    scanner: &S,
    project_root: &str,
    maximum_changes: usize,
    cancellation: &CancellationToken,
    mut on_progress: impl FnMut(RefreshProgress),
) -> Result<Vec<RefreshEvent>, CoordinatorError> {
    catalog.clear_for_rebuild()?;
    run_refresh(
        catalog,
        scanner,
        project_root,
        Walk::Rebuild,
        maximum_changes,
        cancellation,
        &mut on_progress,
    )
}

/// An import's first refresh: a walk that carries each committed entry the host vouches for (same
/// path, kind and size, not listed as changed, read-only when that is required, and nothing else
/// in its bundle changed) with the local modified time instead of reading its header again. Every
/// other entry is compared and read as a walk does. Only a Catalog holding a seed it has not
/// refreshed yet accepts it; see [`Catalog::accepts_vouched_entries`].
pub fn import_listing_changes<C: CatalogSnapshot, S: ProjectScanner>(
    catalog: &mut C,
    scanner: &S,
    project_root: &str,
    vouching: &Vouching,
    maximum_changes: usize,
    cancellation: &CancellationToken,
    mut on_progress: impl FnMut(RefreshProgress),
) -> Result<Vec<RefreshEvent>, CoordinatorError> {
    if !catalog.accepts_vouched_entries() {
        return Err(CoordinatorError::InvalidRequest {
            message: "only a seeded Project Index that has not been refreshed yet can carry entries a host vouches for".to_owned(),
        });
    }
    run_refresh(
        catalog,
        scanner,
        project_root,
        Walk::Import(vouching),
        maximum_changes,
        cancellation,
        &mut on_progress,
    )
}

/// Paths a targeted refresh accepts; past this many it walks the project instead.
pub const PROJECT_INDEX_MAX_TARGETED_PATHS: usize = 4_096;

/// How a refresh found what changed on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshReach {
    /// It looked only at the bundles of the paths the host said changed.
    Targeted,
    /// It looked only at the directories the change journal said changed.
    Journal,
    /// It walked every content root; with a reason when the host named changed paths but they
    /// could not be trusted alone.
    Walked(Option<&'static str>),
}

/// A refresh told which paths changed (as an operating system file watcher reports them). It
/// lists, compares and reads only those paths' bundles (a package and its sidecars), and gives
/// exactly what a full walk would. When it cannot be sure of that (no complete committed
/// generation, a directory or descriptor among the paths, too many paths, changed mount points,
/// or a scanner that cannot list bundles) it walks the project instead and says why.
pub fn refresh_changed_paths<C: CatalogSnapshot, S: ProjectScanner>(
    catalog: &mut C,
    scanner: &S,
    project_root: &str,
    changed_paths: &[String],
    maximum_changes: usize,
    cancellation: &CancellationToken,
    mut on_progress: impl FnMut(RefreshProgress),
) -> Result<(Vec<RefreshEvent>, RefreshReach), CoordinatorError> {
    let mut walk = |catalog: &mut C, reason: Option<&'static str>| {
        run_refresh(
            catalog,
            scanner,
            project_root,
            Walk::Refresh,
            maximum_changes,
            cancellation,
            &mut on_progress,
        )
        .map(|events| (events, RefreshReach::Walked(reason)))
    };
    if changed_paths.is_empty() {
        return walk(catalog, None);
    }
    let mounts = scanner.mount_points();
    let plan = match targeted_plan(catalog, scanner, project_root, &mounts, changed_paths) {
        Ok(plan) => plan,
        Err(reason) => return walk(catalog, Some(reason)),
    };
    checkpoint(cancellation, "discovery")?;
    let listed = match scanner.list_bundles(project_root, &plan.stems, cancellation)? {
        BundleListing::Entries(entries) => entries,
        BundleListing::Walk(reason) => return walk(catalog, Some(reason)),
    };
    run_targeted_refresh(
        catalog,
        scanner,
        project_root,
        plan,
        listed,
        mounts,
        maximum_changes,
        cancellation,
        &mut on_progress,
    )
    .map(|events| (events, RefreshReach::Targeted))
}

/// A refresh told which directories changed (as the volume's change journal reports them, which
/// names directories, not files). It lists those directories, compares every bundle they hold or
/// held, and gives exactly what a full walk would; when it cannot be sure of that (as
/// [`refresh_changed_paths`] decides), it walks the project instead and says why.
pub fn refresh_changed_directories<C: CatalogSnapshot, S: ProjectScanner>(
    catalog: &mut C,
    scanner: &S,
    project_root: &str,
    directories: &[String],
    maximum_changes: usize,
    cancellation: &CancellationToken,
    mut on_progress: impl FnMut(RefreshProgress),
) -> Result<(Vec<RefreshEvent>, RefreshReach), CoordinatorError> {
    let mut walk = |catalog: &mut C, reason: Option<&'static str>| {
        run_refresh(
            catalog,
            scanner,
            project_root,
            Walk::Refresh,
            maximum_changes,
            cancellation,
            &mut on_progress,
        )
        .map(|events| (events, RefreshReach::Walked(reason)))
    };
    let mounts = scanner.mount_points();
    let bounded = || {
        if directories.len() > PROJECT_INDEX_MAX_TARGETED_PATHS {
            Err("too_many_changed_directories")
        } else {
            Ok(())
        }
    };
    let committed = match committed_plan(catalog, scanner, project_root, &mounts, bounded) {
        Ok(committed) => committed,
        Err(reason) => return walk(catalog, Some(reason)),
    };
    let in_content = |directory: &String| {
        let directory = format!("{directory}/");
        mounts
            .iter()
            .any(|mount| directory.starts_with(mount.path.as_str()))
    };
    if !directories.iter().all(in_content) {
        return walk(catalog, Some("changed_path_outside_content"));
    }
    checkpoint(cancellation, "discovery")?;
    let listed = match scanner.list_directories(project_root, directories, cancellation)? {
        BundleListing::Entries(entries) => entries,
        BundleListing::Walk(reason) => return walk(catalog, Some(reason)),
    };
    // Every bundle the directories hold now or held at the committed generation.
    let mut stems = std::collections::BTreeSet::new();
    for directory in directories {
        checkpoint(cancellation, "read")?;
        let prefix = format!("{directory}/");
        catalog.visit_committed_prefix(&prefix, &mut |entry| {
            let directly_in = entry
                .relative_path
                .get(prefix.len()..)
                .is_some_and(|name| !name.contains('/'));
            if directly_in && let Some(stem) = bundle_stem(entry.relative_path) {
                stems.insert(stem.to_owned());
            }
            Ok(())
        })?;
    }
    stems.extend(
        listed
            .iter()
            .filter_map(|signature| bundle_stem(&signature.relative_path))
            .map(str::to_owned),
    );
    let plan = TargetedPlan {
        stems: stems.into_iter().collect(),
        committed,
    };
    run_targeted_refresh(
        catalog,
        scanner,
        project_root,
        plan,
        listed,
        mounts,
        maximum_changes,
        cancellation,
        &mut on_progress,
    )
    .map(|events| (events, RefreshReach::Journal))
}

/// What a targeted refresh starts from: the bundle stems to look at and the committed summary.
struct TargetedPlan {
    stems: Vec<String>,
    committed: RefreshSummary,
}

/// The bundle stems `changed_paths` name, when a targeted refresh can stand in for a walk.
fn targeted_plan<C: CatalogSnapshot, S: ProjectScanner>(
    catalog: &C,
    scanner: &S,
    project_root: &str,
    mounts: &[MountPoint],
    changed_paths: &[String],
) -> Result<TargetedPlan, &'static str> {
    let committed = committed_plan(catalog, scanner, project_root, mounts, || {
        if changed_paths.len() > PROJECT_INDEX_MAX_TARGETED_PATHS {
            Err("too_many_changed_paths")
        } else {
            Ok(())
        }
    })?;
    let stems = targeted_stems(scanner, project_root, mounts, changed_paths)?;
    Ok(TargetedPlan { stems, committed })
}

/// The committed summary, when a refresh that looks only at some of the project can stand in
/// for a walk: a complete generation of this project and these mount points, read with the
/// current index profile. `bounded` checks the refresh's own size before the (slower) evidence
/// check.
fn committed_plan<C: CatalogSnapshot, S: ProjectScanner>(
    catalog: &C,
    scanner: &S,
    project_root: &str,
    mounts: &[MountPoint],
    bounded: impl FnOnce() -> Result<(), &'static str>,
) -> Result<RefreshSummary, &'static str> {
    let CatalogStatus::Ready { summary: committed } = catalog.status() else {
        return Err("no_committed_generation");
    };
    if committed.completeness != Completeness::Complete {
        return Err("committed_generation_is_partial");
    }
    if committed.project_id != project_id_for(project_root, scanner.scope()) {
        return Err("project_identity_changed");
    }
    if !catalog.committed_inventory_is_local() {
        return Err("unverified_local_inventory");
    }
    if committed.mounts != mounts {
        return Err("mount_points_changed");
    }
    bounded()?;
    if !catalog.committed_evidence_is_current().unwrap_or(false) {
        return Err("committed_evidence_is_outdated");
    }
    Ok(committed)
}

fn has_extension_in(path: &str, extensions: &[&str]) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        !extension.contains('/')
            && extensions
                .iter()
                .any(|candidate| extension.eq_ignore_ascii_case(candidate))
    })
}

fn is_absolute_path(path: &str) -> bool {
    path.starts_with('/') || path.as_bytes().get(1) == Some(&b':')
}

/// The sorted, unique bundle stems of `changed_paths`: each path relative to the project root,
/// without its package or sidecar extension. Paths outside every content root are dropped; one
/// that may name a directory, a descriptor, or a content root in another case is a reason to walk.
fn targeted_stems<S: ProjectScanner>(
    scanner: &S,
    project_root: &str,
    mounts: &[MountPoint],
    changed_paths: &[String],
) -> Result<Vec<String>, &'static str> {
    use super::scanner::{PACKAGE_EXTENSIONS, SIDECAR_EXTENSIONS};
    let mut stems = std::collections::BTreeSet::new();
    for raw in changed_paths {
        let mut owned = raw.replace('\\', "/");
        if is_absolute_path(&owned) {
            owned = super::catalog::project_relative_path(project_root, &owned);
            if is_absolute_path(&owned) {
                // Outside the project: no content root holds it.
                continue;
            }
        }
        let mut path = owned.as_str();
        while let Some(rest) = path.strip_prefix("./") {
            path = rest;
        }
        if path.is_empty() || path.ends_with('/') {
            return Err("changed_path_is_a_directory");
        }
        if path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err("changed_path_is_not_canonical");
        }
        if has_extension_in(path, &["uproject", "uplugin"]) {
            return Err("descriptor_changed");
        }
        if !mounts
            .iter()
            .any(|mount| path.starts_with(mount.path.as_str()))
        {
            let differently_cased = mounts.iter().any(|mount| {
                path.get(..mount.path.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(&mount.path))
            });
            if differently_cased {
                return Err("changed_path_case_differs");
            }
            let plugins = path
                .get(..8)
                .is_some_and(|head| head.eq_ignore_ascii_case("Plugins/"));
            if plugins && scanner.scope() == IndexScope::ContentAndPlugins {
                return Err("plugin_content_changed");
            }
            continue;
        }
        let asset = has_extension_in(path, PACKAGE_EXTENSIONS)
            || has_extension_in(path, SIDECAR_EXTENSIONS);
        if !asset {
            if scanner.is_ignored_file(project_root, path) {
                continue;
            }
            return Err("changed_path_may_be_a_directory");
        }
        if let Some(stem) = bundle_stem(path) {
            stems.insert(stem.to_owned());
        }
    }
    Ok(stems.into_iter().collect())
}

/// A committed entry of a hinted bundle, copied for comparison.
struct CommittedBundleEntry {
    handle: u32,
    kind: EntryKind,
    size: u64,
    modified_nanos: u64,
    reusable: bool,
}

#[expect(
    clippy::too_many_arguments,
    reason = "a targeted refresh takes the refresh's arguments and its plan"
)]
fn run_targeted_refresh<C: CatalogSnapshot, S: ProjectScanner>(
    catalog: &mut C,
    scanner: &S,
    project_root: &str,
    plan: TargetedPlan,
    listed: Vec<PackageSignature>,
    mounts: Vec<MountPoint>,
    maximum_changes: usize,
    cancellation: &CancellationToken,
    on_progress: &mut dyn FnMut(RefreshProgress),
) -> Result<Vec<RefreshEvent>, CoordinatorError> {
    use std::collections::{BTreeMap, BTreeSet};
    let TargetedPlan { stems, committed } = plan;
    let mut events = vec![RefreshEvent::Started { rebuild: false }];
    let base_generation = catalog.committed_generation();
    // The committed entries of each hinted bundle, read before staging begins.
    let mut prior = BTreeMap::new();
    for stem in &stems {
        checkpoint(cancellation, "read")?;
        catalog.visit_committed_prefix(&format!("{stem}."), &mut |entry| {
            if bundle_stem(entry.relative_path) == Some(stem.as_str()) {
                prior.insert(
                    entry.relative_path.to_owned(),
                    CommittedBundleEntry {
                        handle: entry.handle,
                        kind: entry.kind,
                        size: entry.size,
                        modified_nanos: entry.modified_nanos,
                        reusable: entry.kind == EntryKind::Sidecar
                            || (entry.header_profile_version == Some(INDEX_PROFILE_VERSION)
                                && !entry.header_failure),
                    },
                );
            }
            Ok(())
        })?;
    }
    let stem_set = stems.iter().map(String::as_str).collect::<BTreeSet<_>>();
    let mut on_disk = listed
        .into_iter()
        .filter(|signature| {
            bundle_stem(&signature.relative_path).is_some_and(|stem| stem_set.contains(stem))
        })
        .map(|signature| (signature.relative_path.clone(), signature))
        .collect::<BTreeMap<_, _>>();
    let listed_packages = on_disk
        .values()
        .filter(|signature| signature.kind == EntryKind::Package)
        .count() as u64;
    let mut token = Some(catalog.begin_refresh()?);
    let result = (|| {
        emit_progress(
            &mut events,
            on_progress,
            RefreshPhase::Enumerating,
            0,
            Some(listed_packages),
        );
        emit_progress(
            &mut events,
            on_progress,
            RefreshPhase::Comparing,
            0,
            Some(listed_packages),
        );
        let mut changes = ChangeReport::new(base_generation, maximum_changes);
        let mut replaced = Vec::new();
        let mut changed_package_entries = Vec::new();
        let mut changed_sidecars = Vec::new();
        let (mut package_count, mut map_count) = (committed.package_count, committed.map_count);
        let (mut changed_packages, mut removed_packages) = (0_u64, 0_u64);
        let paths = prior
            .keys()
            .chain(on_disk.keys())
            .cloned()
            .collect::<BTreeSet<_>>();
        for path in paths {
            checkpoint(cancellation, "read")?;
            let before = prior.get(&path);
            if let Some(before) = before
                && before.kind == EntryKind::Package
            {
                package_count = package_count.saturating_sub(1);
                map_count = map_count.saturating_sub(u64::from(is_map_path(&path)));
            }
            let Some(after) = on_disk.remove(&path) else {
                if let Some(before) = before {
                    changes.removed(&path);
                    replaced.push(before.handle);
                    if before.kind == EntryKind::Package {
                        removed_packages += 1;
                    }
                }
                continue;
            };
            if after.kind == EntryKind::Package {
                package_count += 1;
                map_count += u64::from(is_map_path(&path));
            }
            let same = before.is_some_and(|before| {
                before.kind == after.kind
                    && before.size == after.size
                    && before.modified_nanos == after.modified_nanos
            });
            if !same {
                changes.changed(&path);
            }
            if same && before.is_some_and(|before| before.reusable) {
                continue;
            }
            if let Some(before) = before {
                replaced.push(before.handle);
            }
            if after.kind == EntryKind::Sidecar {
                changed_sidecars.push(after);
            } else {
                changed_packages += 1;
                changed_package_entries.push(after);
            }
        }
        replaced.sort_unstable();
        #[expect(
            clippy::expect_used,
            reason = "the token is set above and taken only at commit, after this borrow ends"
        )]
        let staging = token
            .as_ref()
            .expect("staging token present for refresh body");
        catalog.observe_unchanged_except(staging, &replaced)?;
        let mut diagnostics = RefreshDiagnostics::default();
        let changed = changed_package_entries
            .iter()
            .chain(&changed_sidecars)
            .collect::<SignatureArena>();
        let package_rows = (0..changed_package_entries.len() as u32).collect::<Vec<_>>();
        let sidecar_rows =
            (changed_package_entries.len() as u32..changed.len() as u32).collect::<Vec<_>>();
        stage_changes(
            catalog,
            scanner,
            project_root,
            staging,
            &changed,
            &package_rows,
            &sidecar_rows,
            &mounts,
            &mut diagnostics,
            &mut events,
            on_progress,
            cancellation,
        )?;
        emit_progress(
            &mut events,
            on_progress,
            RefreshPhase::Committing,
            package_count,
            Some(package_count),
        );
        let summary = RefreshSummary {
            project_id: committed.project_id.clone(),
            generation: staging.generation,
            package_count,
            map_count,
            changed_packages,
            removed_packages,
            completeness: if diagnostics.kept.is_empty() {
                Completeness::Complete
            } else {
                Completeness::Partial
            },
            diagnostics: diagnostics.kept,
            omitted_diagnostics: diagnostics.omitted,
            mounts,
            inventory_digest: None,
        };
        #[expect(
            clippy::expect_used,
            reason = "the token is set before the refresh body and taken only here or on failure"
        )]
        let staging = token.take().expect("staging token present for commit");
        let changes = changes.finish();
        let summary = commit(catalog, staging, summary, false, &changes)?;
        events.push(RefreshEvent::Completed { summary, changes });
        Ok(events)
    })();
    match result {
        Ok(events) => Ok(events),
        Err(error) => {
            if let Some(staging) = token.take() {
                let _ = catalog.discard_refresh(staging);
            }
            Err(error)
        }
    }
}

/// What a walk reads: changed entries, every header, or changed entries less those a host vouches for.
#[derive(Clone, Copy)]
enum Walk<'a> {
    Refresh,
    Rebuild,
    Import(&'a Vouching),
}

fn run_refresh<C: CatalogSnapshot, S: ProjectScanner>(
    catalog: &mut C,
    scanner: &S,
    project_root: &str,
    walk: Walk<'_>,
    maximum_changes: usize,
    cancellation: &CancellationToken,
    on_progress: &mut dyn FnMut(RefreshProgress),
) -> Result<Vec<RefreshEvent>, CoordinatorError> {
    let rebuild = matches!(walk, Walk::Rebuild);
    let vouching = match walk {
        Walk::Import(vouching) => Some(vouching),
        Walk::Refresh | Walk::Rebuild => None,
    };
    let project_id = project_id_for(project_root, scanner.scope());
    let mut events = vec![RefreshEvent::Started { rebuild }];
    let base_generation = catalog.committed_generation();
    let mut token = Some(catalog.begin_refresh()?);
    let result = (|| {
        checkpoint(cancellation, "discovery")?;
        let mut enumerated = scanner.enumerate(project_root, cancellation)?;
        // Scanners list in path order already; this sorts only when one did not.
        enumerated.sort_by_path();
        let total_packages = (0..enumerated.len())
            .filter(|&row| enumerated.kind(row) == EntryKind::Package)
            .count() as u64;
        emit_progress(
            &mut events,
            on_progress,
            RefreshPhase::Enumerating,
            0,
            Some(total_packages),
        );

        let mut diagnostics = RefreshDiagnostics::default();
        let mut changes = ChangeReport::new(base_generation, maximum_changes);

        emit_progress(
            &mut events,
            on_progress,
            RefreshPhase::Comparing,
            0,
            Some(total_packages),
        );
        let mounts = scanner.mount_points();
        // Compare against the committed entries as the Catalog visits them: nothing committed is
        // copied or held whole.
        let comparison = compare(
            catalog,
            &enumerated,
            vouching,
            &mounts,
            total_packages,
            &mut changes,
            cancellation,
            &mut |completed| {
                emit_progress(
                    &mut events,
                    on_progress,
                    RefreshPhase::Comparing,
                    completed,
                    Some(total_packages),
                );
            },
        )?;
        #[expect(
            clippy::expect_used,
            reason = "the token is set above and taken only at commit, after this borrow ends"
        )]
        let staging = token
            .as_ref()
            .expect("staging token present for refresh body");
        let mut changed_package_entries = Vec::with_capacity(comparison.changed_packages as usize);
        let mut changed_sidecars = Vec::new();
        for (row, reuse) in comparison.reuse.iter().enumerate() {
            match reuse {
                Some(committed_index) if comparison.vouched.get(row) == Some(&true) => catalog
                    .observe_vouched_committed(
                        staging,
                        enumerated.path(row),
                        *committed_index as usize,
                        enumerated.modified_nanos(row),
                    )?,
                Some(committed_index) => catalog.observe_unchanged_committed(
                    staging,
                    enumerated.path(row),
                    *committed_index as usize,
                )?,
                None if enumerated.kind(row) == EntryKind::Sidecar => {
                    changed_sidecars.push(row as u32);
                }
                None => changed_package_entries.push(row as u32),
            }
        }
        stage_changes(
            catalog,
            scanner,
            project_root,
            staging,
            &enumerated,
            &changed_package_entries,
            &changed_sidecars,
            &mounts,
            &mut diagnostics,
            &mut events,
            on_progress,
            cancellation,
        )?;
        // The listing is not needed to commit; give its memory back before the commit's.
        drop((enumerated, changed_package_entries, changed_sidecars));
        emit_progress(
            &mut events,
            on_progress,
            RefreshPhase::Committing,
            total_packages,
            Some(total_packages),
        );
        let summary = RefreshSummary {
            project_id,
            generation: staging.generation,
            package_count: comparison.package_count,
            map_count: comparison.map_count,
            changed_packages: comparison.changed_packages,
            removed_packages: comparison.removed_packages,
            completeness: if diagnostics.kept.is_empty() {
                Completeness::Complete
            } else {
                Completeness::Partial
            },
            diagnostics: diagnostics.kept,
            omitted_diagnostics: diagnostics.omitted,
            mounts,
            inventory_digest: None,
        };
        #[expect(
            clippy::expect_used,
            reason = "the token is set before the refresh body and taken only here or on failure"
        )]
        let staging = token.take().expect("staging token present for commit");
        let changes = changes.finish();
        let summary = commit(catalog, staging, summary, true, &changes)?;
        events.push(RefreshEvent::Completed { summary, changes });
        Ok(events)
    })();

    match result {
        Ok(events) => Ok(events),
        Err(error) => {
            if let Some(staging) = token.take() {
                let _ = catalog.discard_refresh(staging);
            }
            Err(error)
        }
    }
}

/// Reads and stages the changed packages (in path order, with the changed sidecars staged between
/// them), after promising the Catalog that staging follows path order.
#[expect(
    clippy::too_many_arguments,
    reason = "staging needs the scanner, the Catalog, the refresh's reports and its cancellation"
)]
fn stage_changes<C: CatalogSnapshot, S: ProjectScanner>(
    catalog: &mut C,
    scanner: &S,
    project_root: &str,
    staging: &StagingToken,
    signatures: &SignatureArena,
    changed_package_entries: &[u32],
    changed_sidecars: &[u32],
    mounts: &[MountPoint],
    diagnostics: &mut RefreshDiagnostics,
    events: &mut Vec<RefreshEvent>,
    on_progress: &mut dyn FnMut(RefreshProgress),
    cancellation: &CancellationToken,
) -> Result<(), CoordinatorError> {
    let changed_packages = changed_package_entries.len() as u64;
    emit_progress(
        events,
        on_progress,
        RefreshPhase::ReadingHeaders,
        0,
        Some(changed_packages),
    );
    // Header workers prepare evidence for this Catalog as they read it; the coordinator only
    // stages it. Each staged entry follows the previous one in path order, so changed sidecars
    // are staged between the packages around them.
    let preparer = catalog.evidence_preparer(staging)?;
    let preparer = Normalizing(&preparer);
    let mut coordinator_worker = preparer.worker();
    catalog.stage_in_path_order(
        staging,
        &StagingPlan {
            entries: changed_package_entries.len() + changed_sidecars.len(),
            mounts,
        },
    )?;
    let mut sidecars = changed_sidecars.iter().peekable();
    let mut completed_headers = 0_u64;
    scanner.stream_header_evidence(
        project_root,
        signatures,
        changed_package_entries,
        cancellation,
        &preparer,
        &mut |signature, header_result| {
            checkpoint(cancellation, "inspection")?;
            while let Some(&sidecar) = sidecars.next_if(|&&sidecar| {
                signatures
                    .cmp_path(sidecar as usize, &signature.relative_path)
                    .is_lt()
            }) {
                catalog.stage_prepared(staging, &signatures.signature(sidecar as usize), None)?;
            }
            let (staged, header) = stage_with_initial_header(
                scanner,
                project_root,
                signature,
                header_result,
                &preparer,
                &mut coordinator_worker,
                &mut |released| Ok(catalog.release_prepared(staging, released)?),
                cancellation,
                diagnostics,
            )?;
            completed_headers += 1;
            if should_emit_package_progress(completed_headers, changed_packages) {
                emit_progress(
                    events,
                    on_progress,
                    RefreshPhase::ReadingHeaders,
                    completed_headers,
                    Some(changed_packages),
                );
            }
            catalog.stage_prepared(staging, &staged, Some(header))?;
            Ok(())
        },
    )?;
    for &sidecar in sidecars {
        catalog.stage_prepared(staging, &signatures.signature(sidecar as usize), None)?;
    }
    Ok(())
}

/// Commits `summary` and returns it as committed, with the inventory digest the Catalog computed.
fn commit<C: Catalog>(
    catalog: &mut C,
    staging: StagingToken,
    mut summary: RefreshSummary,
    walked: bool,
    changes: &RefreshChanges,
) -> Result<RefreshSummary, CoordinatorError> {
    catalog.committing(&staging, walked);
    catalog.commit_refresh(staging, summary.clone())?;
    catalog.committed_changes(changes);
    if let CatalogStatus::Ready { summary: committed } = catalog.status() {
        summary.inventory_digest = committed.inventory_digest;
    }
    Ok(summary)
}

/// One enumeration compared with the committed entries.
struct Comparison {
    /// For each enumerated entry, the committed entry it reuses unchanged, else `None`.
    reuse: Vec<Option<u32>>,
    /// For each enumerated entry, whether it reuses its committed entry on the host's word (its
    /// modified time differs); empty unless the refresh imports.
    vouched: Vec<bool>,
    package_count: u64,
    map_count: u64,
    changed_packages: u64,
    removed_packages: u64,
}

/// Merges the enumeration with the committed entries (both in path order) as the Catalog visits
/// them: which entries reuse their committed evidence, what changed, and what was removed.
///
/// With `vouching`, an entry is carried when the host vouches for it: same kind and size, not listed
/// as changed, read-only when that is required. Its modified time only decides whether it takes the
/// local one; a matching time never stands in for the host's word. A bundle (a package and its
/// sidecars) is carried whole or not at all: once any of its files is new, gone, listed or differs
/// otherwise, all of it is read again.
#[expect(
    clippy::too_many_arguments,
    reason = "the comparison reports progress and changes and honours cancellation"
)]
fn compare<C: CatalogSnapshot>(
    catalog: &C,
    enumerated: &SignatureArena,
    vouching: Option<&Vouching>,
    mounts: &[MountPoint],
    total_packages: u64,
    changes: &mut ChangeReport,
    cancellation: &CancellationToken,
    on_progress: &mut dyn FnMut(u64),
) -> Result<Comparison, CoordinatorError> {
    // Dependency extraction uses the mounted package name. Portable snapshots carry
    // no source mount table. Only Content/ has the same /Game/ mapping everywhere.
    let mounts_verified = mounts.len() == 1
        || (catalog.committed_inventory_is_local()
            && matches!(catalog.status(), CatalogStatus::Ready { summary } if summary.mounts == mounts));
    let mut comparison = Comparison {
        reuse: Vec::with_capacity(enumerated.len()),
        vouched: if vouching.is_some() {
            Vec::with_capacity(enumerated.len())
        } else {
            Vec::new()
        },
        package_count: 0,
        map_count: 0,
        changed_packages: 0,
        removed_packages: 0,
    };
    // Bundles with a file the host cannot vouch for, by stem hash; carried rows waiting on them.
    let mut tainted = Vec::new();
    let mut pending = Vec::new();
    let mut completed_packages = 0_u64;
    // Records enumerated entry `row` against the committed entry at its path, if there is one.
    let mut observe = |comparison: &mut Comparison,
                       changes: &mut ChangeReport,
                       row: usize,
                       prior: Option<&CommittedEntry<'_>>|
     -> Result<(), CoordinatorError> {
        checkpoint(cancellation, "read")?;
        let kind = enumerated.kind(row);
        let path = enumerated.path(row);
        if kind == EntryKind::Package {
            completed_packages += 1;
        }
        // Entries are paired only with the committed entry at their own path.
        let same_file =
            prior.is_some_and(|prior| prior.kind == kind && prior.size == enumerated.size(row));
        let same_time =
            prior.is_some_and(|prior| prior.modified_nanos == enumerated.modified_nanos(row));
        // An import goes by the host's word, whatever the file's time; a refresh by its time.
        let unchanged = same_file
            && match vouching {
                Some(vouching) => {
                    !vouching.changed.contains(path)
                        && (!vouching.only_read_only || enumerated.read_only(row))
                }
                None => same_time,
            };
        // A changed file differs on disk; a reused profile or a failed read is re-read
        // without counting as a change.
        if !unchanged {
            changes.changed(&path);
            if vouching.is_some() {
                tainted.push(bundle_stem_hash(path));
            }
        }
        let reuse = prior
            .filter(|prior| {
                unchanged
                    && (kind == EntryKind::Sidecar
                        || (prior.header_profile_version == Some(INDEX_PROFILE_VERSION)
                            && !prior.header_failure
                            && (mounts_verified || prior.relative_path.starts_with("Content/"))))
            })
            .map(|prior| prior.handle);
        if reuse.is_none() && kind == EntryKind::Package {
            comparison.changed_packages += 1;
        }
        if vouching.is_some() {
            if reuse.is_some() {
                pending.push(row as u32);
            }
            comparison.vouched.push(reuse.is_some() && !same_time);
        }
        comparison.reuse.push(reuse);
        if kind == EntryKind::Package {
            comparison.package_count += 1;
            if path.ends_with_ignore_ascii_case(".umap") {
                comparison.map_count += 1;
            }
        }
        if should_emit_package_progress(completed_packages, total_packages) {
            on_progress(completed_packages);
        }
        Ok(())
    };
    let mut removed_stems = Vec::new();
    let mut next = 0;
    catalog.visit_committed_entries(&mut |prior| {
        while next < enumerated.len() && enumerated.cmp_path(next, prior.relative_path).is_lt() {
            observe(&mut comparison, changes, next, None)?;
            next += 1;
        }
        let mut present = false;
        while next < enumerated.len() && enumerated.cmp_path(next, prior.relative_path).is_eq() {
            observe(&mut comparison, changes, next, Some(&prior))?;
            present = true;
            next += 1;
        }
        if !present {
            changes.removed(prior.relative_path);
            if prior.kind == EntryKind::Package {
                comparison.removed_packages += 1;
            }
            if vouching.is_some() {
                removed_stems.push(bundle_stem_hash(SplitPath {
                    head: "",
                    tail: prior.relative_path,
                }));
            }
        }
        Ok(())
    })?;
    for row in next..enumerated.len() {
        observe(&mut comparison, changes, row, None)?;
    }
    tainted.extend(removed_stems);
    if !pending.is_empty() && !tainted.is_empty() {
        tainted.sort_unstable();
        tainted.dedup();
        let mut demoted = false;
        for row in pending {
            let row = row as usize;
            let path = enumerated.path(row);
            if tainted.binary_search(&bundle_stem_hash(path)).is_err() {
                continue;
            }
            comparison.vouched[row] = false;
            comparison.reuse[row] = None;
            changes.changed(&path);
            if enumerated.kind(row) == EntryKind::Package {
                comparison.changed_packages += 1;
            }
            demoted = true;
        }
        if demoted {
            changes.sort_changed();
        }
    }
    Ok(comparison)
}

/// Evidence as every Project Index consumer reads it: the current profile, and at most the
/// profile's classes and names. Header workers apply it before preparing evidence.
fn normalize(evidence: &mut HeaderEvidence) {
    evidence.profile_version = INDEX_PROFILE_VERSION;
    evidence.classes.truncate(PROJECT_INDEX_MAX_CLASSES);
    evidence.serialized_names.truncate(PROJECT_INDEX_MAX_NAMES);
}

/// A Catalog's preparer behind [`normalize`].
struct Normalizing<'a, P>(&'a P);

impl<P: EvidencePreparer> EvidencePreparer for Normalizing<'_, P> {
    type Worker = P::Worker;
    type Prepared = P::Prepared;

    fn worker(&self) -> P::Worker {
        self.0.worker()
    }

    fn prepare(&self, worker: &mut P::Worker, mut evidence: HeaderEvidence) -> P::Prepared {
        normalize(&mut evidence);
        self.0.prepare(worker, evidence)
    }
}

/// The signature and prepared evidence to stage for one package: its first observation, or a
/// reread when the package changed while it was read. Observations a reread replaces go to
/// `release`, so their preparer worker's order is kept.
#[expect(
    clippy::too_many_arguments,
    reason = "one package's revalidation needs the scanner, preparer and diagnostics together"
)]
fn stage_with_initial_header<'s, S: ProjectScanner, P: EvidencePreparer>(
    scanner: &S,
    project_root: &str,
    signature: &'s PackageSignature,
    first: Result<HeaderObservation<P::Prepared>, CoordinatorError>,
    preparer: &P,
    worker: &mut P::Worker,
    release: &mut dyn FnMut(P::Prepared) -> Result<(), CoordinatorError>,
    cancellation: &CancellationToken,
    diagnostics: &mut RefreshDiagnostics,
) -> Result<(Cow<'s, PackageSignature>, P::Prepared), CoordinatorError> {
    let mut current = Cow::Borrowed(signature);
    let mut next_header = Some(first);
    for _ in 0..MAX_SIGNATURE_REVALIDATION_ATTEMPTS {
        checkpoint(cancellation, "inspection")?;
        let result = next_header.take().unwrap_or_else(|| {
            scanner
                .read_header_observation(project_root, &current, cancellation)
                .map(|observation| observation.prepare(preparer, worker))
        });
        let (header, revalidated) = match result {
            Ok(HeaderObservation {
                evidence,
                signature,
            }) => (evidence, signature),
            Err(CoordinatorError::Cancelled { message }) => {
                return Err(CoordinatorError::Cancelled { message });
            }
            Err(_) => {
                push_diagnostic(
                    diagnostics,
                    "header_read",
                    format!(
                        "could not read header evidence for {}",
                        current.relative_path
                    ),
                    true,
                );
                let failure = HeaderEvidence {
                    header_data: None,
                    profile_version: INDEX_PROFILE_VERSION,
                    package_name: String::new(),
                    classes: Vec::new(),
                    serialized_names: Vec::new(),
                    dependencies: Vec::new(),
                    failure_code: Some("header_read".to_owned()),
                };
                return Ok((current, preparer.prepare(worker, failure)));
            }
        };
        checkpoint(cancellation, "read")?;
        match revalidated? {
            SignatureCheck::Unchanged => return Ok((current, header)),
            SignatureCheck::Changed(next) => {
                release(header)?;
                current = Cow::Owned(next);
            }
            SignatureCheck::Missing => {
                push_diagnostic(
                    diagnostics,
                    "signature_missing",
                    format!(
                        "package disappeared during header read: {}",
                        current.relative_path
                    ),
                    true,
                );
                return Err(CoordinatorError::Unavailable {
                    message: format!(
                        "package disappeared during header read: {}",
                        signature.relative_path
                    ),
                });
            }
        }
    }
    push_diagnostic(
        diagnostics,
        "signature_unstable",
        format!(
            "package signature kept changing during header read: {}",
            signature.relative_path
        ),
        true,
    );
    Err(CoordinatorError::Unavailable {
        message: format!(
            "package signature kept changing during header read: {}",
            signature.relative_path
        ),
    })
}

/// Changed and removed paths, bounded by the refresh's change limit so a first build of a large
/// project does not hold every path twice. Every change is counted, listed or not.
struct ChangeReport {
    changes: RefreshChanges,
    maximum: usize,
}

impl ChangeReport {
    fn new(base_generation: Option<super::catalog::Generation>, maximum: usize) -> Self {
        Self {
            changes: RefreshChanges {
                base_generation,
                complete: true,
                ..RefreshChanges::default()
            },
            maximum,
        }
    }

    fn changed(&mut self, path: &impl std::fmt::Display) {
        self.changes.total += 1;
        if self.has_room() {
            self.changes.changed.push(path.to_string());
        }
    }

    fn removed(&mut self, path: &str) {
        self.changes.total += 1;
        if self.has_room() {
            self.changes.removed.push(path.to_owned());
        }
    }

    fn has_room(&mut self) -> bool {
        if self.changes.changed.len() + self.changes.removed.len() >= self.maximum {
            self.changes.complete = false;
        }
        self.changes.complete
    }

    /// Puts the changed paths back in path order after some were reported out of it.
    fn sort_changed(&mut self) {
        self.changes.changed.sort_unstable();
    }

    fn finish(mut self) -> RefreshChanges {
        if !self.changes.complete {
            self.changes.changed.clear();
            self.changes.removed.clear();
        }
        self.changes
    }
}

/// The first `PROJECT_INDEX_MAX_DIAGNOSTICS` diagnostics a refresh records, and how many more.
#[derive(Debug, Default)]
struct RefreshDiagnostics {
    kept: Vec<CatalogDiagnostic>,
    omitted: u64,
}

fn push_diagnostic(
    diagnostics: &mut RefreshDiagnostics,
    code: &str,
    message: String,
    retry_safe: bool,
) {
    if diagnostics.kept.len() >= PROJECT_INDEX_MAX_DIAGNOSTICS {
        diagnostics.omitted += 1;
        return;
    }
    diagnostics.kept.push(CatalogDiagnostic {
        code: code.to_owned(),
        message,
        retry_safe,
    });
}

fn emit_progress(
    events: &mut Vec<RefreshEvent>,
    on_progress: &mut dyn FnMut(RefreshProgress),
    phase: RefreshPhase,
    completed_packages: u64,
    total_packages: Option<u64>,
) {
    let progress = RefreshProgress {
        phase,
        completed_packages,
        total_packages,
    };
    on_progress(progress.clone());
    events.push(RefreshEvent::Progress(progress));
}

fn should_emit_package_progress(completed: u64, total: u64) -> bool {
    completed > 0 && (completed == total || completed.is_multiple_of(PROGRESS_PACKAGE_INTERVAL))
}

/// The coordinator is proven through the adapter-neutral Catalog conformance suite. Every storage
/// adapter runs the same suite unchanged, so coordinator tests never name a storage implementation.
#[cfg(test)]
mod tests {
    use super::{PROGRESS_PACKAGE_INTERVAL, should_emit_package_progress};
    use crate::direct_executor::catalog_conformance::catalog_conformance_tests;
    use crate::direct_executor::catalog_memory::MemoryCatalog;

    use crate::direct_executor::import_conformance::import_conformance_tests;

    catalog_conformance_tests!(memory_adapter, MemoryCatalog::new);
    import_conformance_tests!(
        memory_imports,
        MemoryCatalog::new,
        |exporter: &MemoryCatalog, _mounts: &[crate::direct_executor::catalog::MountPoint]| {
            MemoryCatalog::seeded_from(exporter)
        }
    );

    #[test]
    fn worker_signature_error_is_propagated_without_publishing_partial_evidence() {
        use super::*;
        use crate::direct_executor::catalog::PlainEvidence;
        use crate::direct_executor::catalog_conformance::FakeScanner;

        let signature = PackageSignature {
            relative_path: "Content/A.uasset".to_owned(),
            kind: EntryKind::Package,
            size: 1,
            modified_nanos: 1,
        };
        let first = Ok(HeaderObservation {
            evidence: HeaderEvidence {
                header_data: None,
                profile_version: INDEX_PROFILE_VERSION,
                package_name: "/Game/A".to_owned(),
                classes: Vec::new(),
                serialized_names: Vec::new(),
                dependencies: Vec::new(),
                failure_code: None,
            },
            signature: Err(CoordinatorError::Unavailable {
                message: "signature read failed".to_owned(),
            }),
        });
        let scanner = FakeScanner::default();
        let mut diagnostics = RefreshDiagnostics::default();
        let error = stage_with_initial_header(
            &scanner,
            "C:/Fixture",
            &signature,
            first,
            &PlainEvidence,
            &mut (),
            &mut |_| Ok(()),
            &CancellationToken::new(),
            &mut diagnostics,
        )
        .expect_err("signature errors must abort refresh");
        assert_eq!(error.to_string(), "signature read failed");
        assert!(diagnostics.kept.is_empty());
        assert_eq!(diagnostics.omitted, 0);
        assert_eq!(scanner.header_reads.get(), 0);
    }

    #[test]
    fn package_progress_is_bounded_by_fixed_intervals() {
        assert!(!should_emit_package_progress(0, 10_000));
        assert!(!should_emit_package_progress(1, 10_000));
        assert!(should_emit_package_progress(
            PROGRESS_PACKAGE_INTERVAL,
            10_000
        ));
        assert!(should_emit_package_progress(10_000, 10_000));
    }
}
