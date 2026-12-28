//! Project Index diagnostic workflows (`deps`, `refs`, `closure`, `why`, `namegrep`, `cook`,
//! `subclasses`) running directly over `uasset-io`'s shared `BinaryCatalog`.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fast_fs::DirEntryKind;
use rayon::prelude::*;
use regex::Regex;
use serde::Serialize;
use uasset_inspection::query::{
    ExportQueryOptions, flatten_decoded_asset, local_object_path, short_class_name,
};
use uasset_parser::asset::{AssetDecodeContext, AssetDecodeSession};
use uasset_parser::package::{Package, PackageIndex};
use uasset_parser::schema::embedded_source_model;

pub(crate) use super::catalog::EdgeFilter;
use super::catalog::{IndexScope, project_id_for};
use super::catalog_binary::BinaryCatalog;
pub(crate) use super::catalog_binary::DEFAULT_TRANSFER_LEVEL;
pub(crate) use super::catalog_binary::{
    ClosureReport, DirectDepsReport, NameGrepHit, PackageRefEntry, SnapshotExportReport,
    SnapshotSeedReport, WhyPathsReport,
};
use super::project_index::ProjectScanner as _;
use super::project_index_io::{
    ImportOptions, ProjectIndexRefreshOutput, RefreshOptions, open_catalog,
    open_catalog_for_status, refresh as refresh_catalog, status as catalog_status,
};
use super::query::{compile_query_regex, normalize_msys_unreal_path};
use super::{Failure, scanner};
use crate::cancellation::CancellationToken;
use crate::protocol_result::ProjectIndexStatusPayload;

/// Default cache root when the caller omits `--cache`: `%LOCALAPPDATA%/ue-shed/project-index`
/// on Windows, `$XDG_CACHE_HOME/ue-shed/project-index` or `$HOME/.cache/ue-shed/project-index`
/// elsewhere.
#[must_use]
pub(crate) fn default_project_index_cache_root() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA")
        && !local.is_empty()
    {
        return PathBuf::from(local).join("ue-shed").join("project-index");
    }
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("ue-shed").join("project-index");
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        && !home.is_empty()
    {
        return PathBuf::from(home)
            .join(".cache")
            .join("ue-shed")
            .join("project-index");
    }
    std::env::temp_dir().join("ue-shed-project-index")
}

pub(crate) fn resolve_cache_root(explicit: Option<&Path>) -> String {
    let dir = explicit.map_or_else(default_project_index_cache_root, Path::to_path_buf);
    dir.to_string_lossy().into_owned()
}

pub(crate) fn index_scope(plugins: bool) -> IndexScope {
    if plugins {
        IndexScope::ContentAndPlugins
    } else {
        IndexScope::Content
    }
}

fn default_refresh_options(scope: IndexScope) -> RefreshOptions {
    RefreshOptions {
        scope,
        rebuild: false,
        changes: false,
        maximum_changes: 0,
        changed_paths: Vec::new(),
        import: None,
    }
}

/// Refreshes the Project Index and returns the refresh summary.
pub(crate) fn run_refresh(
    project_root: &str,
    cache_root: Option<&Path>,
    plugins: bool,
    cancellation: &CancellationToken,
) -> Result<ProjectIndexRefreshOutput, Failure> {
    let cache = resolve_cache_root(cache_root);
    let scope = index_scope(plugins);
    let mut catalog = open_catalog(&cache, project_root, scope)?;
    let options = default_refresh_options(scope);
    refresh_catalog(&mut catalog, project_root, &options, cancellation, |_| {})
}

/// Reads the committed Project Index status without refreshing.
pub(crate) fn run_status(
    project_root: &str,
    cache_root: Option<&Path>,
    plugins: bool,
) -> Result<ProjectIndexStatusPayload, Failure> {
    let cache = resolve_cache_root(cache_root);
    let scope = index_scope(plugins);
    let catalog = open_catalog_for_status(&cache, project_root, scope, None)?;
    Ok(catalog_status(&catalog))
}

/// Exports the committed Project Index generation as a single verified portable `.catalog` base
/// snapshot (compacting base + delta when present without mutating the live catalog).
pub(crate) fn run_export(
    project_root: &str,
    output_path: &Path,
    cache_root: Option<&Path>,
    plugins: bool,
    compact_level: Option<i32>,
) -> Result<SnapshotExportReport, Failure> {
    let cache = resolve_cache_root(cache_root);
    let scope = index_scope(plugins);
    let project_id = project_id_for(project_root, scope);
    let catalog = BinaryCatalog::open_for_query(Path::new(&cache), &project_id)
        .map_err(|e| Failure::new("catalog", e.to_string(), false))?;
    catalog
        .export_snapshot(output_path, compact_level)
        .map_err(|e| {
            let code = match e {
                super::catalog::CatalogError::InvalidRequest { .. } => "invalid_request",
                _ => "catalog",
            };
            Failure::new(code, e.to_string(), false)
        })
}

/// Validates and atomically installs a portable base `.catalog` snapshot into the local Project
/// Index cache for `project_root`, clearing any source-machine USN journal cursor.
pub(crate) fn run_seed(
    project_root: &str,
    snapshot_path: &Path,
    cache_root: Option<&Path>,
    plugins: bool,
    force: bool,
    cancellation: &CancellationToken,
) -> Result<SnapshotSeedReport, Failure> {
    let cache = resolve_cache_root(cache_root);
    let scope = index_scope(plugins);
    let scanner = scanner::FilesystemProjectScanner::new(project_root, scope, cancellation)?;
    let mounts = scanner.mount_points();
    let project_id = project_id_for(project_root, scope);
    BinaryCatalog::seed_snapshot(
        Path::new(&cache),
        &project_id,
        &mounts,
        snapshot_path,
        force,
    )
    .map_err(|e| {
        let code = match e {
            super::catalog::CatalogError::InvalidRequest { .. } => "invalid_request",
            _ => "catalog",
        };
        Failure::new(code, e.to_string(), false)
    })
}

/// Seeds the Project Index for `project_root` from another workspace's snapshot (block format or
/// compact transfer file) and refreshes it in one step, carrying every file the host does not list
/// in `changed_paths_file` (see [`ImportOptions`]). Nothing is published unless it all succeeds.
#[expect(
    clippy::too_many_arguments,
    reason = "an import names its snapshot, its changed paths and the options a refresh takes"
)]
pub(crate) fn run_import(
    project_root: &str,
    snapshot_path: &Path,
    changed_paths_file: &Path,
    cache_root: Option<&Path>,
    plugins: bool,
    only_read_only: bool,
    force: bool,
    cancellation: &CancellationToken,
) -> Result<ProjectIndexRefreshOutput, Failure> {
    let cache = resolve_cache_root(cache_root);
    let scope = index_scope(plugins);
    let mut catalog = open_catalog(&cache, project_root, scope)?;
    let options = RefreshOptions {
        import: Some(ImportOptions {
            snapshot_path: snapshot_path.to_path_buf(),
            changed_paths_file: changed_paths_file.to_path_buf(),
            only_read_only,
            force,
        }),
        ..default_refresh_options(scope)
    };
    refresh_catalog(&mut catalog, project_root, &options, cancellation, |_| {})
}

/// Summary returned by [`run_warm`] after pre-reading package headers to warm OS/AV caches.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct WarmCacheReport {
    pub(crate) source: String,
    pub(crate) total_candidates: usize,
    pub(crate) files_warmed: usize,
    pub(crate) files_missing: usize,
    pub(crate) errors: usize,
    pub(crate) bytes_read: u64,
    pub(crate) concurrency: usize,
    pub(crate) elapsed_ms: f64,
}

const DEFAULT_WARM_CONCURRENCY: usize = 8;
const MAX_WARM_CONCURRENCY: usize = 64;
const WARM_PROBE_BYTES: usize = 16 * 1024;
const WARM_CHUNK_SIZE: usize = 16;

/// Lock-free background pre-warmer: opens `.uasset`/`.umap` headers in optimal alphabetical path
/// order via `fast_fs::open_read_no_atime` + 16 KiB sequential read at bounded concurrency.
///
/// Populates the OS standby page cache and clears synchronous first-open AV scans without holding
/// the Project Index writer lock or modifying file atimes/USN records.
pub(crate) fn run_warm(
    project_root: &str,
    cache_root: Option<&Path>,
    plugins: bool,
    concurrency: Option<usize>,
    filter_pattern: Option<&str>,
    limit: Option<usize>,
    cancellation: &CancellationToken,
) -> Result<WarmCacheReport, Failure> {
    use std::io::Read as _;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::time::Instant;

    let started = Instant::now();
    let filter = filter_pattern
        .map(|pat| compile_query_regex(pat, "--filter"))
        .transpose()?;
    let cache = resolve_cache_root(cache_root);
    let scope = index_scope(plugins);
    let project_id = project_id_for(project_root, scope);

    // Prefer the committed catalog's path list (zero directory walk, zero writer lock); fall back
    // to a filesystem walk when no catalog has been created yet.
    let (source, mut paths) = match BinaryCatalog::open_for_query(Path::new(&cache), &project_id) {
        Ok(catalog)
            if matches!(
                super::project_index::status(&catalog),
                super::catalog::CatalogStatus::Ready { .. }
            ) =>
        {
            let listed = catalog
                .all_package_paths()
                .map_err(|e| Failure::new("catalog", e.to_string(), false))?;
            ("catalog".to_owned(), listed)
        }
        _ => {
            let fs_scanner =
                scanner::FilesystemProjectScanner::new(project_root, scope, cancellation)?;
            let arena = fs_scanner
                .enumerate(project_root, cancellation)
                .map_err(|e| Failure::new("io", e.to_string(), false))?;
            let mut listed = Vec::with_capacity(arena.len());
            for idx in 0..arena.len() {
                let sig = arena.signature(idx);
                if sig.kind == super::catalog::EntryKind::Package {
                    listed.push(sig.relative_path);
                }
            }
            ("filesystem".to_owned(), listed)
        }
    };

    if let Some(rx) = &filter {
        paths.retain(|p| rx.is_match(p));
    }
    let total_candidates = paths.len();
    if let Some(max_files) = limit
        && paths.len() > max_files
    {
        paths.truncate(max_files);
    }

    let workers = concurrency
        .unwrap_or(DEFAULT_WARM_CONCURRENCY)
        .clamp(1, MAX_WARM_CONCURRENCY)
        .min(paths.len().max(1));

    let root = Path::new(project_root);
    let cursor = AtomicUsize::new(0);
    let files_warmed = AtomicUsize::new(0);
    let files_missing = AtomicUsize::new(0);
    let errors = AtomicUsize::new(0);
    let bytes_read = AtomicU64::new(0);

    std::thread::scope(|s| {
        for _ in 0..workers {
            let paths = &paths;
            let cursor = &cursor;
            let files_warmed = &files_warmed;
            let files_missing = &files_missing;
            let errors = &errors;
            let bytes_read = &bytes_read;
            s.spawn(move || {
                let mut buf = [0u8; WARM_PROBE_BYTES];
                let mut local_warmed = 0usize;
                let mut local_missing = 0usize;
                let mut local_errors = 0usize;
                let mut local_bytes = 0u64;
                loop {
                    if cancellation.is_cancelled() {
                        break;
                    }
                    let start = cursor.fetch_add(WARM_CHUNK_SIZE, Ordering::Relaxed);
                    if start >= paths.len() {
                        break;
                    }
                    let end = (start + WARM_CHUNK_SIZE).min(paths.len());
                    for rel in &paths[start..end] {
                        if cancellation.is_cancelled() {
                            break;
                        }
                        let full = root.join(rel);
                        match fast_fs::open_read_no_atime(&full) {
                            Ok(mut file) => match file.read(&mut buf) {
                                Ok(n) => {
                                    local_warmed += 1;
                                    local_bytes += n as u64;
                                }
                                Err(_) => local_errors += 1,
                            },
                            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                                local_missing += 1;
                            }
                            Err(_) => local_errors += 1,
                        }
                    }
                }
                files_warmed.fetch_add(local_warmed, Ordering::Relaxed);
                files_missing.fetch_add(local_missing, Ordering::Relaxed);
                errors.fetch_add(local_errors, Ordering::Relaxed);
                bytes_read.fetch_add(local_bytes, Ordering::Relaxed);
            });
        }
    });

    if cancellation.is_cancelled() {
        return Err(Failure::new("cancelled", "cache warm-up cancelled", true));
    }

    Ok(WarmCacheReport {
        source,
        total_candidates,
        files_warmed: files_warmed.load(Ordering::Relaxed),
        files_missing: files_missing.load(Ordering::Relaxed),
        errors: errors.load(Ordering::Relaxed),
        bytes_read: bytes_read.load(Ordering::Relaxed),
        concurrency: workers,
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Opens the Project Index for querying: uses the committed generation directly when `cached` is
/// true and a generation already exists, otherwise performs an incremental refresh first.
fn open_ready_catalog(
    project_root: &str,
    cache_root: Option<&Path>,
    plugins: bool,
    cached: bool,
    cancellation: &CancellationToken,
) -> Result<BinaryCatalog, Failure> {
    let cache = resolve_cache_root(cache_root);
    let scope = index_scope(plugins);
    if cached {
        let project_id = project_id_for(project_root, scope);
        let query_cat = BinaryCatalog::open_for_query(Path::new(&cache), &project_id)
            .map_err(|e| Failure::new("catalog", e.to_string(), false))?;
        if matches!(
            super::project_index::status(&query_cat),
            super::catalog::CatalogStatus::Ready { .. }
        ) {
            return Ok(query_cat);
        }
    }
    let mut catalog = open_catalog(&cache, project_root, scope)?;
    let options = default_refresh_options(scope);
    let _ = refresh_catalog(&mut catalog, project_root, &options, cancellation, |_| {})?;
    Ok(catalog)
}

pub(crate) fn run_namegrep(
    project_root: &str,
    pattern: &str,
    cache_root: Option<&Path>,
    plugins: bool,
    cached: bool,
    cancellation: &CancellationToken,
) -> Result<Vec<NameGrepHit>, Failure> {
    let regex = compile_query_regex(pattern, "pattern")?;
    let catalog = open_ready_catalog(project_root, cache_root, plugins, cached, cancellation)?;
    catalog
        .namegrep_regex(&regex)
        .map_err(|e| Failure::new("catalog", e.to_string(), false))
}

pub(crate) fn run_deps(
    project_root: &str,
    target: &str,
    edges: &EdgeFilter,
    cache_root: Option<&Path>,
    plugins: bool,
    cached: bool,
    cancellation: &CancellationToken,
) -> Result<DirectDepsReport, Failure> {
    let cleaned = normalize_msys_unreal_path(target);
    let catalog = open_ready_catalog(project_root, cache_root, plugins, cached, cancellation)?;
    catalog
        .direct_dependencies(&cleaned, edges)
        .map_err(|e| Failure::new("catalog", e.to_string(), false))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_refs(
    project_root: &str,
    targets: &[String],
    transitive: bool,
    edges: &EdgeFilter,
    classes: &[String],
    cache_root: Option<&Path>,
    plugins: bool,
    cached: bool,
    cancellation: &CancellationToken,
) -> Result<Vec<PackageRefEntry>, Failure> {
    let cleaned: Vec<String> = targets
        .iter()
        .map(|t| normalize_msys_unreal_path(t))
        .collect();
    let catalog = open_ready_catalog(project_root, cache_root, plugins, cached, cancellation)?;
    catalog
        .referencers_walk(&cleaned, transitive, edges, classes)
        .map_err(|e| Failure::new("catalog", e.to_string(), false))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_closure(
    project_root: &str,
    roots: &[String],
    minus: &[String],
    within_file: Option<&Path>,
    edges: &EdgeFilter,
    include_sizes: bool,
    cache_root: Option<&Path>,
    plugins: bool,
    cached: bool,
    cancellation: &CancellationToken,
) -> Result<ClosureReport, Failure> {
    let cleaned_roots: Vec<String> = roots
        .iter()
        .map(|t| normalize_msys_unreal_path(t))
        .collect();
    let cleaned_minus: Vec<String> = minus
        .iter()
        .map(|t| normalize_msys_unreal_path(t))
        .collect();
    let within_set = match within_file {
        Some(path) => {
            let content = fs::read_to_string(path).map_err(|error| {
                Failure::new(
                    "io",
                    format!("could not read --within list {}: {error}", path.display()),
                    false,
                )
            })?;
            let set: HashSet<String> = content
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(|line| {
                    normalize_msys_unreal_path(line)
                        .replace('\\', "/")
                        .to_ascii_lowercase()
                })
                .collect();
            Some(set)
        }
        None => None,
    };
    let catalog = open_ready_catalog(project_root, cache_root, plugins, cached, cancellation)?;
    catalog
        .dependency_closure(
            &cleaned_roots,
            &cleaned_minus,
            within_set.as_ref(),
            edges,
            include_sizes,
        )
        .map_err(|e| Failure::new("catalog", e.to_string(), false))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_why(
    project_root: &str,
    from: &str,
    to: &str,
    edges: &EdgeFilter,
    all: bool,
    slack: usize,
    max_paths: usize,
    explain_via: bool,
    cache_root: Option<&Path>,
    plugins: bool,
    cached: bool,
    cancellation: &CancellationToken,
) -> Result<WhyPathsReport, Failure> {
    let cleaned_from = normalize_msys_unreal_path(from);
    let cleaned_to = normalize_msys_unreal_path(to);
    let catalog = open_ready_catalog(project_root, cache_root, plugins, cached, cancellation)?;
    let mut report = catalog
        .shortest_dependency_paths(&cleaned_from, &cleaned_to, edges, all, slack, max_paths)
        .map_err(|e| Failure::new("catalog", e.to_string(), false))?;

    if explain_via && !report.paths.is_empty() {
        // Deduplicate `(from_path, to_name)` hop inspections across all returned paths.
        let mut hop_cache: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
        for path in &mut report.paths {
            for hop in &mut path.hops {
                let key = (hop.from_path.clone(), hop.to_name.clone());
                let sites = hop_cache.entry(key).or_insert_with(|| {
                    let full_path = Path::new(project_root).join(&hop.from_path);
                    explain_hop_via_sites(&full_path, &hop.to_name, cancellation)
                });
                hop.via = sites.clone();
            }
        }
    }

    Ok(report)
}

/// Opens one saved package and explains every reference site pointing to `target_package_name`
/// (export class / SuperStruct / template, soft object path list, or decoded property paths).
fn explain_hop_via_sites(
    from_file: &Path,
    target_package_name: &str,
    cancellation: &CancellationToken,
) -> Vec<String> {
    let target_lower = target_package_name.to_ascii_lowercase();
    let target_prefix_dot = format!("{target_lower}.");
    let mut scratch = Vec::new();
    let Ok((package, mut file, bytes_read, file_len)) =
        scanner::open_and_parse_header(from_file, &mut scratch, cancellation)
    else {
        return Vec::new();
    };

    // 1. Find all import indices whose package/object path belongs to `target_package_name`.
    let mut target_imports: HashSet<u32> = HashSet::new();
    for (i, imp) in package.imports.iter().enumerate() {
        let obj = imp.object_path.as_str().to_ascii_lowercase();
        if obj == target_lower || obj.starts_with(&target_prefix_dot) {
            target_imports.insert(i as u32);
        }
    }

    let mut sites: BTreeSet<String> = BTreeSet::new();
    let pkg_name = &package.summary.package_name;

    // 2. Check export header references (`class_index`, `super_index`, `template_index`).
    let matches_target_import = |idx: PackageIndex| -> bool {
        matches!(idx, PackageIndex::Import(i) if target_imports.contains(&i))
    };
    for exp in &package.exports {
        let local = local_object_path(pkg_name, exp.object_path.as_str());
        if matches_target_import(exp.class_index) {
            let target_str = package
                .resolve_index_str(exp.class_index)
                .unwrap_or(target_package_name);
            sites.insert(format!("{local} [class={target_str}]"));
        }
        if matches_target_import(exp.super_index) {
            let target_str = package
                .resolve_index_str(exp.super_index)
                .unwrap_or(target_package_name);
            sites.insert(format!("{local} [SuperStruct={target_str}]"));
        }
        if let Some(tpl) = exp.template_index
            && matches_target_import(tpl)
        {
            let target_str = package
                .resolve_index_str(tpl)
                .unwrap_or(target_package_name);
            sites.insert(format!("{local} [template={target_str}]"));
        }
    }

    // 3. Check soft object paths recorded in the header.
    for soft in &package.soft_object_paths {
        let s_lower = soft.to_ascii_lowercase();
        if s_lower == target_lower || s_lower.starts_with(&target_prefix_dot) {
            sites.insert(format!("[soft] {soft}"));
        }
    }

    // 4. Decode export properties when we need property-level attribution (cap at 12 sites).
    if sites.len() < 12
        && scanner::read_remaining_package_bytes(&mut file, &mut scratch, bytes_read, file_len)
            .is_ok()
    {
        let full_bytes = &scratch[..file_len];
        let context = AssetDecodeContext {
            source: full_bytes,
            package: &package,
            schemas: embedded_source_model(),
            property_filter: None,
        };
        let mut decoder = AssetDecodeSession::new(&context);
        let _ = ExportQueryOptions::default();
        for exp in &package.exports {
            if sites.len() >= 12 {
                break;
            }
            let Ok(Some(decoded)) = decoder.decode(exp) else {
                continue;
            };
            let local = local_object_path(pkg_name, exp.object_path.as_str());
            let mut flat = Vec::new();
            flatten_decoded_asset(&package, &decoded, &mut flat);
            for (prop_path, val) in flat {
                let val_lower = val.to_ascii_lowercase();
                if val_lower == target_lower
                    || val_lower.starts_with(&target_prefix_dot)
                    || val_lower.contains(&target_prefix_dot)
                {
                    sites.insert(format!("{local}.{prop_path} = {val}"));
                    if sites.len() >= 12 {
                        break;
                    }
                }
            }
        }
    }

    // Fallback: list matching import symbols if no export property matched directly (e.g., bytecode).
    if sites.is_empty() && !target_imports.is_empty() {
        for &imp_idx in &target_imports {
            if let Some(imp) = package.imports.get(imp_idx as usize) {
                sites.insert(format!("[import] {} ({})", imp.object_path, imp.class_path));
                if sites.len() >= 8 {
                    break;
                }
            }
        }
    }

    sites.into_iter().collect()
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct CookReport {
    pub(crate) config_path: String,
    pub(crate) directories_to_cook: Vec<String>,
    pub(crate) maps_to_cook: Vec<String>,
    pub(crate) always_cook_packages: Vec<String>,
    pub(crate) directories_to_never_cook: Vec<String>,
    pub(crate) seed_package_count: usize,
    pub(crate) closure: ClosureReport,
}

/// Computes offline cook-root closure from `Config/DefaultGame.ini` (`ProjectPackagingSettings`).
pub(crate) fn run_cook(
    project_root: &str,
    include_sizes: bool,
    cache_root: Option<&Path>,
    plugins: bool,
    cached: bool,
    cancellation: &CancellationToken,
) -> Result<CookReport, Failure> {
    let ini_path = Path::new(project_root)
        .join("Config")
        .join("DefaultGame.ini");
    let ini_text = fs::read_to_string(&ini_path).map_err(|error| {
        Failure::new(
            "io",
            format!("could not read {}: {error}", ini_path.display()),
            false,
        )
    })?;

    let settings = parse_packaging_settings(&ini_text);
    let catalog = open_ready_catalog(project_root, cache_root, plugins, cached, cancellation)?;

    let mut include_prefixes: Vec<String> = Vec::new();
    for dir in &settings.directories_to_cook {
        let mut norm = dir.clone();
        if !norm.ends_with('/') {
            norm.push('/');
        }
        include_prefixes.push(norm);
    }
    let mut exclude_prefixes: Vec<String> = Vec::new();
    for dir in &settings.directories_to_never_cook {
        let mut norm = dir.clone();
        if !norm.ends_with('/') {
            norm.push('/');
        }
        exclude_prefixes.push(norm);
    }

    let mut seeds: BTreeSet<String> = BTreeSet::new();
    if !include_prefixes.is_empty() {
        let dir_pkgs = catalog
            .packages_under_prefixes(&include_prefixes, &exclude_prefixes)
            .map_err(|e| Failure::new("catalog", e.to_string(), false))?;
        seeds.extend(dir_pkgs);
    }
    for map in &settings.maps_to_cook {
        seeds.insert(map.clone());
    }
    for pkg in &settings.always_cook_packages {
        seeds.insert(pkg.clone());
    }

    // If DefaultGame.ini specifies no explicit roots, fall back to all maps in Content/.
    if seeds.is_empty() {
        let all_maps = catalog
            .packages_under_prefixes(&["/Game/".to_owned()], &exclude_prefixes)
            .map_err(|e| Failure::new("catalog", e.to_string(), false))?;
        for path in all_maps {
            if path.to_ascii_lowercase().ends_with(".umap") {
                seeds.insert(path);
            }
        }
    }

    // Filter out seeds that do not exist in the committed index so stale DefaultGame.ini entries
    // do not abort the cook closure.
    let mut valid_roots = Vec::new();
    for seed in &seeds {
        if catalog
            .direct_dependencies(seed, &EdgeFilter::default())
            .is_ok()
        {
            valid_roots.push(seed.clone());
        }
    }

    let edges = EdgeFilter {
        hard: None,
        game: Some(true),
        build: None,
    };
    let closure = if valid_roots.is_empty() {
        ClosureReport {
            roots: Vec::new(),
            minus_roots: Vec::new(),
            total_packages: 0,
            total_bytes: 0,
            by_class: Vec::new(),
            packages: Vec::new(),
        }
    } else {
        catalog
            .dependency_closure(&valid_roots, &[], None, &edges, include_sizes)
            .map_err(|e| Failure::new("catalog", e.to_string(), false))?
    };

    Ok(CookReport {
        config_path: ini_path.to_string_lossy().replace('\\', "/"),
        directories_to_cook: settings.directories_to_cook,
        maps_to_cook: settings.maps_to_cook,
        always_cook_packages: settings.always_cook_packages,
        directories_to_never_cook: settings.directories_to_never_cook,
        seed_package_count: valid_roots.len(),
        closure,
    })
}

#[derive(Default)]
struct PackagingSettings {
    directories_to_cook: Vec<String>,
    maps_to_cook: Vec<String>,
    always_cook_packages: Vec<String>,
    directories_to_never_cook: Vec<String>,
}

fn parse_packaging_settings(ini: &str) -> PackagingSettings {
    let mut out = PackagingSettings::default();
    let mut in_section = false;
    for raw_line in ini.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_section = line.eq_ignore_ascii_case("[/Script/UnrealEd.ProjectPackagingSettings]");
            continue;
        }
        if !in_section {
            continue;
        }
        let cleaned = line.trim_start_matches(['+', '-', '.', '!']);
        let Some((key, val)) = cleaned.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        let extracted = extract_ini_path_value(val);
        if extracted.is_empty() {
            continue;
        }
        if key.eq_ignore_ascii_case("DirectoriesToAlwaysCook") {
            out.directories_to_cook.push(extracted);
        } else if key.eq_ignore_ascii_case("MapsToCook") {
            out.maps_to_cook.push(extracted);
        } else if key.eq_ignore_ascii_case("AlwaysCookPackages") {
            out.always_cook_packages.push(extracted);
        } else if key.eq_ignore_ascii_case("DirectoriesToNeverCook") {
            out.directories_to_never_cook.push(extracted);
        }
    }
    out
}

fn extract_ini_path_value(raw: &str) -> String {
    // Handles `(Path="/Game/...")`, `(FilePath="/Game/...")`, or bare `"/Game/..."`.
    if let Some(start) = raw.find('"')
        && let Some(end_rel) = raw[start + 1..].find('"')
    {
        return raw[start + 1..start + 1 + end_rel].trim().to_owned();
    }
    raw.trim_matches(['(', ')', '"', ' ']).to_owned()
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct SubclassNode {
    pub(crate) name: String,
    pub(crate) parent: String,
    pub(crate) kind: String,
    pub(crate) source: String,
    pub(crate) depth: usize,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct SubclassesReport {
    pub(crate) base_class: String,
    pub(crate) cpp_classes_indexed: usize,
    pub(crate) blueprint_classes_indexed: usize,
    pub(crate) total_subclasses: usize,
    pub(crate) subclasses: Vec<SubclassNode>,
}

/// Computes the transitive subclass tree for `base_class`, joining C++ headers under `Source/`
/// and `Plugins/*/Source/` with Blueprint `SuperStruct` inheritance from the Project Index.
pub(crate) fn run_subclasses(
    project_root: &str,
    base_class: &str,
    extra_source_dirs: &[PathBuf],
    cache_root: Option<&Path>,
    plugins: bool,
    cached: bool,
    cancellation: &CancellationToken,
) -> Result<SubclassesReport, Failure> {
    // 1. Scan C++ headers under Source/, Plugins/*/Source/, and any caller-supplied --source dirs.
    let mut source_roots = Vec::new();
    let root_path = Path::new(project_root);
    let main_source = root_path.join("Source");
    if main_source.is_dir() {
        source_roots.push(main_source);
    }
    let plugins_dir = root_path.join("Plugins");
    if plugins_dir.is_dir() {
        let _ = fast_fs::visit_dir_entries(&plugins_dir, |entry| {
            if matches!(entry.kind(), Ok(DirEntryKind::Directory)) {
                let p_src = plugins_dir.join(entry.file_name()).join("Source");
                if p_src.is_dir() {
                    source_roots.push(p_src);
                }
            }
            Ok(true)
        });
    }
    source_roots.extend(extra_source_dirs.iter().cloned());

    let cpp_edges = scan_cpp_subclasses(&source_roots)?;
    let cpp_classes_indexed = cpp_edges.len();

    // 2. Scan Blueprint headers from the Project Index (header-only: reads export `super_index`).
    let catalog = open_ready_catalog(project_root, cache_root, plugins, cached, cancellation)?;
    let bp_paths = catalog
        .class_suffix_packages(&["Blueprint".to_owned()])
        .map_err(|e| Failure::new("catalog", e.to_string(), false))?;
    let bp_edges = scan_blueprint_superstructs(root_path, &bp_paths, cancellation);
    let blueprint_classes_indexed = bp_edges.len();

    // 3. Build parent -> children map keyed by normalized Unreal class name (without A/U/F prefix
    //    and without `_C` suffix so C++ `ACharacter` seamlessly connects to Blueprint `Character`).
    let mut children_by_parent: BTreeMap<String, Vec<(String, String, String, String)>> =
        BTreeMap::new();
    for (child, parent, src) in cpp_edges {
        let key = normalize_ue_class_key(&parent);
        children_by_parent
            .entry(key)
            .or_default()
            .push((child, parent, "cpp".to_owned(), src));
    }
    for (child, parent, src) in bp_edges {
        let key = normalize_ue_class_key(&parent);
        children_by_parent.entry(key).or_default().push((
            child,
            parent,
            "blueprint".to_owned(),
            src,
        ));
    }
    for list in children_by_parent.values_mut() {
        list.sort_unstable();
        list.dedup();
    }

    // 4. BFS from `base_class`.
    let root_key = normalize_ue_class_key(base_class);
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(root_key.clone());
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    queue.push_back((root_key, 0));
    let mut subclasses = Vec::new();

    while let Some((parent_key, depth)) = queue.pop_front() {
        let Some(children) = children_by_parent.get(&parent_key) else {
            continue;
        };
        for (child_name, parent_display, kind, source) in children {
            let child_key = normalize_ue_class_key(child_name);
            if visited.insert(child_key.clone()) {
                subclasses.push(SubclassNode {
                    name: child_name.clone(),
                    parent: parent_display.clone(),
                    kind: kind.clone(),
                    source: source.clone(),
                    depth: depth + 1,
                });
                queue.push_back((child_key, depth + 1));
            }
        }
    }

    Ok(SubclassesReport {
        base_class: base_class.to_owned(),
        cpp_classes_indexed,
        blueprint_classes_indexed,
        total_subclasses: subclasses.len(),
        subclasses,
    })
}

fn normalize_ue_class_key(raw: &str) -> String {
    let short = raw.rsplit(['.', ':']).next().unwrap_or(raw).trim();
    let no_c = short.strip_suffix("_C").unwrap_or(short);
    // Strip standard Unreal C++ `A` / `U` prefix when followed by an uppercase letter
    // (e.g. `AActor` -> `actor`, `UUserWidget` -> `userwidget`).
    let bytes = no_c.as_bytes();
    let stripped =
        if bytes.len() >= 2 && matches!(bytes[0], b'A' | b'U') && bytes[1].is_ascii_uppercase() {
            &no_c[1..]
        } else {
            no_c
        };
    stripped.to_ascii_lowercase()
}

fn scan_cpp_subclasses(roots: &[PathBuf]) -> Result<Vec<(String, String, String)>, Failure> {
    if roots.is_empty() {
        return Ok(Vec::new());
    }
    let header_files = super::query::collect_query_files(roots, &[".h".to_owned()], None)?;
    let class_rx = Regex::new(
        r"\bclass\s+(?:[A-Z0-9_]+_API\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*(?:final\s*)?:\s*public\s+([A-Za-z_][A-Za-z0-9_:]*)",
    )
    .map_err(|e| Failure::new("internal", format!("cpp class regex failed: {e}"), false))?;

    let found: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());
    header_files.par_iter().for_each(|path| {
        let Ok(text) = fs::read_to_string(path) else {
            return;
        };
        let mut local = Vec::new();
        let display = path.to_string_lossy().replace('\\', "/");
        for cap in class_rx.captures_iter(&text) {
            if let (Some(child), Some(parent)) = (cap.get(1), cap.get(2)) {
                let p = parent
                    .as_str()
                    .rsplit("::")
                    .next()
                    .unwrap_or(parent.as_str());
                local.push((child.as_str().to_owned(), p.to_owned(), display.clone()));
            }
        }
        if !local.is_empty()
            && let Ok(mut guard) = found.lock()
        {
            guard.extend(local);
        }
    });
    Ok(found
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner()))
}

fn scan_blueprint_superstructs(
    project_root: &Path,
    bp_rel_paths: &[String],
    cancellation: &CancellationToken,
) -> Vec<(String, String, String)> {
    bp_rel_paths
        .par_iter()
        .filter_map(|rel| {
            let full = project_root.join(rel);
            let mut scratch = Vec::new();
            let (pkg, _, _, _) =
                scanner::open_and_parse_header(&full, &mut scratch, cancellation).ok()?;
            extract_blueprint_superstruct(&pkg, rel)
        })
        .collect()
}

fn extract_blueprint_superstruct(
    pkg: &Package,
    rel_path: &str,
) -> Option<(String, String, String)> {
    for exp in &pkg.exports {
        let cls = short_class_name(exp.class_path.as_ref().map(|p| p.as_str()));
        if !cls.ends_with("BlueprintGeneratedClass") {
            continue;
        }
        if matches!(exp.super_index, PackageIndex::Null) {
            continue;
        }
        let child = pkg.resolve_name(exp.object_name)?;
        let parent_full = pkg.resolve_index_str(exp.super_index)?;
        let parent = parent_full
            .rsplit(['.', ':'])
            .next()
            .unwrap_or(parent_full)
            .to_owned();
        return Some((child, parent, rel_path.to_owned()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direct_executor::project_index_io::PROJECT_INDEX_EXISTS;
    use std::time::SystemTime;

    /// A temporary project holding copies of fixture packages, removed on drop.
    struct TempProject {
        root: std::path::PathBuf,
    }

    impl TempProject {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "ue-shed-import-{name}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            let content = root.join("Project/Content/Assets");
            fs::create_dir_all(&content).unwrap();
            let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/unreal-project/Content/Fixture");
            for (from, to) in [
                ("Animation/A_FixtureMotion.uasset", "A_Motion.uasset"),
                ("Animation/SK_Fixture.uasset", "SK_Mesh.uasset"),
                ("Offline/L_OfflineWorld.umap", "L_World.umap"),
            ] {
                fs::copy(fixtures.join(from), content.join(to)).unwrap();
            }
            fs::write(content.join("SK_Mesh.uexp"), [1, 2, 3]).unwrap();
            Self { root }
        }

        fn project(&self) -> String {
            self.root.join("Project").to_string_lossy().into_owned()
        }
    }

    impl Drop for TempProject {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn catalog_files(cache: &Path) -> Vec<(String, Vec<u8>)> {
        let mut files = Vec::new();
        let mut pending = vec![cache.to_path_buf()];
        while let Some(directory) = pending.pop() {
            let Ok(entries) = fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else if !path
                    .extension()
                    .is_some_and(|extension| extension == "lock")
                {
                    files.push((
                        path.to_string_lossy().into_owned(),
                        fs::read(&path).unwrap_or_default(),
                    ));
                }
            }
        }
        files.sort();
        files
    }

    /// An import that is cancelled after its seed is staged, or that names a malformed path,
    /// publishes nothing: an empty cache stays without an index, and an existing index (even with
    /// `force`) keeps every byte. One that commits matches a local index; a second one is refused
    /// with `project_index_exists`.
    #[test]
    fn imports_that_do_not_commit_leave_the_cache_as_it_was() {
        let project = TempProject::new("io");
        let root = project.root.clone();
        let project_root = project.project();
        let cancel = CancellationToken::new();
        let exporter_cache = root.join("exporter-cache");
        run_refresh(&project_root, Some(&exporter_cache), false, &cancel).unwrap();
        let snapshot = root.join("export.catalog");
        run_export(&project_root, &snapshot, Some(&exporter_cache), false, None).unwrap();
        let changed = root.join("changed.txt");
        fs::write(&changed, "Content/Assets/L_World.umap\r\n").unwrap();

        let import = |force: bool| RefreshOptions {
            import: Some(ImportOptions {
                snapshot_path: snapshot.clone(),
                changed_paths_file: changed.clone(),
                only_read_only: false,
                force,
            }),
            changes: true,
            maximum_changes: crate::direct_executor::catalog::PROJECT_INDEX_MAX_REPORTED_CHANGES,
            ..default_refresh_options(IndexScope::Content)
        };
        let cancelled = |cache: &Path, force: bool| {
            let cancellation = CancellationToken::new();
            let mut catalog =
                open_catalog(&cache.to_string_lossy(), &project_root, IndexScope::Content).unwrap();
            let error = refresh_catalog(
                &mut catalog,
                &project_root,
                &import(force),
                &cancellation,
                |_| cancellation.cancel(),
            )
            .err()
            .expect("cancelled");
            assert_eq!(error.code, "cancelled");
        };

        let empty = root.join("empty-cache");
        cancelled(&empty, false);
        let status = run_status(&project_root, Some(&empty), false).unwrap();
        assert_eq!(serde_json::to_value(&status).unwrap()["status"], "absent");
        assert!(
            catalog_files(&empty)
                .iter()
                .all(|(path, _)| !path.ends_with(".catalog")),
            "the staged seed is removed"
        );

        let local = root.join("local-cache");
        run_refresh(&project_root, Some(&local), false, &cancel).unwrap();
        let before = catalog_files(&local);
        cancelled(&local, true);
        assert_eq!(catalog_files(&local), before, "a cancelled forced import");
        fs::write(&changed, "C:/Elsewhere/Content/A.uasset\n").unwrap();
        let error = run_import(
            &project_root,
            &snapshot,
            &changed,
            Some(&local),
            false,
            false,
            true,
            &cancel,
        )
        .err()
        .expect("an absolute path");
        assert_eq!(error.code, "invalid_request");
        assert!(error.message.contains("absolute"), "{}", error.message);
        assert_eq!(catalog_files(&local), before, "a malformed list");
        let error = run_import(
            &project_root,
            &snapshot,
            &changed,
            Some(&local),
            false,
            false,
            false,
            &cancel,
        )
        .err()
        .expect("an index exists");
        assert_eq!(error.code, "invalid_request", "the list is read first");

        fs::write(&changed, "").unwrap();
        let error = run_import(
            &project_root,
            &snapshot,
            &changed,
            Some(&local),
            false,
            false,
            false,
            &cancel,
        )
        .err()
        .expect("an index exists");
        assert_eq!(error.code, PROJECT_INDEX_EXISTS);
        assert!(error.message.contains("force"), "{}", error.message);
        assert_eq!(catalog_files(&local), before);

        // A damaged snapshot is the caller's mistake, not a damaged cache.
        let damaged = root.join("damaged.catalog");
        fs::write(&damaged, b"not a snapshot").unwrap();
        let error = run_import(
            &project_root,
            &damaged,
            &changed,
            Some(&empty),
            false,
            false,
            false,
            &cancel,
        )
        .err()
        .expect("a damaged snapshot");
        assert_eq!(error.code, "invalid_request");

        let imported = root.join("imported-cache");
        let output = run_import(
            &project_root,
            &snapshot,
            &changed,
            Some(&imported),
            false,
            false,
            false,
            &cancel,
        )
        .unwrap();
        let seed = output.seeded.as_ref().expect("the seed report");
        assert_eq!(seed.generation, 1);
        assert_eq!(output.summary.generation, 2);
        let local_summary = run_status(&project_root, Some(&local), false).unwrap();
        let imported_summary = run_status(&project_root, Some(&imported), false).unwrap();
        let digest = |status: &ProjectIndexStatusPayload| {
            serde_json::to_value(status).unwrap()["summary"]["inventoryDigest"].clone()
        };
        assert!(digest(&local_summary).is_string());
        assert_eq!(digest(&imported_summary), digest(&local_summary));
        let error = run_import(
            &project_root,
            &snapshot,
            &changed,
            Some(&imported),
            false,
            false,
            false,
            &cancel,
        )
        .err()
        .expect("a second import");
        assert_eq!(error.code, PROJECT_INDEX_EXISTS);
    }

    #[test]
    fn parses_default_game_ini_packaging_settings() {
        let ini = r#"
[/Script/EngineSettings.GameMapsSettings]
GameDefaultMap=/Game/Maps/Entry

[/Script/UnrealEd.ProjectPackagingSettings]
+DirectoriesToAlwaysCook=(Path="/Game/Data")
+MapsToCook=(FilePath="/Game/Maps/Main")
+AlwaysCookPackages=(FilePath="/Game/Core/DA_Config")
+DirectoriesToNeverCook=(Path="/Game/Dev")
"#;
        let parsed = parse_packaging_settings(ini);
        assert_eq!(parsed.directories_to_cook, vec!["/Game/Data"]);
        assert_eq!(parsed.maps_to_cook, vec!["/Game/Maps/Main"]);
        assert_eq!(parsed.always_cook_packages, vec!["/Game/Core/DA_Config"]);
        assert_eq!(parsed.directories_to_never_cook, vec!["/Game/Dev"]);
    }

    #[test]
    fn normalizes_cpp_and_blueprint_class_keys_consistently() {
        assert_eq!(normalize_ue_class_key("AActor"), "actor");
        assert_eq!(normalize_ue_class_key("/Script/Engine.Actor"), "actor");
        assert_eq!(normalize_ue_class_key("UUserWidget"), "userwidget");
        assert_eq!(normalize_ue_class_key("BP_Hero_C"), "bp_hero");
        assert_eq!(normalize_ue_class_key("BP_Hero"), "bp_hero");
    }
}
