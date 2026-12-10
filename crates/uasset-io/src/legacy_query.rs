//! Human-facing CLI adapters for `uasset info`, `uasset names`, `uasset exp`, `uasset dt`, and
//! `uasset query`.
//!
//! Owns only strict CLI parsing and compact output rendering. All filesystem discovery, header
//! probing, and parallel execution live in `direct_executor::query`.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::{self, Write};

use serde_json::json;
use uasset_inspection::query::{BoundingBox2D, PackageInfo, PackageNameEntry, QueriedExport};

use crate::cancellation::CancellationToken;
use crate::direct_executor::Failure;
use crate::direct_executor::query::{
    CompiledExportQuery, CompiledHeaderFilter, CompiledWhereClause, MultiPackageQueryResult,
    PackageDataTableQueryResult, PackageExportQueryResult, compile_query_regex, package_info,
    package_names, query_packages, query_single_datatable, query_single_exports,
    resolve_package_path,
};

pub(crate) const EXIT_SUCCESS: u8 = 0;
const EXIT_MALFORMED: u8 = 2;
const EXIT_UNSUPPORTED: u8 = 3;
const EXIT_IO: u8 = 4;
const EXIT_INTERNAL: u8 = 5;
const EXIT_RESOURCE_LIMIT: u8 = 7;
pub(crate) const EXIT_USAGE: u8 = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueryFormat {
    Text,
    Tsv,
    Flat,
    Table,
    Json,
}

pub(crate) fn try_run(command: &str, args: &[OsString]) -> Option<u8> {
    match command {
        "info" => Some(run_info(args)),
        "names" => Some(run_names(args)),
        "exp" => Some(run_exp(args)),
        "dt" => Some(run_dt(args)),
        "query" => Some(run_query(args)),
        _ => None,
    }
}

fn run_info(args: &[OsString]) -> u8 {
    let mut format = QueryFormat::Text;
    let mut target: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("info argument is not valid UTF-8");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INFO_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s, &[QueryFormat::Text, QueryFormat::Json])) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown info option {text:?}"));
        } else if target.is_some() {
            return usage_err("info accepts exactly one package path");
        } else {
            target = Some(text.to_owned());
        }
        i += 1;
    }

    let Some(raw_path) = target else {
        return usage_err("info requires a package path");
    };
    let path = match resolve_package_path(&raw_path, None) {
        Ok(p) => p,
        Err(err) => return emit_failure(format, &raw_path, err),
    };
    let cancel = CancellationToken::new();
    match package_info(&path, &cancel) {
        Ok(info) => match format {
            QueryFormat::Json => write_json_line(&info),
            _ => write_stdout(render_info_text(&info).as_bytes()),
        },
        Err(err) => emit_failure(format, &raw_path, err),
    }
}

fn run_names(args: &[OsString]) -> u8 {
    let mut format = QueryFormat::Text;
    let mut target: Option<String> = None;
    let mut pattern: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("names argument is not valid UTF-8");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(NAMES_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s, &[QueryFormat::Text, QueryFormat::Json])) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown names option {text:?}"));
        } else if target.is_none() {
            target = Some(text.to_owned());
        } else if pattern.is_none() {
            pattern = Some(text.to_owned());
        } else {
            return usage_err("names accepts <path> and an optional [regex]");
        }
        i += 1;
    }

    let Some(raw_path) = target else {
        return usage_err("names requires a package path");
    };
    let regex = match pattern
        .as_deref()
        .map(|p| compile_query_regex(p, "pattern"))
        .transpose()
    {
        Ok(rx) => rx,
        Err(err) => return usage_err(&err.message),
    };
    let path = match resolve_package_path(&raw_path, None) {
        Ok(p) => p,
        Err(err) => return emit_failure(format, &raw_path, err),
    };
    let cancel = CancellationToken::new();
    match package_names(&path, regex.as_ref(), &cancel) {
        Ok(entries) => match format {
            QueryFormat::Json => write_json_line(&entries),
            _ => write_stdout(render_names_text(&entries).as_bytes()),
        },
        Err(err) => emit_failure(format, &raw_path, err),
    }
}

fn run_exp(args: &[OsString]) -> u8 {
    let mut format = QueryFormat::Text;
    let mut target: Option<String> = None;
    let mut class_pat: Option<String> = None;
    let mut name_pat: Option<String> = None;
    let mut outer_pat: Option<String> = None;
    let mut outer_class_pat: Option<String> = None;
    let mut root_only = false;
    let mut fields: Vec<String> = Vec::new();
    let mut child_fields: Vec<String> = Vec::new();
    let mut raw_wheres: Vec<String> = Vec::new();
    let mut raw_box: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("exp argument is not valid UTF-8");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(EXP_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| {
                parse_format(
                    &s,
                    &[QueryFormat::Text, QueryFormat::Flat, QueryFormat::Json],
                )
            }) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--class") {
            match val {
                Ok(s) => class_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--name") {
            match val {
                Ok(s) => name_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--outer") {
            match val {
                Ok(s) => outer_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--outer-class") {
            match val {
                Ok(s) => outer_class_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--fields") {
            match val {
                Ok(s) => extend_csv(&s, &mut fields),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--child-fields") {
            match val {
                Ok(s) => extend_csv(&s, &mut child_fields),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--where") {
            match val {
                Ok(s) => raw_wheres.push(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--box") {
            match val {
                Ok(s) => raw_box = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if text == "--root" {
            root_only = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown exp option {text:?}"));
        } else if target.is_some() {
            return usage_err("exp accepts exactly one package path");
        } else {
            target = Some(text.to_owned());
        }
        i += 1;
    }

    let Some(raw_path) = target else {
        return usage_err("exp requires a package path");
    };
    let compiled = match compile_export_query(
        class_pat.as_deref(),
        name_pat.as_deref(),
        outer_pat.as_deref(),
        outer_class_pat.as_deref(),
        None,
        root_only,
        true,
        fields,
        child_fields,
        &raw_wheres,
        raw_box.as_deref(),
    ) {
        Ok(q) => q,
        Err(e) => return usage_err(&e),
    };

    let path = match resolve_package_path(&raw_path, None) {
        Ok(p) => p,
        Err(err) => return emit_failure(format, &raw_path, err),
    };
    let cancel = CancellationToken::new();
    match query_single_exports(&path, &compiled, &cancel) {
        Ok(result) => match format {
            QueryFormat::Json => write_json_line(&result),
            QueryFormat::Flat => write_stdout(render_exp_flat(&result).as_bytes()),
            _ => write_stdout(render_exp_text(&result).as_bytes()),
        },
        Err(err) => emit_failure(format, &raw_path, err),
    }
}

fn run_dt(args: &[OsString]) -> u8 {
    let mut format = QueryFormat::Text;
    let mut target: Option<String> = None;
    let mut rows_pat: Option<String> = None;
    let mut fields: Vec<String> = Vec::new();
    let mut raw_wheres: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("dt argument is not valid UTF-8");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(DT_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| {
                parse_format(
                    &s,
                    &[
                        QueryFormat::Text,
                        QueryFormat::Table,
                        QueryFormat::Flat,
                        QueryFormat::Json,
                    ],
                )
            }) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--rows") {
            match val {
                Ok(s) => rows_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--fields") {
            match val {
                Ok(s) => extend_csv(&s, &mut fields),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--where") {
            match val {
                Ok(s) => raw_wheres.push(s),
                Err(e) => return usage_err(&e),
            }
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown dt option {text:?}"));
        } else if target.is_some() {
            return usage_err("dt accepts exactly one package path");
        } else {
            target = Some(text.to_owned());
        }
        i += 1;
    }

    let Some(raw_path) = target else {
        return usage_err("dt requires a DataTable package path");
    };
    let rows_rx = match rows_pat
        .as_deref()
        .map(|p| compile_query_regex(p, "--rows"))
        .transpose()
    {
        Ok(rx) => rx,
        Err(e) => return usage_err(&e.message),
    };
    let wheres = match parse_where_clauses(&raw_wheres) {
        Ok(w) => w,
        Err(e) => return usage_err(&e),
    };

    let path = match resolve_package_path(&raw_path, None) {
        Ok(p) => p,
        Err(err) => return emit_failure(format, &raw_path, err),
    };
    let cancel = CancellationToken::new();
    match query_single_datatable(&path, rows_rx.as_ref(), &fields, &wheres, &cancel) {
        Ok(result) => match format {
            QueryFormat::Json => write_json_line(&result),
            QueryFormat::Flat => write_stdout(render_dt_flat(&result).as_bytes()),
            QueryFormat::Table => write_stdout(render_dt_table(&result, &fields).as_bytes()),
            _ => write_stdout(render_dt_text(&result).as_bytes()),
        },
        Err(err) => emit_failure(format, &raw_path, err),
    }
}

fn run_query(args: &[OsString]) -> u8 {
    let mut format = QueryFormat::Text;
    let mut raw_roots: Vec<String> = Vec::new();
    let mut extensions: Vec<String> = Vec::new();
    let mut class_pat: Option<String> = None;
    let mut name_pat: Option<String> = None;
    let mut outer_pat: Option<String> = None;
    let mut outer_class_pat: Option<String> = None;
    let mut rows_pat: Option<String> = None;
    let mut root_only = false;
    let mut include_all_properties = false;
    let mut fields: Vec<String> = Vec::new();
    let mut child_fields: Vec<String> = Vec::new();
    let mut raw_wheres: Vec<String> = Vec::new();
    let mut raw_box: Option<String> = None;
    let mut concurrency: Option<usize> = None;
    let mut quiet = false;

    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("query argument is not valid UTF-8");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(QUERY_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| {
                parse_format(
                    &s,
                    &[
                        QueryFormat::Text,
                        QueryFormat::Tsv,
                        QueryFormat::Flat,
                        QueryFormat::Json,
                    ],
                )
            }) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--ext") {
            match val {
                Ok(s) => extend_csv(&s, &mut extensions),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--class") {
            match val {
                Ok(s) => class_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--name") {
            match val {
                Ok(s) => name_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--outer") {
            match val {
                Ok(s) => outer_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--outer-class") {
            match val {
                Ok(s) => outer_class_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--rows") {
            match val {
                Ok(s) => rows_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--fields") {
            match val {
                Ok(s) => extend_csv(&s, &mut fields),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--child-fields") {
            match val {
                Ok(s) => extend_csv(&s, &mut child_fields),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--where") {
            match val {
                Ok(s) => raw_wheres.push(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--box") {
            match val {
                Ok(s) => raw_box = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--concurrency") {
            match val.and_then(|s| {
                s.parse::<usize>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| "--concurrency requires a positive integer".to_owned())
            }) {
                Ok(n) => concurrency = Some(n),
                Err(e) => return usage_err(&e),
            }
        } else if text == "--root" {
            root_only = true;
        } else if text == "--props" {
            include_all_properties = true;
        } else if text == "--quiet" {
            quiet = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown query option {text:?}"));
        } else {
            raw_roots.push(text.to_owned());
        }
        i += 1;
    }

    if raw_roots.is_empty() {
        return usage_err("query requires at least one file or directory path");
    }
    if extensions.is_empty() {
        extensions = vec![".uasset".to_owned(), ".umap".to_owned()];
    }

    let compiled = match compile_export_query(
        class_pat.as_deref(),
        name_pat.as_deref(),
        outer_pat.as_deref(),
        outer_class_pat.as_deref(),
        rows_pat.as_deref(),
        root_only,
        include_all_properties,
        fields,
        child_fields,
        &raw_wheres,
        raw_box.as_deref(),
    ) {
        Ok(q) => q,
        Err(e) => return usage_err(&e),
    };

    let mut roots = Vec::with_capacity(raw_roots.len());
    for raw in &raw_roots {
        match resolve_package_path(raw, None) {
            Ok(p) => roots.push(p),
            Err(err) => return emit_failure(format, raw, err),
        }
    }

    let cancel = CancellationToken::new();
    match query_packages(&roots, &extensions, &compiled, concurrency, &cancel) {
        Ok(result) => {
            let status = match format {
                QueryFormat::Json => write_json_line(&result),
                QueryFormat::Tsv => write_stdout(render_query_tsv(&result).as_bytes()),
                QueryFormat::Flat => write_stdout(render_query_flat(&result).as_bytes()),
                _ => write_stdout(render_query_text(&result).as_bytes()),
            };
            if format != QueryFormat::Json && !quiet {
                for err in &result.errors {
                    eprintln!("!ERR {} [{}] {}", err.path, err.code, err.message);
                }
                eprintln!(
                    "[query] {} files, {} matched, {} hits, {} errors",
                    result.files_scanned,
                    result.files_matched,
                    result.total_hits,
                    result.errors.len()
                );
            }
            status
        }
        Err(err) => emit_failure(format, &raw_roots.join(", "), err),
    }
}

#[allow(clippy::too_many_arguments)]
fn compile_export_query(
    class_pat: Option<&str>,
    name_pat: Option<&str>,
    outer_pat: Option<&str>,
    outer_class_pat: Option<&str>,
    rows_pat: Option<&str>,
    root_only: bool,
    include_all_properties: bool,
    fields: Vec<String>,
    child_fields: Vec<String>,
    raw_wheres: &[String],
    raw_box: Option<&str>,
) -> Result<CompiledExportQuery, String> {
    let header = CompiledHeaderFilter {
        class: class_pat
            .map(|p| compile_query_regex(p, "--class").map_err(|e| e.message))
            .transpose()?,
        name: name_pat
            .map(|p| compile_query_regex(p, "--name").map_err(|e| e.message))
            .transpose()?,
        outer: outer_pat
            .map(|p| compile_query_regex(p, "--outer").map_err(|e| e.message))
            .transpose()?,
        outer_class: outer_class_pat
            .map(|p| compile_query_regex(p, "--outer-class").map_err(|e| e.message))
            .transpose()?,
    };
    let rows = rows_pat
        .map(|p| compile_query_regex(p, "--rows").map_err(|e| e.message))
        .transpose()?;
    let where_clauses = parse_where_clauses(raw_wheres)?;
    let bounds_xy = raw_box.map(parse_bounds_xy).transpose()?;

    Ok(CompiledExportQuery {
        header,
        root_only,
        include_all_properties,
        fields,
        child_fields,
        where_clauses,
        bounds_xy,
        rows,
    })
}

fn parse_where_clauses(raw: &[String]) -> Result<Vec<CompiledWhereClause>, String> {
    let mut clauses = Vec::with_capacity(raw.len());
    for entry in raw {
        let Some((path, value_pat)) = entry.split_once('=') else {
            return Err(format!(
                "--where requires path=regex syntax (got {entry:?})"
            ));
        };
        let path_pattern = path.trim();
        if path_pattern.is_empty() {
            return Err(format!("--where path must not be empty (got {entry:?})"));
        }
        let value_regex = compile_query_regex(value_pat, "--where").map_err(|e| e.message)?;
        clauses.push(CompiledWhereClause {
            path_pattern: path_pattern.to_owned(),
            value_regex,
        });
    }
    Ok(clauses)
}

fn parse_bounds_xy(raw: &str) -> Result<BoundingBox2D, String> {
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    if parts.len() != 4 {
        return Err("--box requires x0,x1,y0,y1 (4 numbers)".to_owned());
    }
    let nums: Result<Vec<f64>, _> = parts.iter().map(|p| p.parse::<f64>()).collect();
    let nums = nums.map_err(|_| "--box requires valid floating-point x0,x1,y0,y1".to_owned())?;
    let (min_x, max_x) = if nums[0] <= nums[1] {
        (nums[0], nums[1])
    } else {
        (nums[1], nums[0])
    };
    let (min_y, max_y) = if nums[2] <= nums[3] {
        (nums[2], nums[3])
    } else {
        (nums[3], nums[2])
    };
    Ok(BoundingBox2D {
        min_x,
        max_x,
        min_y,
        max_y,
    })
}

pub(crate) fn opt_value(
    args: &[OsString],
    index: &mut usize,
    text: &str,
    name: &str,
) -> Option<Result<String, String>> {
    if text == name {
        *index += 1;
        return Some(
            args.get(*index)
                .and_then(|v| v.to_str())
                .map(ToOwned::to_owned)
                .ok_or_else(|| format!("{name} requires a value")),
        );
    }
    text.strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('='))
        .map(|val| Ok(val.to_owned()))
}

pub(crate) fn parse_format(raw: &str, allowed: &[QueryFormat]) -> Result<QueryFormat, String> {
    let parsed = match raw {
        "text" => QueryFormat::Text,
        "tsv" => QueryFormat::Tsv,
        "flat" => QueryFormat::Flat,
        "table" => QueryFormat::Table,
        "json" => QueryFormat::Json,
        other => return Err(format!("unknown format {other:?}")),
    };
    if allowed.contains(&parsed) {
        Ok(parsed)
    } else {
        let names: Vec<&str> = allowed
            .iter()
            .map(|f| match f {
                QueryFormat::Text => "text",
                QueryFormat::Tsv => "tsv",
                QueryFormat::Flat => "flat",
                QueryFormat::Table => "table",
                QueryFormat::Json => "json",
            })
            .collect();
        Err(format!(
            "--format {raw:?} is not supported for this command (expected {})",
            names.join("|")
        ))
    }
}

pub(crate) fn extend_csv(raw: &str, out: &mut Vec<String>) {
    for part in raw.split(',') {
        let trimmed = part.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_owned());
        }
    }
}

fn render_info_text(info: &PackageInfo) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Package: {}", info.package_name);
    let _ = writeln!(out, "Path: {}", info.path);
    let _ = writeln!(
        out,
        "Version: legacy={} ue4={} ue5={} licensee={} flags=0x{:08x} header={}B",
        info.version.legacy_file,
        info.version.ue4,
        info.version.ue5,
        info.version.licensee,
        info.package_flags,
        info.total_header_size
    );
    if let Some(loc_id) = &info.localization_id {
        let _ = writeln!(out, "LocalizationId: {loc_id}");
    }
    if let Some(ns) = &info.package_localization_namespace {
        let _ = writeln!(out, "PackageLocalizationNamespace: {ns}");
    }
    let _ = writeln!(
        out,
        "Counts: names={} imports={} exports={} soft_paths={}",
        info.name_count,
        info.imports.len(),
        info.exports.len(),
        info.soft_object_paths.len()
    );
    if !info.exports.is_empty() {
        let _ = writeln!(out, "\nExports ({}):", info.exports.len());
        for exp in &info.exports {
            let _ = writeln!(
                out,
                "  [{}] {} ({}) offset={} size={}",
                exp.index, exp.local_path, exp.class_name, exp.serial_offset, exp.serial_size
            );
        }
    }
    if !info.imports.is_empty() {
        let _ = writeln!(out, "\nImports ({}):", info.imports.len());
        for imp in &info.imports {
            let _ = writeln!(
                out,
                "  [{}] {} ({})",
                imp.index, imp.object_path, imp.class_path
            );
        }
    }
    out
}

fn render_names_text(entries: &[PackageNameEntry]) -> String {
    let mut out = String::new();
    for entry in entries {
        let _ = writeln!(out, "{}\t{}", entry.index, entry.name);
    }
    out
}

fn render_exp_text(result: &PackageExportQueryResult) -> String {
    let mut out = String::new();
    for exp in &result.exports {
        let _ = write!(
            out,
            "[{}] {} ({})",
            exp.index, exp.local_path, exp.class_name
        );
        if let Some(outer) = &exp.outer_path {
            let _ = write!(out, " outer={outer}");
        }
        out.push('\n');
        if let Some(err) = &exp.decode_error {
            let _ = writeln!(out, "  !decode_error: {err}");
        }
        for field in &exp.properties {
            let _ = writeln!(out, "  {} = {}", field.path, field.value);
        }
        for field in &exp.child_properties {
            let _ = writeln!(out, "  {} = {}", field.path, field.value);
        }
    }
    out
}

fn render_exp_flat(result: &PackageExportQueryResult) -> String {
    let mut out = String::new();
    for exp in &result.exports {
        if exp.properties.is_empty() && exp.child_properties.is_empty() {
            let _ = writeln!(out, "{} ({})", exp.local_path, exp.class_name);
            continue;
        }
        for field in exp.properties.iter().chain(exp.child_properties.iter()) {
            let _ = writeln!(out, "{}.{} = {}", exp.local_path, field.path, field.value);
        }
    }
    out
}

fn render_dt_text(result: &PackageDataTableQueryResult) -> String {
    let mut out = String::new();
    for table in &result.tables {
        let row_struct = table.row_struct.as_deref().unwrap_or("Unknown");
        let _ = writeln!(
            out,
            "DataTable: {} (RowStruct={}, rows={}/{})",
            table.object_path,
            row_struct,
            table.rows.len(),
            table.total_rows
        );
        for row in &table.rows {
            let _ = writeln!(out, "  [{}]", row.name);
            for field in &row.fields {
                let _ = writeln!(out, "    {} = {}", field.path, field.value);
            }
        }
    }
    out
}

fn render_dt_flat(result: &PackageDataTableQueryResult) -> String {
    let mut out = String::new();
    for table in &result.tables {
        for row in &table.rows {
            if row.fields.is_empty() {
                let _ = writeln!(out, "{}", row.name);
                continue;
            }
            for field in &row.fields {
                let _ = writeln!(out, "{}.{} = {}", row.name, field.path, field.value);
            }
        }
    }
    out
}

fn render_dt_table(result: &PackageDataTableQueryResult, requested_fields: &[String]) -> String {
    let mut out = String::new();
    for table in &result.tables {
        let columns: Vec<String> = if !requested_fields.is_empty() {
            requested_fields.to_vec()
        } else {
            let mut cols = Vec::new();
            for row in &table.rows {
                for f in &row.fields {
                    if !cols.iter().any(|c| c == &f.path) {
                        cols.push(f.path.clone());
                    }
                }
            }
            cols
        };
        let _ = write!(out, "Row");
        for col in &columns {
            let _ = write!(out, "\t{col}");
        }
        out.push('\n');
        for row in &table.rows {
            let _ = write!(out, "{}", row.name);
            for col in &columns {
                let val = row
                    .fields
                    .iter()
                    .find(|f| f.path.eq_ignore_ascii_case(col))
                    .map_or("", |f| f.value.as_str());
                let _ = write!(out, "\t{}", sanitize_tsv(val));
            }
            out.push('\n');
        }
    }
    out
}

fn render_query_text(result: &MultiPackageQueryResult) -> String {
    let mut out = String::new();
    for hit in &result.hits {
        for exp in &hit.exports {
            format_query_export_line(&hit.path, exp, &mut out);
        }
        for table in &hit.tables {
            for row in &table.rows {
                let _ = write!(out, "{} | row {}", hit.path, row.name);
                for field in &row.fields {
                    let _ = write!(out, " | {}={}", field.path, field.value);
                }
                out.push('\n');
            }
        }
    }
    out
}

fn format_query_export_line(file_path: &str, exp: &QueriedExport, out: &mut String) {
    let _ = write!(out, "{file_path} | {} ({})", exp.local_path, exp.class_name);
    for field in &exp.properties {
        let _ = write!(out, " | {}={}", field.path, field.value);
    }
    for field in &exp.child_properties {
        let _ = write!(out, " | {}={}", field.path, field.value);
    }
    out.push('\n');
}

fn render_query_tsv(result: &MultiPackageQueryResult) -> String {
    let mut out = String::new();
    for hit in &result.hits {
        for exp in &hit.exports {
            let _ = write!(
                out,
                "{}\t{}\t{}",
                sanitize_tsv(&hit.path),
                sanitize_tsv(&exp.local_path),
                sanitize_tsv(&exp.class_name)
            );
            for field in exp.properties.iter().chain(exp.child_properties.iter()) {
                let _ = write!(
                    out,
                    "\t{}={}",
                    sanitize_tsv(&field.path),
                    sanitize_tsv(&field.value)
                );
            }
            out.push('\n');
        }
        for table in &hit.tables {
            for row in &table.rows {
                let _ = write!(
                    out,
                    "{}\trow:{}\tDataTable",
                    sanitize_tsv(&hit.path),
                    sanitize_tsv(&row.name)
                );
                for field in &row.fields {
                    let _ = write!(
                        out,
                        "\t{}={}",
                        sanitize_tsv(&field.path),
                        sanitize_tsv(&field.value)
                    );
                }
                out.push('\n');
            }
        }
    }
    out
}

fn render_query_flat(result: &MultiPackageQueryResult) -> String {
    let mut out = String::new();
    for hit in &result.hits {
        for exp in &hit.exports {
            if exp.properties.is_empty() && exp.child_properties.is_empty() {
                let _ = writeln!(out, "{}:{} ({})", hit.path, exp.local_path, exp.class_name);
                continue;
            }
            for field in exp.properties.iter().chain(exp.child_properties.iter()) {
                let _ = writeln!(
                    out,
                    "{}:{}.{} = {}",
                    hit.path, exp.local_path, field.path, field.value
                );
            }
        }
        for table in &hit.tables {
            for row in &table.rows {
                for field in &row.fields {
                    let _ = writeln!(
                        out,
                        "{}:row:{}.{} = {}",
                        hit.path, row.name, field.path, field.value
                    );
                }
            }
        }
    }
    out
}

pub(crate) fn sanitize_tsv(value: &str) -> String {
    value.replace(['\t', '\r', '\n'], " ")
}

pub(crate) fn write_json_line<T: serde::Serialize>(value: &T) -> u8 {
    match serde_json::to_vec(value) {
        Ok(mut bytes) => {
            bytes.push(b'\n');
            write_stdout(&bytes)
        }
        Err(error) => {
            eprintln!("uasset: failed to serialize JSON output: {error}");
            EXIT_INTERNAL
        }
    }
}

pub(crate) fn write_stdout(bytes: &[u8]) -> u8 {
    match io::stdout().write_all(bytes) {
        Ok(()) => EXIT_SUCCESS,
        Err(error) => {
            eprintln!("uasset: could not write stdout: {error}");
            EXIT_IO
        }
    }
}

pub(crate) fn usage_err(message: &str) -> u8 {
    eprintln!("uasset: {message}");
    EXIT_USAGE
}

pub(crate) fn emit_failure(format: QueryFormat, path: &str, error: Failure) -> u8 {
    if format == QueryFormat::Json {
        let status = write_json_line(&json!({
            "error": {
                "code": error.code,
                "message": error.message,
                "path": path,
                "retrySafe": error.retry_safe,
            }
        }));
        if status != EXIT_SUCCESS {
            return status;
        }
    } else {
        eprintln!("uasset: {}: {}", error.code, error.message);
    }
    match error.code.as_str() {
        "malformed_data"
        | "asset_malformed_data"
        | "unsupported_format"
        | "asset_unsupported_format"
        | "unsupported_version"
        | "asset_unsupported_version" => EXIT_MALFORMED,
        "unsupported" | "unsupported_capability" | "asset_unsupported_capability" => {
            EXIT_UNSUPPORTED
        }
        "resource_limit" | "asset_resource_limit" => EXIT_RESOURCE_LIMIT,
        "io" | "asset_io" => EXIT_IO,
        "invalid_request" => EXIT_USAGE,
        _ => EXIT_INTERNAL,
    }
}

const INFO_HELP: &str = concat!(
    "Usage: uasset info <path> [--format text|json]\n",
    "Inspect a package header: version, flags, localization id, name count, imports, and exports.\n"
);

const NAMES_HELP: &str = concat!(
    "Usage: uasset names <path> [regex] [--format text|json]\n",
    "List the complete package name table (header-only), optionally filtered by regex.\n"
);

const EXP_HELP: &str = concat!(
    "Usage: uasset exp <path> [options]\n",
    "Inspect and filter exports inside one package.\n\n",
    "Options:\n",
    "  --class <RE>           Filter exports by class name or full class path.\n",
    "  --name <RE>            Filter exports by object name or full object path.\n",
    "  --outer <RE>           Filter exports by outer object name or path.\n",
    "  --outer-class <RE>     Filter exports by outer export class.\n",
    "  --root                 Inspect the export's RootComponent instead of the actor.\n",
    "  --where <path=RE>      Require a property path to match regex (repeatable).\n",
    "  --fields <a,b.c>       Project only listed property paths (comma-separated).\n",
    "  --child-fields <a,b>   Also join listed fields from direct child subobjects.\n",
    "  --box <x0,x1,y0,y1>    Filter by 2D RelativeLocation bounding box.\n",
    "  --format text|flat|json Output format (default: text).\n"
);

const DT_HELP: &str = concat!(
    "Usage: uasset dt <path> [options]\n",
    "Inspect and filter DataTable rows inside one package.\n\n",
    "Options:\n",
    "  --rows <RE>            Filter row names by regex.\n",
    "  --where <path=RE>      Require a row field to match regex (repeatable).\n",
    "  --fields <a,b.c>       Project only listed row field paths (comma-separated).\n",
    "  --format text|table|flat|json Output format (default: text).\n"
);

const QUERY_HELP: &str = concat!(
    "Usage: uasset query <root|file>... [options]\n",
    "Header-first parallel query across arbitrary directories or package files.\n\n",
    "Options:\n",
    "  --ext <.uasset,.umap>  File extensions to scan (default: .uasset,.umap).\n",
    "  --class <RE>           Filter exports by class name or full class path.\n",
    "  --name <RE>            Filter exports by object name or full object path.\n",
    "  --outer <RE>           Filter exports by outer object name or path.\n",
    "  --outer-class <RE>     Filter exports by outer export class.\n",
    "  --rows <RE>            Query matching DataTable rows instead of export props.\n",
    "  --root                 Inspect each matched actor's RootComponent.\n",
    "  --props                Include all properties of matched exports.\n",
    "  --where <path=RE>      Require a property path to match regex (repeatable).\n",
    "  --fields <a,b.c>       Project only listed property paths (comma-separated).\n",
    "  --child-fields <a,b>   Also join listed fields from direct child subobjects.\n",
    "  --box <x0,x1,y0,y1>    Filter by 2D RelativeLocation bounding box.\n",
    "  --concurrency <N>      Worker thread count.\n",
    "  --quiet                Suppress stderr summary and per-file error lines.\n",
    "  --format text|tsv|flat|json Output format (default: text).\n"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_where_and_box_strictly() {
        let clauses = parse_where_clauses(&["Items[*].Tag=^Foo$".to_owned()]).expect("valid where");
        assert_eq!(clauses.len(), 1);
        assert_eq!(clauses[0].path_pattern, "Items[*].Tag");
        assert!(clauses[0].value_regex.is_match("foo"));

        assert!(parse_where_clauses(&["NoEquals".to_owned()]).is_err());
        assert!(parse_where_clauses(&["=empty_path".to_owned()]).is_err());

        let b = parse_bounds_xy("100,-50,20,40").expect("valid box");
        assert_eq!(b.min_x, -50.0);
        assert_eq!(b.max_x, 100.0);
        assert_eq!(b.min_y, 20.0);
        assert_eq!(b.max_y, 40.0);
        assert!(parse_bounds_xy("1,2,3").is_err());
    }
}
