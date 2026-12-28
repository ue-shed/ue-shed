//! Human-facing CLI adapter for `uasset index <refresh|status|deps|refs|closure|why|namegrep|cook|subclasses>`.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::cancellation::CancellationToken;
use crate::direct_executor::Failure;
use crate::direct_executor::index_diagnostics::DEFAULT_TRANSFER_LEVEL;
use crate::direct_executor::index_diagnostics::{
    ClosureReport, CookReport, DirectDepsReport, EdgeFilter, NameGrepHit, PackageRefEntry,
    SnapshotExportReport, SnapshotSeedReport, SubclassesReport, WarmCacheReport, WhyPathsReport,
    run_closure, run_cook, run_deps, run_export, run_import, run_namegrep, run_refresh, run_refs,
    run_seed, run_status, run_subclasses, run_warm, run_why,
};

const EXIT_SUCCESS: u8 = 0;
const EXIT_IO: u8 = 4;
const EXIT_INTERNAL: u8 = 5;
const EXIT_USAGE: u8 = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum IndexFormat {
    Text,
    Json,
}

pub(crate) fn run(args: &[OsString]) -> u8 {
    let Some((sub, rest)) = args.split_first() else {
        return write_stdout(INDEX_HELP.as_bytes());
    };
    let Some(sub_str) = sub.to_str() else {
        return usage_err("index subcommand is not valid UTF-8");
    };
    match sub_str {
        "-h" | "--help" | "help" => write_stdout(INDEX_HELP.as_bytes()),
        "refresh" => cmd_refresh(rest),
        "status" => cmd_status(rest),
        "export" => cmd_export(rest),
        "seed" => cmd_seed(rest),
        "import" => cmd_import(rest),
        "warm" => cmd_warm(rest),
        "deps" => cmd_deps(rest),
        "refs" => cmd_refs(rest),
        "closure" => cmd_closure(rest),
        "why" => cmd_why(rest),
        "namegrep" => cmd_namegrep(rest),
        "cook" => cmd_cook(rest),
        "subclasses" => cmd_subclasses(rest),
        other => usage_err(&format!("unknown index subcommand {other:?}")),
    }
}

fn cmd_refresh(args: &[OsString]) -> u8 {
    let mut project: Option<String> = None;
    let mut cache: Option<PathBuf> = None;
    let mut plugins = false;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown refresh option {text:?}"));
        } else if project.is_some() {
            return usage_err("index refresh accepts one <project-root>");
        } else {
            project = Some(text.to_owned());
        }
        i += 1;
    }
    let Some(project_root) = project else {
        return usage_err("index refresh requires <project-root>");
    };
    let cancel = CancellationToken::new();
    match run_refresh(&project_root, cache.as_deref(), plugins, &cancel) {
        Ok(out) => match format {
            IndexFormat::Json => write_json_line(&json!({
                "summary": out.summary,
                "durationMs": out.duration_ms,
                "storageBytes": out.storage_bytes,
                "rebuild": out.rebuild,
                "targeted": out.targeted,
                "diagnostics": out.diagnostics,
            })),
            IndexFormat::Text => {
                let s = &out.summary;
                let line = format!(
                    "Project Index ready: gen={} packages={} maps={} changed={} removed={} ({} ms, {:.2} MiB)\n",
                    s.generation,
                    s.package_count,
                    s.map_count,
                    s.changed_packages,
                    s.removed_packages,
                    out.duration_ms,
                    out.storage_bytes as f64 / (1024.0 * 1024.0)
                );
                write_stdout(line.as_bytes())
            }
        },
        Err(err) => emit_failure(format, err),
    }
}

fn cmd_status(args: &[OsString]) -> u8 {
    let mut project: Option<String> = None;
    let mut cache: Option<PathBuf> = None;
    let mut plugins = false;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown status option {text:?}"));
        } else if project.is_some() {
            return usage_err("index status accepts one <project-root>");
        } else {
            project = Some(text.to_owned());
        }
        i += 1;
    }
    let Some(project_root) = project else {
        return usage_err("index status requires <project-root>");
    };
    match run_status(&project_root, cache.as_deref(), plugins) {
        Ok(payload) => match format {
            IndexFormat::Json => write_json_line(&payload),
            IndexFormat::Text => match payload {
                crate::protocol_result::ProjectIndexStatusPayload::Absent => {
                    write_stdout(b"Project Index: absent\n")
                }
                crate::protocol_result::ProjectIndexStatusPayload::Ready { summary } => {
                    let line = format!(
                        "Project Index: ready gen={} packages={} maps={} ({})\n",
                        summary.generation,
                        summary.package_count,
                        summary.map_count,
                        summary.project_id
                    );
                    write_stdout(line.as_bytes())
                }
            },
        },
        Err(err) => emit_failure(format, err),
    }
}

fn cmd_deps(args: &[OsString]) -> u8 {
    let mut project: Option<String> = None;
    let mut target: Option<String> = None;
    let mut cache: Option<PathBuf> = None;
    let mut plugins = false;
    let mut cached = false;
    let mut hard_only = false;
    let mut soft_only = false;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text == "--cached" {
            cached = true;
        } else if text == "--hard" {
            hard_only = true;
        } else if text == "--soft" {
            soft_only = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown deps option {text:?}"));
        } else if project.is_none() {
            project = Some(text.to_owned());
        } else if target.is_none() {
            target = Some(text.to_owned());
        } else {
            return usage_err("index deps accepts <project-root> <package>");
        }
        i += 1;
    }
    let (Some(project_root), Some(pkg)) = (project, target) else {
        return usage_err("index deps requires <project-root> <package>");
    };
    let edges = edge_filter_from_flags(hard_only, soft_only);
    let cancel = CancellationToken::new();
    match run_deps(
        &project_root,
        &pkg,
        &edges,
        cache.as_deref(),
        plugins,
        cached,
        &cancel,
    ) {
        Ok(report) => match format {
            IndexFormat::Json => write_json_line(&report),
            IndexFormat::Text => write_stdout(render_deps_text(&report).as_bytes()),
        },
        Err(err) => emit_failure(format, err),
    }
}

fn cmd_refs(args: &[OsString]) -> u8 {
    let mut project: Option<String> = None;
    let mut targets: Vec<String> = Vec::new();
    let mut classes: Vec<String> = Vec::new();
    let mut cache: Option<PathBuf> = None;
    let mut plugins = false;
    let mut cached = false;
    let mut transitive = false;
    let mut hard_only = false;
    let mut soft_only = false;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--class") {
            match val {
                Ok(s) => classes.push(s),
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text == "--cached" {
            cached = true;
        } else if text == "--transitive" {
            transitive = true;
        } else if text == "--hard" {
            hard_only = true;
        } else if text == "--soft" {
            soft_only = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown refs option {text:?}"));
        } else if project.is_none() {
            project = Some(text.to_owned());
        } else {
            targets.push(text.to_owned());
        }
        i += 1;
    }
    let Some(project_root) = project else {
        return usage_err("index refs requires <project-root> <package>...");
    };
    if targets.is_empty() {
        return usage_err("index refs requires at least one <package>");
    }
    let edges = edge_filter_from_flags(hard_only, soft_only);
    let cancel = CancellationToken::new();
    match run_refs(
        &project_root,
        &targets,
        transitive,
        &edges,
        &classes,
        cache.as_deref(),
        plugins,
        cached,
        &cancel,
    ) {
        Ok(entries) => match format {
            IndexFormat::Json => write_json_line(&entries),
            IndexFormat::Text => write_stdout(render_refs_text(&entries).as_bytes()),
        },
        Err(err) => emit_failure(format, err),
    }
}

fn cmd_closure(args: &[OsString]) -> u8 {
    let mut project: Option<String> = None;
    let mut roots: Vec<String> = Vec::new();
    let mut minus: Vec<String> = Vec::new();
    let mut within: Option<PathBuf> = None;
    let mut cache: Option<PathBuf> = None;
    let mut plugins = false;
    let mut cached = false;
    let mut hard_only = true;
    let mut include_soft = false;
    let mut include_sizes = false;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--minus") {
            match val {
                Ok(s) => {
                    for part in s.split(',') {
                        let t = part.trim();
                        if !t.is_empty() {
                            minus.push(t.to_owned());
                        }
                    }
                }
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--within") {
            match val {
                Ok(s) => within = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text == "--cached" {
            cached = true;
        } else if text == "--soft" {
            include_soft = true;
            hard_only = false;
        } else if text == "--hard" {
            hard_only = true;
            include_soft = false;
        } else if text == "--sizes" {
            include_sizes = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown closure option {text:?}"));
        } else if project.is_none() {
            project = Some(text.to_owned());
        } else {
            roots.push(text.to_owned());
        }
        i += 1;
    }
    let Some(project_root) = project else {
        return usage_err("index closure requires <project-root> <package>...");
    };
    if roots.is_empty() {
        return usage_err("index closure requires at least one root <package>");
    }
    let edges = if include_soft {
        EdgeFilter::default()
    } else if hard_only {
        EdgeFilter {
            hard: Some(true),
            ..EdgeFilter::default()
        }
    } else {
        EdgeFilter::default()
    };
    let cancel = CancellationToken::new();
    match run_closure(
        &project_root,
        &roots,
        &minus,
        within.as_deref(),
        &edges,
        include_sizes,
        cache.as_deref(),
        plugins,
        cached,
        &cancel,
    ) {
        Ok(report) => match format {
            IndexFormat::Json => write_json_line(&report),
            IndexFormat::Text => {
                write_stdout(render_closure_text(&report, include_sizes).as_bytes())
            }
        },
        Err(err) => emit_failure(format, err),
    }
}

fn cmd_why(args: &[OsString]) -> u8 {
    let mut project: Option<String> = None;
    let mut from: Option<String> = None;
    let mut to: Option<String> = None;
    let mut cache: Option<PathBuf> = None;
    let mut plugins = false;
    let mut cached = false;
    let mut include_soft = false;
    let mut all = false;
    let mut slack = 0usize;
    let mut max_paths = 32usize;
    let mut explain_via = true;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--slack") {
            match val.and_then(|s| {
                s.parse::<usize>()
                    .map_err(|_| "--slack requires a non-negative integer".to_owned())
            }) {
                Ok(n) => slack = n,
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--max-paths") {
            match val.and_then(|s| {
                s.parse::<usize>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| "--max-paths requires a positive integer".to_owned())
            }) {
                Ok(n) => max_paths = n,
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text == "--cached" {
            cached = true;
        } else if text == "--soft" {
            include_soft = true;
        } else if text == "--hard" {
            include_soft = false;
        } else if text == "--all" {
            all = true;
        } else if text == "--via" {
            explain_via = true;
        } else if text == "--no-via" {
            explain_via = false;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown why option {text:?}"));
        } else if project.is_none() {
            project = Some(text.to_owned());
        } else if from.is_none() {
            from = Some(text.to_owned());
        } else if to.is_none() {
            to = Some(text.to_owned());
        } else {
            return usage_err("index why accepts <project-root> <from> <to>");
        }
        i += 1;
    }
    let (Some(project_root), Some(from_pkg), Some(to_pkg)) = (project, from, to) else {
        return usage_err("index why requires <project-root> <from> <to>");
    };
    let edges = if include_soft {
        EdgeFilter::default()
    } else {
        EdgeFilter {
            hard: Some(true),
            ..EdgeFilter::default()
        }
    };
    let cancel = CancellationToken::new();
    match run_why(
        &project_root,
        &from_pkg,
        &to_pkg,
        &edges,
        all,
        slack,
        max_paths,
        explain_via,
        cache.as_deref(),
        plugins,
        cached,
        &cancel,
    ) {
        Ok(report) => match format {
            IndexFormat::Json => write_json_line(&report),
            IndexFormat::Text => write_stdout(render_why_text(&report).as_bytes()),
        },
        Err(err) => emit_failure(format, err),
    }
}

fn cmd_namegrep(args: &[OsString]) -> u8 {
    let mut project: Option<String> = None;
    let mut pattern: Option<String> = None;
    let mut cache: Option<PathBuf> = None;
    let mut plugins = false;
    let mut cached = false;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text == "--cached" {
            cached = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown namegrep option {text:?}"));
        } else if project.is_none() {
            project = Some(text.to_owned());
        } else if pattern.is_none() {
            pattern = Some(text.to_owned());
        } else {
            return usage_err("index namegrep accepts <project-root> <regex>");
        }
        i += 1;
    }
    let (Some(project_root), Some(pat)) = (project, pattern) else {
        return usage_err("index namegrep requires <project-root> <regex>");
    };
    let cancel = CancellationToken::new();
    match run_namegrep(
        &project_root,
        &pat,
        cache.as_deref(),
        plugins,
        cached,
        &cancel,
    ) {
        Ok(hits) => match format {
            IndexFormat::Json => write_json_line(&hits),
            IndexFormat::Text => write_stdout(render_namegrep_text(&hits).as_bytes()),
        },
        Err(err) => emit_failure(format, err),
    }
}

fn cmd_cook(args: &[OsString]) -> u8 {
    let mut project: Option<String> = None;
    let mut cache: Option<PathBuf> = None;
    let mut plugins = false;
    let mut cached = false;
    let mut include_sizes = true;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text == "--cached" {
            cached = true;
        } else if text == "--sizes" {
            include_sizes = true;
        } else if text == "--no-sizes" {
            include_sizes = false;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown cook option {text:?}"));
        } else if project.is_some() {
            return usage_err("index cook accepts one <project-root>");
        } else {
            project = Some(text.to_owned());
        }
        i += 1;
    }
    let Some(project_root) = project else {
        return usage_err("index cook requires <project-root>");
    };
    let cancel = CancellationToken::new();
    match run_cook(
        &project_root,
        include_sizes,
        cache.as_deref(),
        plugins,
        cached,
        &cancel,
    ) {
        Ok(report) => match format {
            IndexFormat::Json => write_json_line(&report),
            IndexFormat::Text => write_stdout(render_cook_text(&report).as_bytes()),
        },
        Err(err) => emit_failure(format, err),
    }
}

fn cmd_subclasses(args: &[OsString]) -> u8 {
    let mut project: Option<String> = None;
    let mut base_class: Option<String> = None;
    let mut extra_sources: Vec<PathBuf> = Vec::new();
    let mut cache: Option<PathBuf> = None;
    let mut plugins = false;
    let mut cached = false;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--source") {
            match val {
                Ok(s) => extra_sources.push(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text == "--cached" {
            cached = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown subclasses option {text:?}"));
        } else if project.is_none() {
            project = Some(text.to_owned());
        } else if base_class.is_none() {
            base_class = Some(text.to_owned());
        } else {
            return usage_err("index subclasses accepts <project-root> <class>");
        }
        i += 1;
    }
    let (Some(project_root), Some(cls)) = (project, base_class) else {
        return usage_err("index subclasses requires <project-root> <class>");
    };
    let cancel = CancellationToken::new();
    match run_subclasses(
        &project_root,
        &cls,
        &extra_sources,
        cache.as_deref(),
        plugins,
        cached,
        &cancel,
    ) {
        Ok(report) => match format {
            IndexFormat::Json => write_json_line(&report),
            IndexFormat::Text => write_stdout(render_subclasses_text(&report).as_bytes()),
        },
        Err(err) => emit_failure(format, err),
    }
}

fn edge_filter_from_flags(hard_only: bool, soft_only: bool) -> EdgeFilter {
    if hard_only && !soft_only {
        EdgeFilter {
            hard: Some(true),
            ..EdgeFilter::default()
        }
    } else if soft_only && !hard_only {
        EdgeFilter {
            hard: Some(false),
            game: Some(true),
            build: None,
        }
    } else {
        EdgeFilter::default()
    }
}

fn render_deps_text(report: &DirectDepsReport) -> String {
    let mut out = String::new();
    for dep in &report.dependencies {
        let kind = if dep.hard {
            "H"
        } else if dep.soft {
            "S"
        } else if dep.build {
            "B"
        } else {
            "E"
        };
        if let Some(path) = &dep.resolved_path {
            let _ = writeln!(out, "{kind}\t{}\t{path}", dep.package_name);
        } else {
            let _ = writeln!(out, "{kind}\t{}", dep.package_name);
        }
    }
    out
}

fn render_refs_text(entries: &[PackageRefEntry]) -> String {
    let mut out = String::new();
    for entry in entries {
        let kind = match (entry.hard, entry.soft) {
            (true, true) => "HS",
            (true, false) => "H",
            (false, true) => "S",
            (false, false) => "-",
        };
        let _ = writeln!(
            out,
            "{kind}\t{}\t{}\t{}",
            entry.hops, entry.package_name, entry.package_path
        );
    }
    out
}

fn render_closure_text(report: &ClosureReport, include_sizes: bool) -> String {
    let mut out = String::new();
    if include_sizes {
        let _ = writeln!(
            out,
            "# packages={} total={:.2} MiB",
            report.total_packages,
            report.total_bytes as f64 / (1024.0 * 1024.0)
        );
        for cls in &report.by_class {
            let _ = writeln!(
                out,
                "class\t{}\t{}\t{:.2} MiB",
                cls.class_name,
                cls.package_count,
                cls.total_bytes as f64 / (1024.0 * 1024.0)
            );
        }
        for pkg in &report.packages {
            let _ = writeln!(
                out,
                "pkg\t{}\t{}\t{}\t{}",
                pkg.hops, pkg.total_bytes, pkg.primary_class, pkg.package_name
            );
        }
    } else {
        for pkg in &report.packages {
            let _ = writeln!(
                out,
                "{}\t{}\t{}",
                pkg.hops, pkg.package_name, pkg.package_path
            );
        }
    }
    out
}

fn render_why_text(report: &WhyPathsReport) -> String {
    let mut out = String::new();
    if report.paths.is_empty() {
        let _ = writeln!(
            out,
            "No dependency path from {} to {}",
            report.from_name, report.to_name
        );
        return out;
    }
    for (idx, path) in report.paths.iter().enumerate() {
        let _ = writeln!(out, "Path {} ({} hops):", idx + 1, path.hops.len());
        for hop in &path.hops {
            let kind = if hop.hard {
                "H"
            } else if hop.soft {
                "S"
            } else {
                "?"
            };
            let _ = writeln!(out, "  {} --[{kind}]--> {}", hop.from_name, hop.to_name);
            for site in &hop.via {
                let _ = writeln!(out, "      via {site}");
            }
        }
    }
    out
}

fn render_namegrep_text(hits: &[NameGrepHit]) -> String {
    let mut out = String::with_capacity(hits.len().saturating_mul(96));
    for hit in hits {
        out.push_str(&hit.package_name);
        out.push('\t');
        out.push_str(&hit.package_path);
        out.push('\t');
        for (idx, name) in hit.matched_names.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(name);
        }
        out.push('\n');
    }
    out
}

fn render_cook_text(report: &CookReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Cook closure from {} (seeds={}, packages={}, total={:.2} MiB)",
        report.config_path,
        report.seed_package_count,
        report.closure.total_packages,
        report.closure.total_bytes as f64 / (1024.0 * 1024.0)
    );
    for cls in &report.closure.by_class {
        let _ = writeln!(
            out,
            "  {:32} {:>6} pkgs  {:>8.2} MiB",
            cls.class_name,
            cls.package_count,
            cls.total_bytes as f64 / (1024.0 * 1024.0)
        );
    }
    out
}

fn cmd_export(args: &[OsString]) -> u8 {
    let mut positionals: Vec<String> = Vec::new();
    let mut cache: Option<PathBuf> = None;
    let mut plugins = false;
    let mut compact: Option<i32> = None;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text == "--compact" {
            compact = compact.or(Some(DEFAULT_TRANSFER_LEVEL));
        } else if let Some(val) = opt_value(args, &mut i, text, "--compact-level") {
            match val.and_then(|s| {
                s.parse::<i32>()
                    .ok()
                    .filter(|level| (1..=22).contains(level))
                    .ok_or_else(|| "--compact-level requires a zstd level from 1 to 22".to_owned())
            }) {
                Ok(level) => compact = Some(level),
                Err(e) => return usage_err(&e),
            }
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown export option {text:?}"));
        } else {
            positionals.push(text.to_owned());
        }
        i += 1;
    }
    if positionals.len() != 2 {
        return usage_err("index export requires <project-root> <output-file>");
    }
    let output_path = PathBuf::from(&positionals[1]);
    match run_export(
        &positionals[0],
        &output_path,
        cache.as_deref(),
        plugins,
        compact,
    ) {
        Ok(report) => match format {
            IndexFormat::Json => write_json_line(&report),
            IndexFormat::Text => write_stdout(render_export_text(&report).as_bytes()),
        },
        Err(err) => emit_failure(format, err),
    }
}

fn cmd_seed(args: &[OsString]) -> u8 {
    let mut positionals: Vec<String> = Vec::new();
    let mut cache: Option<PathBuf> = None;
    let mut plugins = false;
    let mut force = false;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text == "--force" {
            force = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown seed option {text:?}"));
        } else {
            positionals.push(text.to_owned());
        }
        i += 1;
    }
    if positionals.len() != 2 {
        return usage_err("index seed requires <project-root> <snapshot-file>");
    }
    let snapshot_path = PathBuf::from(&positionals[1]);
    let cancel = CancellationToken::new();
    match run_seed(
        &positionals[0],
        &snapshot_path,
        cache.as_deref(),
        plugins,
        force,
        &cancel,
    ) {
        Ok(report) => match format {
            IndexFormat::Json => write_json_line(&report),
            IndexFormat::Text => write_stdout(render_seed_text(&report).as_bytes()),
        },
        Err(err) => emit_failure(format, err),
    }
}

fn cmd_import(args: &[OsString]) -> u8 {
    let mut positionals: Vec<String> = Vec::new();
    let mut cache: Option<PathBuf> = None;
    let mut changed: Option<PathBuf> = None;
    let mut plugins = false;
    let mut only_read_only = false;
    let mut force = false;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--changed") {
            match val {
                Ok(s) => changed = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text == "--read-only-only" {
            only_read_only = true;
        } else if text == "--force" {
            force = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown import option {text:?}"));
        } else {
            positionals.push(text.to_owned());
        }
        i += 1;
    }
    if positionals.len() != 2 {
        return usage_err("index import requires <project-root> <snapshot-file>");
    }
    let Some(changed) = changed else {
        return usage_err(
            "index import requires --changed <file>: the project-relative paths that differ from the snapshot, one per line (an empty file says none do)",
        );
    };
    let cancel = CancellationToken::new();
    match run_import(
        &positionals[0],
        Path::new(&positionals[1]),
        &changed,
        cache.as_deref(),
        plugins,
        only_read_only,
        force,
        &cancel,
    ) {
        Ok(out) => match format {
            IndexFormat::Json => write_json_line(&json!({
                "seed": out.seeded,
                "summary": out.summary,
                "durationMs": out.duration_ms,
                "storageBytes": out.storage_bytes,
                "diagnostics": out.diagnostics,
            })),
            IndexFormat::Text => {
                let s = &out.summary;
                let line = format!(
                    "Project Index imported: gen={} packages={} maps={} read={} removed={} ({} ms, {:.2} MiB)\n",
                    s.generation,
                    s.package_count,
                    s.map_count,
                    s.changed_packages,
                    s.removed_packages,
                    out.duration_ms,
                    out.storage_bytes as f64 / (1024.0 * 1024.0)
                );
                write_stdout(line.as_bytes())
            }
        },
        Err(err) => emit_failure(format, err),
    }
}

fn cmd_warm(args: &[OsString]) -> u8 {
    let mut project: Option<String> = None;
    let mut cache: Option<PathBuf> = None;
    let mut plugins = false;
    let mut concurrency: Option<usize> = None;
    let mut filter: Option<String> = None;
    let mut limit: Option<usize> = None;
    let mut format = IndexFormat::Text;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("invalid UTF-8 argument");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(INDEX_HELP.as_bytes());
        } else if let Some(val) = opt_value(args, &mut i, text, "--cache") {
            match val {
                Ok(s) => cache = Some(PathBuf::from(s)),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--format") {
            match val.and_then(|s| parse_format(&s)) {
                Ok(f) => format = f,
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
        } else if let Some(val) = opt_value(args, &mut i, text, "--filter") {
            match val {
                Ok(s) => filter = Some(s),
                Err(e) => return usage_err(&e),
            }
        } else if let Some(val) = opt_value(args, &mut i, text, "--limit") {
            match val.and_then(|s| {
                s.parse::<usize>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| "--limit requires a positive integer".to_owned())
            }) {
                Ok(n) => limit = Some(n),
                Err(e) => return usage_err(&e),
            }
        } else if text == "--plugins" {
            plugins = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown warm option {text:?}"));
        } else if project.is_some() {
            return usage_err("index warm accepts one <project-root>");
        } else {
            project = Some(text.to_owned());
        }
        i += 1;
    }
    let Some(project_root) = project else {
        return usage_err("index warm requires <project-root>");
    };
    let cancel = CancellationToken::new();
    match run_warm(
        &project_root,
        cache.as_deref(),
        plugins,
        concurrency,
        filter.as_deref(),
        limit,
        &cancel,
    ) {
        Ok(report) => match format {
            IndexFormat::Json => write_json_line(&report),
            IndexFormat::Text => write_stdout(render_warm_text(&report).as_bytes()),
        },
        Err(err) => emit_failure(format, err),
    }
}

fn render_export_text(report: &SnapshotExportReport) -> String {
    format!(
        "Exported Project Index snapshot to {} ({:.2} MiB, packages={}, maps={}, gen={}, profile={}, compacted_delta={}, fingerprint={}{})\n",
        report.output_path,
        report.bytes as f64 / (1024.0 * 1024.0),
        report.package_count,
        report.map_count,
        report.generation,
        report.profile_version,
        report.compacted_delta,
        report.fingerprint,
        report
            .compact_level
            .map_or_else(String::new, |level| format!(", compact_level={level}"))
    )
}

fn render_seed_text(report: &SnapshotSeedReport) -> String {
    format!(
        "Seeded Project Index from {} (gen={}, {:.2} MiB, packages={}, maps={}, completeness={}, replaced_existing={}, fingerprint={})\n",
        report.snapshot_path,
        report.generation,
        report.bytes as f64 / (1024.0 * 1024.0),
        report.package_count,
        report.map_count,
        report.completeness,
        report.replaced_existing,
        report.fingerprint
    )
}

fn render_warm_text(report: &WarmCacheReport) -> String {
    format!(
        "Warmed {} / {} packages from {} ({:.2} MiB read, missing={}, errors={}, concurrency={}, {:.1} ms)\n",
        report.files_warmed,
        report.total_candidates,
        report.source,
        report.bytes_read as f64 / (1024.0 * 1024.0),
        report.files_missing,
        report.errors,
        report.concurrency,
        report.elapsed_ms
    )
}

fn render_subclasses_text(report: &SubclassesReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Subclasses of {} ({} found; cpp_indexed={}, bp_indexed={}):",
        report.base_class,
        report.total_subclasses,
        report.cpp_classes_indexed,
        report.blueprint_classes_indexed
    );
    for node in &report.subclasses {
        let indent = "  ".repeat(node.depth);
        let _ = writeln!(
            out,
            "{indent}{} : {} [{}] ({})",
            node.name, node.parent, node.kind, node.source
        );
    }
    out
}

fn opt_value(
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

fn parse_format(raw: &str) -> Result<IndexFormat, String> {
    match raw {
        "text" => Ok(IndexFormat::Text),
        "json" => Ok(IndexFormat::Json),
        other => Err(format!("unknown format {other:?} (expected text or json)")),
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

fn write_stdout(bytes: &[u8]) -> u8 {
    match io::stdout().write_all(bytes) {
        Ok(()) => EXIT_SUCCESS,
        Err(error) => {
            eprintln!("uasset: could not write stdout: {error}");
            EXIT_IO
        }
    }
}

fn usage_err(message: &str) -> u8 {
    eprintln!("uasset: {message}");
    EXIT_USAGE
}

fn emit_failure(format: IndexFormat, error: Failure) -> u8 {
    if format == IndexFormat::Json {
        let _ = write_json_line(&json!({
            "error": {
                "code": error.code,
                "message": error.message,
                "retrySafe": error.retry_safe,
            }
        }));
    } else {
        eprintln!("uasset: {}: {}", error.code, error.message);
    }
    match error.code.as_str() {
        "io" => EXIT_IO,
        "invalid_request" => EXIT_USAGE,
        _ => EXIT_INTERNAL,
    }
}

const INDEX_HELP: &str = concat!(
    "Usage: uasset index <subcommand> <project-root> [options]\n\n",
    "Subcommands:\n",
    "  refresh    <project>                      Refresh the Project Index cache.\n",
    "  status     <project>                      Show committed Project Index status.\n",
    "  export     <project> <output-file>        Export a portable verified base .catalog snapshot\n",
    "                                            (--compact [--compact-level N]: smaller transfer file).\n",
    "  seed       <project> <snapshot-file>      Install a verified snapshot into local cache (--force).\n",
    "  import     <project> <snapshot-file>      Seed and refresh in one step (--changed <file>,\n",
    "                                            --read-only-only, --force).\n",
    "  warm       <project>                      Background NTFS/AV header warm-up (--concurrency/--filter/--limit).\n",
    "  deps       <project> <pkg>                List direct dependencies (--hard/--soft).\n",
    "  refs       <project> <pkg>...             List referencers (--hard/--soft/--transitive/--class).\n",
    "  closure    <project> <pkg>...             Transitive closure (--soft/--minus/--within/--sizes).\n",
    "  why        <project> <from> <to>          Shortest path(s) with exact via sites (--soft/--all/--slack/--no-via).\n",
    "  namegrep   <project> <regex>              Regex search across full indexed package name tables.\n",
    "  cook       <project>                      Offline cook-root closure from Config/DefaultGame.ini.\n",
    "  subclasses <project> <class>              Transitive C++ + Blueprint subclass tree (--source).\n\n",
    "Common options:\n",
    "  --cache <dir>    Explicit Project Index cache directory.\n",
    "  --cached         Use committed cache without scanning disk for updates.\n",
    "  --plugins        Include project plugin content roots.\n",
    "  --format text|json Output format (default: text).\n"
);
