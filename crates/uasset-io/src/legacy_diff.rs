//! Human-facing CLI adapter for `uasset diff`.
//!
//! Owns strict CLI argument parsing, compact text/JSON rendering, and exit-code mapping
//! (`0` identical, `1` differences found, `2` malformed, `3` unsupported, `4` IO, `5` internal,
//! `6` partial decode errors, `64` usage).

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::{self, Write};

use serde_json::json;
use uasset_inspection::package_diff::{ChangeKind, DiffSide, PackageDiff};

use crate::cancellation::CancellationToken;
use crate::direct_executor::Failure;
use crate::direct_executor::diff::{CompiledPackageDiffOptions, diff_package_files};
use crate::direct_executor::query::{compile_query_regex, resolve_package_path};

const EXIT_IDENTICAL: u8 = 0;
const EXIT_DIFFERENCES: u8 = 1;
const EXIT_MALFORMED: u8 = 2;
const EXIT_UNSUPPORTED: u8 = 3;
const EXIT_IO: u8 = 4;
const EXIT_INTERNAL: u8 = 5;
const EXIT_PARTIAL: u8 = 6;
const EXIT_RESOURCE_LIMIT: u8 = 7;
const EXIT_USAGE: u8 = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DiffFormat {
    Text,
    Json,
}

pub(crate) fn run(args: &[OsString]) -> u8 {
    let mut format = DiffFormat::Text;
    let mut class_pat: Option<String> = None;
    let mut rows_pat: Option<String> = None;
    let mut filter_pat: Option<String> = None;
    let mut include_imports = true;
    let mut include_exports = true;
    let mut include_names = true;
    let mut include_flags = true;
    let mut positionals: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("diff argument is not valid UTF-8");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(DIFF_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--class") {
            match val {
                Ok(s) => class_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--rows") {
            match val {
                Ok(s) => rows_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--filter") {
            match val {
                Ok(s) => filter_pat = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if text == "--no-imports" {
            include_imports = false;
        } else if text == "--no-exports" {
            include_exports = false;
        } else if text == "--no-names" {
            include_names = false;
        } else if text == "--no-flags" {
            include_flags = false;
        } else if text == "--properties-only" {
            include_imports = false;
            include_exports = false;
            include_names = false;
            include_flags = false;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown diff option {text:?}"));
        } else {
            positionals.push(text.to_owned());
        }
        i += 1;
    }

    if positionals.len() != 2 {
        return usage_err("diff requires exactly two package paths: <left> <right>");
    }

    let left_raw = &positionals[0];
    let right_raw = &positionals[1];

    let class_rx = match class_pat
        .as_deref()
        .map(|pat| compile_query_regex(pat, "--class"))
        .transpose()
    {
        Ok(rx) => rx,
        Err(err) => return usage_err(&err.message),
    };
    let rows_rx = match rows_pat
        .as_deref()
        .map(|pat| compile_query_regex(pat, "--rows"))
        .transpose()
    {
        Ok(rx) => rx,
        Err(err) => return usage_err(&err.message),
    };
    let filter_rx = match filter_pat
        .as_deref()
        .map(|pat| compile_query_regex(pat, "--filter"))
        .transpose()
    {
        Ok(rx) => rx,
        Err(err) => return usage_err(&err.message),
    };

    let left_path = match resolve_package_path(left_raw, None) {
        Ok(p) => p,
        Err(err) => return emit_failure(format, left_raw, err),
    };
    let right_path = match resolve_package_path(right_raw, None) {
        Ok(p) => p,
        Err(err) => return emit_failure(format, right_raw, err),
    };

    let options = CompiledPackageDiffOptions {
        class: class_rx,
        rows: rows_rx,
        filter: filter_rx,
        include_imports,
        include_exports,
        include_names,
        include_flags,
    };

    let cancel = CancellationToken::new();
    match diff_package_files(
        &left_path,
        &right_path,
        left_raw,
        right_raw,
        &options,
        &cancel,
    ) {
        Ok(diff) => {
            let write_code = match format {
                DiffFormat::Json => write_json_line(&diff),
                DiffFormat::Text => write_stdout(render_diff_text(&diff).as_bytes()),
            };
            if write_code != EXIT_IDENTICAL {
                return write_code;
            }
            if diff.total_changes > 0 {
                EXIT_DIFFERENCES
            } else if !diff.decode_errors.is_empty() {
                EXIT_PARTIAL
            } else {
                EXIT_IDENTICAL
            }
        }
        Err(err) => emit_failure(format, left_raw, err),
    }
}

fn render_diff_text(diff: &PackageDiff) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "--- {}", diff.left_label);
    let _ = writeln!(out, "+++ {}", diff.right_label);

    for item in &diff.imports {
        let sign = match item.kind {
            ChangeKind::Added => '+',
            ChangeKind::Removed => '-',
            ChangeKind::Changed => '~',
        };
        let _ = writeln!(out, "{sign} import {}", item.entry);
    }
    for item in &diff.exports {
        let sign = match item.kind {
            ChangeKind::Added => '+',
            ChangeKind::Removed => '-',
            ChangeKind::Changed => '~',
        };
        let _ = writeln!(out, "{sign} export {}", item.entry);
    }
    for item in &diff.names {
        let sign = match item.kind {
            ChangeKind::Added => '+',
            ChangeKind::Removed => '-',
            ChangeKind::Changed => '~',
        };
        let _ = writeln!(out, "{sign} name {}", item.entry);
    }
    for item in &diff.flags {
        let _ = writeln!(
            out,
            "~ flags {}: 0x{:X} -> 0x{:X}",
            item.object_path, item.left_flags, item.right_flags
        );
    }
    for item in &diff.properties {
        match item.kind {
            ChangeKind::Removed => {
                let val = item.left.as_deref().unwrap_or("");
                let _ = writeln!(out, "- {} = {val}", item.path);
            }
            ChangeKind::Added => {
                let val = item.right.as_deref().unwrap_or("");
                let _ = writeln!(out, "+ {} = {val}", item.path);
            }
            ChangeKind::Changed => {
                let left = item.left.as_deref().unwrap_or("");
                let right = item.right.as_deref().unwrap_or("");
                let _ = writeln!(out, "~ {}: {left} -> {right}", item.path);
            }
        }
    }
    for err in &diff.decode_errors {
        let side = match err.side {
            DiffSide::Left => "left",
            DiffSide::Right => "right",
        };
        let _ = writeln!(
            out,
            "! decode-error [{side}] {}: {}",
            err.object_path, err.message
        );
    }

    if diff.total_changes == 0 {
        if diff.identical_bytes {
            let _ = writeln!(out, "(no differences; files are byte-identical)");
        } else if diff.left_bytes != diff.right_bytes {
            let _ = writeln!(
                out,
                "(no differences in decoded content; file sizes differ {} vs {} bytes - header/padding/bulk data only)",
                diff.left_bytes, diff.right_bytes
            );
        } else {
            let _ = writeln!(
                out,
                "(no differences in decoded content; raw bytes differ - header/export order/bulk data only)"
            );
        }
    }

    out
}

fn opt_value(
    args: &[OsString],
    index: &mut usize,
    text: &str,
    flag: &str,
) -> Option<Result<String, String>> {
    if text == flag {
        *index += 1;
        let Some(next) = args.get(*index) else {
            return Some(Err(format!("{flag} requires a value")));
        };
        let Some(val) = next.to_str() else {
            return Some(Err(format!("{flag} value is not valid UTF-8")));
        };
        return Some(Ok(val.to_owned()));
    }
    if let Some(rest) = text.strip_prefix(flag).and_then(|r| r.strip_prefix('=')) {
        return Some(Ok(rest.to_owned()));
    }
    None
}

fn parse_format(raw: &str) -> Result<DiffFormat, String> {
    match raw {
        "text" => Ok(DiffFormat::Text),
        "json" => Ok(DiffFormat::Json),
        other => Err(format!("--format must be text or json, got {other:?}")),
    }
}

fn usage_err(message: &str) -> u8 {
    eprintln!("uasset: {message}\n\n{DIFF_HELP}");
    EXIT_USAGE
}

fn write_stdout(bytes: &[u8]) -> u8 {
    match io::stdout().write_all(bytes) {
        Ok(()) => EXIT_IDENTICAL,
        Err(error) => {
            eprintln!("uasset: could not write stdout: {error}");
            EXIT_IO
        }
    }
}

fn write_json_line<T: serde::Serialize>(value: &T) -> u8 {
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

fn emit_failure(format: DiffFormat, path: &str, err: Failure) -> u8 {
    if format == DiffFormat::Json {
        let code = write_json_line(&json!({
            "error": {
                "code": err.code,
                "message": err.message,
                "path": path,
                "retrySafe": err.retry_safe,
            }
        }));
        if code != EXIT_IDENTICAL {
            return code;
        }
    } else {
        eprintln!("uasset: {}: {}", err.code, err.message);
    }
    match err.code.as_str() {
        "malformed_data" | "unsupported_format" | "unsupported_version" => EXIT_MALFORMED,
        "unsupported" | "unsupported_capability" => EXIT_UNSUPPORTED,
        "resource_limit" => EXIT_RESOURCE_LIMIT,
        "io" | "asset_io" => EXIT_IO,
        _ => EXIT_INTERNAL,
    }
}

const DIFF_HELP: &str = concat!(
    "Usage: uasset diff <left> <right> [options]\n\n",
    "Semantic value-by-value diff of two saved .uasset/.umap packages, keyed by\n",
    "package-relative object path and property path (immune to export reordering).\n\n",
    "Options:\n",
    "  --class <regex>      Filter exports by class name or full class path.\n",
    "  --rows <regex>       Filter DataTable rows by row name.\n",
    "  --filter <regex>     Filter emitted diff entries (imports, exports, names, flags, properties).\n",
    "  --no-imports         Omit import table differences.\n",
    "  --no-exports         Omit export table differences.\n",
    "  --no-names           Omit name table differences.\n",
    "  --no-flags           Omit export object-flag differences.\n",
    "  --properties-only    Compare decoded properties and rows only.\n",
    "  --format <text|json> Output format (default: text).\n\n",
    "Exit codes: 0 identical, 1 differences found, 2 malformed, 3 unsupported, 4 IO, 6 partial decode, 64 usage.\n"
);
