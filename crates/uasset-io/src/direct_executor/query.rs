//! Fast native IO adapters for general-purpose offline package inspection and filtered
//! multi-package queries (`info`, `names`, `exp`, `dt`, `query`).
//!
//! Multi-file queries use a two-stage pipeline:
//! 1. Parallel directory discovery via `fast_fs::visit_dir_entries`.
//! 2. Per-file header-only probe via `scanner::open_and_parse_header` (16 KiB initial read).
//!    Files with zero matching exports never read their payload bytes or decode any export.
//!    Header-only queries (no `--fields`/`--where`/`--box`/`--root`/`--props`/`--rows`) never
//!    read export payloads even on matching files.
//! 3. Matching files that need property decoding finish reading from the already-open file handle
//!    and decode only matched exports with a selective property decode filter.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fast_fs::DirEntryKind;
use rayon::prelude::*;
use regex::{Regex, RegexBuilder};
use serde::Serialize;
use uasset_inspection::query::{
    BoundingBox2D, DataTableQueryOptions, ExportHeaderFilter, ExportQueryOptions, PackageInfo,
    PackageNameEntry, QUERY_SCHEMA_VERSION, QueriedDataTable, QueriedExport, WhereClause,
    package_info_from_package, package_names_from_package, query_package_datatables,
    query_package_exports, query_package_exports_header_only, select_matching_exports,
};

use super::{Failure, scanner};
use crate::cancellation::CancellationToken;

thread_local! {
    static QUERY_SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// Each audit worker's package buffer. Audits read matching packages through their
    /// selected exports (often most of a multi-MB mesh), so the buffer keeps up to
    /// [`AUDIT_SCRATCH_RETAIN_BYTES`] between files: freeing and zero-filling fresh pages for
    /// every package serializes the workers on the OS's page faults.
    static AUDIT_SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// The most an audit worker's buffer keeps between files.
const AUDIT_SCRATCH_RETAIN_BYTES: usize = 64 * 1024 * 1024;

/// Reverses Windows Git Bash / MSYS path rewriting on Unreal virtual paths
/// (e.g. `C:/Program Files/Git/Game/Maps/Foo` -> `/Game/Maps/Foo`).
///
/// Ordinary filesystem paths are returned unchanged.
#[must_use]
pub fn normalize_msys_unreal_path(input: &str) -> String {
    let normalized = input.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if bytes.len() < 4 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'/' {
        return input.to_owned();
    }
    let lower = normalized.to_ascii_lowercase();
    for marker in [
        "/git/game/",
        "/git/engine/",
        "/git/script/",
        "/git/temp/",
        "/msys64/game/",
        "/msys64/engine/",
        "/msys64/script/",
        "/msys64/temp/",
        "/msys32/game/",
        "/msys32/engine/",
        "/msys32/script/",
        "/msys32/temp/",
        "/mingw64/game/",
        "/mingw64/engine/",
        "/mingw64/script/",
        "/mingw64/temp/",
    ] {
        if let Some(pos) = lower.find(marker) {
            // Keep from `/Game/`, `/Engine/`, `/Script/`, or `/Temp/` onward.
            let prefix_end = marker
                .rfind('/')
                .and_then(|last| marker[..last].rfind('/'))
                .map_or(pos, |slash| pos + slash);
            return normalized[prefix_end..].to_owned();
        }
    }
    // Also catch bare `/Git/Game` without a trailing slash.
    for (suffix, replacement) in [
        ("/git/game", "/Game"),
        ("/git/engine", "/Engine"),
        ("/git/script", "/Script"),
        ("/msys64/game", "/Game"),
        ("/msys64/engine", "/Engine"),
        ("/msys64/script", "/Script"),
    ] {
        if lower.ends_with(suffix) {
            return replacement.to_owned();
        }
    }
    input.to_owned()
}

/// Resolves a CLI package path argument, supporting MSYS un-mangling, `/Game/...` virtual paths
/// resolved against the nearest `Content/` directory, and optional `.uasset`/`.umap` extension
/// probing.
pub(crate) fn resolve_package_path(input: &str, cwd: Option<&Path>) -> Result<PathBuf, Failure> {
    let cleaned = normalize_msys_unreal_path(input);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return Err(Failure::new(
            "invalid_request",
            "package path must not be empty",
            false,
        ));
    }

    // Handle `/Game/...` virtual paths relative to nearest Content/ directory.
    if let Some(rel) = trimmed
        .strip_prefix("/Game/")
        .or_else(|| trimmed.strip_prefix("/game/"))
    {
        // Strip optional `.ObjectName` suffix from object paths like `/Game/Foo/Bar.Bar`.
        let rel_pkg = rel.split('.').next().unwrap_or(rel);
        let search_start = match cwd {
            Some(dir) => dir.to_path_buf(),
            None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        };
        if let Some(content_dir) = find_nearest_content_root(&search_start) {
            let base = content_dir.join(rel_pkg);
            if let Some(found) = probe_package_or_dir(&base) {
                return Ok(found);
            }
        }
        return Err(Failure::new(
            "io",
            format!(
                "could not resolve virtual package path {trimmed:?} under any nearby Content/ directory"
            ),
            false,
        ));
    }

    let candidate = PathBuf::from(trimmed);
    if let Some(found) = probe_package_or_dir(&candidate) {
        return Ok(found);
    }

    // Preserve the original path so downstream error messages report the exact target.
    Ok(candidate)
}

fn probe_package_or_dir(base: &Path) -> Option<PathBuf> {
    if base.exists() {
        return Some(base.to_path_buf());
    }
    if base.extension().is_none() {
        for ext in ["uasset", "umap"] {
            let with_ext = base.with_extension(ext);
            if with_ext.exists() {
                return Some(with_ext);
            }
        }
    }
    None
}

fn find_nearest_content_root(start: &Path) -> Option<PathBuf> {
    let mut current = Some(start);
    while let Some(dir) = current {
        if dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("Content"))
        {
            return Some(dir.to_path_buf());
        }
        let content = dir.join("Content");
        if content.is_dir() {
            return Some(content);
        }
        current = dir.parent();
    }
    None
}

/// Compiles a case-insensitive regex for Unreal FName / class / property queries.
pub(crate) fn compile_query_regex(pattern: &str, flag_name: &str) -> Result<Regex, Failure> {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .map_err(|error| {
            Failure::new(
                "invalid_request",
                format!("invalid regex for {flag_name} ({pattern:?}): {error}"),
                false,
            )
        })
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CompiledHeaderFilter {
    pub(crate) class: Option<Regex>,
    pub(crate) name: Option<Regex>,
    pub(crate) outer: Option<Regex>,
    pub(crate) outer_class: Option<Regex>,
}

#[derive(Clone, Debug)]
pub(crate) struct CompiledWhereClause {
    pub(crate) path_pattern: String,
    pub(crate) value_regex: Regex,
}

#[derive(Clone, Debug)]
pub(crate) struct CompiledExportQuery {
    pub(crate) header: CompiledHeaderFilter,
    pub(crate) root_only: bool,
    pub(crate) include_all_properties: bool,
    pub(crate) fields: Vec<String>,
    pub(crate) child_fields: Vec<String>,
    pub(crate) where_clauses: Vec<CompiledWhereClause>,
    pub(crate) bounds_xy: Option<BoundingBox2D>,
    pub(crate) rows: Option<Regex>,
}

impl CompiledExportQuery {
    pub(crate) fn needs_body_decode(&self) -> bool {
        self.include_all_properties
            || !self.fields.is_empty()
            || !self.child_fields.is_empty()
            || !self.where_clauses.is_empty()
            || self.bounds_xy.is_some()
            || self.root_only
            || self.rows.is_some()
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct PackageExportQueryResult {
    pub(crate) schema_version: u8,
    pub(crate) path: String,
    pub(crate) package_name: String,
    pub(crate) exports: Vec<QueriedExport>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct PackageDataTableQueryResult {
    pub(crate) schema_version: u8,
    pub(crate) path: String,
    pub(crate) package_name: String,
    pub(crate) tables: Vec<QueriedDataTable>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct MultiPackageFileHit {
    pub(crate) path: String,
    pub(crate) package_name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) exports: Vec<QueriedExport>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) tables: Vec<QueriedDataTable>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct QueryFileError {
    pub(crate) path: String,
    pub(crate) code: String,
    pub(crate) message: String,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct MultiPackageQueryResult {
    pub(crate) schema_version: u8,
    pub(crate) files_scanned: usize,
    pub(crate) files_matched: usize,
    pub(crate) total_hits: usize,
    pub(crate) hits: Vec<MultiPackageFileHit>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) errors: Vec<QueryFileError>,
}

/// Normalizes a path to forward slashes for deterministic cross-platform output.
#[must_use]
pub(crate) fn slash_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Reads package header & metadata summary for `uasset info`.
pub(crate) fn package_info(
    path: &Path,
    cancellation: &CancellationToken,
) -> Result<PackageInfo, Failure> {
    let display = slash_path(path);
    let mut scratch = Vec::new();
    let (package, mut file, bytes_read, file_len) =
        scanner::open_and_parse_header(path, &mut scratch, cancellation)?;
    // Only read the full file when PackageMetadata lives beyond the already-read prefix.
    let metadata_bytes = if package.summary.metadata_offset.is_some() {
        if bytes_read < file_len {
            let _ = scanner::read_remaining_package_bytes(
                &mut file,
                &mut scratch,
                bytes_read,
                file_len,
            );
        }
        Some(&scratch[..file_len])
    } else {
        None
    };
    Ok(package_info_from_package(
        &display,
        &package,
        metadata_bytes,
    ))
}

/// Reads the full package name table (header-only; never reads export payloads) for `uasset names`.
pub(crate) fn package_names(
    path: &Path,
    filter: Option<&Regex>,
    cancellation: &CancellationToken,
) -> Result<Vec<PackageNameEntry>, Failure> {
    let mut scratch = Vec::new();
    let (package, _file, _bytes_read, _file_len) =
        scanner::open_and_parse_header(path, &mut scratch, cancellation)?;
    let mut entries = package_names_from_package(&package);
    if let Some(rx) = filter {
        entries.retain(|entry| rx.is_match(&entry.name));
    }
    Ok(entries)
}

/// Inspects and filters exports inside one package (`uasset exp`).
pub(crate) fn query_single_exports(
    path: &Path,
    query: &CompiledExportQuery,
    cancellation: &CancellationToken,
) -> Result<PackageExportQueryResult, Failure> {
    let display = slash_path(path);
    let mut scratch = Vec::new();
    let (package, mut file, bytes_read, file_len) =
        scanner::open_and_parse_header(path, &mut scratch, cancellation)?;

    let selected = select_with_compiled_header(&package, &query.header);
    if selected.is_empty() {
        return Ok(PackageExportQueryResult {
            schema_version: QUERY_SCHEMA_VERSION,
            path: display,
            package_name: package.summary.package_name,
            exports: Vec::new(),
        });
    }

    let exports = if !query.needs_body_decode() {
        query_package_exports_header_only(&package, &selected)
    } else {
        scanner::read_remaining_package_bytes(&mut file, &mut scratch, bytes_read, file_len)?;
        run_export_query_on_bytes(&package, &scratch[..file_len], &selected, query)
    };

    Ok(PackageExportQueryResult {
        schema_version: QUERY_SCHEMA_VERSION,
        path: display,
        package_name: package.summary.package_name,
        exports,
    })
}

/// Inspects and filters DataTable exports inside one package (`uasset dt`).
pub(crate) fn query_single_datatable(
    path: &Path,
    rows: Option<&Regex>,
    fields: &[String],
    where_clauses: &[CompiledWhereClause],
    cancellation: &CancellationToken,
) -> Result<PackageDataTableQueryResult, Failure> {
    let display = slash_path(path);
    let mut scratch = Vec::new();
    let (package, mut file, bytes_read, file_len) =
        scanner::open_and_parse_header(path, &mut scratch, cancellation)?;

    let has_dt = package.exports.iter().any(|e| {
        e.class_path
            .as_ref()
            .is_some_and(|c| c.as_str().contains("DataTable"))
    });
    if !has_dt {
        return Ok(PackageDataTableQueryResult {
            schema_version: QUERY_SCHEMA_VERSION,
            path: display,
            package_name: package.summary.package_name,
            tables: Vec::new(),
        });
    }

    scanner::read_remaining_package_bytes(&mut file, &mut scratch, bytes_read, file_len)?;
    let tables =
        run_datatable_query_on_bytes(&package, &scratch[..file_len], rows, fields, where_clauses);

    Ok(PackageDataTableQueryResult {
        schema_version: QUERY_SCHEMA_VERSION,
        path: display,
        package_name: package.summary.package_name,
        tables,
    })
}

/// Recursively collects files matching `extensions` (normalized lowercase without leading dot)
/// across arbitrary files and directories using parallel `fast_fs::visit_dir_entries`.
pub(crate) fn collect_query_files(
    roots: &[PathBuf],
    extensions: &[String],
    concurrency: Option<usize>,
) -> Result<Vec<PathBuf>, Failure> {
    let normalized_exts: Vec<String> = extensions
        .iter()
        .map(|ext| ext.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|ext| !ext.is_empty())
        .collect();

    let mut direct_files = Vec::new();
    let mut dirs = Vec::new();
    for root in roots {
        if !root.exists() {
            return Err(Failure::new(
                "io",
                format!("path does not exist: {}", root.display()),
                false,
            ));
        }
        if root.is_file() {
            direct_files.push(root.clone());
        } else if root.is_dir() {
            dirs.push(root.clone());
        }
    }

    let collected = Mutex::new(direct_files);
    let walk_dir_task = |dir: PathBuf, exts: &[String], out: &Mutex<Vec<PathBuf>>| {
        fn visit<'a>(
            scope: &rayon::Scope<'a>,
            dir: PathBuf,
            exts: &'a [String],
            out: &'a Mutex<Vec<PathBuf>>,
        ) {
            let mut local_files = Vec::new();
            let mut subdirs = Vec::new();
            let _ = fast_fs::visit_dir_entries(&dir, |entry| {
                let Ok(kind) = entry.kind() else {
                    return Ok(true);
                };
                match kind {
                    DirEntryKind::Directory => {
                        subdirs.push(dir.join(entry.file_name()));
                    }
                    DirEntryKind::File => {
                        let path = dir.join(entry.file_name());
                        if matches_extension(&path, exts) {
                            local_files.push(path);
                        }
                    }
                    DirEntryKind::Other => {}
                }
                Ok(true)
            });
            if !local_files.is_empty()
                && let Ok(mut guard) = out.lock()
            {
                guard.extend(local_files);
            }
            for sub in subdirs {
                scope.spawn(move |s| visit(s, sub, exts, out));
            }
        }

        rayon::scope(|scope| {
            visit(scope, dir, exts, out);
        });
    };

    if !dirs.is_empty() {
        run_in_pool(concurrency, || {
            dirs.into_par_iter().for_each(|dir| {
                walk_dir_task(dir, &normalized_exts, &collected);
            });
        })?;
    }

    let mut files = collected
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    files.sort_by_cached_key(|p| slash_path(p));
    files.dedup();
    Ok(files)
}

fn matches_extension(path: &Path, normalized_exts: &[String]) -> bool {
    if normalized_exts.is_empty() {
        return true;
    }
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        normalized_exts
            .iter()
            .any(|ext| e.eq_ignore_ascii_case(ext))
    })
}

/// Runs a header-first parallel query across arbitrary files and directories (`uasset query`).
pub(crate) fn query_packages(
    roots: &[PathBuf],
    extensions: &[String],
    query: &CompiledExportQuery,
    concurrency: Option<usize>,
    cancellation: &CancellationToken,
) -> Result<MultiPackageQueryResult, Failure> {
    let files = collect_query_files(roots, extensions, concurrency)?;
    let files_scanned = files.len();

    enum FileOutcome {
        Empty,
        Hit(MultiPackageFileHit),
        Error(QueryFileError),
    }

    let outcomes: Vec<FileOutcome> = run_in_pool(concurrency, || {
        files
            .par_iter()
            .map(|path| {
                QUERY_SCRATCH.with(|cell| {
                    let mut scratch = cell.borrow_mut();
                    let result = process_query_file(path, query, &mut scratch, cancellation);
                    scanner::trim_header_scratch(&mut scratch);
                    match result {
                        Ok(Some(hit)) => FileOutcome::Hit(hit),
                        Ok(None) => FileOutcome::Empty,
                        Err(err) => FileOutcome::Error(QueryFileError {
                            path: slash_path(path),
                            code: err.code,
                            message: err.message,
                        }),
                    }
                })
            })
            .collect()
    })?;

    let mut hits = Vec::new();
    let mut errors = Vec::new();
    let mut total_hits = 0usize;
    for outcome in outcomes {
        match outcome {
            FileOutcome::Empty => {}
            FileOutcome::Hit(hit) => {
                total_hits +=
                    hit.exports.len() + hit.tables.iter().map(|t| t.rows.len()).sum::<usize>();
                hits.push(hit);
            }
            FileOutcome::Error(err) => errors.push(err),
        }
    }

    Ok(MultiPackageQueryResult {
        schema_version: QUERY_SCHEMA_VERSION,
        files_scanned,
        files_matched: hits.len(),
        total_hits,
        hits,
        errors,
    })
}

fn process_query_file(
    path: &Path,
    query: &CompiledExportQuery,
    scratch: &mut Vec<u8>,
    cancellation: &CancellationToken,
) -> Result<Option<MultiPackageFileHit>, Failure> {
    let (package, mut file, bytes_read, file_len) =
        scanner::open_and_parse_header(path, scratch, cancellation)?;

    let selected = select_with_compiled_header(&package, &query.header);
    if selected.is_empty() {
        return Ok(None);
    }

    // DataTable row query mode when `--rows` is supplied.
    if let Some(rows_rx) = &query.rows {
        let has_dt = selected.iter().any(|&idx| {
            package.exports.get(idx).is_some_and(|e| {
                e.class_path
                    .as_ref()
                    .is_some_and(|c| c.as_str().contains("DataTable"))
            })
        });
        if !has_dt {
            return Ok(None);
        }
        scanner::read_remaining_package_bytes(&mut file, scratch, bytes_read, file_len)?;
        let mut tables = run_datatable_query_on_bytes(
            &package,
            &scratch[..file_len],
            Some(rows_rx),
            &query.fields,
            &query.where_clauses,
        );
        tables.retain(|t| !t.rows.is_empty());
        if tables.is_empty() {
            return Ok(None);
        }
        return Ok(Some(MultiPackageFileHit {
            path: slash_path(path),
            package_name: package.summary.package_name,
            exports: Vec::new(),
            tables,
        }));
    }

    let exports = if !query.needs_body_decode() {
        query_package_exports_header_only(&package, &selected)
    } else {
        scanner::read_remaining_package_bytes(&mut file, scratch, bytes_read, file_len)?;
        run_export_query_on_bytes(&package, &scratch[..file_len], &selected, query)
    };

    if exports.is_empty() {
        return Ok(None);
    }

    Ok(Some(MultiPackageFileHit {
        path: slash_path(path),
        package_name: package.summary.package_name,
        exports,
        tables: Vec::new(),
    }))
}

pub(crate) fn select_with_compiled_header(
    package: &uasset_parser::Package,
    header: &CompiledHeaderFilter,
) -> Vec<usize> {
    let class_pred = |short: &str, full: &str| {
        header
            .class
            .as_ref()
            .is_none_or(|rx| rx.is_match(short) || rx.is_match(full))
    };
    let name_pred = |short: &str, full: &str| {
        header
            .name
            .as_ref()
            .is_none_or(|rx| rx.is_match(short) || rx.is_match(full))
    };
    let outer_pred = |short: &str, full: &str| {
        header
            .outer
            .as_ref()
            .is_none_or(|rx| rx.is_match(short) || rx.is_match(full))
    };
    let outer_class_pred = |short: &str, full: &str| {
        header
            .outer_class
            .as_ref()
            .is_none_or(|rx| rx.is_match(short) || rx.is_match(full))
    };

    let filter = ExportHeaderFilter {
        class_matches: header.class.as_ref().map(|_| &class_pred as _),
        name_matches: header.name.as_ref().map(|_| &name_pred as _),
        outer_matches: header.outer.as_ref().map(|_| &outer_pred as _),
        outer_class_matches: header.outer_class.as_ref().map(|_| &outer_class_pred as _),
    };
    select_matching_exports(package, &filter)
}

type BoxedValuePredicate<'a> = Box<dyn Fn(&str) -> bool + Sync + 'a>;

fn build_value_predicates<'a>(clauses: &'a [CompiledWhereClause]) -> Vec<BoxedValuePredicate<'a>> {
    clauses
        .iter()
        .map(|clause| {
            let rx = &clause.value_regex;
            Box::new(move |val: &str| rx.is_match(val)) as BoxedValuePredicate<'a>
        })
        .collect()
}

fn run_export_query_on_bytes(
    package: &uasset_parser::Package,
    bytes: &[u8],
    selected: &[usize],
    query: &CompiledExportQuery,
) -> Vec<QueriedExport> {
    let preds = build_value_predicates(&query.where_clauses);
    let where_clauses: Vec<WhereClause<'_>> = query
        .where_clauses
        .iter()
        .zip(preds.iter())
        .map(|(clause, pred)| WhereClause {
            path_pattern: &clause.path_pattern,
            value_matches: pred.as_ref(),
        })
        .collect();

    let options = ExportQueryOptions {
        root_only: query.root_only,
        include_all_properties: query.include_all_properties,
        fields: &query.fields,
        child_fields: &query.child_fields,
        where_clauses: &where_clauses,
        bounds_xy: query.bounds_xy,
    };
    query_package_exports(package, bytes, selected, &options)
}

fn run_datatable_query_on_bytes(
    package: &uasset_parser::Package,
    bytes: &[u8],
    rows: Option<&Regex>,
    fields: &[String],
    where_clauses: &[CompiledWhereClause],
) -> Vec<QueriedDataTable> {
    let row_pred = |row_name: &str| rows.is_none_or(|rx| rx.is_match(row_name));
    let preds = build_value_predicates(where_clauses);
    let clauses: Vec<WhereClause<'_>> = where_clauses
        .iter()
        .zip(preds.iter())
        .map(|(clause, pred)| WhereClause {
            path_pattern: &clause.path_pattern,
            value_matches: pred.as_ref(),
        })
        .collect();

    let options = DataTableQueryOptions {
        row_matches: rows.map(|_| &row_pred as _),
        fields,
        where_clauses: &clauses,
    };
    query_package_datatables(package, bytes, &options)
}

/// Reads a package's header and then, only when `select` names any export, the bytes of the
/// selected exports: the bulk-data tail and every unselected export past the header are never
/// read. Selected exports that cover most of the range from the header to the last of them are
/// read in one contiguous read; sparse ones (a level's mesh components, a mesh's body setup after
/// its large render data) are read span by span. Returns the package, the selected export
/// indices and the length of `scratch` the decode may use; only the header and the selected
/// spans in it hold this package's bytes.
pub(crate) fn read_selected_exports(
    path: &Path,
    scratch: &mut Vec<u8>,
    select: &(dyn Fn(&uasset_parser::Package) -> Vec<usize> + Sync),
    cancellation: &CancellationToken,
) -> Result<(uasset_parser::Package, Vec<usize>, usize), Failure> {
    read_exports(path, scratch, select, cancellation, false)
}

/// [`read_selected_exports`], optionally always reading span by span.
pub(crate) fn read_exports(
    path: &Path,
    scratch: &mut Vec<u8>,
    select: &(dyn Fn(&uasset_parser::Package) -> Vec<usize> + Sync),
    cancellation: &CancellationToken,
    always_sparse: bool,
) -> Result<(uasset_parser::Package, Vec<usize>, usize), Failure> {
    let (package, mut file, bytes_read, file_len) =
        scanner::open_and_parse_header(path, scratch, cancellation)?;
    let selected = select(&package);
    let spans = export_spans(&package, &selected, bytes_read, file_len);
    let Some(&(_, end)) = spans.last() else {
        return Ok((package, selected, bytes_read));
    };
    let wanted: usize = spans.iter().map(|(start, end)| end - start).sum();
    if !always_sparse && wanted.saturating_mul(2) >= end - bytes_read {
        scanner::read_remaining_package_bytes(&mut file, scratch, bytes_read, end)?;
    } else {
        scanner::read_package_spans(&mut file, scratch, bytes_read, &spans, end)?;
    }
    Ok((package, selected, end))
}

/// The selected exports' byte ranges past the header, clamped to the file, sorted and merged.
fn export_spans(
    package: &uasset_parser::Package,
    selected: &[usize],
    header_len: usize,
    file_len: usize,
) -> Vec<(usize, usize)> {
    let offset = |value: u64| usize::try_from(value).unwrap_or(file_len).min(file_len);
    let mut spans: Vec<(usize, usize)> = selected
        .iter()
        .filter_map(|&index| package.exports.get(index))
        .map(|export| {
            let start = export.serial_offset.get();
            let end = start.saturating_add(export.serial_size);
            (offset(start).max(header_len), offset(end))
        })
        .filter(|(start, end)| start < end)
        .collect();
    spans.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// What a multi-package audit scan found: how many files it listed, and for each file whose
/// header selected an export (in path order), its output or why it couldn't be read.
pub(crate) struct SelectedExportScan<T> {
    pub(crate) files_scanned: usize,
    pub(crate) outcomes: Vec<(String, Result<T, Failure>)>,
}

/// Runs a header-first audit across files and directories, as [`query_packages`] does: each file
/// is opened on the worker pool, `select` picks the exports to decode from its header, files it
/// selects nothing in are dropped without reading past the header, and the rest are read through
/// their last selected export and handed to `inspect` with their slash-separated path. Outcomes
/// keep the sorted file order whatever thread produced them.
pub(crate) fn scan_selected_exports<T: Send>(
    roots: &[PathBuf],
    extensions: &[String],
    concurrency: Option<usize>,
    select: &(dyn Fn(&uasset_parser::Package) -> Vec<usize> + Sync),
    inspect: &(dyn Fn(&str, &uasset_parser::Package, &[u8]) -> T + Sync),
    cancellation: &CancellationToken,
) -> Result<SelectedExportScan<T>, Failure> {
    let files = collect_query_files(roots, extensions, concurrency)?;
    let outcomes: Vec<Option<(String, Result<T, Failure>)>> = run_in_pool(concurrency, || {
        files
            .par_iter()
            .map(|path| {
                AUDIT_SCRATCH.with(|cell| {
                    let mut scratch = cell.borrow_mut();
                    let display = slash_path(path);
                    let outcome =
                        match read_selected_exports(path, &mut scratch, select, cancellation) {
                            Ok((_, selected, _)) if selected.is_empty() => None,
                            Ok((package, _, source_len)) => {
                                Some(Ok(inspect(&display, &package, &scratch[..source_len])))
                            }
                            Err(error) => Some(Err(error)),
                        };
                    if scratch.len() > AUDIT_SCRATCH_RETAIN_BYTES {
                        *scratch = Vec::new();
                    }
                    outcome.map(|outcome| (display, outcome))
                })
            })
            .collect()
    })?;
    Ok(SelectedExportScan {
        files_scanned: files.len(),
        outcomes: outcomes.into_iter().flatten().collect(),
    })
}

pub(crate) fn run_in_pool<R: Send>(
    concurrency: Option<usize>,
    work: impl FnOnce() -> R + Send,
) -> Result<R, Failure> {
    match concurrency {
        Some(threads) if threads > 0 => {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .map_err(|error| {
                    Failure::new(
                        "internal",
                        format!("could not create worker pool ({threads} threads): {error}"),
                        false,
                    )
                })?;
            Ok(pool.install(work))
        }
        _ => Ok(work()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_msys_rewritten_unreal_paths() {
        assert_eq!(
            normalize_msys_unreal_path("C:/Program Files/Git/Game/Maps/L_Town"),
            "/Game/Maps/L_Town"
        );
        assert_eq!(
            normalize_msys_unreal_path(r"C:\Program Files\Git\Game\Data\DT_Items.uasset"),
            "/Game/Data/DT_Items.uasset"
        );
        assert_eq!(
            normalize_msys_unreal_path("C:/msys64/Script/Engine.PlayerStart"),
            "/Script/Engine.PlayerStart"
        );
        assert_eq!(
            normalize_msys_unreal_path("C:/Program Files/Git/Game"),
            "/Game"
        );
        // Normal project paths are never mangled.
        assert_eq!(
            normalize_msys_unreal_path("D:/Projects/MyGame/Content/Maps/L_Town.umap"),
            "D:/Projects/MyGame/Content/Maps/L_Town.umap"
        );
    }

    #[test]
    fn queries_fixture_directory_with_header_only_and_filtered_modes() {
        let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/unreal-project/Content/Fixture");
        let cancel = CancellationToken::new();

        // Header-only query for WorldSettings across all fixture packages.
        let query = CompiledExportQuery {
            header: CompiledHeaderFilter {
                class: Some(compile_query_regex("^WorldSettings$", "--class").expect("regex")),
                ..Default::default()
            },
            root_only: false,
            include_all_properties: false,
            fields: Vec::new(),
            child_fields: Vec::new(),
            where_clauses: Vec::new(),
            bounds_xy: None,
            rows: None,
        };
        let result = query_packages(
            std::slice::from_ref(&fixture_root),
            &[".uasset".to_owned(), ".umap".to_owned()],
            &query,
            Some(2),
            &cancel,
        )
        .expect("query succeeds");
        assert!(result.files_scanned > 0);
        assert!(result.files_matched > 0);
        assert!(result.errors.is_empty());
        assert!(result.hits.iter().all(|h| {
            h.exports
                .iter()
                .all(|e| e.class_name == "WorldSettings" && e.properties.is_empty())
        }));

        // DataTable query via `--rows`.
        let dt_query = CompiledExportQuery {
            header: CompiledHeaderFilter::default(),
            root_only: false,
            include_all_properties: false,
            fields: Vec::new(),
            child_fields: Vec::new(),
            where_clauses: Vec::new(),
            bounds_xy: None,
            rows: Some(compile_query_regex(".*", "--rows").expect("regex")),
        };
        let dt_result = query_packages(
            &[fixture_root.join("Authoring")],
            &[".uasset".to_owned()],
            &dt_query,
            Some(2),
            &cancel,
        )
        .expect("dt query succeeds");
        assert!(dt_result.total_hits > 0);
        assert!(dt_result.hits.iter().any(|h| !h.tables.is_empty()));
    }
}
