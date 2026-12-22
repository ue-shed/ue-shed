use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use uasset_inspection::blueprint_classes::blueprint_classes;
use uasset_inspection::blueprint_text::reconcile_blueprint_text;
use uasset_inspection::gather_coverage::{DecodedTextKeys, GatherCoverage, gather_table};
use uasset_inspection::package_header::LeadingHeader;
use uasset_inspection::projection::{
    NamedPropertyFilter, TextAssetProjection, TextureRecord, project_text_export,
    project_texture_asset, text_feature_version_gap,
};
use uasset_inspection::saved_world::{
    SavedWorldPackageFragment, SavedWorldTransform, project_saved_world_package,
    resolve_saved_world_actors,
};
use uasset_inspection::saved_world_wire::saved_world_actor;
use uasset_inspection::text_wire::{
    gather_coverage as gather_coverage_record, text_coverage_gap, text_occurrence,
};
use uasset_inspection::texture_wire::texture_record;
use uasset_parser::HeaderIndex;
use uasset_parser::asset::{AssetDecodeContext, AssetDecodeSession, AssetErrorKind};
use uasset_parser::package::{
    Export, ObjectPath, Package, PackageError, PackageErrorKind, PackageIndex,
};
use uasset_parser::schema::{SchemaProvider, embedded_source_model};

use super::scanner;
use super::{
    Diagnostic, Failure, ProjectionOutput, SavedWorldOutput, ScanOutput, checkpoint,
    scan_diagnostic, scan_failure_code, summary_diagnostics,
};
use crate::cancellation::CancellationToken;
use crate::package_text_columns::{self, Columns, Expected, SnapshotRequest};
use crate::protocol::{Operation, ProjectSelection, Request, ScanDepth, ScanFilters};
use crate::protocol_result::{
    Completeness, ManifestEntryKind, PackageHeaderOutcome, ProjectionStatus, ResultFrame,
    SavedAssetExtractionEvent, SavedAssetHeader, SavedAssetHeaderExport, SavedAssetHeaderPackage,
    SavedAssetManifestEntry, SavedAssetPackageTextEvent, SavedAssetPackageTextRecord,
    SavedAssetProjectionDiagnostic, SavedAssetScanEntry, SavedAssetScanSummary,
    SavedAssetTextExtractionEvent, SavedAssetTextureExtractionEvent, SavedWorld,
    SavedWorldAuthority, SavedWorldContract, SavedWorldContractName, SavedWorldContractVersion,
    SavedWorldDiagnostic, SavedWorldPackageError, SavedWorldSourceKind, SavedWorldSummary,
    ScanSummaryDepth, TextGapCounts,
};
use crate::reader_memory::{self, Stage as MemoryStage};

mod projection_budget;
use projection_budget::JobQueue;

#[cfg(test)]
mod package_header_tests;

const DEFAULT_IN_FLIGHT_PACKAGE_BYTES: u64 = 256 * 1024 * 1024;

const SCHEMA_VERSION: u8 = 8;
const SCAN_CACHE_VERSION: u32 = 3;
const DEFAULT_SAVED_WORLD_MAXIMUM_ASSETS: u64 = 100_000;

#[derive(Clone)]
struct AssetSignature {
    modified_nanos: u64,
    path: PathBuf,
    size: u64,
}

#[derive(Clone, Deserialize, Serialize)]
struct ScanHeaderExport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    class_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    class_path: Option<String>,
    object_path: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct ScanHeaderCacheEntry {
    #[serde(default)]
    header_data: Option<uasset_inspection::package_header::PackageHeaderData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure_code: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    exports: Vec<ScanHeaderExport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    matched_names: Vec<String>,
    matched: bool,
    modified_nanos: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    package_name: String,
    path: String,
    size: u64,
}

#[derive(Deserialize, Serialize)]
struct ScanHeaderCache {
    entries: Vec<ScanHeaderCacheEntry>,
    filters: String,
    schema_version: u8,
    version: u32,
}

struct ScanWorkResult {
    entry: Option<SavedAssetScanEntry>,
    diagnostic: Option<Diagnostic>,
    cache_entry: Option<ScanHeaderCacheEntry>,
    cache_hit: bool,
    failed: bool,
    partial: bool,
    skipped: bool,
}

struct ProjectionWorkResult {
    results: Vec<ResultFrame>,
    diagnostic: Option<Diagnostic>,
    failed: bool,
    partial: bool,
    skipped: bool,
}

struct ProjectionDelivery {
    result: ProjectionWorkResult,
    staged: Vec<StagedPackageTextRecord>,
}

struct StagedPackageTextRecord {
    group: u32,
    line: Vec<u8>,
    path: String,
    columns: Option<Columns>,
}

pub(crate) fn scan(request: &Request) -> Result<ScanOutput, Failure> {
    scan_with_cancellation(request, &CancellationToken::new())
}

pub(crate) fn scan_with_cancellation(
    request: &Request,
    cancellation: &CancellationToken,
) -> Result<ScanOutput, Failure> {
    let Operation::Scan {
        cache_path,
        depth,
        selection,
        filters,
        inventory,
    } = &request.operation
    else {
        return Err(Failure {
            code: "unsupported".to_owned(),
            message: "direct executor expected a scan operation".to_owned(),
            retry_safe: false,
            ..Default::default()
        });
    };
    if cache_path.is_some() && *depth == ScanDepth::Full {
        return Err(Failure {
            code: "invalid_request".to_owned(),
            message: "scan cache requires header depth".to_owned(),
            retry_safe: false,
            ..Default::default()
        });
    }
    checkpoint(cancellation, "discovery")?;
    let roots = resolve_roots(selection, cancellation)?;
    let (asset_paths, sidecar_paths) =
        scanner::discover_paths(&roots, inventory.unwrap_or(false), cancellation)?;
    checkpoint(cancellation, "discovery")?;
    enforce_maximum_assets(request, asset_paths.len())?;
    let inventory_requested = inventory.unwrap_or(false);
    let mut diagnostics = Vec::new();
    let mut inventory_entries = Vec::new();
    let mut inventory_complete = true;
    let asset_signatures =
        if inventory_requested {
            for path in &sidecar_paths {
                match read_asset_signature_with_cancellation(path, cancellation)? {
                    Some(signature) => inventory_entries
                        .push(manifest_entry(&signature, ManifestEntryKind::Sidecar)),
                    None => record_inventory_metadata_failure(
                        path,
                        &mut inventory_complete,
                        &mut diagnostics,
                    ),
                }
            }
            let mut signatures = Vec::with_capacity(asset_paths.len());
            for path in &asset_paths {
                let signature = read_asset_signature_with_cancellation(path, cancellation)?;
                match &signature {
                    Some(signature) => inventory_entries
                        .push(manifest_entry(signature, ManifestEntryKind::Package)),
                    None => record_inventory_metadata_failure(
                        path,
                        &mut inventory_complete,
                        &mut diagnostics,
                    ),
                }
                signatures.push(signature);
            }
            inventory_entries.sort_by(|left, right| left.path.cmp(&right.path));
            checkpoint(cancellation, "read")?;
            Some(signatures)
        } else {
            None
        };

    checkpoint(cancellation, "read")?;
    let cached_entries = load_scan_header_cache(cache_path.as_deref(), filters);
    let cache_was_loaded = cached_entries.is_some();
    let cached_entry_count = cached_entries.as_ref().map_or(0, Vec::len);
    let cached_by_path = cached_entries
        .unwrap_or_default()
        .into_iter()
        .map(|entry| (entry.path.clone(), entry))
        .collect::<BTreeMap<_, _>>();
    checkpoint(cancellation, "read")?;
    let collect_headers = cache_path.is_some() && *depth == ScanDepth::Header;
    let next_path = AtomicUsize::new(0);
    let worker_count = request.limits.concurrency.unwrap_or(4).max(1) as usize;
    let slots = Mutex::new(
        (0..asset_paths.len())
            .map(|_| None::<Result<ScanWorkResult, Failure>>)
            .collect::<Vec<_>>(),
    );
    let paths = &asset_paths;
    let signatures = asset_signatures.as_deref();
    std::thread::scope(|scope| {
        for _ in 0..worker_count.min(asset_paths.len().max(1)) {
            let next_path = &next_path;
            let slots = &slots;
            let cached_by_path = &cached_by_path;
            let cancellation = cancellation.clone();
            scope.spawn(move || {
                loop {
                    if checkpoint(&cancellation, "discovery").is_err() {
                        break;
                    }
                    let index = next_path.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = paths.get(index) else {
                        break;
                    };
                    let signature = match signatures {
                        Some(signatures) => signatures[index].clone(),
                        None => match read_asset_signature_with_cancellation(path, &cancellation) {
                            Ok(signature) => signature,
                            Err(error) => {
                                slots.lock().unwrap_or_else(PoisonError::into_inner)[index] =
                                    Some(Err(error));
                                continue;
                            }
                        },
                    };
                    let result = scan_one_path_with_cancellation(
                        path,
                        signature,
                        depth.clone(),
                        filters,
                        cached_by_path,
                        collect_headers,
                        &cancellation,
                    );
                    slots.lock().unwrap_or_else(PoisonError::into_inner)[index] = Some(result);
                }
            });
        }
    });

    let mut entries = Vec::new();
    let mut cache_entries = Vec::new();
    let mut cache_hits = 0_u64;
    let mut failed_assets = 0_u64;
    let mut partial_assets = 0_u64;
    let mut skipped_assets = 0_u64;
    let results = slots.into_inner().unwrap_or_else(PoisonError::into_inner);
    for result in results.into_iter().flatten() {
        let result = result?;
        checkpoint(cancellation, "inspection")?;
        if result.cache_hit {
            cache_hits += 1;
        }
        if result.failed {
            failed_assets += 1;
        }
        if result.partial {
            partial_assets += 1;
        }
        if result.skipped {
            skipped_assets += 1;
        }
        if let Some(diagnostic) = result.diagnostic {
            diagnostics.push(diagnostic);
        }
        if let Some(entry) = result.entry {
            entries.push(entry);
        }
        if let Some(cache_entry) = result.cache_entry {
            cache_entries.push(cache_entry);
        }
    }

    if collect_headers
        && scan_header_cache_needs_write(
            cache_was_loaded,
            cached_entry_count,
            cached_by_path.len(),
            asset_paths.len(),
            cache_hits,
        )
    {
        checkpoint(cancellation, "emitting")?;
        cache_entries.sort_by(|left, right| left.path.cmp(&right.path));
        if let Err(error) = save_scan_header_cache(cache_path.as_deref(), filters, cache_entries) {
            diagnostics.push(scan_diagnostic(
                "scan_cache_write",
                format!("could not write scan cache: {error}"),
                cache_path.as_deref().unwrap_or_default(),
            ));
        }
        checkpoint(cancellation, "emitting")?;
    }

    let depth = match depth {
        ScanDepth::Header => ScanSummaryDepth::Header,
        ScanDepth::Full => ScanSummaryDepth::Full,
    };
    let summary = SavedAssetScanSummary {
        cache_hits,
        depth,
        diagnostics: summary_diagnostics(&diagnostics),
        emitted_assets: entries.len() as u64,
        failed_assets,
        inventory_complete: Some(inventory_complete),
        inventory_files: Some(if inventory_requested {
            inventory_entries.len() as u64
        } else {
            0
        }),
        partial_assets,
        project_root: selection.project_root.clone(),
        roots: roots
            .iter()
            .map(|root| root.to_string_lossy().into_owned())
            .collect(),
        scanned_assets: asset_paths.len() as u64,
        schema_version: SCHEMA_VERSION,
        skipped_assets,
    };
    let partial = failed_assets > 0
        || partial_assets > 0
        || !inventory_complete
        || diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "scan_cache_write");
    checkpoint(cancellation, "inspection")?;
    Ok(ScanOutput {
        entries,
        inventory: inventory_entries,
        summary,
        diagnostics,
        partial,
    })
}

fn scan_one_path_with_cancellation(
    path: &Path,
    signature: Option<AssetSignature>,
    depth: ScanDepth,
    filters: &ScanFilters,
    cached_by_path: &BTreeMap<String, ScanHeaderCacheEntry>,
    collect_headers: bool,
    cancellation: &CancellationToken,
) -> Result<ScanWorkResult, Failure> {
    checkpoint(cancellation, "read")?;
    let Some(signature) = signature else {
        return Ok(ScanWorkResult {
            entry: None,
            diagnostic: Some(scan_diagnostic(
                "asset_io",
                format!("could not read asset {}", path.display()),
                &path.to_string_lossy(),
            )),
            cache_entry: None,
            cache_hit: false,
            failed: true,
            partial: false,
            skipped: false,
        });
    };
    match depth {
        ScanDepth::Header => {
            let key = signature.path.to_string_lossy().into_owned();
            let (entry, cache_hit) = match cached_by_path.get(&key) {
                Some(entry) if scan_header_entry_matches(entry, &signature) => {
                    (entry.clone(), true)
                }
                _ => (read_scan_header(&signature, filters, cancellation)?, false),
            };
            if let Some(code) = &entry.failure_code {
                return Ok(ScanWorkResult {
                    entry: None,
                    diagnostic: Some(scan_diagnostic(
                        code,
                        format!("could not inspect asset ({code})"),
                        &key,
                    )),
                    cache_entry: collect_headers.then_some(entry),
                    cache_hit,
                    failed: true,
                    partial: false,
                    skipped: false,
                });
            }
            if !entry.matched {
                return Ok(ScanWorkResult {
                    entry: None,
                    diagnostic: None,
                    cache_entry: collect_headers.then_some(entry),
                    cache_hit,
                    failed: false,
                    partial: false,
                    skipped: true,
                });
            }
            let header = header_result(&entry);
            Ok(ScanWorkResult {
                entry: Some(SavedAssetScanEntry::Header {
                    file_bytes: signature.size,
                    header,
                }),
                diagnostic: None,
                cache_entry: collect_headers.then_some(entry),
                cache_hit,
                failed: false,
                partial: false,
                skipped: false,
            })
        }
        ScanDepth::Full => {
            if !filters_empty(filters) {
                match read_package_header(&signature, cancellation) {
                    Ok(package) => {
                        checkpoint(cancellation, "inspection")?;
                        if !package_matches(&package, filters) {
                            return Ok(ScanWorkResult {
                                entry: None,
                                diagnostic: None,
                                cache_entry: None,
                                cache_hit: false,
                                failed: false,
                                partial: false,
                                skipped: true,
                            });
                        }
                        checkpoint(cancellation, "inspection")?;
                    }
                    Err(error) if error.code == "cancelled" => return Err(error),
                    Err(error) => {
                        return Ok(ScanWorkResult {
                            entry: None,
                            diagnostic: Some(scan_diagnostic(
                                &error.code,
                                format!("could not inspect asset ({})", error.code),
                                &signature.path.to_string_lossy(),
                            )),
                            cache_entry: None,
                            cache_hit: false,
                            failed: true,
                            partial: false,
                            skipped: false,
                        });
                    }
                }
            }
            let path_string = signature.path.to_string_lossy().into_owned();
            checkpoint(cancellation, "read")?;
            let bytes = match fast_fs::read_no_atime(path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    return Ok(ScanWorkResult {
                        entry: None,
                        diagnostic: Some(scan_diagnostic(
                            "asset_io",
                            format!("could not read asset {path_string}: {error}"),
                            &path_string,
                        )),
                        cache_entry: None,
                        cache_hit: false,
                        failed: true,
                        partial: false,
                        skipped: false,
                    });
                }
            };
            checkpoint(cancellation, "read")?;
            match super::inspect_bytes_with_cancellation(&path_string, &bytes, cancellation) {
                Ok((inspection, partial)) => Ok(ScanWorkResult {
                    entry: Some(SavedAssetScanEntry::Full {
                        file_bytes: bytes.len() as u64,
                        inspection,
                    }),
                    diagnostic: None,
                    cache_entry: None,
                    cache_hit: false,
                    failed: false,
                    partial,
                    skipped: false,
                }),
                Err(error) if error.code == "cancelled" => Err(error),
                Err(error) => Ok(ScanWorkResult {
                    entry: None,
                    diagnostic: Some(scan_diagnostic(
                        &scan_failure_code(&error.code),
                        format!(
                            "could not inspect asset ({})",
                            scan_failure_code(&error.code)
                        ),
                        &path_string,
                    )),
                    cache_entry: None,
                    cache_hit: false,
                    failed: true,
                    partial: false,
                    skipped: false,
                }),
            }
        }
    }
}

pub(crate) fn extract_text(request: &Request) -> Result<ProjectionOutput, Failure> {
    extract_text_with_cancellation(request, &CancellationToken::new())
}

pub(crate) fn extract_text_with_cancellation(
    request: &Request,
    cancellation: &CancellationToken,
) -> Result<ProjectionOutput, Failure> {
    projection(
        request,
        if matches!(request.operation, Operation::ExtractTextPackages { .. }) {
            ProjectionKind::TextPackages
        } else {
            ProjectionKind::Text
        },
        cancellation,
        None,
    )
}

/// Streams a compact projection (text, package text, texture or asset extraction, chosen by the
/// request's operation) one package at a time instead of collecting it.
pub(crate) fn extract_streaming(
    request: &Request,
    cancellation: &CancellationToken,
    emit: &mut ProjectionSink<'_>,
) -> Result<ProjectionOutput, Failure> {
    let kind = match request.operation {
        Operation::ExtractTextPackages { .. } => ProjectionKind::TextPackages,
        Operation::ExtractTexture { .. } => ProjectionKind::Texture,
        Operation::ExtractAssets { .. } => ProjectionKind::Assets,
        _ => ProjectionKind::Text,
    };
    projection(request, kind, cancellation, Some(emit))
}

pub(crate) enum ProjectionStreamEvent<'a> {
    Progress { completed: u64, total: u64 },
    Result(&'a ResultFrame),
}

type ProjectionSink<'a> =
    dyn for<'event> FnMut(ProjectionStreamEvent<'event>) -> Result<(), Failure> + 'a;

pub(crate) fn extract_texture(request: &Request) -> Result<ProjectionOutput, Failure> {
    projection(
        request,
        ProjectionKind::Texture,
        &CancellationToken::new(),
        None,
    )
}

/// Projection reads parse whole packages; one large package can take a worker for most of a
/// read, so the default uses the machine's cores, with separate input-byte admission. Requests
/// can set both the worker count and the active package-byte budget.
fn default_projection_workers() -> usize {
    // Twelve workers are the fastest count measured whose reader peak stays under 5 GiB on the
    // released project.
    std::thread::available_parallelism().map_or(4, |cores| cores.get().clamp(4, 12))
}

/// Workers for `kind`. Selected-export reads hold at most a header and a few exports each, and
/// wait on opening and reading files far more than they decode, so they run more workers than
/// cores: 24 measured 20% faster than 12 over 37,000 texture packages on 32 cores.
fn projection_workers(kind: ProjectionKind) -> usize {
    if !kind.reads_selected_exports() {
        return default_projection_workers();
    }
    std::thread::available_parallelism().map_or(12, |cores| (cores.get() * 2).clamp(12, 24))
}

#[derive(Clone, Copy)]
enum ProjectionKind {
    Text,
    TextPackages,
    Texture,
    /// v1.28 `extract_assets`: exports of the requested classes as inspection assets.
    Assets,
}

impl ProjectionKind {
    /// Kinds that decode only some exports read a package's header and those exports, never
    /// the bulk data saved after them, so they budget a package by what they read.
    fn reads_selected_exports(self) -> bool {
        matches!(self, Self::Texture | Self::Assets)
    }
}

/// The in-flight budget charged per package by kinds that read only selected exports.
const SELECTED_EXPORTS_BUDGET_BYTES: u64 = 1024 * 1024;

/// A package's bundle signature as the Catalog records it (`bundle_signature`), from its files as
/// they are now: the package, then its `.uexp`, `.ubulk` and `.uptnl` sidecars.
pub(super) fn bundle_signature(path: &Path) -> Result<String, Failure> {
    let mut parts = [None; 4];
    for (part, extension) in
        parts
            .iter_mut()
            .zip([None, Some("uexp"), Some("ubulk"), Some("uptnl")])
    {
        let file = extension.map_or_else(
            || path.to_path_buf(),
            |extension| path.with_extension(extension),
        );
        *part = match std::fs::metadata(&file) {
            Ok(metadata) => Some((metadata.len(), scanner::metadata_modified_nanos(&metadata))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(Failure {
                    code: "io_error".to_owned(),
                    message: format!("{} could not be read: {error}", file.display()),
                    retry_safe: true,
                    ..Default::default()
                });
            }
        };
    }
    Ok(super::catalog::bundle_signature(parts))
}

/// The bytes of a bundle signature's files: the sum of its parts' `size` fields. Only a
/// scheduling estimate, so a size it cannot read counts as 0.
fn signature_bytes(signature: &str) -> u64 {
    signature
        .split(r#"{"size":"#)
        .skip(1)
        .map(|rest| {
            let end = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            rest[..end].parse::<u64>().unwrap_or(0)
        })
        .fold(0, u64::saturating_add)
}

/// The selected packages of planned shards and each one's group, in reading order: shards stay
/// contiguous, so only a few shard builders are open at once, but the shards with the most
/// package bytes come first, and within a shard its largest packages. The longest reads then
/// start early instead of finishing last while the other workers idle. Ties keep plan order.
/// Each shard snapshot sorts its packages by path, so this order changes no snapshot.
fn heaviest_first(shards: &[(u32, Vec<Expected>)]) -> (Vec<String>, Vec<u32>) {
    let mut order = shards
        .iter()
        .map(|(group, expected)| {
            let mut selected = expected
                .iter()
                .filter(|entry| entry.selected)
                .map(|entry| (signature_bytes(&entry.signature), entry))
                .collect::<Vec<_>>();
            selected.sort_by_key(|&(bytes, _)| std::cmp::Reverse(bytes));
            let total = selected
                .iter()
                .fold(0, |total: u64, &(bytes, _)| total.saturating_add(bytes));
            (total, *group, selected)
        })
        .collect::<Vec<_>>();
    order.sort_by_key(|&(total, _, _)| std::cmp::Reverse(total));
    order
        .into_iter()
        .flat_map(|(_, group, selected)| {
            selected
                .into_iter()
                .map(move |(_, entry)| (entry.path.clone(), group))
        })
        .unzip()
}

/// A staging request that names a plan file, as the request listing its shards' entries and
/// selected paths would: the reader reads them from the file `plan_packages` wrote.
fn planned_staging(
    selection: &crate::protocol::ProjectSelection,
    staging: &crate::protocol::PackageTextStaging,
    snapshots: &crate::package_text_columns::SnapshotRequest,
    file: &str,
) -> Result<
    (
        crate::protocol::ProjectSelection,
        crate::protocol::PackageTextStaging,
    ),
    Failure,
> {
    let shards =
        game_text_index::package_text_plan::read_plan_file(Path::new(file), &snapshots.groups)
            .map_err(|error| Failure {
                code: "invalid_request".to_owned(),
                message: format!("The package-text plan could not be read: {error}"),
                retry_safe: false,
                ..Default::default()
            })?;
    let (paths, groups) = heaviest_first(&shards);
    let mut request = snapshots.clone();
    request.plan_file = None;
    request.groups = Vec::new();
    request.shards = shards
        .into_iter()
        .map(
            |(group, expected)| game_text_index::package_text_contract::PackageTextShard {
                group,
                expected,
            },
        )
        .collect();
    Ok((
        crate::protocol::ProjectSelection {
            paths: Some(paths),
            project_root: selection.project_root.clone(),
        },
        crate::protocol::PackageTextStaging {
            directory: staging.directory.clone(),
            groups,
            snapshots: Some(request),
        },
    ))
}

fn projection(
    request: &Request,
    kind: ProjectionKind,
    cancellation: &CancellationToken,
    mut emit: Option<&mut ProjectionSink<'_>>,
) -> Result<ProjectionOutput, Failure> {
    let _measure = game_text_index::scan_timings::Request::new("extract_text_packages");
    let _span = game_text_index::scan_timings::Span::new("extract.coordinator");
    let (selection, staging) = match (&request.operation, kind) {
        (Operation::ExtractText { selection }, ProjectionKind::Text)
        | (Operation::ExtractTexture { selection }, ProjectionKind::Texture)
        | (Operation::ExtractAssets { selection, .. }, ProjectionKind::Assets) => (selection, None),
        (Operation::ExtractTextPackages { selection, staging }, ProjectionKind::TextPackages) => {
            (selection, staging.as_ref())
        }
        _ => {
            return Err(Failure {
                code: "unsupported".to_owned(),
                message: "direct executor expected a compact extraction operation".to_owned(),
                retry_safe: false,
                ..Default::default()
            });
        }
    };
    let planned;
    let from_plan_file;
    let (selection, staging) = match staging {
        Some(staging)
            if let Some(snapshots) = &staging.snapshots
                && let Some(file) = &snapshots.plan_file =>
        {
            planned = planned_staging(selection, staging, snapshots, file)?;
            from_plan_file = true;
            (&planned.0, Some(&planned.1))
        }
        _ => {
            from_plan_file = false;
            (selection, staging)
        }
    };
    if let Some(staging) = staging
        && let Some(snapshots) = &staging.snapshots
        && (!snapshots.record_files.is_empty() || !snapshots.records.is_empty())
    {
        return replay_package_snapshots(
            request,
            selection,
            staging,
            snapshots,
            cancellation,
            emit,
        );
    }
    checkpoint(cancellation, "discovery")?;
    let memory_probe = reader_memory::Probe::new(staging.is_some());
    let worker_count = request
        .limits
        .concurrency
        .map_or_else(|| projection_workers(kind), |count| count.max(1) as usize);
    let property_filter = match &request.operation {
        Operation::ExtractAssets {
            properties: Some(properties),
            ..
        } => Some(NamedPropertyFilter::new(properties.iter().cloned())),
        _ => None,
    };
    let filters = match &request.operation {
        Operation::ExtractAssets { classes, .. } => ScanFilters {
            class_name_suffixes: None,
            class_prefixes: None,
            classes: Some(classes.clone()),
            names: None,
        },
        _ => projection_filters(kind, selection.paths.is_none()),
    };
    let (roots, paths, listed_sizes) = if from_plan_file
        && let Some(planned_paths) = &selection.paths
        && planned_paths.iter().all(|rel| {
            let p = Path::new(rel);
            !p.is_absolute()
                && p.components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                && scanner::is_package_path(p)
        }) {
        // Canonicalize every planned package in parallel against the project root (rejecting
        // symlinks or junctions that escape it) while keeping exact shard-grouped order from the
        // plan so at most a few shards stay live in RAM.
        let resolved = resolve_planned_package_paths(
            selection,
            cancellation,
            if emit.is_some() { worker_count } else { 1 },
        )?;
        let roots = resolved.clone();
        (roots, resolved, None)
    } else if selection.paths.is_none()
        && staging.is_none()
        && let Some(paths) = super::indexed_selection::indexed_candidates(
            &selection.project_root,
            &filters,
            cancellation,
        )?
    {
        // A Project Index already in the cache names the packages a header scan would find.
        (
            vec![Path::new(&selection.project_root).join("Content")],
            paths,
            None,
        )
    } else {
        let roots = if emit.is_some() {
            resolve_roots_with_concurrency(selection, cancellation, worker_count)?
        } else {
            resolve_roots(selection, cancellation)?
        };
        let _span = game_text_index::scan_timings::Span::new("extract.discovery");
        let (paths, sizes) = scanner::discover_files(&roots, false, cancellation)?
            .packages
            .into_iter()
            .map(|file| (file.path, file.size))
            .unzip::<_, _, Vec<_>, Vec<_>>();
        (roots, paths, Some(sizes))
    };
    let staging_groups = staging
        .map(|staging| PackageTextGroups::new(staging, &roots, Path::new(&selection.project_root)))
        .transpose()?;
    let mut stager = staging.map(PackageTextStager::new).transpose()?;
    checkpoint(cancellation, "discovery")?;
    enforce_maximum_assets(request, paths.len())?;
    memory_probe.configure(&paths, || {
        let path_storage = |paths: &[PathBuf]| paths.iter().map(|p| p.capacity()).sum::<usize>();
        [
            selection.paths.as_ref().map_or(0, |paths| {
                (paths.capacity() * std::mem::size_of::<String>()
                    + paths.iter().map(String::capacity).sum::<usize>()) as u64
            }),
            (roots.capacity() * std::mem::size_of::<PathBuf>() + path_storage(&roots)) as u64,
            (paths.capacity() * std::mem::size_of::<PathBuf>() + path_storage(&paths)) as u64,
            staging_groups.as_ref().map_or(0, |groups| {
                (groups.groups.capacity() * std::mem::size_of::<(PathBuf, u32)>()
                    + groups
                        .groups
                        .iter()
                        .map(|(p, _)| p.capacity())
                        .sum::<usize>()) as u64
            }),
        ]
    });
    if let Some(emit) = &mut emit {
        emit(ProjectionStreamEvent::Progress {
            completed: 0,
            total: paths.len() as u64,
        })?;
    }
    let delivery_order = if stager.is_some() {
        // Staged records name their own group, so their results need no path order.
        DeliveryOrder::AsFinished
    } else if emit.is_some() {
        // Streamed results leave memory as they are consumed; reading far ahead would hold them.
        DeliveryOrder::ByPath
    } else {
        // Collected results all stay until the end, so no worker waits for a slow package.
        DeliveryOrder::ByPathReadingOn
    };
    let mut results = Vec::new();
    let mut diagnostics = Vec::new();
    let mut emitted_assets = 0_u64;
    let mut failed_assets = 0_u64;
    let mut partial_assets = 0_u64;
    let mut skipped_assets = 0_u64;
    let mut completed_assets = 0_u64;
    let work = |index: usize| {
        let memory_job = memory_probe.job(index);
        let result = if let Some(groups) = &staging_groups
            && filters_empty(&filters)
            && let Some((_, expected)) = groups.expected.get(&paths[index])
        {
            project_one_staged_path(&paths[index], expected, kind, cancellation)?
        } else {
            // A staged package is read as the Catalog recorded it, and is still so once decoded.
            if let Some(groups) = &staging_groups {
                groups.verify(&paths[index])?;
            }
            let result = project_one_path(
                &paths[index],
                kind,
                &filters,
                property_filter.as_ref(),
                cancellation,
            )?;
            if let Some(groups) = &staging_groups {
                groups.verify(&paths[index])?;
            }
            result
        };
        reader_memory::checkpoint(MemoryStage::Serialize);
        let delivery = match &staging_groups {
            Some(groups) => groups.prepare(&paths[index], result),
            None => Ok(ProjectionDelivery {
                result,
                staged: Vec::new(),
            }),
        };
        if let Ok(delivery) = &delivery {
            memory_job.ready(|| {
                delivery
                    .staged
                    .iter()
                    .fold((0, 0), |(bytes, capacity), record| {
                        (
                            bytes
                                + record.line.len() as u64
                                + record
                                    .columns
                                    .as_ref()
                                    .map_or(0, |c| c.resident_bytes() as u64),
                            capacity
                                + record.line.capacity() as u64
                                + record
                                    .columns
                                    .as_ref()
                                    .map_or(0, |c| c.resident_bytes() as u64),
                        )
                    })
            });
        }
        delivery
    };
    let total_paths = paths.len() as u64;
    let emit_batch = |batch: Vec<ResultFrame>,
                      emit: &mut Option<&mut ProjectionSink<'_>>,
                      results: &mut Vec<ResultFrame>,
                      completed_assets: &mut u64|
     -> Result<(), Failure> {
        if let Some(emit) = emit.as_deref_mut() {
            for result in &batch {
                let _span = game_text_index::scan_timings::Span::new("extract.emit");
                emit(ProjectionStreamEvent::Result(result))?;
            }
            *completed_assets += 1;
            if completed_assets.is_multiple_of(128) || *completed_assets == total_paths {
                emit(ProjectionStreamEvent::Progress {
                    completed: *completed_assets,
                    total: total_paths,
                })?;
            }
        } else {
            results.extend(batch);
        }
        Ok(())
    };
    let mut consume = |index: usize, delivery: Result<ProjectionDelivery, Failure>| {
        let _memory_consume = memory_probe.consume(index);
        let _span = game_text_index::scan_timings::Span::new("extract.consume");
        let ProjectionDelivery { result, staged } = delivery?;
        checkpoint(cancellation, "inspection")?;
        if result.diagnostic.is_some() {
            failed_assets += u64::from(result.failed);
        }
        if result.partial {
            partial_assets += 1;
        }
        if result.skipped {
            skipped_assets += 1;
        }
        if result.diagnostic.is_some() {
            diagnostics.extend(result.diagnostic);
        } else if !result.results.is_empty() {
            emitted_assets += 1;
        }
        if let Some(stager) = &mut stager {
            let mut frames = Some(result.results);
            let mut ready = Vec::new();
            for record in staged {
                let payload = frames.take().unwrap_or_default();
                let outcome = stager.write(record, payload)?;
                if let Some(now) = outcome.now {
                    frames = Some(now);
                }
                ready.extend(outcome.completed);
            }
            if let Some(now) = frames {
                emit_batch(now, &mut emit, &mut results, &mut completed_assets)?;
            }
            for batch in ready {
                emit_batch(batch, &mut emit, &mut results, &mut completed_assets)?;
            }
        } else {
            emit_batch(
                result.results,
                &mut emit,
                &mut results,
                &mut completed_assets,
            )?;
        }
        Ok(())
    };
    let package_sizes = {
        let _span = game_text_index::scan_timings::Span::new("extract.budget_inventory");
        paths
            .iter()
            .enumerate()
            .map(|(index, path)| {
                checkpoint(cancellation, "discovery")?;
                if let Some(groups) = &staging_groups
                    && let Some(size) = groups.expected_size(path)
                {
                    return Ok(size);
                }
                if kind.reads_selected_exports() {
                    return Ok(SELECTED_EXPORTS_BUDGET_BYTES);
                }
                if let Some(size) = listed_sizes.as_ref().and_then(|sizes| sizes[index]) {
                    return Ok(size);
                }
                // Unknown sizes reserve the largest size and keep the worker's read diagnostic.
                Ok(fs::metadata(path).map_or_else(
                    |_| {
                        game_text_index::scan_timings::count("extract.budget_unknown_sizes", 1);
                        u64::MAX
                    },
                    |metadata| metadata.len(),
                ))
            })
            .collect::<Result<Vec<_>, Failure>>()?
    };
    project_paths_bounded(
        &package_sizes,
        worker_count,
        request
            .limits
            .maximum_in_flight_package_bytes
            .unwrap_or(DEFAULT_IN_FLIGHT_PACKAGE_BYTES),
        cancellation,
        delivery_order,
        &work,
        &mut consume,
    )?;
    if let Some(stager) = stager {
        for batch in stager.finish()? {
            emit_batch(batch, &mut emit, &mut results, &mut completed_assets)?;
        }
    }
    let depth = match kind {
        ProjectionKind::Text | ProjectionKind::TextPackages => ScanSummaryDepth::Text,
        ProjectionKind::Texture => ScanSummaryDepth::Texture,
        ProjectionKind::Assets => ScanSummaryDepth::Assets,
    };
    let summary = SavedAssetScanSummary {
        cache_hits: 0,
        depth,
        diagnostics: summary_diagnostics(&diagnostics),
        emitted_assets,
        failed_assets,
        inventory_complete: Some(false),
        inventory_files: Some(0),
        partial_assets,
        project_root: selection.project_root.clone(),
        roots: roots
            .iter()
            .map(|root| root.to_string_lossy().into_owned())
            .collect(),
        scanned_assets: paths.len() as u64,
        schema_version: SCHEMA_VERSION,
        skipped_assets,
    };
    let summary_result = match kind {
        ProjectionKind::TextPackages => ResultFrame::ExtractTextPackages {
            event: SavedAssetPackageTextEvent::Summary {
                summary: summary.clone(),
            },
        },
        ProjectionKind::Text => ResultFrame::ExtractText {
            event: SavedAssetTextExtractionEvent::TextSummary {
                summary: summary.clone(),
            },
        },
        ProjectionKind::Texture => ResultFrame::ExtractTexture {
            event: SavedAssetTextureExtractionEvent::TextureSummary {
                summary: summary.clone(),
            },
        },
        ProjectionKind::Assets => ResultFrame::ExtractAssets {
            event: SavedAssetExtractionEvent::AssetSummary {
                summary: summary.clone(),
            },
        },
    };
    results.push(summary_result);
    checkpoint(cancellation, "inspection")?;
    let partial = failed_assets > 0 || partial_assets > 0;
    Ok(ProjectionOutput {
        results,
        summary,
        diagnostics,
        partial,
    })
}

fn replay_package_snapshots(
    request: &Request,
    selection: &ProjectSelection,
    staging: &crate::protocol::PackageTextStaging,
    snapshots: &SnapshotRequest,
    cancellation: &CancellationToken,
    mut emit: Option<&mut ProjectionSink<'_>>,
) -> Result<ProjectionOutput, Failure> {
    use std::io::{BufRead, Read};
    let _span = game_text_index::scan_timings::Span::new("extract.replay");
    let root = Path::new(&selection.project_root);
    let mut shards =
        package_text_columns::shards::Shards::new(Path::new(&staging.directory), root, snapshots)
            .map_err(|e| staging_failure(e.to_string()))?;
    let expected = shards.expected.clone();
    let weights = snapshots
        .record_files
        .iter()
        .map(|file| fs::metadata(file).map_or(u64::MAX, |m| m.len()))
        .chain(snapshots.records.iter().map(|record| record.len() as u64))
        .collect::<Vec<_>>();
    let convert = |line: &str| -> Result<Option<StagedPackageTextRecord>, Failure> {
        checkpoint(cancellation, "package conversion")?;
        if line.len() > MAX_STAGED_PACKAGE_TEXT_BYTES {
            return Err(staging_failure("package record exceeds its bound".into()));
        }
        let stored: package_text_columns::Stored = game_text_index::wtf8::parse_json_as(line)
            .map_err(|e| staging_failure(e.to_string()))?;
        // Retained records hold scalar views; the inventory holds raw paths and signatures.
        let (group, entry) = game_text_index::wtf8::Wtf8Buf::from_view(&stored.path)
            .to_utf8()
            .ok()
            .and_then(|path| expected.get(&root.join(path)))
            .ok_or_else(|| staging_failure("unexpected retained package".into()))?;
        let evidence_path = match &stored.evidence {
            package_text_columns::Evidence::Package { record, .. } => &record.path,
            package_text_columns::Evidence::NotGatherable { path }
            | package_text_columns::Evidence::Error { path, .. } => path,
        };
        if stored.signature
            != game_text_index::wtf8::Wtf8Buf::from_utf8(&entry.signature).into_view()
            || stored.path != *evidence_path
            || entry.selected
                == matches!(
                    stored.evidence,
                    package_text_columns::Evidence::NotGatherable { .. }
                )
        {
            return Err(staging_failure(
                "Cold records differ from their signature/header inventory.".into(),
            ));
        }
        if !entry.selected {
            return Ok(None);
        }
        let mut columns = Columns::new().map_err(|e| staging_failure(e.to_string()))?;
        columns
            .feed(stored, &snapshots.rules)
            .map_err(|e| staging_failure(e.to_string()))?;
        Ok(Some(StagedPackageTextRecord {
            group: *group,
            path: entry.path.clone(),
            columns: Some(columns),
            line: Vec::new(),
        }))
    };
    let work = |index: usize| -> Result<Vec<StagedPackageTextRecord>, Failure> {
        if index >= snapshots.record_files.len() {
            return Ok(
                convert(&snapshots.records[index - snapshots.record_files.len()])?
                    .into_iter()
                    .collect(),
            );
        }
        let file = fs::File::open(&snapshots.record_files[index])
            .map_err(|e| staging_failure(e.to_string()))?;
        let mut reader = io::BufReader::new(file);
        let mut bytes = Vec::new();
        let mut converted = Vec::new();
        loop {
            bytes.clear();
            let read = reader
                .by_ref()
                .take(MAX_STAGED_PACKAGE_TEXT_BYTES as u64 + 2)
                .read_until(b'\n', &mut bytes)
                .map_err(|e| staging_failure(e.to_string()))?;
            if read == 0 {
                break;
            }
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| staging_failure(e.to_string()))?
                .trim_end_matches(['\r', '\n']);
            if !text.is_empty()
                && let Some(record) = convert(text)?
            {
                converted.push(record);
            }
        }
        Ok(converted)
    };
    let mut completed = 0_u64;
    let total = expected.values().filter(|(_, e)| e.selected).count() as u64;
    let mut results = Vec::new();
    let emit_replay_frame = |frame: ResultFrame,
                             emit: &mut Option<&mut ProjectionSink<'_>>,
                             results: &mut Vec<ResultFrame>,
                             completed: &mut u64|
     -> Result<(), Failure> {
        if let Some(emit) = emit.as_deref_mut() {
            emit(ProjectionStreamEvent::Result(&frame))?;
        } else {
            results.push(frame);
        }
        *completed += 1;
        if let Some(emit) = emit.as_deref_mut()
            && (completed.is_multiple_of(128) || *completed == total)
        {
            emit(ProjectionStreamEvent::Progress {
                completed: *completed,
                total,
            })?;
        }
        Ok(())
    };
    project_paths_bounded(
        &weights,
        request
            .limits
            .concurrency
            .map_or_else(default_projection_workers, |v| v as usize),
        request
            .limits
            .maximum_in_flight_package_bytes
            .unwrap_or(DEFAULT_IN_FLIGHT_PACKAGE_BYTES),
        cancellation,
        DeliveryOrder::AsFinished,
        &work,
        &mut |_, records| {
            for record in records? {
                let frame = ResultFrame::StagedTextPackage {
                    path: root.join(&record.path).to_string_lossy().into_owned(),
                    group: record.group,
                    bytes: 0,
                };
                let (now, ready) = shards
                    .add_deferred(
                        record.group,
                        record.path,
                        record
                            .columns
                            .ok_or_else(|| staging_failure("missing package columns".into()))?,
                        frame,
                    )
                    .map_err(|e| staging_failure(e.to_string()))?;
                if let Some(frame) = now {
                    emit_replay_frame(frame, &mut emit, &mut results, &mut completed)?;
                }
                for frame in ready {
                    emit_replay_frame(frame, &mut emit, &mut results, &mut completed)?;
                }
            }
            Ok(())
        },
    )?;
    for frame in shards
        .finish()
        .map_err(|e| staging_failure(e.to_string()))?
    {
        emit_replay_frame(frame, &mut emit, &mut results, &mut completed)?;
    }
    let summary = SavedAssetScanSummary {
        cache_hits: 0,
        depth: ScanSummaryDepth::Text,
        diagnostics: Vec::new(),
        emitted_assets: completed,
        failed_assets: 0,
        inventory_complete: Some(false),
        inventory_files: Some(0),
        partial_assets: 0,
        project_root: selection.project_root.clone(),
        roots: Vec::new(),
        scanned_assets: completed,
        schema_version: SCHEMA_VERSION,
        skipped_assets: 0,
    };
    results.push(ResultFrame::ExtractTextPackages {
        event: SavedAssetPackageTextEvent::Summary {
            summary: summary.clone(),
        },
    });
    Ok(ProjectionOutput {
        results,
        summary,
        diagnostics: Vec::new(),
        partial: false,
    })
}

struct PackageTextGroups {
    groups: Vec<(PathBuf, u32)>,
    /// Each requested path's group, for the packages requested by path.
    exact: std::collections::HashMap<PathBuf, u32>,
    snapshots: Option<SnapshotRequest>,
    expected: BTreeMap<PathBuf, (u32, Expected)>,
}

impl PackageTextGroups {
    fn new(
        staging: &crate::protocol::PackageTextStaging,
        roots: &[PathBuf],
        project_root: &Path,
    ) -> Result<Self, Failure> {
        if roots.len() != staging.groups.len() {
            return Err(staging_failure(
                "staging needs one group for each requested path".into(),
            ));
        }
        Ok(Self {
            snapshots: staging.snapshots.clone(),
            expected: staging
                .snapshots
                .iter()
                .flat_map(|s| &s.shards)
                .flat_map(|s| {
                    s.expected
                        .iter()
                        .filter(|e| e.selected)
                        .map(move |e| (project_root.join(&e.path), (s.group, e.clone())))
                })
                .collect(),
            groups: roots
                .iter()
                .cloned()
                .zip(staging.groups.iter().copied())
                .collect(),
            exact: roots
                .iter()
                .cloned()
                .zip(staging.groups.iter().copied())
                .collect(),
        })
    }

    /// Parses the primary `.uasset`/`.umap` byte size directly from the expected bundle signature
    /// (`[{"size":12345,...`), avoiding a single-threaded `fs::metadata` pass over every package.
    fn expected_size(&self, path: &Path) -> Option<u64> {
        let (_, expected) = self.expected.get(path)?;
        let rest = expected.signature.strip_prefix(r#"[{"size":"#)?;
        let end = rest.find(|c: char| !c.is_ascii_digit())?;
        rest[..end].parse::<u64>().ok()
    }

    /// Fails when a staged package's bundle differs from its inventory signature: the package
    /// or a sidecar changed since the Catalog recorded it.
    fn verify(&self, path: &Path) -> Result<(), Failure> {
        let Some((_, expected)) = self.expected.get(path) else {
            return Ok(());
        };
        let _span = game_text_index::scan_timings::Span::new("extract.verify");
        if bundle_signature(path)? == expected.signature {
            return Ok(());
        }
        Err(Failure {
            code: "package_changed".to_owned(),
            message: format!(
                "Package or sidecar changed while reading {}.",
                expected.path
            ),
            retry_safe: true,
            ..Default::default()
        })
    }

    /// The group of the requested path the package was discovered from: the path itself, or
    /// the requested directory containing it.
    fn group(&self, path: &Path) -> Result<u32, Failure> {
        self.exact
            .get(path)
            .copied()
            .or_else(|| {
                self.groups
                    .iter()
                    .find(|(root, _)| path.starts_with(root))
                    .map(|(_, group)| *group)
            })
            .ok_or_else(|| staging_failure(format!("{} has no staging group", path.display())))
    }

    fn prepare(
        &self,
        path: &Path,
        mut result: ProjectionWorkResult,
    ) -> Result<ProjectionDelivery, Failure> {
        let _span = game_text_index::scan_timings::Span::new("extract.serialize");
        let mut staged = Vec::new();
        for frame in &mut result.results {
            if let ResultFrame::ExtractTextPackages { event } = frame {
                let record_path = match event {
                    SavedAssetPackageTextEvent::Package { record } => record.path.clone(),
                    SavedAssetPackageTextEvent::Error { path, .. } => path.clone(),
                    SavedAssetPackageTextEvent::Summary { .. } => continue,
                };
                let group = self.group(path)?;
                if let Some(snapshots) = &self.snapshots {
                    let (expected_group, expected) = self
                        .expected
                        .get(path)
                        .ok_or_else(|| staging_failure("unexpected package".into()))?;
                    if *expected_group != group {
                        return Err(staging_failure(
                            "package group differs from inventory".into(),
                        ));
                    }
                    let original = std::mem::replace(
                        frame,
                        ResultFrame::StagedTextPackage {
                            path: record_path,
                            group,
                            bytes: 0,
                        },
                    );
                    let ResultFrame::ExtractTextPackages { event } = original else {
                        unreachable!("matched package frame");
                    };
                    let stored = package_text_columns::native_stored(
                        event,
                        &expected.path,
                        &expected.signature,
                    )
                    .ok_or_else(|| staging_failure("unexpected summary".into()))?;
                    let mut columns = Columns::new().map_err(|e| staging_failure(e.to_string()))?;
                    columns
                        .feed(stored, &snapshots.rules)
                        .map_err(|e| staging_failure(e.to_string()))?;
                    staged.push(StagedPackageTextRecord {
                        group,
                        path: expected.path.clone(),
                        columns: Some(columns),
                        line: Vec::new(),
                    });
                    continue;
                }
                let mut line = serde_json::to_vec(event).map_err(|error| {
                    staging_failure(format!("could not serialize a record: {error}"))
                })?;
                if line.len() > MAX_STAGED_PACKAGE_TEXT_BYTES {
                    return Err(Failure {
                        code: "resource_limit".to_owned(),
                        message: format!(
                            "{record_path} has more package text than one record can hold"
                        ),
                        retry_safe: false,
                        ..Default::default()
                    });
                }
                line.push(b'\n');
                game_text_index::scan_timings::count("extract.staging_bytes", line.len() as u64);
                *frame = ResultFrame::StagedTextPackage {
                    path: record_path,
                    group,
                    bytes: line.len() as u64,
                };
                staged.push(StagedPackageTextRecord {
                    group,
                    line,
                    path: String::new(),
                    columns: None,
                });
            }
        }
        Ok(ProjectionDelivery { result, staged })
    }
}

struct StagedWriteOutcome {
    now: Option<Vec<ResultFrame>>,
    completed: Vec<Vec<ResultFrame>>,
}

/// Workers prepare each v1.19 JSON line and its result; only this coordinator appends files.
struct PackageTextStager {
    directory: PathBuf,
    files: BTreeMap<u32, io::BufWriter<fs::File>>,
    snapshots: Option<package_text_columns::shards::Shards<Vec<ResultFrame>>>,
}

impl PackageTextStager {
    fn new(staging: &crate::protocol::PackageTextStaging) -> Result<Self, Failure> {
        let snapshots = staging
            .snapshots
            .as_ref()
            .map(|s| {
                package_text_columns::shards::Shards::new_without_expected(
                    Path::new(&staging.directory),
                    s,
                )
            })
            .transpose()
            .map_err(|e| staging_failure(e.to_string()))?;
        Ok(Self {
            directory: PathBuf::from(&staging.directory),
            files: BTreeMap::new(),
            snapshots,
        })
    }
    fn write(
        &mut self,
        record: StagedPackageTextRecord,
        frames: Vec<ResultFrame>,
    ) -> Result<StagedWriteOutcome, Failure> {
        if let Some(columns) = record.columns {
            let (now, completed) = self
                .snapshots
                .as_mut()
                .ok_or_else(|| staging_failure("missing shard builder".into()))?
                .add_deferred(record.group, record.path, columns, frames)
                .map_err(|e| staging_failure(e.to_string()))?;
            return Ok(StagedWriteOutcome { now, completed });
        }
        let _span = game_text_index::scan_timings::Span::new("extract.staging");
        let file = match self.files.entry(record.group) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(self.directory.join(format!("{}.ndjson", record.group)))
                    .map_err(|error| {
                        staging_failure(format!("could not create a staging file: {error}"))
                    })?;
                entry.insert(io::BufWriter::with_capacity(16 * 1024, file))
            }
        };
        file.write_all(&record.line)
            .map_err(|error| staging_failure(format!("could not write a staging file: {error}")))?;
        reader_memory::writers(
            self.files
                .values()
                .map(|file| (file.buffer().len(), file.capacity())),
        );
        Ok(StagedWriteOutcome {
            now: Some(frames),
            completed: Vec::new(),
        })
    }

    fn finish(self) -> Result<Vec<Vec<ResultFrame>>, Failure> {
        if let Some(snapshots) = self.snapshots {
            return snapshots
                .finish()
                .map_err(|e| staging_failure(e.to_string()));
        }
        let _span = game_text_index::scan_timings::Span::new("extract.staging_flush");
        for (_, mut file) in self.files {
            file.flush().map_err(|error| {
                staging_failure(format!("could not write a staging file: {error}"))
            })?;
        }
        reader_memory::writers(std::iter::empty());
        Ok(Vec::new())
    }
}

/// The same bound as a streamed package-text frame.
const MAX_STAGED_PACKAGE_TEXT_BYTES: usize = 64 * 1024 * 1024;

fn staging_failure(message: String) -> Failure {
    Failure {
        code: "staging".to_owned(),
        message,
        retry_safe: true,
        ..Default::default()
    }
}

/// The order [`project_paths_bounded`] hands results over in.
#[derive(Clone, Copy)]
enum DeliveryOrder {
    /// Each result as it is finished: a slow package delays only its own.
    AsFinished,
    /// Path order. A slow package also holds back the packages read after it, so finished
    /// results waiting for it stay within the jobs in flight.
    ByPath,
    /// Path order, reading on past a slow package: any number of finished results wait for it.
    ByPathReadingOn,
}

/// Jobs per worker in flight when reading on. Most packages are skipped after a short header read,
/// and a worker must not run out before the next one is scheduled; a worker looking for a job that
/// fits the byte budget searches no further than these.
const READING_ON_JOBS: usize = 16;

/// At most two jobs per worker in flight ([`READING_ON_JOBS`] when reading on), refilled before
/// consumption: when a result is finished, or for [`DeliveryOrder::ByPath`] when the next one
/// leaves the reorder buffer.
fn project_paths_bounded<T: Send>(
    package_sizes: &[u64],
    worker_count: usize,
    maximum_bytes: u64,
    cancellation: &CancellationToken,
    order: DeliveryOrder,
    work: &(impl Fn(usize) -> Result<T, Failure> + Sync),
    consume: &mut dyn FnMut(usize, Result<T, Failure>) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let path_count = package_sizes.len();
    let worker_count = worker_count.min(path_count.max(1));
    let window = worker_count
        * match order {
            DeliveryOrder::AsFinished | DeliveryOrder::ByPath => 2,
            DeliveryOrder::ByPathReadingOn => READING_ON_JOBS,
        };
    let jobs = JobQueue::new(package_sizes, maximum_bytes, window);
    let (finished, receive_result) = mpsc::sync_channel(window);
    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let jobs = &jobs;
            let finished = finished.clone();
            scope.spawn(move || {
                let _span = game_text_index::scan_timings::Span::new("extract.worker");
                loop {
                    let admitted = match jobs.take(cancellation) {
                        Ok(Some(admitted)) => admitted,
                        Ok(None) | Err(_) => break,
                    };
                    let index = admitted.index;
                    let result = checkpoint(cancellation, "inspection").and_then(|()| work(index));
                    drop(admitted);
                    let _send = game_text_index::scan_timings::Span::new("extract.send_wait");
                    if finished.send((index, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(finished);
        // Ensure waiting workers are released before scoped joins even if `consume` panics.
        struct CloseOnDrop<'a, 'b, U> {
            jobs: &'a JobQueue<'b>,
            receive_result: mpsc::Receiver<(usize, Result<U, Failure>)>,
        }
        impl<U> Drop for CloseOnDrop<'_, '_, U> {
            fn drop(&mut self) {
                self.jobs.close();
            }
        }
        let close_guard = CloseOnDrop {
            jobs: &jobs,
            receive_result,
        };
        let receive_result = &close_guard.receive_result;
        let result = (|| {
            let mut scheduled = 0;
            let mut schedule_next = || {
                if scheduled < path_count {
                    reader_memory::scheduled(scheduled);
                    jobs.push(scheduled);
                    scheduled += 1;
                }
            };
            for _ in 0..window {
                schedule_next();
            }
            let mut pending = BTreeMap::new();
            let mut next = 0;
            for _ in 0..path_count {
                checkpoint(cancellation, "inspection")?;
                let (index, result) = receive_projection_result(receive_result, cancellation)?;
                if !matches!(order, DeliveryOrder::ByPath) {
                    schedule_next();
                }
                if matches!(order, DeliveryOrder::AsFinished) {
                    consume(index, result)?;
                    continue;
                }
                pending.insert(index, result);
                while let Some(result) = pending.remove(&next) {
                    if matches!(order, DeliveryOrder::ByPath) {
                        schedule_next();
                    }
                    consume(next, result)?;
                    next += 1;
                }
            }
            Ok(())
        })();
        drop(close_guard);
        result
    })
}

fn receive_projection_result<T>(
    receiver: &mpsc::Receiver<T>,
    cancellation: &CancellationToken,
) -> Result<T, Failure> {
    loop {
        checkpoint(cancellation, "inspection")?;
        match receiver.recv_timeout(std::time::Duration::from_millis(20)) {
            Ok(result) => return Ok(result),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                checkpoint(cancellation, "inspection")?;
                return Err(workers_stopped());
            }
        }
    }
}

const EXTRACT_SCRATCH_RETAIN_BYTES: usize = 4 * 1024 * 1024;

thread_local! {
    /// Worker-local read buffer for staged package extraction; oversized buffers (> 4 MiB) are
    /// released immediately after the package finishes so peak RAM stays bounded.
    static EXTRACT_SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn package_changed_failure(expected: &Expected) -> Failure {
    Failure {
        code: "package_changed".to_owned(),
        message: format!(
            "Package or sidecar changed while reading {}.",
            expected.path
        ),
        retry_safe: true,
        ..Default::default()
    }
}

/// Reads and projects one staged package with a single open: verifies the open file's
/// size and mtime before and after reading (catching in-place mutation during the read), reuses
/// a bounded thread-local read buffer, and verifies the live bundle at `path` after projection
/// so atomic replacements during extraction fail with `package_changed`.
fn project_one_staged_path(
    path: &Path,
    expected: &Expected,
    kind: ProjectionKind,
    cancellation: &CancellationToken,
) -> Result<ProjectionWorkResult, Failure> {
    project_one_staged_path_with_hook(path, expected, kind, cancellation, || Ok(()))
}

fn project_one_staged_path_with_hook(
    path: &Path,
    expected: &Expected,
    kind: ProjectionKind,
    cancellation: &CancellationToken,
    after_read: impl FnOnce() -> Result<(), Failure>,
) -> Result<ProjectionWorkResult, Failure> {
    let mut measured_package = game_text_index::scan_timings::PackageTimer::new();
    let _span = game_text_index::scan_timings::Span::new("extract.package");
    let path_string = path.to_string_lossy().into_owned();
    checkpoint(cancellation, "read")?;
    let read_span = game_text_index::scan_timings::Span::new("extract.read");
    let mut file = match fast_fs::open_read_no_atime(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(package_changed_failure(expected));
        }
        Err(error) => {
            return Ok(ProjectionWorkResult {
                results: Vec::new(),
                diagnostic: Some(scan_diagnostic(
                    "asset_io",
                    format!("could not read asset {path_string}: {error}"),
                    &path_string,
                )),
                failed: true,
                partial: false,
                skipped: false,
            });
        }
    };
    let pre_meta = file.metadata().map_err(|error| Failure {
        code: "asset_io".to_owned(),
        message: format!("could not inspect bundle file {}: {error}", path.display()),
        retry_safe: true,
        ..Default::default()
    })?;
    let pre_stamp = (pre_meta.len(), scanner::metadata_modified_nanos(&pre_meta));
    let expected_prefix_matches = {
        let primary_sig = super::catalog::bundle_signature([Some(pre_stamp), None, None, None]);
        let primary_part = primary_sig
            .strip_suffix(",null,null,null]")
            .unwrap_or(&primary_sig);
        expected.signature.starts_with(primary_part)
    };
    if !expected_prefix_matches {
        return Err(package_changed_failure(expected));
    }
    let result = EXTRACT_SCRATCH.with_borrow_mut(|bytes| {
        bytes.clear();
        if let Ok(len) = usize::try_from(pre_stamp.0)
            && bytes.capacity() < len
        {
            bytes.reserve(len - bytes.len());
        }
        let read_result = std::io::Read::read_to_end(&mut file, bytes);
        if let Err(error) = read_result {
            if bytes.capacity() > EXTRACT_SCRATCH_RETAIN_BYTES {
                *bytes = Vec::new();
            }
            return Ok(ProjectionWorkResult {
                results: Vec::new(),
                diagnostic: Some(scan_diagnostic(
                    "asset_io",
                    format!("could not read asset {path_string}: {error}"),
                    &path_string,
                )),
                failed: true,
                partial: false,
                skipped: false,
            });
        }
        let post_meta = match file.metadata() {
            Ok(meta) => meta,
            Err(error) => {
                if bytes.capacity() > EXTRACT_SCRATCH_RETAIN_BYTES {
                    *bytes = Vec::new();
                }
                return Err(Failure {
                    code: "asset_io".to_owned(),
                    message: format!("could not inspect bundle file {}: {error}", path.display()),
                    retry_safe: true,
                    ..Default::default()
                });
            }
        };
        drop(file);
        drop(read_span);
        let post_stamp = (
            post_meta.len(),
            scanner::metadata_modified_nanos(&post_meta),
        );
        if post_stamp != pre_stamp {
            if bytes.capacity() > EXTRACT_SCRATCH_RETAIN_BYTES {
                *bytes = Vec::new();
            }
            return Err(package_changed_failure(expected));
        }
        if let Err(error) = after_read() {
            if bytes.capacity() > EXTRACT_SCRATCH_RETAIN_BYTES {
                *bytes = Vec::new();
            }
            return Err(error);
        }
        let _memory_read = reader_memory::read_buffer(bytes.capacity());
        reader_memory::checkpoint(MemoryStage::Parse);
        measured_package.bytes = bytes.len() as u64;
        game_text_index::scan_timings::count("extract.packages", 1);
        game_text_index::scan_timings::count("extract.read_bytes", bytes.len() as u64);
        let projected = (|| {
            checkpoint(cancellation, "read")?;
            checkpoint(cancellation, "parsing")?;
            let parse_span = game_text_index::scan_timings::Span::new("extract.parse");
            let package = match Package::parse(bytes) {
                Ok(package) => package,
                Err(error) => {
                    let code = package_error_code(&error);
                    return Ok(ProjectionWorkResult {
                        results: Vec::new(),
                        diagnostic: Some(scan_diagnostic(
                            code,
                            format!("could not inspect asset ({code})"),
                            &path_string,
                        )),
                        failed: true,
                        partial: false,
                        skipped: false,
                    });
                }
            };
            drop(parse_span);
            reader_memory::checkpoint(MemoryStage::Decode);
            if game_text_index::scan_timings::enabled() {
                let class = owning_asset_class(&package, &path_string);
                measured_package.kind = match class.as_deref().and_then(|s| s.rsplit('.').next()) {
                    Some("DataTable") => "DataTable",
                    Some("StringTable") => "StringTable",
                    Some("Blueprint") => "Blueprint",
                    Some("WidgetBlueprint") => "WidgetBlueprint",
                    Some("World") => "World",
                    _ => "Other",
                };
            }
            let file_bytes = bytes.len() as u64;
            project_parsed_package(kind, path_string, bytes, file_bytes, &package, cancellation)
        })();
        if bytes.capacity() > EXTRACT_SCRATCH_RETAIN_BYTES {
            *bytes = Vec::new();
        }
        let projected = projected?;
        {
            let _span = game_text_index::scan_timings::Span::new("extract.verify");
            if bundle_signature(path)? != expected.signature {
                return Err(package_changed_failure(expected));
            }
        }
        Ok(projected)
    });
    reader_memory::checkpoint(MemoryStage::Release);
    result
}

fn project_one_path(
    path: &Path,
    kind: ProjectionKind,
    filters: &ScanFilters,
    property_filter: Option<&NamedPropertyFilter>,
    cancellation: &CancellationToken,
) -> Result<ProjectionWorkResult, Failure> {
    if kind.reads_selected_exports() {
        return project_selected_exports(path, kind, filters, property_filter, cancellation);
    }
    let path_string = path.to_string_lossy().into_owned();
    let _span = game_text_index::scan_timings::Span::new("extract.package");
    checkpoint(cancellation, "read")?;
    if filters_empty(filters) {
        let read_span = game_text_index::scan_timings::Span::new("extract.read");
        return match fast_fs::read_no_atime(path) {
            Ok(bytes) => {
                drop(read_span);
                let _memory_read = reader_memory::read_buffer(bytes.capacity());
                project_package_bytes(kind, path_string, &bytes, cancellation)
            }
            Err(error) => {
                let message = format!("could not read asset {path_string}: {error}");
                Ok(failed_projection("asset_io", message, &path_string))
            }
        };
    }
    EXTRACT_SCRATCH.with_borrow_mut(|scratch| {
        let result = (|| {
            let filter_span = game_text_index::scan_timings::Span::new("extract.filter");
            let opened = scanner::open_if_header(path, scratch, cancellation, |index| {
                header_matches(index, filters)
            });
            drop(filter_span);
            let (mut file, bytes_read, file_len) = match opened {
                Ok(Some(opened)) => opened,
                Ok(None) => return Ok(skipped_projection()),
                Err(error) if error.code == "cancelled" => return Err(error),
                Err(error) => {
                    let message = format!("could not inspect asset ({})", error.code);
                    return Ok(failed_projection(&error.code, message, &path_string));
                }
            };
            checkpoint(cancellation, "read")?;
            let read_span = game_text_index::scan_timings::Span::new("extract.read");
            let read = scanner::read_package_prefix(&mut file, scratch, bytes_read, file_len);
            drop(read_span);
            drop(file);
            if let Err(error) = read {
                let message = format!("could not read asset {path_string}: {}", error.message);
                return Ok(failed_projection("asset_io", message, &path_string));
            }
            let _memory_read = reader_memory::read_buffer(scratch.capacity());
            project_package_bytes(kind, path_string, &scratch[..file_len], cancellation)
        })();
        if scratch.capacity() > EXTRACT_SCRATCH_RETAIN_BYTES {
            *scratch = Vec::new();
        }
        result
    })
}

/// Parses a whole package that has been read, and projects it.
fn project_package_bytes(
    kind: ProjectionKind,
    path_string: String,
    bytes: &[u8],
    cancellation: &CancellationToken,
) -> Result<ProjectionWorkResult, Failure> {
    let mut measured_package = game_text_index::scan_timings::PackageTimer::new();
    let file_bytes = bytes.len() as u64;
    reader_memory::checkpoint(MemoryStage::Parse);
    measured_package.bytes = file_bytes;
    game_text_index::scan_timings::count("extract.packages", 1);
    game_text_index::scan_timings::count("extract.read_bytes", file_bytes);
    checkpoint(cancellation, "read")?;
    checkpoint(cancellation, "parsing")?;
    let parse_span = game_text_index::scan_timings::Span::new("extract.parse");
    let package = match Package::parse(bytes) {
        Ok(package) => package,
        Err(error) => {
            let code = package_error_code(&error);
            let message = format!("could not inspect asset ({code})");
            return Ok(failed_projection(code, message, &path_string));
        }
    };
    drop(parse_span);
    reader_memory::checkpoint(MemoryStage::Decode);
    if game_text_index::scan_timings::enabled() {
        let class = owning_asset_class(&package, &path_string);
        measured_package.kind = match class.as_deref().and_then(|s| s.rsplit('.').next()) {
            Some("DataTable") => "DataTable",
            Some("StringTable") => "StringTable",
            Some("Blueprint") => "Blueprint",
            Some("WidgetBlueprint") => "WidgetBlueprint",
            Some("World") => "World",
            _ => "Other",
        };
    }
    let result =
        project_parsed_package(kind, path_string, bytes, file_bytes, &package, cancellation);
    reader_memory::checkpoint(MemoryStage::Release);
    result
}

fn failed_projection(code: &str, message: String, path: &str) -> ProjectionWorkResult {
    ProjectionWorkResult {
        results: Vec::new(),
        diagnostic: Some(scan_diagnostic(code, message, path)),
        failed: true,
        partial: false,
        skipped: false,
    }
}

/// A package the request's filters leave out.
fn skipped_projection() -> ProjectionWorkResult {
    ProjectionWorkResult {
        results: Vec::new(),
        diagnostic: None,
        failed: false,
        partial: false,
        skipped: true,
    }
}

/// Projects a package from its header and the exports `kind` decodes: the read stops at the
/// end of the last of them, so bulk data saved after the exports (texture pixels, for example)
/// is never read. A package `filters` does not match is skipped after its header.
fn project_selected_exports(
    path: &Path,
    kind: ProjectionKind,
    filters: &ScanFilters,
    property_filter: Option<&NamedPropertyFilter>,
    cancellation: &CancellationToken,
) -> Result<ProjectionWorkResult, Failure> {
    let _span = game_text_index::scan_timings::Span::new("extract.package");
    let path_string = path.to_string_lossy().into_owned();
    let failed = |code: &str, message: String| failed_projection(code, message, &path_string);
    EXTRACT_SCRATCH.with_borrow_mut(|scratch| {
        let result = (|| {
            let opened = scanner::open_and_parse_header_if(path, scratch, cancellation, |index| {
                header_matches(index, filters)
            });
            let (package, mut file, bytes_read, file_len) = match opened {
                Ok(Some(opened)) => opened,
                Ok(None) => return Ok(skipped_projection()),
                Err(error) if error.code == "cancelled" => return Err(error),
                Err(error) => {
                    let message = format!("could not inspect asset ({})", error.code);
                    return Ok(failed(&error.code, message));
                }
            };
            checkpoint(cancellation, "inspection")?;
            if !filters_empty(filters) && !package_matches(&package, filters) {
                return Ok(skipped_projection());
            }
            let end = package
                .exports
                .iter()
                .filter(|export| selected_export(kind, filters, export))
                .map(|export| {
                    export
                        .serial_offset
                        .get()
                        .saturating_add(export.serial_size)
                })
                .max()
                .map_or(0, |end| usize::try_from(end).unwrap_or(usize::MAX))
                .min(file_len);
            checkpoint(cancellation, "read")?;
            if let Err(error) = scanner::read_package_prefix(&mut file, scratch, bytes_read, end) {
                let message = format!("could not read asset {path_string}: {}", error.message);
                return Ok(failed("asset_io", message));
            }
            drop(file);
            let bytes = &scratch[..bytes_read.max(end)];
            let _memory_read = reader_memory::read_buffer(bytes.len());
            game_text_index::scan_timings::count("extract.packages", 1);
            game_text_index::scan_timings::count("extract.read_bytes", bytes.len() as u64);
            checkpoint(cancellation, "parsing")?;
            reader_memory::checkpoint(MemoryStage::Decode);
            let result = match kind {
                ProjectionKind::Assets => project_package_assets(
                    path_string.clone(),
                    bytes,
                    file_len as u64,
                    &package,
                    filters,
                    property_filter,
                    cancellation,
                ),
                _ => project_parsed_package(
                    kind,
                    path_string.clone(),
                    bytes,
                    file_len as u64,
                    &package,
                    cancellation,
                ),
            };
            reader_memory::checkpoint(MemoryStage::Release);
            result
        })();
        if scratch.capacity() > EXTRACT_SCRATCH_RETAIN_BYTES {
            *scratch = Vec::new();
        }
        result
    })
}

/// Whether `kind` decodes `export`: Texture2D for textures, the requested classes for assets.
fn selected_export(kind: ProjectionKind, filters: &ScanFilters, export: &Export) -> bool {
    let Some(class_path) = export.class_path.as_ref() else {
        return false;
    };
    match kind {
        ProjectionKind::Texture => {
            class_path.as_str() == uasset_inspection::projection::TEXTURE2D_CLASS
        }
        ProjectionKind::Assets => filters
            .classes
            .as_deref()
            .unwrap_or_default()
            .iter()
            .any(|filter| class_filter_matches(filter, class_path.as_str())),
        ProjectionKind::Text | ProjectionKind::TextPackages => true,
    }
}

/// One parsed package's text events, projected as the shard staging projects them, and whether
/// the read was partial. Points read revisions this way.
pub(crate) fn package_text_events(
    path: &str,
    bytes: &[u8],
    package: &Package,
) -> Result<(Vec<SavedAssetPackageTextEvent>, bool), Failure> {
    let result = project_parsed_package(
        ProjectionKind::TextPackages,
        path.to_owned(),
        bytes,
        bytes.len() as u64,
        package,
        &CancellationToken::new(),
    )?;
    let events = result
        .results
        .into_iter()
        .filter_map(|frame| match frame {
            ResultFrame::ExtractTextPackages { event } => Some(event),
            _ => None,
        })
        .collect();
    Ok((events, result.partial))
}

fn project_parsed_package(
    kind: ProjectionKind,
    path_string: String,
    bytes: &[u8],
    file_bytes: u64,
    package: &Package,
    cancellation: &CancellationToken,
) -> Result<ProjectionWorkResult, Failure> {
    let _span = game_text_index::scan_timings::Span::new("extract.text");
    checkpoint(cancellation, "parsing")?;
    checkpoint(cancellation, "inspection")?;
    if let ProjectionKind::Assets = kind {
        // Asset packages decode through their request's classes (project_selected_exports).
        return Err(Failure::new(
            "contract",
            "asset extraction needs its requested classes",
            false,
        ));
    }
    let context = AssetDecodeContext {
        property_filter: match kind {
            ProjectionKind::Text | ProjectionKind::TextPackages => {
                Some(&uasset_inspection::projection::TextDecodeFilter)
            }
            ProjectionKind::Texture | ProjectionKind::Assets => None,
        },
        source: bytes,
        package,
        schemas: embedded_source_model(),
    };
    let mut results = Vec::new();
    let mut diagnostics = Vec::new();
    let mut occurrence_count = 0_u64;
    let mut coverage_gap_count = 0_u64;
    let mut text_gap_count = 0_u64;
    let mut texture_count = 0_u64;
    let mut record = SavedAssetPackageTextRecord {
        file_bytes,
        path: path_string.clone(),
        package_name: Some(package.summary.package_name.clone()),
        asset_class: owning_asset_class(package, &path_string),
        schema_version: 1,
        status: ProjectionStatus::Complete,
        decode_errors: 0,
        occurrences: Vec::new(),
        gap_counts: TextGapCounts::default(),
        text_gap_counts: Some(TextGapCounts::default()),
        gap_samples: Vec::new(),
        gather_coverage: None,
        blueprint_classes: Vec::new(),
    };
    let mut decoded_keys = DecodedTextKeys::default();
    let mut graph_text_incomplete = false;
    let mut text_projection = TextAssetProjection {
        occurrences: Vec::new(),
        coverage_gaps: Vec::new(),
    };
    let mut decoder = AssetDecodeSession::new(&context);
    for export in &package.exports {
        checkpoint(cancellation, "parsing")?;
        if matches!(kind, ProjectionKind::Texture)
            && export.class_path.as_ref().is_none_or(|class_path| {
                class_path.as_str() != uasset_inspection::projection::TEXTURE2D_CLASS
            })
        {
            continue;
        }
        checkpoint(cancellation, "inspection")?;
        let decoded = {
            let _span = game_text_index::scan_timings::Span::new("extract.decode");
            decoder.decode(export)
        };
        reader_memory::checkpoint(MemoryStage::Project);
        match decoded {
            Ok(Some(asset)) => match kind {
                ProjectionKind::Text | ProjectionKind::TextPackages => {
                    if matches!(kind, ProjectionKind::TextPackages)
                        && let Some(classes) = blueprint_classes(package, &asset)
                    {
                        record.blueprint_classes.push(classes);
                    }
                    let projection = project_text_export(package, export, &asset);
                    graph_text_incomplete |= projection
                        .coverage_gaps
                        .iter()
                        .any(|gap| gap.is_graph_pin_gap());
                    checkpoint(cancellation, "inspection")?;
                    decoded_keys.record(&projection.occurrences);
                    occurrence_count += projection.occurrences.len() as u64;
                    coverage_gap_count += projection.coverage_gaps.len() as u64;
                    text_gap_count += projection
                        .coverage_gaps
                        .iter()
                        .filter(|gap| gap.may_contain_text)
                        .count() as u64;
                    text_projection.occurrences.extend(projection.occurrences);
                    text_projection
                        .coverage_gaps
                        .extend(projection.coverage_gaps);
                }
                ProjectionKind::Texture | ProjectionKind::Assets => {
                    if let Some(record) = project_texture_asset(package, &asset, file_bytes) {
                        checkpoint(cancellation, "inspection")?;
                        texture_count += 1;
                        results.push(texture_record_result(&path_string, record));
                    }
                }
            },
            Ok(None) => {}
            Err(error) => {
                if matches!(kind, ProjectionKind::Text | ProjectionKind::TextPackages)
                    && let Some(gap) = text_feature_version_gap(&context, export, &error)
                {
                    graph_text_incomplete |= gap.is_graph_pin_gap();
                    coverage_gap_count += 1;
                    text_gap_count += u64::from(gap.may_contain_text);
                    text_projection.coverage_gaps.push(gap);
                }
                diagnostics.push(projection_diagnostic(export, error.kind(), error.message()))
            }
        }
        reader_memory::checkpoint(MemoryStage::Decode);
    }
    reader_memory::checkpoint(MemoryStage::Project);
    checkpoint(cancellation, "inspection")?;
    reconcile_blueprint_text(&mut text_projection.occurrences);
    if matches!(kind, ProjectionKind::TextPackages) {
        record.occurrences = text_projection
            .occurrences
            .into_iter()
            .map(text_occurrence)
            .collect();
        for gap in text_projection.coverage_gaps {
            record.push_gap(text_coverage_gap(gap));
        }
    } else if matches!(kind, ProjectionKind::Text) {
        results.extend(text_results(&path_string, file_bytes, text_projection));
    }
    // Undecoded properties rarely hold text. When the package's own gather table can be read,
    // text coverage is partial only if a runtime entry from that table was not decoded.
    let table = matches!(kind, ProjectionKind::Text | ProjectionKind::TextPackages)
        .then(|| {
            gather_table(bytes, package, &path_string, &decoded_keys)
                .ok()
                .flatten()
        })
        .flatten();
    // Package records carry each text's editor-only bit from the same table (v1.11).
    if let Some(table) = &table {
        for occurrence in &mut record.occurrences {
            occurrence.record_gather_audience(&table.audience);
        }
    }
    let gather = table.map(|table| table.coverage);
    let partial = graph_text_incomplete
        || text_coverage_partial(gather.as_ref(), !diagnostics.is_empty(), text_gap_count);
    record.gather_coverage = gather.map(gather_coverage_record);
    match kind {
        ProjectionKind::TextPackages => {
            record.status = if partial {
                ProjectionStatus::Partial
            } else {
                ProjectionStatus::Complete
            };
            record.decode_errors = diagnostics.len() as u64;
            results.push(ResultFrame::ExtractTextPackages {
                event: SavedAssetPackageTextEvent::Package { record },
            });
        }
        ProjectionKind::Text => results.push(ResultFrame::ExtractText {
            event: SavedAssetTextExtractionEvent::TextPackage {
                file_bytes,
                path: path_string,
                schema_version: 1,
                status: if partial {
                    ProjectionStatus::Partial
                } else {
                    ProjectionStatus::Complete
                },
                diagnostics,
                occurrences: occurrence_count,
                coverage_gaps: coverage_gap_count,
            },
        }),
        ProjectionKind::Texture | ProjectionKind::Assets => {
            results.push(ResultFrame::ExtractTexture {
                event: SavedAssetTextureExtractionEvent::TexturePackage {
                    file_bytes,
                    path: path_string,
                    schema_version: 1,
                    status: if partial {
                        ProjectionStatus::Partial
                    } else {
                        ProjectionStatus::Complete
                    },
                    diagnostics,
                    records: texture_count,
                },
            })
        }
    }
    Ok(ProjectionWorkResult {
        results,
        diagnostic: None,
        failed: false,
        partial,
        skipped: false,
    })
}

/// One package's exports of the requested classes as an inspection (v1.28 `extract_assets`).
/// `bytes` may end after the last of them; decode failures make the package partial.
fn project_package_assets(
    path_string: String,
    bytes: &[u8],
    file_bytes: u64,
    package: &Package,
    filters: &ScanFilters,
    property_filter: Option<&NamedPropertyFilter>,
    cancellation: &CancellationToken,
) -> Result<ProjectionWorkResult, Failure> {
    let select = |export: &Export| selected_export(ProjectionKind::Assets, filters, export);
    let (inspection, partial) =
        uasset_inspection::saved_inspection::inspect_package_exports_with_checkpoint(
            &path_string,
            bytes,
            package,
            &|stage| {
                checkpoint(cancellation, stage).map_err(|error| {
                    uasset_inspection::saved_inspection::InspectionError::new(
                        error.code,
                        error.message,
                        error.retry_safe,
                    )
                })
            },
            &select,
            property_filter.map(|filter| filter as &dyn uasset_parser::asset::PropertyDecodeFilter),
        )
        .map_err(|error| Failure::new(error.code, error.message, error.retry_safe))?;
    Ok(ProjectionWorkResult {
        results: vec![ResultFrame::ExtractAssets {
            event: SavedAssetExtractionEvent::AssetPackage {
                file_bytes,
                inspection: Box::new(inspection),
            },
        }],
        diagnostic: None,
        failed: false,
        partial,
        skipped: false,
    })
}

fn text_results(path: &str, file_bytes: u64, projection: TextAssetProjection) -> Vec<ResultFrame> {
    let mut results = Vec::new();
    for occurrence in projection.occurrences {
        results.push(ResultFrame::ExtractText {
            event: SavedAssetTextExtractionEvent::TextOccurrence {
                schema_version: 1,
                path: path.to_owned(),
                file_bytes,
                occurrence: text_occurrence(occurrence),
            },
        });
    }
    for gap in projection.coverage_gaps {
        results.push(ResultFrame::ExtractText {
            event: SavedAssetTextExtractionEvent::TextCoverageGap {
                schema_version: 1,
                path: path.to_owned(),
                coverage_gap: text_coverage_gap(gap),
            },
        });
    }
    results
}

fn texture_record_result(path: &str, record: TextureRecord) -> ResultFrame {
    ResultFrame::ExtractTexture {
        event: SavedAssetTextureExtractionEvent::TextureRecord {
            schema_version: 1,
            path: path.to_owned(),
            record: texture_record(record),
        },
    }
}

fn projection_diagnostic(
    export: &uasset_parser::package::Export,
    kind: AssetErrorKind,
    message: &str,
) -> SavedAssetProjectionDiagnostic {
    SavedAssetProjectionDiagnostic {
        object_path: export.object_path.to_string(),
        class_path: export.class_path.as_ref().map(ToString::to_string),
        code: projection_error_kind(kind),
        message: message.to_owned(),
    }
}

fn projection_error_kind(
    kind: AssetErrorKind,
) -> crate::protocol_result::SavedAssetDecodeErrorKind {
    match kind {
        AssetErrorKind::MalformedData => {
            crate::protocol_result::SavedAssetDecodeErrorKind::MalformedData
        }
        AssetErrorKind::ResourceLimit => {
            crate::protocol_result::SavedAssetDecodeErrorKind::ResourceLimit
        }
        AssetErrorKind::UnsupportedFormat => {
            crate::protocol_result::SavedAssetDecodeErrorKind::UnsupportedFormat
        }
        AssetErrorKind::UnsupportedVersion => {
            crate::protocol_result::SavedAssetDecodeErrorKind::UnsupportedVersion
        }
        AssetErrorKind::UnsupportedCapability => {
            crate::protocol_result::SavedAssetDecodeErrorKind::UnsupportedCapability
        }
    }
}

fn projection_filters(kind: ProjectionKind, implicit_selection: bool) -> ScanFilters {
    if !implicit_selection {
        return ScanFilters {
            class_name_suffixes: None,
            class_prefixes: None,
            classes: None,
            names: None,
        };
    }
    match kind {
        ProjectionKind::Text | ProjectionKind::TextPackages => ScanFilters {
            class_name_suffixes: None,
            class_prefixes: None,
            classes: Some(vec!["/Script/Engine.StringTable".to_owned()]),
            names: Some(vec!["TextProperty".to_owned()]),
        },
        // Asset requests always filter by their own classes (see `projection`).
        ProjectionKind::Texture | ProjectionKind::Assets => ScanFilters {
            class_name_suffixes: None,
            class_prefixes: None,
            classes: Some(vec![
                uasset_inspection::projection::TEXTURE2D_CLASS.to_owned(),
            ]),
            names: None,
        },
    }
}

fn filters_empty(filters: &ScanFilters) -> bool {
    filters.classes.as_deref().unwrap_or_default().is_empty()
        && filters
            .class_prefixes
            .as_deref()
            .unwrap_or_default()
            .is_empty()
        && filters
            .class_name_suffixes
            .as_deref()
            .unwrap_or_default()
            .is_empty()
        && filters.names.as_deref().unwrap_or_default().is_empty()
}

fn package_matches(package: &Package, filters: &ScanFilters) -> bool {
    filters_empty(filters)
        || filter_names_match(filters, package.names.iter().map(String::as_str))
        || package
            .exports
            .iter()
            .filter_map(|export| export.class_path.as_ref())
            .any(|class_path| class_matches(class_path.as_str(), filters))
}

/// [`package_matches`] from a [`HeaderIndex`], which builds only the export classes.
fn header_matches(index: &HeaderIndex<'_>, filters: &ScanFilters) -> bool {
    filters_empty(filters)
        || filter_names_match(filters, index.names().iter().map(AsRef::as_ref))
        // An accepted header's class paths always resolve; one that did not would be read in full.
        || index.export_class_paths().map_or(true, |class_paths| {
            class_paths
                .iter()
                .any(|class_path| class_matches(class_path, filters))
        })
}

fn filter_names_match<'a>(filters: &ScanFilters, mut names: impl Iterator<Item = &'a str>) -> bool {
    let wanted = filters.names.as_deref().unwrap_or_default();
    !wanted.is_empty() && names.any(|name| wanted.iter().any(|wanted| wanted == name))
}

fn class_filter_matches(filter: &str, class_path: &str) -> bool {
    if filter.contains('/') {
        return filter == class_path;
    }
    class_path
        .rsplit_once('.')
        .is_some_and(|(_, name)| name == filter)
}

fn class_name_suffix_matches(suffix: &str, class_path: &str) -> bool {
    !suffix.is_empty()
        && class_path
            .rsplit_once('.')
            .is_some_and(|(_, name)| name.ends_with(suffix))
}

fn read_scan_header(
    signature: &AssetSignature,
    filters: &ScanFilters,
    cancellation: &CancellationToken,
) -> Result<ScanHeaderCacheEntry, Failure> {
    let path = signature.path.to_string_lossy().into_owned();
    let package = match read_package_header(signature, cancellation) {
        Ok(package) => package,
        Err(error) if error.code != "cancelled" => {
            return Ok(ScanHeaderCacheEntry {
                header_data: None,
                failure_code: Some(error.code),
                exports: Vec::new(),
                matched_names: Vec::new(),
                matched: false,
                modified_nanos: signature.modified_nanos,
                package_name: String::new(),
                path,
                size: signature.size,
            });
        }
        Err(error) => return Err(error),
    };
    checkpoint(cancellation, "inspection")?;
    let entry = scan_header_entry(
        &package,
        filters,
        path,
        signature.size,
        signature.modified_nanos,
    );
    checkpoint(cancellation, "inspection")?;
    Ok(entry)
}

/// v1.24: the header a header-depth scan gives for one package, read from a file of the
/// package's leading bytes and the declared size of the whole package. `package_path` names the
/// package in the header's `path`, which otherwise is the file of leading bytes.
pub(crate) fn package_header_with_cancellation(
    asset_path: &str,
    file_bytes: u64,
    package_path: Option<&str>,
    cancellation: &CancellationToken,
) -> Result<PackageHeaderOutcome, Failure> {
    let package = match scanner::read_leading_package_header(
        Path::new(asset_path),
        file_bytes,
        cancellation,
    )? {
        LeadingHeader::Parsed(package) => package,
        LeadingHeader::NeedsBytes(required_bytes) => {
            return Ok(PackageHeaderOutcome::NeedsBytes { required_bytes });
        }
    };
    checkpoint(cancellation, "inspection")?;
    let unfiltered = ScanFilters {
        class_name_suffixes: None,
        class_prefixes: None,
        classes: None,
        names: None,
    };
    let entry = scan_header_entry(
        &package,
        &unfiltered,
        package_path.unwrap_or(asset_path).to_owned(),
        file_bytes,
        0,
    );
    checkpoint(cancellation, "inspection")?;
    Ok(PackageHeaderOutcome::Header {
        header: header_result(&entry),
    })
}

/// One parsed package's header-depth projection, as a scan caches and emits it.
fn scan_header_entry(
    package: &Package,
    filters: &ScanFilters,
    path: String,
    size: u64,
    modified_nanos: u64,
) -> ScanHeaderCacheEntry {
    let exports = package
        .exports
        .iter()
        .filter(|export| {
            filters_empty(filters)
                || export
                    .class_path
                    .as_ref()
                    .is_some_and(|class_path| class_matches(&class_path.to_string(), filters))
        })
        .map(|export| {
            let class_path = export.class_path.as_ref().map(ToString::to_string);
            ScanHeaderExport {
                class_name: class_path
                    .as_deref()
                    .and_then(|value| value.rsplit_once('.'))
                    .map(|(_, name)| name.to_owned()),
                class_path,
                object_path: export.object_path.to_string(),
            }
        })
        .collect::<Vec<_>>();
    let matched_names = filters
        .names
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|name| package.names.iter().any(|entry| entry == *name))
        .cloned()
        .collect::<Vec<_>>();
    ScanHeaderCacheEntry {
        header_data: Some(
            uasset_inspection::package_header::PackageHeaderData::from_package(package),
        ),
        failure_code: None,
        matched: filters_empty(filters) || !exports.is_empty() || !matched_names.is_empty(),
        exports,
        matched_names,
        modified_nanos,
        package_name: package.summary.package_name.clone(),
        path,
        size,
    }
}

fn class_matches(class_path: &str, filters: &ScanFilters) -> bool {
    filters
        .classes
        .as_deref()
        .unwrap_or_default()
        .iter()
        .any(|filter| class_filter_matches(filter, class_path))
        || filters
            .class_prefixes
            .as_deref()
            .unwrap_or_default()
            .iter()
            .any(|prefix| class_path.starts_with(prefix))
        || filters
            .class_name_suffixes
            .as_deref()
            .unwrap_or_default()
            .iter()
            .any(|suffix| class_name_suffix_matches(suffix, class_path))
}

fn header_result(entry: &ScanHeaderCacheEntry) -> SavedAssetHeader {
    SavedAssetHeader {
        exports: entry
            .exports
            .iter()
            .map(|export| SavedAssetHeaderExport {
                class_name: export.class_name.clone(),
                class_path: export.class_path.clone(),
                object_path: export.object_path.clone(),
            })
            .collect(),
        matched_names: Some(entry.matched_names.clone()),
        package: SavedAssetHeaderPackage {
            name: entry.package_name.clone(),
            header_data: entry.header_data.clone(),
        },
        path: entry.path.clone(),
        schema_version: SCHEMA_VERSION,
    }
}

fn filters_fingerprint(filters: &ScanFilters) -> String {
    let group = |values: &[String]| {
        let mut sorted = values.to_vec();
        sorted.sort();
        sorted.join(",")
    };
    format!(
        "classes={}|prefixes={}|suffixes={}|names={}",
        group(filters.classes.as_deref().unwrap_or_default()),
        group(filters.class_prefixes.as_deref().unwrap_or_default()),
        group(filters.class_name_suffixes.as_deref().unwrap_or_default()),
        group(filters.names.as_deref().unwrap_or_default())
    )
}

fn scan_header_entry_matches(entry: &ScanHeaderCacheEntry, signature: &AssetSignature) -> bool {
    entry.path == signature.path.to_string_lossy()
        && entry.size == signature.size
        && entry.modified_nanos == signature.modified_nanos
}

fn scan_header_cache_needs_write(
    cache_was_loaded: bool,
    cached_entry_count: usize,
    unique_cached_entry_count: usize,
    asset_count: usize,
    cache_hits: u64,
) -> bool {
    !cache_was_loaded
        || cached_entry_count != asset_count
        || unique_cached_entry_count != asset_count
        || cache_hits != asset_count as u64
}

fn load_scan_header_cache(
    path: Option<&str>,
    filters: &ScanFilters,
) -> Option<Vec<ScanHeaderCacheEntry>> {
    let path = path?;
    let cache = serde_json::from_slice::<ScanHeaderCache>(&fs::read(path).ok()?).ok()?;
    (cache.version == SCAN_CACHE_VERSION
        && cache.schema_version == SCHEMA_VERSION
        && cache.filters == filters_fingerprint(filters))
    .then_some(cache.entries)
}

fn save_scan_header_cache(
    path: Option<&str>,
    filters: &ScanFilters,
    entries: Vec<ScanHeaderCacheEntry>,
) -> io::Result<()> {
    let Some(path) = path else {
        return Ok(());
    };
    let path = Path::new(path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let rendered = serde_json::to_vec(&ScanHeaderCache {
        entries,
        filters: filters_fingerprint(filters),
        schema_version: SCHEMA_VERSION,
        version: SCAN_CACHE_VERSION,
    })
    .map_err(io::Error::other)?;
    fs::write(path, rendered)
}

fn resolve_planned_package_paths(
    selection: &ProjectSelection,
    cancellation: &CancellationToken,
    concurrency: usize,
) -> Result<Vec<PathBuf>, Failure> {
    checkpoint(cancellation, "discovery")?;
    let project_root = PathBuf::from(&selection.project_root);
    let Some(requested) = &selection.paths else {
        return Ok(Vec::new());
    };
    let canonical_project_root = fs::canonicalize(&project_root).map_err(|error| Failure {
        code: "discovery".to_owned(),
        message: format!(
            "scan requires a readable project root {}: {error}",
            project_root.display()
        ),
        retry_safe: true,
        ..Default::default()
    })?;
    let resolve = |requested: &str| -> Result<PathBuf, Failure> {
        checkpoint(cancellation, "discovery")?;
        let joined = project_root.join(requested);
        let canonical = fs::canonicalize(&joined).map_err(|error| Failure {
            code: "discovery".to_owned(),
            message: format!("--path {} is not readable: {error}", joined.display()),
            retry_safe: true,
            ..Default::default()
        })?;
        if !canonical.starts_with(&canonical_project_root) {
            return Err(Failure {
                code: "invalid_request".to_owned(),
                message: format!("--path {} is outside the project root", joined.display()),
                retry_safe: false,
                ..Default::default()
            });
        }
        if !canonical.is_file() || !scanner::is_package_path(&canonical) {
            return Err(Failure {
                code: "invalid_request".to_owned(),
                message: format!("--path {} is not a .uasset or .umap file", joined.display()),
                retry_safe: false,
                ..Default::default()
            });
        }
        Ok(joined)
    };
    if requested.len() < 64 || concurrency <= 1 {
        return requested.iter().map(|path| resolve(path)).collect();
    }
    let next = AtomicUsize::new(0);
    let resolved = Mutex::new(
        requested
            .iter()
            .map(|_| None::<Result<PathBuf, Failure>>)
            .collect::<Vec<_>>(),
    );
    std::thread::scope(|scope| {
        for _ in 0..concurrency.min(requested.len()) {
            let next = &next;
            let resolved = &resolved;
            let resolve = &resolve;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = requested.get(index) else {
                        break;
                    };
                    let result = resolve(path);
                    resolved.lock().unwrap_or_else(PoisonError::into_inner)[index] = Some(result);
                }
            });
        }
    });
    checkpoint(cancellation, "discovery")?;
    resolved
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .into_iter()
        .map(|value| value.unwrap_or_else(|| Err(workers_stopped())))
        .collect()
}

fn resolve_roots(
    selection: &ProjectSelection,
    cancellation: &CancellationToken,
) -> Result<Vec<PathBuf>, Failure> {
    resolve_roots_with_concurrency(selection, cancellation, 1)
}

fn resolve_roots_with_concurrency(
    selection: &ProjectSelection,
    cancellation: &CancellationToken,
    concurrency: usize,
) -> Result<Vec<PathBuf>, Failure> {
    checkpoint(cancellation, "discovery")?;
    let project_root = PathBuf::from(&selection.project_root);
    let Some(requested) = &selection.paths else {
        return Ok(vec![project_root.join("Content")]);
    };
    let canonical_project_root = fs::canonicalize(&project_root).map_err(|error| Failure {
        code: "discovery".to_owned(),
        message: format!(
            "scan requires a readable project root {}: {error}",
            project_root.display()
        ),
        retry_safe: true,
        ..Default::default()
    })?;
    let resolve = |requested: &str| {
        resolve_requested_root(
            requested,
            &project_root,
            &canonical_project_root,
            cancellation,
        )
    };
    if requested.len() < 64 || concurrency <= 1 {
        return requested.iter().map(|path| resolve(path)).collect();
    }
    let next = AtomicUsize::new(0);
    let resolved = Mutex::new(
        requested
            .iter()
            .map(|_| None::<Result<PathBuf, Failure>>)
            .collect::<Vec<_>>(),
    );
    std::thread::scope(|scope| {
        for _ in 0..concurrency.min(requested.len()) {
            let next = &next;
            let resolved = &resolved;
            let resolve = &resolve;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = requested.get(index) else {
                        break;
                    };
                    let result = resolve(path);
                    resolved.lock().unwrap_or_else(PoisonError::into_inner)[index] = Some(result);
                }
            });
        }
    });
    checkpoint(cancellation, "discovery")?;
    resolved
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .into_iter()
        .map(|value| value.unwrap_or_else(|| Err(workers_stopped())))
        .collect()
}

/// Every projection worker stopped before the work was done, which only a worker panic causes.
fn workers_stopped() -> Failure {
    Failure::new(
        "unavailable",
        "the projection workers stopped before every package was read; retry the request",
        true,
    )
}

fn resolve_requested_root(
    requested: &str,
    project_root: &Path,
    canonical_project_root: &Path,
    cancellation: &CancellationToken,
) -> Result<PathBuf, Failure> {
    checkpoint(cancellation, "discovery")?;
    let path = PathBuf::from(requested);
    let joined = if path.is_absolute() {
        path
    } else {
        project_root.join(path)
    };
    let canonical = fs::canonicalize(&joined).map_err(|error| Failure {
        code: "discovery".to_owned(),
        message: format!("--path {} is not readable: {error}", joined.display()),
        retry_safe: true,
        ..Default::default()
    })?;
    if !canonical.starts_with(canonical_project_root) {
        return Err(Failure {
            code: "invalid_request".to_owned(),
            message: format!("--path {} is outside the project root", joined.display()),
            retry_safe: false,
            ..Default::default()
        });
    }
    if !scanner::is_package_path(&canonical) && canonical.is_file() {
        return Err(Failure {
            code: "invalid_request".to_owned(),
            message: format!("--path {} is not a .uasset or .umap file", joined.display()),
            retry_safe: false,
            ..Default::default()
        });
    }
    checkpoint(cancellation, "discovery")?;
    Ok(joined)
}

fn enforce_maximum_assets(request: &Request, count: usize) -> Result<(), Failure> {
    if let Some(maximum_assets) = request.limits.maximum_assets
        && count as u64 > maximum_assets
    {
        return Err(Failure {
            code: "resource_limit".to_owned(),
            message: format!("Scan found {count} packages, above the limit of {maximum_assets}."),
            retry_safe: false,
            ..Default::default()
        });
    }
    Ok(())
}

fn read_asset_signature_with_cancellation(
    path: &Path,
    cancellation: &CancellationToken,
) -> Result<Option<AssetSignature>, Failure> {
    Ok(
        scanner::read_asset_signature_with_cancellation(path, cancellation)?.map(|signature| {
            AssetSignature {
                modified_nanos: signature.modified_nanos,
                path: signature.path,
                size: signature.size,
            }
        }),
    )
}

fn record_inventory_metadata_failure(
    path: &Path,
    inventory_complete: &mut bool,
    diagnostics: &mut Vec<Diagnostic>,
) {
    *inventory_complete = false;
    diagnostics.push(scan_diagnostic(
        "inventory_io",
        format!("could not read inventory metadata for {}", path.display()),
        &path.to_string_lossy(),
    ));
}

fn manifest_entry(signature: &AssetSignature, kind: ManifestEntryKind) -> SavedAssetManifestEntry {
    SavedAssetManifestEntry {
        kind,
        modified_ms: signature.modified_nanos as f64 / 1_000_000.0,
        path: signature.path.to_string_lossy().into_owned(),
        size: signature.size,
    }
}

fn read_package_header(
    signature: &AssetSignature,
    cancellation: &CancellationToken,
) -> Result<Package, Failure> {
    scanner::read_package_header(&signature.path, signature.size, cancellation)
}

fn package_error_code(error: &PackageError) -> &'static str {
    match error.kind() {
        PackageErrorKind::MalformedData => "asset_malformed_data",
        PackageErrorKind::ResourceLimit => "asset_resource_limit",
        PackageErrorKind::UnsupportedFormat => "asset_unsupported_format",
        PackageErrorKind::UnsupportedVersion => "asset_unsupported_version",
        PackageErrorKind::UnsupportedCapability => "asset_unsupported_capability",
    }
}

pub(crate) fn saved_world_with_options(
    request: &Request,
    options: SavedWorldReadOptions,
) -> Result<SavedWorldOutput, Failure> {
    saved_world_with_cancellation_progress_and_options(
        request,
        &CancellationToken::new(),
        &|_, _| {},
        options,
    )
}

#[cfg(test)]
#[path = "../../../uasset-inspection/tests/support/custom_graph.rs"]
mod custom_graph_support;

#[cfg(test)]
pub(crate) fn saved_world_with_cancellation(
    request: &Request,
    cancellation: &CancellationToken,
) -> Result<SavedWorldOutput, Failure> {
    saved_world_with_cancellation_and_progress(request, cancellation, &|_, _| {})
}

pub(crate) fn saved_world_with_cancellation_and_progress<F>(
    request: &Request,
    cancellation: &CancellationToken,
    on_progress: &F,
) -> Result<SavedWorldOutput, Failure>
where
    F: Fn(u64, u64) + Sync,
{
    saved_world_with_cancellation_progress_and_options(
        request,
        cancellation,
        on_progress,
        SavedWorldReadOptions::default(),
    )
}

fn saved_world_with_cancellation_progress_and_options<F>(
    request: &Request,
    cancellation: &CancellationToken,
    on_progress: &F,
    options: SavedWorldReadOptions,
) -> Result<SavedWorldOutput, Failure>
where
    F: Fn(u64, u64) + Sync,
{
    let Operation::SavedWorld {
        map_path,
        project_root,
    } = &request.operation
    else {
        return Err(Failure {
            code: "unsupported".to_owned(),
            message: "direct executor expected a saved-world operation".to_owned(),
            retry_safe: false,
            ..Default::default()
        });
    };
    checkpoint(cancellation, "discovery")?;
    let roots =
        resolve_saved_world_roots(Path::new(project_root), Path::new(map_path), cancellation)?;
    let mut package_paths = match &roots.source {
        SavedWorldSource::Level => vec![roots.map_path.clone()],
        SavedWorldSource::WorldPartition {
            external_actor_root,
        } => {
            let (paths, _) = scanner::discover_paths(
                std::slice::from_ref(external_actor_root),
                false,
                cancellation,
            )?;
            paths
        }
    };
    package_paths.sort();
    package_paths.dedup();
    let maximum_assets = request
        .limits
        .maximum_assets
        .unwrap_or(DEFAULT_SAVED_WORLD_MAXIMUM_ASSETS);
    if package_paths.len() as u64 > maximum_assets {
        return Err(Failure {
            code: "resource_limit".to_owned(),
            message: format!(
                "saved map found {} packages, above the requested limit {}",
                package_paths.len(),
                maximum_assets
            ),
            retry_safe: false,
            ..Default::default()
        });
    }
    let total_packages = package_paths.len() as u64;
    on_progress(0, total_packages);
    let next_path = AtomicUsize::new(0);
    let completed_packages = AtomicUsize::new(0);
    let worker_count = request.limits.concurrency.unwrap_or(4).max(1) as usize;
    let slots = Mutex::new(
        (0..package_paths.len())
            .map(|_| None::<Result<SavedWorldPackageRead, Failure>>)
            .collect::<Vec<_>>(),
    );
    let paths = &package_paths;
    let content_root = roots.content_root.as_path();
    std::thread::scope(|scope| {
        for _ in 0..worker_count.min(package_paths.len().max(1)) {
            let next_path = &next_path;
            let completed_packages = &completed_packages;
            let slots = &slots;
            let cancellation = cancellation.clone();
            scope.spawn(move || {
                loop {
                    if checkpoint(&cancellation, "discovery").is_err() {
                        break;
                    }
                    let index = next_path.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = paths.get(index) else {
                        break;
                    };
                    let result =
                        read_saved_world_package(path, content_root, options, &cancellation);
                    slots.lock().unwrap_or_else(PoisonError::into_inner)[index] = Some(result);
                    let completed_packages =
                        completed_packages.fetch_add(1, Ordering::Relaxed) as u64 + 1;
                    on_progress(completed_packages, total_packages);
                }
            });
        }
    });

    let mut fragments = Vec::new();
    let mut diagnostic_counts = BTreeMap::<String, u64>::new();
    let mut package_errors = Vec::new();
    let mut partial_packages = 0_u64;
    let mut failed_packages = 0_u64;
    for result in slots
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .into_iter()
        .flatten()
    {
        let result = result?;
        checkpoint(cancellation, "inspection")?;
        if let Some(fragment) = result.fragment {
            fragments.push(fragment);
            if result.partial {
                partial_packages += 1;
            }
        } else {
            failed_packages += 1;
        }
        if let Some(code) = result.failure_code {
            *diagnostic_counts.entry(code).or_default() += 1;
        }
        package_errors.extend(result.errors);
    }
    checkpoint(cancellation, "inspection")?;
    let actors = resolve_saved_world_actors(&fragments);
    checkpoint(cancellation, "inspection")?;
    let resolved_actors = actors
        .iter()
        .filter(|actor| matches!(actor.transform, SavedWorldTransform::Resolved { .. }))
        .count() as u64;
    let diagnostics = diagnostic_counts
        .into_iter()
        .map(|(code, count)| SavedWorldDiagnostic {
            code,
            message: format!("{count} saved map package(s) could not be fully read"),
            retry_safe: true,
        })
        .collect();
    let partial = partial_packages > 0 || failed_packages > 0;
    checkpoint(cancellation, "inspection")?;
    let world = SavedWorld {
        authority: SavedWorldAuthority {
            kind: crate::protocol_result::ProjectFilesKind,
            map_package: roots.map_package,
        },
        completeness: if partial {
            Completeness::Partial
        } else {
            Completeness::Complete
        },
        contract: SavedWorldContract {
            name: SavedWorldContractName,
            version: SavedWorldContractVersion::CURRENT,
        },
        diagnostics,
        external_actor_root: roots
            .source
            .external_actor_root()
            .map(|path| path.to_string_lossy().into_owned()),
        map_path: roots.map_path.to_string_lossy().into_owned(),
        package_errors,
        source_kind: roots.source.kind(),
        actors: actors.into_iter().map(saved_world_actor).collect(),
        summary: SavedWorldSummary {
            failed_packages,
            partial_packages,
            resolved_actors,
            scanned_packages: package_paths.len() as u64,
        },
    };
    Ok(SavedWorldOutput { world, partial })
}

struct SavedWorldRoots {
    content_root: PathBuf,
    map_package: String,
    map_path: PathBuf,
    source: SavedWorldSource,
}

enum SavedWorldSource {
    Level,
    WorldPartition { external_actor_root: PathBuf },
}

impl SavedWorldSource {
    fn external_actor_root(&self) -> Option<&Path> {
        match self {
            Self::Level => None,
            Self::WorldPartition {
                external_actor_root,
            } => Some(external_actor_root),
        }
    }

    fn kind(&self) -> SavedWorldSourceKind {
        match self {
            Self::Level => SavedWorldSourceKind::Level,
            Self::WorldPartition { .. } => SavedWorldSourceKind::WorldPartition,
        }
    }
}

fn resolve_saved_world_roots(
    project_root: &Path,
    requested_map_path: &Path,
    cancellation: &CancellationToken,
) -> Result<SavedWorldRoots, Failure> {
    checkpoint(cancellation, "discovery")?;
    let project_root = fs::canonicalize(project_root).map_err(|error| Failure {
        code: "io".to_owned(),
        message: format!(
            "saved-world requires a readable project root {}: {error}",
            project_root.display()
        ),
        retry_safe: true,
        ..Default::default()
    })?;
    let content_root = project_root.join("Content");
    let map_candidate = if requested_map_path.is_absolute() {
        requested_map_path.to_owned()
    } else {
        project_root.join(requested_map_path)
    };
    let map_path = fs::canonicalize(&map_candidate).map_err(|error| Failure {
        code: "io".to_owned(),
        message: format!(
            "saved-world requires a readable .umap inside the project: {}: {error}",
            map_candidate.display()
        ),
        retry_safe: true,
        ..Default::default()
    })?;
    checkpoint(cancellation, "discovery")?;
    if !map_path.starts_with(&content_root) {
        return Err(Failure {
            code: "invalid_request".to_owned(),
            message: format!(
                "saved-world map {} is outside the project's Content directory",
                map_candidate.display()
            ),
            retry_safe: false,
            ..Default::default()
        });
    }
    let relative_map_path = map_path.strip_prefix(&content_root).map_err(|_| Failure {
        code: "invalid_request".to_owned(),
        message: "saved-world could not make the map path relative to Content".to_owned(),
        retry_safe: false,
        ..Default::default()
    })?;
    let external_actor_relative = external_actor_relative_path(relative_map_path)?;
    let external_actor_root = content_root
        .join("__ExternalActors__")
        .join(external_actor_relative);
    checkpoint(cancellation, "discovery")?;
    Ok(SavedWorldRoots {
        content_root: content_root.clone(),
        map_package: format!(
            "/Game/{}",
            relative_map_path
                .with_extension("")
                .to_string_lossy()
                .replace('\\', "/")
        ),
        map_path,
        source: if external_actor_root.is_dir() {
            SavedWorldSource::WorldPartition {
                external_actor_root,
            }
        } else {
            SavedWorldSource::Level
        },
    })
}

fn external_actor_relative_path(relative_map_path: &Path) -> Result<PathBuf, Failure> {
    if relative_map_path
        .extension()
        .and_then(|extension| extension.to_str())
        != Some("umap")
    {
        return Err(Failure {
            code: "invalid_request".to_owned(),
            message: format!(
                "saved-world map {} must have a .umap extension",
                relative_map_path.display()
            ),
            retry_safe: false,
            ..Default::default()
        });
    }
    let path = relative_map_path.with_extension("");
    if path.as_os_str().is_empty() || path.is_absolute() || path.starts_with("..") {
        return Err(Failure {
            code: "invalid_request".to_owned(),
            message: "saved-world map must be a relative path beneath Content".to_owned(),
            retry_safe: false,
            ..Default::default()
        });
    }
    Ok(path)
}

struct SavedWorldPackageRead {
    errors: Vec<SavedWorldPackageError>,
    failure_code: Option<String>,
    fragment: Option<SavedWorldPackageFragment>,
    partial: bool,
}

impl SavedWorldPackageRead {
    /// A package that could not be read at all. Its contents are unknown, so by convention it is
    /// reported as possibly dropping an actor (every external actor package holds one).
    fn failed(package: String, code: &str, detail: String) -> Self {
        Self {
            errors: vec![SavedWorldPackageError {
                package,
                export: None,
                category: code.to_owned(),
                detail,
                actor_dropped: true,
                count: None,
                exports: None,
            }],
            failure_code: Some(code.to_owned()),
            fragment: None,
            partial: false,
        }
    }
}

/// The long package name implied by a file path beneath `Content`, for packages whose header
/// could not be read. Falls back to the file path when it is outside `Content`.
fn package_name_from_path(path: &Path, content_root: &Path) -> String {
    path.strip_prefix(content_root).map_or_else(
        |_| path.to_string_lossy().into_owned(),
        |relative| {
            format!(
                "/Game/{}",
                relative
                    .with_extension("")
                    .to_string_lossy()
                    .replace('\\', "/")
            )
        },
    )
}

/// `packageErrors` category for decoded exports that kept property values raw.
const SKIPPED_PROPERTY_CATEGORY: &str = "skipped_property";
/// Types named in an aggregated `skipped_property` detail; the rest are counted.
const SKIPPED_PROPERTY_TYPE_LIMIT: usize = 5;
/// Property paths named in a per-export `skipped_property` detail.
const SKIPPED_PROPERTY_PATH_LIMIT: usize = 3;

/// How saved-world reports exports that decoded with raw property values.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum SkippedPropertyDetail {
    /// One `skipped_property` entry per package, with counts and the most frequent types.
    #[default]
    Package,
    /// One entry per affected export, naming its first property paths. Opt-in: large maps can
    /// have thousands of such exports.
    Export,
}

/// Options for a saved-world read that are not part of the protocol request.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct SavedWorldReadOptions {
    pub(crate) skipped_property_detail: SkippedPropertyDetail,
}

fn skipped_property_errors(
    package: &str,
    exports: &[uasset_inspection::saved_world::SavedWorldIncompleteExport],
    detail: SkippedPropertyDetail,
) -> Vec<SavedWorldPackageError> {
    let entry = |export: Option<String>, count: usize, exports: usize, detail: String| {
        SavedWorldPackageError {
            package: package.to_owned(),
            export,
            category: SKIPPED_PROPERTY_CATEGORY.to_owned(),
            detail,
            actor_dropped: false,
            count: Some(count as u64),
            exports: Some(exports as u64),
        }
    };
    match detail {
        _ if exports.is_empty() => Vec::new(),
        SkippedPropertyDetail::Export => exports
            .iter()
            .map(|export| {
                let properties = &export.properties;
                let listed = properties
                    .iter()
                    .take(SKIPPED_PROPERTY_PATH_LIMIT)
                    .map(|property| format!("{} ({})", property.path, property.reason))
                    .collect::<Vec<_>>()
                    .join("; ");
                let more = properties.len().saturating_sub(SKIPPED_PROPERTY_PATH_LIMIT);
                let suffix = if more > 0 {
                    format!("; and {more} more")
                } else {
                    String::new()
                };
                entry(
                    Some(export.object_path.to_string()),
                    properties.len(),
                    1,
                    format!(
                        "{} property value(s) not decoded: {listed}{suffix}",
                        properties.len()
                    ),
                )
            })
            .collect(),
        SkippedPropertyDetail::Package => {
            let mut by_type = BTreeMap::<&str, usize>::new();
            for property in exports.iter().flat_map(|export| &export.properties) {
                *by_type.entry(property.type_name.as_str()).or_default() += 1;
            }
            let count = by_type.values().sum::<usize>();
            let mut ranked: Vec<_> = by_type.into_iter().collect();
            ranked.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(right.0)));
            let listed = ranked
                .iter()
                .take(SKIPPED_PROPERTY_TYPE_LIMIT)
                .map(|(name, count)| format!("{name} {count}"))
                .collect::<Vec<_>>()
                .join(", ");
            let more = ranked.len().saturating_sub(SKIPPED_PROPERTY_TYPE_LIMIT);
            let suffix = if more > 0 {
                format!(", and {more} more type(s)")
            } else {
                String::new()
            };
            vec![entry(
                None,
                count,
                exports.len(),
                format!(
                    "{count} property value(s) in {} export(s) not decoded; by type: {listed}{suffix}",
                    exports.len()
                ),
            )]
        }
    }
}

fn export_error_category(kind: AssetErrorKind) -> &'static str {
    match kind {
        AssetErrorKind::MalformedData => "export_malformed_data",
        AssetErrorKind::ResourceLimit => "export_resource_limit",
        AssetErrorKind::UnsupportedFormat => "export_unsupported_format",
        AssetErrorKind::UnsupportedVersion => "export_unsupported_version",
        AssetErrorKind::UnsupportedCapability => "export_unsupported_capability",
    }
}

/// Classes Unreal saves directly under a `Level` (or under its brush model) that are not actors:
/// UE 5.7/5.8 `UWorld::InitializeNewWorld` and `AddDefaultBrush` create `UModel`s with the level
/// as outer, `ULevel::UpdateModelComponents` creates `UModelComponent`s, and a model owns `UPolys`.
const NON_ACTOR_LEVEL_CHILD_CLASSES: &[&str] = &[
    "/Script/Engine.Model",
    "/Script/Engine.ModelComponent",
    "/Script/Engine.Polys",
];

/// Whether a failed export may have been an actor, for `packageErrors.actorDropped`.
///
/// Actors are saved with a `Level` as their outer, so anything else is not an actor. Known
/// non-actor level children are rejected, and a class the source model knows answers by its
/// inheritance. A level child of a class the reader cannot classify (typically a project or
/// Blueprint class) is conservatively reported as a possibly dropped actor: the flag means "an
/// actor may be missing", not proof that one was.
fn may_be_actor_export(package: &Package, export: &Export) -> bool {
    if !outer_is_level(package, export) {
        return false;
    }
    let Some(class_path) = export.class_path.as_ref() else {
        return true;
    };
    if NON_ACTOR_LEVEL_CHILD_CLASSES.contains(&class_path.as_str()) {
        return false;
    }
    let schemas = embedded_source_model();
    if schemas.find_class(class_path).is_some() {
        return schemas.class_is_a(class_path, "/Script/Engine.Actor");
    }
    true
}

/// The class of the package's main asset, chosen as `LinkerLoad` does: among exports flagged as
/// assets with an imported class, the one named after the package's file, else the first. An
/// actor saved in its own package is an asset whose outer is its level in another package; it
/// reports the class of that level's top-level object, the world, so its text sorts with the map.
fn owning_asset_class(package: &Package, path: &str) -> Option<String> {
    let leaf = Path::new(path).file_stem().and_then(|stem| stem.to_str());
    let mut main = None;
    for export in &package.exports {
        if export.is_asset != Some(true) || !matches!(export.class_index, PackageIndex::Import(_)) {
            continue;
        }
        if leaf.is_some() && package.resolve_name_str(export.object_name) == leaf {
            main = Some(export);
            break;
        }
        main.get_or_insert(export);
    }
    let main = main?;
    let mut outer = main.outer_index;
    let mut top = None;
    while let PackageIndex::Import(index) = outer {
        let import = usize::try_from(index)
            .ok()
            .and_then(|index| package.imports.get(index))?;
        if matches!(import.outer_index, PackageIndex::Null) {
            break;
        }
        top = Some(import);
        outer = import.outer_index;
    }
    let class = match top {
        Some(import) => import.class_path.as_str(),
        None => main.class_path.as_ref()?.as_str(),
    };
    // Import class paths are rendered as `//Script/Engine.World` by the header parser.
    Some(format!("/{}", class.trim_start_matches('/')))
}

/// Whether `export`'s outer is a `Level` export or import.
fn outer_is_level(package: &Package, export: &Export) -> bool {
    let outer_class = match export.outer_index {
        PackageIndex::Import(index) => usize::try_from(index)
            .ok()
            .and_then(|index| package.imports.get(index))
            .map(|import| import.class_path.as_str()),
        PackageIndex::Export(index) => usize::try_from(index)
            .ok()
            .and_then(|index| package.exports.get(index))
            .and_then(|outer| outer.class_path.as_ref().map(ObjectPath::as_str)),
        PackageIndex::Null => None,
    };
    // Import class paths are rendered as `//Script/Engine.Level` by the header parser.
    outer_class.is_some_and(|class| class.trim_start_matches('/') == "Script/Engine.Level")
}

fn read_saved_world_package(
    path: &Path,
    content_root: &Path,
    options: SavedWorldReadOptions,
    cancellation: &CancellationToken,
) -> Result<SavedWorldPackageRead, Failure> {
    checkpoint(cancellation, "read")?;
    let source = match fast_fs::read_no_atime(path) {
        Ok(source) => source,
        Err(error) => {
            return Ok(SavedWorldPackageRead::failed(
                package_name_from_path(path, content_root),
                "asset_io",
                error.to_string(),
            ));
        }
    };
    checkpoint(cancellation, "read")?;
    checkpoint(cancellation, "parsing")?;
    let package = match Package::parse(&source) {
        Ok(package) => package,
        Err(error) => {
            return Ok(SavedWorldPackageRead::failed(
                package_name_from_path(path, content_root),
                package_error_code(&error),
                error.to_string(),
            ));
        }
    };
    checkpoint(cancellation, "parsing")?;
    let context = AssetDecodeContext {
        property_filter: None,
        source: &source,
        package: &package,
        schemas: embedded_source_model(),
    };
    let mut decoded = Vec::new();
    let mut errors = Vec::new();
    let mut failed_exports = Vec::new();
    let mut decoder = AssetDecodeSession::new(&context);
    for export in &package.exports {
        checkpoint(cancellation, "parsing")?;
        match decoder.decode(export) {
            Ok(Some(asset)) => decoded.push(asset),
            Ok(None) => {}
            Err(error) => {
                errors.push(SavedWorldPackageError {
                    package: package.summary.package_name.clone(),
                    export: Some(export.object_path.to_string()),
                    category: export_error_category(error.kind()).to_owned(),
                    detail: error.message().to_owned(),
                    actor_dropped: may_be_actor_export(&package, export),
                    count: None,
                    exports: None,
                });
                failed_exports.push(export.object_path.clone());
            }
        }
        checkpoint(cancellation, "inspection")?;
    }
    let mut fragment = project_saved_world_package(&package, &decoded);
    fragment.failed_exports = failed_exports;
    errors.extend(skipped_property_errors(
        &package.summary.package_name,
        &fragment.incomplete_exports,
        options.skipped_property_detail,
    ));
    checkpoint(cancellation, "inspection")?;
    // Skipped property values mark their actors partial and are listed, but the export itself
    // was read, so they do not make the package partial.
    let partial = !fragment.failed_exports.is_empty();
    Ok(SavedWorldPackageRead {
        errors,
        failure_code: partial.then_some("export_decode".to_owned()),
        fragment: Some(fragment),
        partial,
    })
}

/// With a readable gather table, only missing runtime gatherable text is partial: Unreal gathers
/// from the table, so an undecoded export can lose a place but not a line. Without one, a decode
/// error or a gap whose undecoded data may contain text is partial.
fn text_coverage_partial(
    gather: Option<&GatherCoverage>,
    decode_errors: bool,
    text_capable_gaps: u64,
) -> bool {
    match gather {
        Some(gather) => gather.missing != 0,
        None => decode_errors || text_capable_gaps != 0,
    }
}

#[cfg(test)]
mod tests {
    use super::custom_graph_support;

    #[test]
    fn custom_graph_membership_gaps_override_complete_runtime_gather() {
        for damage in ["decoded", "rejected", "unreadable"] {
            let (bytes, package) = custom_graph_support::custom_graph_fixture(damage);
            for kind in [
                super::ProjectionKind::Text,
                super::ProjectionKind::TextPackages,
            ] {
                let output = super::project_parsed_package(
                    kind,
                    "Content/BP_Keys.uasset".to_owned(),
                    &bytes,
                    bytes.len() as u64,
                    &package,
                    &CancellationToken::new(),
                )
                .unwrap();
                assert_eq!(output.partial, damage != "decoded", "{damage}");
                let results = serde_json::to_value(&output.results).unwrap();
                let events: Vec<_> = results
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|result| &result["event"])
                    .collect();
                let status = if damage == "decoded" {
                    "complete"
                } else {
                    "partial"
                };
                assert!(
                    events.iter().any(|event| event["status"] == status),
                    "{damage}: {results}"
                );
                if damage != "decoded" {
                    assert!(
                        events.iter().any(|event| {
                            event["coverage_gap"]["property_path"] == "Pins"
                                || event["gapSamples"].as_array().is_some_and(|samples| {
                                    samples.iter().any(|gap| gap["property_path"] == "Pins")
                                })
                        }),
                        "{damage}: {results}"
                    );
                }
            }
        }
    }
    use super::{saved_world_with_cancellation, scan_header_cache_needs_write};
    use crate::cancellation::CancellationToken;
    use crate::protocol::Request;
    use crate::protocol_result::SavedWorldActorDecode;
    use uasset_parser::package::ObjectPath;

    fn text_projection_request(compact: bool) -> Request {
        let project_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/unreal-project");
        serde_json::from_value(serde_json::json!({
            "contract": { "name": "uasset-io", "version": { "major": 1, "minor": 9 } },
            "limits": { "concurrency": 2 },
            "operation": {
                "kind": if compact { "extract_text_packages" } else { "extract_text" },
                "projectRoot": project_root.to_string_lossy(),
                "paths": [
                    "Content/Fixture/Localization/ST_Localization.uasset",
                    "Content/Fixture/Authoring/DT_Text.uasset",
                    "Content/Fixture/Text/ST_Game.uasset"
                ]
            },
            "requestId": "streamed-text"
        }))
        .expect("fixture text request")
    }

    #[test]
    fn streamed_text_preserves_ordered_results_and_measures_completed_packages() {
        for compact in [false, true] {
            let request = text_projection_request(compact);
            let cancellation = CancellationToken::new();
            let buffered = super::extract_text_with_cancellation(&request, &cancellation).unwrap();
            let mut results = Vec::new();
            let mut progress = Vec::new();
            let streamed = super::extract_streaming(&request, &cancellation, &mut |event| {
                match event {
                    super::ProjectionStreamEvent::Result(result) => results.push(result.clone()),
                    super::ProjectionStreamEvent::Progress { completed, total } => {
                        progress.push((completed, total));
                    }
                }
                Ok(())
            })
            .unwrap();
            results.extend(streamed.results);
            assert_eq!(
                serde_json::to_value(results).unwrap(),
                serde_json::to_value(buffered.results).unwrap()
            );
            assert_eq!(
                serde_json::to_value(streamed.summary).unwrap(),
                serde_json::to_value(buffered.summary).unwrap()
            );
            assert_eq!(progress, [(0, 3), (3, 3)]);
        }
    }

    #[test]
    fn projection_refills_before_a_consumer_waits_for_more_work() {
        for order in [
            super::DeliveryOrder::AsFinished,
            super::DeliveryOrder::ByPath,
            super::DeliveryOrder::ByPathReadingOn,
        ] {
            let (started, receive) = std::sync::mpsc::channel();
            let cancellation = CancellationToken::new();
            let mut consumed = Vec::new();
            super::project_paths_bounded(
                &[1, 1, 1],
                1,
                256,
                &cancellation,
                order,
                &|index| {
                    if index == 2 {
                        started.send(()).unwrap();
                    }
                    Ok(index)
                },
                &mut |index, result| {
                    let output = result?;
                    if index != output {
                        return Err(super::staging_failure("wrong result index".into()));
                    }
                    if consumed.is_empty() {
                        receive
                            .recv_timeout(std::time::Duration::from_secs(5))
                            .map_err(|_| {
                                super::staging_failure(
                                    "replacement job did not start before consumption".into(),
                                )
                            })?;
                    }
                    consumed.push(index);
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(consumed, [0, 1, 2]);
        }
    }

    /// Collected results wait for nothing: every later package is read while the first is still
    /// being worked on, and they are still delivered in order.
    #[test]
    fn a_slow_package_does_not_hold_back_collected_results() {
        const PACKAGES: usize = 200;
        let others = std::sync::atomic::AtomicUsize::new(0);
        let mut consumed = Vec::new();
        super::project_paths_bounded(
            &[1; PACKAGES],
            2,
            256,
            &CancellationToken::new(),
            super::DeliveryOrder::ByPathReadingOn,
            &|index| {
                if index == 0 {
                    let start = std::time::Instant::now();
                    while others.load(std::sync::atomic::Ordering::Relaxed) < PACKAGES - 1 {
                        if start.elapsed() > std::time::Duration::from_secs(10) {
                            return Err(super::staging_failure("the others waited".into()));
                        }
                        std::thread::yield_now();
                    }
                } else {
                    others.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                Ok(index)
            },
            &mut |index, result| {
                assert_eq!(result?, index);
                consumed.push(index);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(consumed, (0..PACKAGES).collect::<Vec<_>>());
    }

    #[test]
    fn projection_cancels_while_workers_wait_for_input_byte_credits() {
        let cancellation = CancellationToken::new();
        let (started, receive) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let cancellation = &cancellation;
            let task = scope.spawn(move || {
                super::project_paths_bounded(
                    &[100; 8],
                    4,
                    100,
                    cancellation,
                    super::DeliveryOrder::AsFinished,
                    &|index| {
                        assert_eq!(index, 0, "only the first package fits");
                        started.send(()).unwrap();
                        while !cancellation.is_cancelled() {
                            std::thread::yield_now();
                        }
                        super::checkpoint(cancellation, "inspection")?;
                        Ok(())
                    },
                    &mut |_, result| result,
                )
            });
            receive
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap();
            let start = std::time::Instant::now();
            cancellation.cancel();
            assert_eq!(task.join().unwrap().unwrap_err().code, "cancelled");
            assert!(start.elapsed() < std::time::Duration::from_millis(250));
        });
    }

    #[test]
    fn staging_preparation_uses_the_exact_root_before_a_containing_directory() {
        let path = std::path::PathBuf::from("Content/Fixture/Text/ST_Game.uasset");
        let groups = super::PackageTextGroups::new(
            &crate::protocol::PackageTextStaging {
                directory: "unused".into(),
                groups: vec![2, 7],
                snapshots: None,
            },
            &[std::path::PathBuf::from("Content/Fixture"), path.clone()],
            std::path::Path::new(""),
        )
        .unwrap();
        assert_eq!(groups.group(&path).unwrap(), 7);
        assert_eq!(
            groups
                .group(std::path::Path::new(
                    "Content/Fixture/Authoring/DT_Text.uasset"
                ))
                .unwrap(),
            2
        );
        assert_eq!(
            groups
                .group(std::path::Path::new("Other.uasset"))
                .unwrap_err()
                .code,
            "staging"
        );
    }

    #[test]
    fn a_planned_package_whose_bundle_changed_fails_its_staging() {
        use crate::package_text_columns::{Expected, SnapshotRequest};
        let mut request = text_projection_request(true);
        request.contract.version.minor = 20;
        let (root, paths) = match &request.operation {
            crate::protocol::Operation::ExtractTextPackages { selection, .. } => (
                std::path::PathBuf::from(&selection.project_root),
                selection.paths.clone().unwrap(),
            ),
            _ => unreachable!(),
        };
        let base =
            std::env::temp_dir().join(format!("ue-shed-package-plan-{}", std::process::id()));
        // Stages the selected packages from a plan file whose signatures `signature` gives.
        let mut stage = |name: &str, signature: &dyn Fn(&std::path::Path) -> String| {
            let directory = base.join(name);
            std::fs::create_dir_all(&directory).unwrap();
            let expected = paths
                .iter()
                .map(|path| {
                    let full = root.join(path);
                    Expected {
                        path: full
                            .strip_prefix(&root)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                        signature: signature(&full),
                        selected: true,
                    }
                })
                .collect::<Vec<_>>();
            let plan = directory.join("plan.ndjson");
            std::fs::write(
                &plan,
                format!(
                    "{}\n",
                    serde_json::json!({"group": 7, "expected": expected})
                ),
            )
            .unwrap();
            if let crate::protocol::Operation::ExtractTextPackages { staging, .. } =
                &mut request.operation
            {
                *staging = Some(crate::protocol::PackageTextStaging {
                    directory: directory.to_string_lossy().into_owned(),
                    groups: Vec::new(),
                    snapshots: Some(SnapshotRequest {
                        rules: Vec::new(),
                        record_files: Vec::new(),
                        records: Vec::new(),
                        plan_file: Some(plan.to_string_lossy().into_owned()),
                        groups: vec![7],
                        shards: Vec::new(),
                    }),
                });
            }
            super::extract_streaming(&request, &CancellationToken::new(), &mut |_| Ok(()))
                .map(|_| ())
        };
        stage("current", &|path| super::bundle_signature(path).unwrap()).unwrap();
        let failure = stage("changed", &|_| "[null,null,null,null]".to_owned()).unwrap_err();
        assert_eq!(failure.code, "package_changed");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn planned_reads_take_heaviest_shards_and_packages_first_keeping_shards_contiguous() {
        use crate::package_text_columns::Expected;
        let signature = |primary: u64, sidecar: Option<u64>| {
            crate::direct_executor::catalog::bundle_signature([
                Some((primary, 1_700_000_000_000_000_000)),
                sidecar.map(|size| (size, 5)),
                None,
                None,
            ])
        };
        assert_eq!(super::signature_bytes(&signature(300, Some(45))), 345);
        assert_eq!(super::signature_bytes("[null,null,null,null]"), 0);
        let entry = |path: &str, bytes: u64, selected: bool| Expected {
            path: path.to_owned(),
            signature: signature(bytes, None),
            selected,
        };
        let shards = vec![
            (
                4,
                vec![
                    entry("A/small.uasset", 10, true),
                    entry("A/huge.uasset", 900, false),
                    entry("A/mid.uasset", 20, true),
                ],
            ),
            (
                9,
                vec![
                    entry("B/one.uasset", 50, true),
                    entry("B/two.uasset", 50, true),
                    entry("B/three.uasset", 60, true),
                ],
            ),
            (2, vec![entry("C/tie.uasset", 30, true)]),
            (7, vec![entry("D/tie.uasset", 30, true)]),
            (5, vec![entry("E/none.uasset", 70, false)]),
        ];
        let (paths, groups) = super::heaviest_first(&shards);
        assert_eq!(
            paths,
            [
                "B/three.uasset",
                "B/one.uasset",
                "B/two.uasset",
                "A/mid.uasset",
                "A/small.uasset",
                "C/tie.uasset",
                "D/tie.uasset",
            ]
        );
        assert_eq!(groups, [9, 9, 9, 4, 4, 2, 7]);
    }

    #[test]
    fn planned_staging_rejects_path_resolving_outside_project_root() {
        use crate::package_text_columns::{Expected, SnapshotRequest};
        let mut request = text_projection_request(true);
        request.contract.version.minor = 20;
        let (fixture_root, fixture_paths) = match &request.operation {
            crate::protocol::Operation::ExtractTextPackages { selection, .. } => (
                std::path::PathBuf::from(&selection.project_root),
                selection.paths.clone().unwrap(),
            ),
            _ => unreachable!(),
        };
        let source_asset = fixture_root.join(&fixture_paths[0]);
        let base = std::env::temp_dir().join(format!("ue-shed-plan-escape-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let project = base.join("project");
        let outside = base.join("outside");
        let staging_dir = base.join("staging");
        std::fs::create_dir_all(project.join("Content")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&staging_dir).unwrap();
        let external_asset = outside.join("Escaped.uasset");
        std::fs::copy(&source_asset, &external_asset).unwrap();
        let link_dir = project.join("Content").join("Linked");
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &link_dir.to_string_lossy(),
                    &outside.to_string_lossy(),
                ])
                .status()
                .expect("create directory junction");
            assert!(status.success(), "mklink /J must succeed");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, &link_dir).expect("create directory symlink");
        }
        let linked_asset = link_dir.join("Escaped.uasset");
        let plan = staging_dir.join("plan.ndjson");
        let expected = vec![Expected {
            path: "Content/Linked/Escaped.uasset".to_owned(),
            signature: super::bundle_signature(&linked_asset).unwrap(),
            selected: true,
        }];
        std::fs::write(
            &plan,
            format!(
                "{}\n",
                serde_json::json!({"group": 1, "expected": expected})
            ),
        )
        .unwrap();
        if let crate::protocol::Operation::ExtractTextPackages { selection, staging } =
            &mut request.operation
        {
            selection.project_root = project.to_string_lossy().into_owned();
            selection.paths = None;
            *staging = Some(crate::protocol::PackageTextStaging {
                directory: staging_dir.to_string_lossy().into_owned(),
                groups: Vec::new(),
                snapshots: Some(SnapshotRequest {
                    rules: Vec::new(),
                    record_files: Vec::new(),
                    records: Vec::new(),
                    plan_file: Some(plan.to_string_lossy().into_owned()),
                    groups: vec![1],
                    shards: Vec::new(),
                }),
            });
        }
        let failure =
            super::extract_streaming(&request, &CancellationToken::new(), &mut |_| Ok(()))
                .unwrap_err();
        assert_eq!(failure.code, "invalid_request");
        assert!(
            failure.message.contains("outside the project root"),
            "unexpected failure: {}",
            failure.message
        );
        #[cfg(windows)]
        {
            let _ = std::fs::remove_dir(&link_dir);
        }
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn staged_extraction_rejects_package_replaced_after_initial_read() {
        use crate::package_text_columns::Expected;
        let request = text_projection_request(true);
        let (fixture_root, fixture_paths) = match &request.operation {
            crate::protocol::Operation::ExtractTextPackages { selection, .. } => (
                std::path::PathBuf::from(&selection.project_root),
                selection.paths.clone().unwrap(),
            ),
            _ => unreachable!(),
        };
        let source_asset = fixture_root.join(&fixture_paths[0]);
        let base =
            std::env::temp_dir().join(format!("ue-shed-staged-replace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let target = base.join("Target.uasset");
        std::fs::copy(&source_asset, &target).unwrap();
        let expected = Expected {
            path: "Content/Target.uasset".to_owned(),
            signature: super::bundle_signature(&target).unwrap(),
            selected: true,
        };
        let replacement = base.join("Target.replacement.uasset");
        let mut modified = std::fs::read(&source_asset).unwrap();
        modified.extend_from_slice(&[0u8; 32]);
        std::fs::write(&replacement, &modified).unwrap();

        let failure = match super::project_one_staged_path_with_hook(
            &target,
            &expected,
            super::ProjectionKind::TextPackages,
            &CancellationToken::new(),
            || {
                // Simulate an editor atomically replacing the package after our initial open+read.
                std::fs::remove_file(&target).unwrap();
                std::fs::rename(&replacement, &target).unwrap();
                Ok(())
            },
        ) {
            Err(failure) => failure,
            Ok(_) => panic!("expected package_changed after replacement"),
        };
        assert_eq!(failure.code, "package_changed");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn native_package_shards_match_streamed_columns_and_retained_replay() {
        use crate::package_text_columns::{self, Columns, Expected, Shard, SnapshotRequest};
        let mut request = text_projection_request(true);
        request.contract.version.minor = 20;
        let cancellation = CancellationToken::new();
        let plain = super::extract_text_with_cancellation(&request, &cancellation).unwrap();
        let (root, paths) = match &request.operation {
            crate::protocol::Operation::ExtractTextPackages { selection, .. } => (
                std::path::PathBuf::from(&selection.project_root),
                selection.paths.clone().unwrap(),
            ),
            _ => unreachable!(),
        };
        let directory =
            std::env::temp_dir().join(format!("ue-shed-package-shards-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let mut stored = plain
            .results
            .into_iter()
            .filter_map(|result| {
                let crate::protocol_result::ResultFrame::ExtractTextPackages { event } = result
                else {
                    return None;
                };
                let path = match &event {
                    crate::protocol_result::SavedAssetPackageTextEvent::Package { record } => {
                        &record.path
                    }
                    crate::protocol_result::SavedAssetPackageTextEvent::Error { path, .. } => path,
                    _ => return None,
                };
                let relative = std::path::Path::new(path)
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let signature = super::bundle_signature(std::path::Path::new(path)).unwrap();
                package_text_columns::native_stored(event, &relative, &signature)
            })
            .collect::<Vec<_>>();
        stored.sort_by(|a, b| a.path.cmp(&b.path));
        let snapshots = SnapshotRequest {
            rules: Vec::new(),
            record_files: Vec::new(),
            records: Vec::new(),
            plan_file: None,
            groups: Vec::new(),
            shards: vec![Shard {
                group: 7,
                expected: stored
                    .iter()
                    .map(|record| Expected {
                        path: record.path.clone(),
                        signature: record.signature.clone(),
                        selected: true,
                    })
                    .collect(),
            }],
        };
        if let crate::protocol::Operation::ExtractTextPackages { staging, .. } =
            &mut request.operation
        {
            *staging = Some(crate::protocol::PackageTextStaging {
                directory: directory.to_string_lossy().into_owned(),
                groups: vec![7; paths.len()],
                snapshots: Some(snapshots.clone()),
            });
        }
        let mut completed = 0;
        super::extract_streaming(&request, &cancellation, &mut |event| {
            if let super::ProjectionStreamEvent::Result(
                crate::protocol_result::ResultFrame::StagedTextPackage { .. },
            ) = event
            {
                completed += 1;
                assert_eq!(
                    directory.join("7.snapshot").exists(),
                    completed == stored.len()
                );
            }
            Ok(())
        })
        .unwrap();
        let mut columns = Columns::new().unwrap();
        for record in &stored {
            columns.feed(record.clone(), &[]).unwrap();
        }
        package_text_columns::write_staged(
            &directory.join("expected.snapshot"),
            &columns.finish().unwrap(),
        )
        .unwrap();
        let expected = std::fs::read(directory.join("expected.snapshot")).unwrap();
        assert_eq!(
            std::fs::read(directory.join("7.snapshot")).unwrap(),
            expected
        );
        let replay = directory.join("replay");
        std::fs::create_dir_all(&replay).unwrap();
        if let crate::protocol::Operation::ExtractTextPackages { selection, staging } =
            &mut request.operation
        {
            selection.paths = Some(Vec::new());
            let mut snapshots = snapshots;
            snapshots.records = stored
                .iter()
                .map(|r| serde_json::to_string(r).unwrap())
                .collect();
            *staging = Some(crate::protocol::PackageTextStaging {
                directory: replay.to_string_lossy().into_owned(),
                groups: Vec::new(),
                snapshots: Some(snapshots),
            });
        }
        super::extract_text_with_cancellation(&request, &cancellation).unwrap();
        assert_eq!(std::fs::read(replay.join("7.snapshot")).unwrap(), expected);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn staged_package_text_writes_each_record_line_to_its_group() {
        use crate::protocol_result::{ResultFrame, SavedAssetPackageTextEvent};
        let cancellation = CancellationToken::new();
        let plain =
            super::extract_text_with_cancellation(&text_projection_request(true), &cancellation)
                .unwrap();
        let directory = std::env::temp_dir().join(format!(
            "ue-shed-staged-text-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let mut request = text_projection_request(true);
        request.contract.version.minor = 19;
        let crate::protocol::Operation::ExtractTextPackages { staging, .. } =
            &mut request.operation
        else {
            unreachable!("package text request");
        };
        *staging = Some(crate::protocol::PackageTextStaging {
            directory: directory.to_string_lossy().into_owned(),
            groups: vec![7, 2, 7],
            snapshots: None,
        });
        let mut staged = Vec::new();
        let output = super::extract_streaming(&request, &cancellation, &mut |event| {
            if let super::ProjectionStreamEvent::Result(result) = event {
                staged.push(result.clone());
            }
            Ok(())
        })
        .unwrap();
        let records = plain
            .results
            .iter()
            .filter(|result| {
                !matches!(
                    result,
                    ResultFrame::ExtractTextPackages {
                        event: SavedAssetPackageTextEvent::Summary { .. }
                    }
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(staged.len(), records.len());
        let lines = records
            .iter()
            .map(|frame| {
                let ResultFrame::ExtractTextPackages {
                    event: event @ SavedAssetPackageTextEvent::Package { record },
                } = frame
                else {
                    panic!("expected a package record: {frame:?}");
                };
                let mut line = serde_json::to_vec(event).unwrap();
                line.push(b'\n');
                (record.path.clone(), line)
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        // Staged results arrive as packages finish; each group's file holds its records' lines.
        let mut expected = std::collections::BTreeMap::<u32, Vec<Vec<u8>>>::new();
        for frame in &staged {
            let ResultFrame::StagedTextPackage { path, group, bytes } = frame else {
                panic!("expected a staged frame: {frame:?}");
            };
            let line = &lines[path];
            assert_eq!(*bytes, line.len() as u64);
            expected.entry(*group).or_default().push(line.clone());
        }
        assert_eq!(expected.keys().copied().collect::<Vec<_>>(), [2, 7]);
        for (group, mut group_lines) in expected {
            let written = std::fs::read(directory.join(format!("{group}.ndjson"))).unwrap();
            let mut written = written
                .split_inclusive(|byte| *byte == b'\n')
                .map(<[u8]>::to_vec)
                .collect::<Vec<_>>();
            written.sort();
            group_lines.sort();
            assert_eq!(written, group_lines);
        }
        assert!(matches!(
            output.results.last(),
            Some(ResultFrame::ExtractTextPackages {
                event: SavedAssetPackageTextEvent::Summary { .. }
            })
        ));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_group_split_across_requests_needs_a_directory_per_request() {
        let cancellation = CancellationToken::new();
        let root = std::env::temp_dir().join(format!(
            "ue-shed-staged-split-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let stage = |paths: std::ops::Range<usize>, directory: &std::path::Path| {
            std::fs::create_dir_all(directory).unwrap();
            let mut request = text_projection_request(true);
            request.contract.version.minor = 19;
            let crate::protocol::Operation::ExtractTextPackages { selection, staging } =
                &mut request.operation
            else {
                unreachable!("package text request");
            };
            let requested = selection.paths.as_mut().expect("explicit paths");
            *requested = requested[paths].to_vec();
            *staging = Some(crate::protocol::PackageTextStaging {
                directory: directory.to_string_lossy().into_owned(),
                groups: vec![5; requested.len()],
                snapshots: None,
            });
            let mut staged = 0;
            super::extract_streaming(&request, &cancellation, &mut |event| {
                if let super::ProjectionStreamEvent::Result(_) = event {
                    staged += 1;
                }
                Ok(())
            })
            .map(|_| staged)
        };
        let lines = |directory: &std::path::Path| {
            std::fs::read(directory.join("5.ndjson"))
                .unwrap()
                .split_inclusive(|byte| *byte == b'\n')
                .count()
        };
        // One group read in two requests: each request creates its own file for the group.
        assert_eq!(stage(0..1, &root.join("0")).unwrap(), 1);
        assert_eq!(stage(1..3, &root.join("1")).unwrap(), 2);
        assert_eq!(lines(&root.join("0")) + lines(&root.join("1")), 3);
        // Reusing a request's directory is refused instead of overwriting or mixing its lines.
        let failure = stage(1..3, &root.join("0")).unwrap_err();
        assert_eq!(failure.code, "staging");
        assert!(failure.message.contains("could not create a staging file"));
        assert_eq!(lines(&root.join("0")), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn text_records_name_the_main_asset_class() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        let class = |path: &str| {
            let bytes = std::fs::read(root.join(path)).expect("read fixture package");
            let package = uasset_parser::package::Package::parse(&bytes).expect("parse package");
            super::owning_asset_class(&package, path)
        };
        let content = "unreal-project/Content/Fixture";
        for (path, expected) in [
            ("Authoring/DT_Text.uasset", "/Script/Engine.DataTable"),
            ("Text/ST_Game.uasset", "/Script/Engine.StringTable"),
            (
                "Blueprints/BP_GraphFixture.uasset",
                "/Script/Engine.Blueprint",
            ),
            (
                "GameTextActions/Branched/WBP_ActionPanel.uasset",
                "/Script/UMGEditor.WidgetBlueprint",
            ),
            (
                "GameTextActions/Slice2/L_IdentityWorld.umap",
                "/Script/Engine.World",
            ),
        ] {
            assert_eq!(
                class(&format!("{content}/{path}")).as_deref(),
                Some(expected),
                "{path}"
            );
        }
        // An actor saved in its own package sorts with the world it belongs to.
        let actors =
            root.join("unreal-project/Content/__ExternalActors__/Fixture/Offline/L_OfflineWorld");
        let actor = walk_files(&actors)
            .into_iter()
            .next()
            .expect("an external actor");
        let actor = actor
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(class(&actor).as_deref(), Some("/Script/Engine.World"));
        assert_eq!(
            class("legacy-unreal-project/Generated/4.27/Content/Legacy/DT_LegacyText.uasset")
                .as_deref(),
            Some("/Script/Engine.DataTable")
        );
    }

    fn walk_files(root: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(root).expect("read fixture directory") {
            let path = entry.expect("fixture entry").path();
            if path.is_dir() {
                files.extend(walk_files(&path));
            } else {
                files.push(path);
            }
        }
        files.sort();
        files
    }

    #[test]
    fn streamed_text_releases_waiting_workers_when_the_consumer_fails() {
        let request = text_projection_request(true);
        let cancellation = CancellationToken::new();
        let mut received = 0;
        let failure = super::extract_streaming(&request, &cancellation, &mut |event| {
            if matches!(event, super::ProjectionStreamEvent::Result(_)) {
                received += 1;
                return Err(super::Failure::new("test_sink", "consumer failed", false));
            }
            Ok(())
        })
        .expect_err("consumer failure");
        assert_eq!(failure.code, "test_sink");
        assert_eq!(received, 1);
    }

    #[test]
    fn streamed_text_stops_between_results_after_cancellation() {
        let request = text_projection_request(true);
        let cancellation = CancellationToken::new();
        let mut received = 0;
        let failure = super::extract_streaming(&request, &cancellation, &mut |event| {
            if matches!(event, super::ProjectionStreamEvent::Result(_)) {
                received += 1;
                cancellation.cancel();
            }
            Ok(())
        })
        .expect_err("cancelled consumer");
        assert_eq!(failure.code, "cancelled");
        assert_eq!(received, 1);
    }

    #[test]
    fn parallel_text_path_validation_retains_input_order_and_rejects_outside_roots() {
        let mut request = text_projection_request(true);
        let crate::protocol::Operation::ExtractTextPackages { selection, .. } =
            &mut request.operation
        else {
            unreachable!();
        };
        selection.paths = Some(vec!["Content/Fixture/Text/ST_Game.uasset".into(); 65]);
        let cancellation = CancellationToken::new();
        let serial = super::resolve_roots(selection, &cancellation).unwrap();
        let parallel = super::resolve_roots_with_concurrency(selection, &cancellation, 4).unwrap();
        assert_eq!(parallel, serial);
        let outside = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        selection.paths.as_mut().unwrap()[63] =
            outside.join("Cargo.toml").to_string_lossy().into_owned();
        selection.paths.as_mut().unwrap()[64] =
            outside.join("src/lib.rs").to_string_lossy().into_owned();
        let serial = super::resolve_roots(selection, &cancellation).unwrap_err();
        let parallel =
            super::resolve_roots_with_concurrency(selection, &cancellation, 4).unwrap_err();
        assert_eq!(parallel.code, serial.code);
        assert_eq!(parallel.message, serial.message);
        assert_eq!(parallel.code, "invalid_request");
    }

    #[test]
    fn package_text_status_follows_gatherable_text_instead_of_decoder_gaps() {
        use crate::protocol_result::{
            ProjectionStatus, ResultFrame, SavedAssetPackageTextEvent,
            SavedAssetTextExtractionEvent,
        };
        for engine in ["4.27", "5.3"] {
            let project_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/legacy-unreal-project/Generated")
                .join(engine);
            for kind in ["extract_text_packages", "extract_text"] {
                let request: Request = serde_json::from_value(serde_json::json!({
                    "contract": { "name": "uasset-io", "version": { "major": 1, "minor": 10 } },
                    "limits": {},
                    "operation": {
                        "kind": kind,
                        "projectRoot": project_root.to_string_lossy(),
                        "paths": ["Content/Legacy/DT_LegacyText.uasset"]
                    },
                    "requestId": "gather-status"
                }))
                .expect("fixture text request");
                let output =
                    super::extract_text_with_cancellation(&request, &CancellationToken::new())
                        .unwrap();
                // NativeVectors cannot be decoded, but every gatherable line was.
                let status = output.results.iter().find_map(|result| match result {
                    ResultFrame::ExtractTextPackages {
                        event: SavedAssetPackageTextEvent::Package { record },
                    } => {
                        assert_eq!(
                            record
                                .gap_counts
                                .legacy_container_element_without_type_information,
                            1
                        );
                        let gather = record.gather_coverage.as_ref().expect("gather coverage");
                        assert_eq!((gather.runtime_sites, gather.missing), (8, 0));
                        // Every gathered line carries the table's runtime bit.
                        let bits: Vec<_> = record
                            .occurrences
                            .iter()
                            .filter_map(|occurrence| occurrence.gather_editor_only)
                            .collect();
                        assert!(bits.len() >= 8, "{engine}: {bits:?}");
                        assert!(bits.iter().all(|editor_only| !editor_only));
                        Some(record.status.clone())
                    }
                    ResultFrame::ExtractText {
                        event: SavedAssetTextExtractionEvent::TextPackage { status, .. },
                    } => Some(status.clone()),
                    _ => None,
                });
                assert_eq!(status, Some(ProjectionStatus::Complete), "{engine} {kind}");
            }
        }
    }

    #[test]
    fn text_status_falls_back_to_decoder_evidence_without_a_gather_table() {
        use uasset_inspection::gather_coverage::{
            DecodedTextKeys, GatherCoverage, gather_coverage,
        };
        let checked = GatherCoverage {
            runtime_sites: 2,
            ..GatherCoverage::default()
        };
        assert!(!super::text_coverage_partial(Some(&checked), true, 50));
        let missing = GatherCoverage {
            missing: 1,
            ..checked
        };
        assert!(super::text_coverage_partial(Some(&missing), false, 0));
        assert!(super::text_coverage_partial(None, false, 1));
        assert!(super::text_coverage_partial(None, true, 0));
        assert!(!super::text_coverage_partial(None, false, 0));
        // Packages saved before VER_UE4_SERIALIZE_TEXT_IN_PACKAGES have no table to compare.
        let (bytes, mut package) = crate::test_support::legacy_text_package(0);
        package.summary.gatherable_text_data = None;
        assert_eq!(
            gather_coverage(
                &bytes,
                &package,
                "Legacy.uasset",
                &DecodedTextKeys::default()
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn text_free_decode_gaps_stay_unfiltered_and_are_omitted_from_text_packages() {
        use crate::protocol_result::{ResultFrame, SavedAssetPackageTextEvent};
        use crate::test_support::{push_i32, write_legacy_property_tag, write_property_terminator};
        for (kind, partial) in [("NameProperty", false), ("TextProperty", true)] {
            let (_, mut package) = crate::test_support::legacy_text_package(0);
            package.summary.gatherable_text_data = None;
            package.names = ["None", "Value", kind]
                .into_iter()
                .map(str::to_owned)
                .collect();
            let export = &mut package.exports[0];
            let start = export.serial_offset.get() as usize;
            let mut source = vec![0; start];
            // Both declarations have a rejected one-byte payload. A name cannot hold text;
            // FText can. Unfiltered recovery retains both gaps; text extraction requests only FText.
            write_legacy_property_tag(&mut source, 1, 2, &[0], &[0xFF]);
            write_property_terminator(&mut source, 0);
            push_i32(&mut source, 0);
            export.serial_size = (source.len() - start) as u64;
            let context = uasset_parser::asset::AssetDecodeContext {
                source: &source,
                package: &package,
                schemas: uasset_parser::schema::embedded_source_model(),
                property_filter: None,
            };
            let asset = uasset_parser::asset::decode_export(&package.exports[0], &context)
                .unwrap()
                .unwrap();
            let unfiltered = uasset_inspection::projection::project_text_asset(&package, &asset);
            assert_eq!(unfiltered.coverage_gaps.len(), 1);
            assert_eq!(unfiltered.coverage_gaps[0].may_contain_text, partial);
            assert_eq!(
                unfiltered.coverage_gaps[0].reason,
                uasset_inspection::projection::TextCoverageGapReason::PropertyDecoderRejected
            );
            let output = super::project_parsed_package(
                super::ProjectionKind::TextPackages,
                "Fixture.uasset".into(),
                &source,
                source.len() as u64,
                &package,
                &crate::cancellation::CancellationToken::new(),
            )
            .unwrap();
            let ResultFrame::ExtractTextPackages {
                event: SavedAssetPackageTextEvent::Package { record },
            } = &output.results[0]
            else {
                panic!("package record");
            };
            assert_eq!(output.partial, partial);
            assert_eq!(
                record.status,
                if partial {
                    crate::protocol_result::ProjectionStatus::Partial
                } else {
                    crate::protocol_result::ProjectionStatus::Complete
                }
            );
            assert_eq!(
                record.gap_counts.property_decoder_rejected,
                u64::from(partial)
            );
            assert_eq!(
                record
                    .text_gap_counts
                    .as_ref()
                    .unwrap()
                    .property_decoder_rejected,
                u64::from(partial)
            );
            if partial {
                assert_eq!(record.gap_samples.len(), 1);
                assert_eq!(record.gap_samples[0].may_contain_text, Some(true));
            } else {
                assert!(record.gap_samples.is_empty());
            }
        }
    }

    #[test]
    fn legacy_text_protocol_frames_preserve_occurrences_and_each_gap_reason() {
        use crate::protocol_result::{ResultFrame, SavedAssetTextExtractionEvent};
        for ue5 in [0, 1000, 1009, 1010, 1011] {
            let (bytes, package) = crate::test_support::legacy_text_package(ue5);
            let context = uasset_parser::asset::AssetDecodeContext {
                property_filter: None,
                source: &bytes,
                package: &package,
                schemas: uasset_parser::schema::embedded_source_model(),
            };
            let asset = uasset_parser::asset::decode_export(&package.exports[0], &context)
                .unwrap()
                .unwrap();
            let projection = uasset_inspection::projection::project_text_asset(&package, &asset);
            let frames = super::text_results("legacy.uasset", bytes.len() as u64, projection);
            assert_eq!(frames.len(), 5);
            let mut reasons = Vec::new();
            for frame in frames {
                match frame {
                    ResultFrame::ExtractText {
                        event: SavedAssetTextExtractionEvent::TextOccurrence { occurrence, .. },
                    } => assert_eq!(occurrence.source, "Hello"),
                    ResultFrame::ExtractText {
                        event: SavedAssetTextExtractionEvent::TextCoverageGap { coverage_gap, .. },
                    } => reasons.push(serde_json::to_value(coverage_gap.reason).unwrap()),
                    _ => panic!("unexpected frame"),
                }
            }
            assert_eq!(
                reasons,
                vec![
                    serde_json::json!("unsupported_text_history"),
                    serde_json::json!("legacy_container_element_without_type_information"),
                    serde_json::json!("feature_unavailable_for_engine_version"),
                    serde_json::json!("property_decoder_rejected"),
                ]
            );
        }
    }

    fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).expect("create copy directory");
        for entry in std::fs::read_dir(from).expect("read fixture directory") {
            let entry = entry.expect("fixture entry");
            let target = to.join(entry.file_name());
            if entry.file_type().expect("fixture entry type").is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), &target).expect("copy fixture file");
            }
        }
    }

    fn overwrite_export_head(path: &std::path::Path, export: &uasset_parser::package::Export) {
        let mut bytes = std::fs::read(path).expect("read package");
        let start = usize::try_from(export.serial_offset.get()).expect("offset fits");
        bytes[start..start + 8].fill(0xFF);
        std::fs::write(path, bytes).expect("corrupt export");
    }

    /// Copies one fixture map (and its external actors, when it has them) into a temporary
    /// project, returning the project root and its sorted package paths.
    fn copy_fixture_map(map: &str, label: &str) -> (std::path::PathBuf, Vec<std::path::PathBuf>) {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/unreal-project/Content");
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time after epoch")
            .as_nanos();
        let project_root =
            std::env::temp_dir().join(format!("ue-shed-saved-world-{label}-{suffix}"));
        let content = project_root.join("Content");
        let map_file = content.join(format!("{map}.umap"));
        std::fs::create_dir_all(map_file.parent().expect("map directory"))
            .expect("create map directory");
        std::fs::copy(fixture.join(format!("{map}.umap")), &map_file).expect("copy map");
        let actors = fixture.join("__ExternalActors__").join(map);
        if !actors.is_dir() {
            return (project_root, vec![map_file]);
        }
        let actors_root = content.join("__ExternalActors__").join(map);
        copy_tree(&actors, &actors_root);
        let (mut packages, _) = super::scanner::discover_paths(
            std::slice::from_ref(&actors_root),
            false,
            &CancellationToken::new(),
        )
        .expect("discover copied actors");
        packages.sort();
        (project_root, packages)
    }

    fn read_fixture_world(project_root: &std::path::Path, map: &str) -> super::SavedWorldOutput {
        read_fixture_world_with(
            project_root,
            map,
            super::SkippedPropertyDetail::Package,
            true,
        )
    }

    fn read_fixture_world_with(
        project_root: &std::path::Path,
        map: &str,
        skipped_property_detail: super::SkippedPropertyDetail,
        remove: bool,
    ) -> super::SavedWorldOutput {
        let request: Request = serde_json::from_value(serde_json::json!({
            "contract": { "name": "uasset-io", "version": { "major": 1, "minor": 0 } },
            "limits": { "concurrency": 2 },
            "operation": {
                "kind": "saved_world",
                "projectRoot": project_root.to_string_lossy(),
                "mapPath": format!("Content/{map}.umap")
            },
            "requestId": "saved-world-package-errors"
        }))
        .expect("saved-world request");
        let output = super::saved_world_with_options(
            &request,
            super::SavedWorldReadOptions {
                skipped_property_detail,
            },
        )
        .expect("partial saved world still succeeds");
        if remove {
            std::fs::remove_dir_all(project_root).expect("remove copied project");
        }
        output
    }

    fn read_package(path: &std::path::Path) -> uasset_parser::package::Package {
        uasset_parser::package::Package::parse(&std::fs::read(path).expect("read package"))
            .expect("parse package")
    }

    /// The first export whose outer is a Level, which in an external actor package is its actor.
    fn level_child_export(
        package: &uasset_parser::package::Package,
    ) -> &uasset_parser::package::Export {
        package
            .exports
            .iter()
            .find(|export| super::outer_is_level(package, export))
            .expect("actor export")
    }

    #[test]
    fn saved_world_marks_actors_with_skipped_property_values_partial() {
        use uasset_parser::property::read_uobject_tagged_property_stream;

        let map = "Fixture/Offline/L_OfflineWorld";
        let (project_root, packages) = copy_fixture_map(map, "skipped");
        // Flag one scalar property of an actor subobject as binary-or-native serialized. Its
        // value can no longer be decoded, but the export and its other properties still are.
        let target = &packages[0];
        let package = read_package(target);
        let actor_path = level_child_export(&package).object_path.to_string();
        let mut bytes = std::fs::read(target).expect("read package");
        let (component_path, property) = package
            .exports
            .iter()
            .filter(|export| {
                export
                    .object_path
                    .as_str()
                    .starts_with(&format!("{actor_path}."))
            })
            .find_map(|export| {
                let mut reader = package.export_reader(&bytes, export).ok()?;
                let stream = read_uobject_tagged_property_stream(
                    &mut reader,
                    &package.summary.versions,
                    &package.names,
                    "fixture",
                )
                .ok()?;
                let record = stream.records.iter().find(|record| {
                    record.property_guid.is_none()
                        && record.extensions.is_none()
                        && matches!(
                            package.resolve_name(record.type_name.name).as_deref(),
                            Some("ObjectProperty" | "IntProperty" | "FloatProperty")
                        )
                })?;
                Some((
                    export.object_path.to_string(),
                    (
                        package.resolve_name(record.name).expect("property name"),
                        usize::try_from(record.payload.offset()).expect("offset fits") - 1,
                    ),
                ))
            })
            .expect("a scalar property on an actor subobject");
        let (property_name, flags_offset) = property;
        bytes[flags_offset] |= 0x08;
        std::fs::write(target, bytes).expect("flag property");

        let package_name = package.summary.package_name.clone();
        let read = |detail| {
            let output = read_fixture_world_with(&project_root, map, detail, false);
            assert!(
                !output.partial,
                "a skipped property does not make the package partial"
            );
            assert_eq!(output.world.summary.partial_packages, 0);
            for actor in &output.world.actors {
                let expected = if actor.actor_path == actor_path {
                    SavedWorldActorDecode::Partial
                } else {
                    SavedWorldActorDecode::Complete
                };
                assert_eq!(actor.decode, Some(expected), "{}", actor.actor_path);
            }
            assert!(
                output
                    .world
                    .actors
                    .iter()
                    .any(|actor| actor.actor_path == actor_path)
            );
            output.world.package_errors
        };

        // By default: one entry for the package, counting values and exports by type.
        let errors = read(super::SkippedPropertyDetail::Package);
        let [error] = errors.as_slice() else {
            panic!("expected one package error, got {errors:#?}");
        };
        assert_eq!(error.category, "skipped_property");
        assert_eq!(error.package, package_name);
        assert_eq!(error.export, None);
        assert_eq!((error.count, error.exports), (Some(1), Some(1)));
        assert!(!error.actor_dropped);
        assert!(
            error
                .detail
                .starts_with("1 property value(s) in 1 export(s) not decoded; by type: "),
            "{}",
            error.detail
        );

        // Opt-in: one entry per affected export, naming the property.
        let errors = read(super::SkippedPropertyDetail::Export);
        let [error] = errors.as_slice() else {
            panic!("expected one export error, got {errors:#?}");
        };
        assert_eq!(error.export.as_deref(), Some(component_path.as_str()));
        assert_eq!((error.count, error.exports), (Some(1), Some(1)));
        assert!(
            error.detail.starts_with(&format!(
                "1 property value(s) not decoded: {property_name} ("
            )),
            "{}",
            error.detail
        );
        std::fs::remove_dir_all(&project_root).expect("remove copied project");
    }

    #[test]
    fn skipped_property_aggregation_ranks_types_and_truncates() {
        use uasset_inspection::saved_world::{
            SavedWorldIncompleteExport, SavedWorldUndecodedProperty,
        };
        let property = |type_name: &str| SavedWorldUndecodedProperty {
            path: "P".to_owned(),
            reason: "unsupported type".to_owned(),
            type_name: type_name.to_owned(),
        };
        let export = |path: &str, types: &[&str]| SavedWorldIncompleteExport {
            object_path: ObjectPath::new(path),
            properties: types.iter().map(|name| property(name)).collect(),
        };
        let exports = [
            export("A", &["F", "A", "A", "B"]),
            export("B", &["A", "C", "D", "E", "G", "B"]),
        ];
        let errors = super::skipped_property_errors(
            "/Game/P",
            &exports,
            super::SkippedPropertyDetail::Package,
        );
        let [error] = errors.as_slice() else {
            panic!("one aggregated entry");
        };
        assert_eq!((error.count, error.exports), (Some(10), Some(2)));
        assert_eq!(
            error.detail,
            "10 property value(s) in 2 export(s) not decoded; by type: A 3, B 2, C 1, D 1, E 1, \
             and 2 more type(s)"
        );
        assert!(
            super::skipped_property_errors("/Game/P", &[], super::SkippedPropertyDetail::Package)
                .is_empty()
        );
        assert_eq!(
            super::skipped_property_errors(
                "/Game/P",
                &exports,
                super::SkippedPropertyDetail::Export
            )
            .len(),
            2
        );
    }

    #[test]
    fn saved_world_reports_each_package_error_and_marks_affected_actors_partial() {
        let map = "Fixture/Offline/L_OfflineWorld";
        let (project_root, packages) = copy_fixture_map(map, "errors");
        let read = |path: &std::path::Path| read_package(path);

        // One package loses its actor export, another one of its actor's subobjects, and a third
        // cannot be parsed at all.
        let (lost_actor, damaged_component, unreadable) =
            (&packages[0], &packages[1], &packages[2]);
        let package = read(lost_actor);
        let actor = level_child_export(&package);
        let lost_actor_path = actor.object_path.to_string();
        overwrite_export_head(lost_actor, actor);
        let package = read(damaged_component);
        let actor_path = level_child_export(&package).object_path.to_string();
        let component = package
            .exports
            .iter()
            .find(|export| {
                export
                    .object_path
                    .as_str()
                    .starts_with(&format!("{actor_path}."))
                    && export.serial_size >= 8
            })
            .expect("actor subobject export");
        let component_path = component.object_path.to_string();
        overwrite_export_head(damaged_component, component);
        let unreadable_name = read(unreadable).summary.package_name.clone();
        std::fs::write(unreadable, [0_u8; 16]).expect("truncate package");

        let output = read_fixture_world(&project_root, map);
        let world = output.world;
        assert!(output.partial);
        assert_eq!(world.summary.partial_packages, 2);
        assert_eq!(world.summary.failed_packages, 1);

        let errors = &world.package_errors;
        assert_eq!(errors.len(), 3, "{errors:#?}");
        let lost = errors
            .iter()
            .find(|error| error.export.as_deref() == Some(lost_actor_path.as_str()))
            .expect("lost actor error");
        assert!(lost.category.starts_with("export_"), "{}", lost.category);
        assert!(lost.actor_dropped);
        assert!(!lost.detail.is_empty());
        let damaged = errors
            .iter()
            .find(|error| error.export.as_deref() == Some(component_path.as_str()))
            .expect("damaged component error");
        assert!(!damaged.actor_dropped);
        let whole = errors
            .iter()
            .find(|error| error.export.is_none())
            .expect("unreadable package error");
        assert_eq!(whole.package, unreadable_name);
        assert!(whole.category.starts_with("asset_"), "{}", whole.category);
        assert!(whole.actor_dropped);

        assert!(
            world
                .actors
                .iter()
                .all(|actor| actor.actor_path != lost_actor_path)
        );
        for actor in &world.actors {
            let expected = if actor.actor_path == actor_path {
                SavedWorldActorDecode::Partial
            } else {
                SavedWorldActorDecode::Complete
            };
            assert_eq!(actor.decode, Some(expected), "{}", actor.actor_path);
        }
    }

    #[test]
    fn failed_level_models_are_not_reported_as_dropped_actors() {
        let map = "Fixture/Cameras/L_CameraLoad";
        let (project_root, packages) = copy_fixture_map(map, "models");
        let [map_file] = packages.as_slice() else {
            panic!("a conventional map is one package");
        };
        let package = read_package(map_file);
        let level_child = |class: &str| {
            package
                .exports
                .iter()
                .filter(|export| {
                    super::outer_is_level(&package, export)
                        && export.class_path.as_ref().map(|path| path.as_str()) == Some(class)
                        && export.serial_size >= 8
                })
                .collect::<Vec<_>>()
        };
        let models = level_child("/Script/Engine.Model");
        let model_components = level_child("/Script/Engine.ModelComponent");
        assert!(!models.is_empty(), "the fixture level saves its BSP models");
        let actor = package
            .exports
            .iter()
            .find(|export| {
                super::outer_is_level(&package, export)
                    && export
                        .class_path
                        .as_ref()
                        .is_some_and(|path| path.as_str().ends_with("Actor"))
                    && export.serial_size >= 8
            })
            .expect("a level actor");
        for export in models.iter().chain(&model_components).chain([&actor]) {
            overwrite_export_head(map_file, export);
        }
        let not_actors: Vec<String> = models
            .iter()
            .chain(&model_components)
            .map(|export| export.object_path.to_string())
            .collect();
        let actor_path = actor.object_path.to_string();

        let world = read_fixture_world(&project_root, map).world;
        for path in &not_actors {
            let error = world
                .package_errors
                .iter()
                .find(|error| error.export.as_deref() == Some(path.as_str()))
                .unwrap_or_else(|| panic!("no package error for {path}"));
            assert!(error.category.starts_with("export_"), "{}", error.category);
            assert!(!error.actor_dropped, "{path} is not an actor");
        }
        let lost = world
            .package_errors
            .iter()
            .find(|error| error.export.as_deref() == Some(actor_path.as_str()))
            .expect("actor error");
        assert!(lost.actor_dropped);
    }

    #[test]
    fn actor_classification_rejects_known_non_actors_and_keeps_unknown_level_children() {
        let package = read_package(
            &std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/unreal-project/Content/Fixture/Cameras/L_CameraLoad.umap"),
        );
        let level_child = package
            .exports
            .iter()
            .find(|export| super::outer_is_level(&package, export))
            .expect("a level child")
            .clone();
        let with_class = |class: &str| {
            let mut export = level_child.clone();
            export.class_path = Some(ObjectPath::new(class));
            export
        };
        for class in super::NON_ACTOR_LEVEL_CHILD_CLASSES {
            assert!(
                !super::may_be_actor_export(&package, &with_class(class)),
                "{class}"
            );
        }
        // The source model knows `Actor`, and an unclassifiable project class stays possible.
        assert!(super::may_be_actor_export(
            &package,
            &with_class("/Script/Engine.Actor")
        ));
        assert!(super::may_be_actor_export(
            &package,
            &with_class("/Script/Project.MysteryActor")
        ));
        // Anything not saved under a level is never an actor.
        let nested = package
            .exports
            .iter()
            .find(|export| !super::outer_is_level(&package, export))
            .expect("a nested export");
        assert!(!super::may_be_actor_export(&package, nested));
    }

    #[test]
    fn package_names_for_unreadable_files_follow_the_content_root() {
        let content = std::path::Path::new("C:/Project/Content");
        assert_eq!(
            super::package_name_from_path(
                &content.join("__ExternalActors__/Maps/L/0/AB/CDEF.uasset"),
                content
            ),
            "/Game/__ExternalActors__/Maps/L/0/AB/CDEF"
        );
        assert_eq!(
            super::package_name_from_path(std::path::Path::new("D:/Elsewhere/X.uasset"), content),
            "D:/Elsewhere/X.uasset"
        );
    }

    #[test]
    fn exact_header_cache_hit_is_a_no_op() {
        assert!(!scan_header_cache_needs_write(true, 10, 10, 10, 10));
    }

    #[test]
    fn header_cache_rewrites_for_missing_changed_added_deleted_or_duplicate_entries() {
        assert!(scan_header_cache_needs_write(false, 0, 0, 10, 0));
        assert!(scan_header_cache_needs_write(true, 10, 10, 10, 9));
        assert!(scan_header_cache_needs_write(true, 10, 10, 11, 10));
        assert!(scan_header_cache_needs_write(true, 11, 11, 10, 10));
        assert!(scan_header_cache_needs_write(true, 11, 10, 10, 10));
    }

    #[test]
    fn saved_world_honors_cancellation_before_filesystem_discovery() {
        let project_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/unreal-project");
        let request: Request = serde_json::from_value(serde_json::json!({
            "contract": { "name": "uasset-io", "version": { "major": 1, "minor": 0 } },
            "limits": { "concurrency": 1 },
            "operation": {
                "kind": "saved_world",
                "projectRoot": project_root.to_string_lossy(),
                "mapPath": "Content/Fixture/Offline/L_OfflineWorld.umap"
            },
            "requestId": "cancelled-saved-world"
        }))
        .expect("saved-world request");
        let cancellation = CancellationToken::new();
        cancellation.cancel();

        let failure = saved_world_with_cancellation(&request, &cancellation)
            .expect_err("pre-cancelled saved-world inspection");
        assert_eq!(failure.code, "cancelled");
        assert!(failure.message.contains("discovery"));
        assert!(failure.retry_safe);
    }
}
