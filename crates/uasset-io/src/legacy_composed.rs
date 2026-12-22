//! Human-facing CLI adapters for `uasset effective` and `uasset volumes`.
//!
//! Owns only strict CLI parsing and compact output rendering. Package discovery, archetype
//! resolution and scheduling live in `direct_executor::composed`.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::PathBuf;

use uasset_inspection::component_shapes::ShapeKind;
use uasset_inspection::composed_world::ComposeOptions;

use crate::cancellation::CancellationToken;
use crate::direct_executor::composed::{
    EffectiveQuery, EffectiveResult, VolumeSpatialFilter, VolumesQuery, VolumesResult,
    effective_properties, volumes,
};
use crate::direct_executor::query::{
    CompiledHeaderFilter, compile_query_regex, resolve_package_path,
};
use crate::legacy_query::{
    QueryFormat, emit_failure, extend_csv, opt_value, parse_format, sanitize_tsv, usage_err,
    write_json_line, write_stdout,
};

pub(crate) fn try_run(command: &str, args: &[OsString]) -> Option<u8> {
    match command {
        "effective" => Some(run_effective(args)),
        "volumes" => Some(run_volumes(args)),
        _ => None,
    }
}

/// Reads one `--name value` or `--name=value` option, turning a parse error into a usage exit.
macro_rules! option {
    ($args:expr, $index:expr, $text:expr, $name:literal) => {
        match opt_value($args, &mut $index, $text, $name) {
            Some(Ok(value)) => Some(value),
            Some(Err(error)) => return usage_err(&error),
            None => None,
        }
    };
}

fn run_effective(args: &[OsString]) -> u8 {
    let mut format = QueryFormat::Text;
    let mut target: Option<String> = None;
    let mut patterns: [Option<String>; 4] = [None, None, None, None];
    let mut fields: Vec<String> = Vec::new();
    let mut project = None;
    let mut engine = None;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("effective argument is not valid UTF-8");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(EFFECTIVE_HELP.as_bytes());
        } else if let Some(value) = option!(args, i, text, "--format") {
            match parse_format(&value, &[QueryFormat::Text, QueryFormat::Json]) {
                Ok(parsed) => format = parsed,
                Err(error) => return usage_err(&error),
            }
        } else if let Some(value) = option!(args, i, text, "--class") {
            patterns[0] = Some(value);
        } else if let Some(value) = option!(args, i, text, "--name") {
            patterns[1] = Some(value);
        } else if let Some(value) = option!(args, i, text, "--outer") {
            patterns[2] = Some(value);
        } else if let Some(value) = option!(args, i, text, "--outer-class") {
            patterns[3] = Some(value);
        } else if let Some(value) = option!(args, i, text, "--fields") {
            extend_csv(&value, &mut fields);
        } else if let Some(value) = option!(args, i, text, "--project") {
            project = Some(PathBuf::from(value));
        } else if let Some(value) = option!(args, i, text, "--engine") {
            engine = Some(PathBuf::from(value));
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown effective option {text:?}"));
        } else if target.is_some() {
            return usage_err("effective takes one package path");
        } else {
            target = Some(text.to_owned());
        }
        i += 1;
    }
    let Some(target) = target else {
        return usage_err("effective requires a package path");
    };
    if fields.is_empty() {
        return usage_err("effective requires --fields <a,b.c>");
    }
    if fields.iter().any(|field| field.contains(['[', '{', '*'])) {
        return usage_err(
            "--fields takes property and struct member names; container elements are not inherited member by member",
        );
    }
    let flags = ["--class", "--name", "--outer", "--outer-class"];
    let mut compiled = [None, None, None, None];
    for ((pattern, flag), slot) in patterns.iter().zip(flags).zip(compiled.iter_mut()) {
        if let Some(pattern) = pattern {
            match compile_query_regex(pattern, flag) {
                Ok(regex) => *slot = Some(regex),
                Err(error) => return emit_failure(format, &target, error),
            }
        }
    }
    let [class, name, outer, outer_class] = compiled;
    let path = match resolve_package_path(&target, None) {
        Ok(path) => path,
        Err(error) => return emit_failure(format, &target, error),
    };
    let query = EffectiveQuery {
        header: CompiledHeaderFilter {
            class,
            name,
            outer,
            outer_class,
        },
        fields,
        project,
        engine,
    };
    match effective_properties(&path, &query, &CancellationToken::new()) {
        Ok(result) => match format {
            QueryFormat::Json => write_json_line(&result),
            _ => write_stdout(render_effective_text(&result).as_bytes()),
        },
        Err(error) => emit_failure(format, &target, error),
    }
}

fn render_effective_text(result: &EffectiveResult) -> String {
    let mut out = String::new();
    for export in &result.exports {
        let _ = writeln!(
            out,
            "[{}] {} ({})",
            export.index + 1,
            export.object_path,
            export.class_name
        );
        for (depth, link) in export.chain.iter().enumerate() {
            let _ = writeln!(
                out,
                "  <{}> {} ({}{})",
                depth + 1,
                link.object_path,
                link.via,
                if link.class_proven {
                    ""
                } else {
                    ", class not comparable"
                }
            );
        }
        let end = &export.chain_end;
        match end.kind {
            "native_default" => {
                let _ = writeln!(
                    out,
                    "  <end> {}{}",
                    end.class_path.as_deref().unwrap_or(""),
                    if end.native_constructor {
                        " (native constructor)"
                    } else {
                        ""
                    }
                );
            }
            _ => {
                let _ = writeln!(
                    out,
                    "  <end> unresolved: {} {}",
                    end.reason.unwrap_or(""),
                    end.path.as_deref().unwrap_or("")
                );
            }
        }
        for field in &export.fields {
            match (&field.value, field.depth) {
                (Some(value), Some(0)) => {
                    let _ = writeln!(out, "  {} = {}", field.path, value);
                }
                (Some(value), Some(depth)) => {
                    let _ = writeln!(out, "  {} = {}  <{}>", field.path, value, depth);
                }
                _ => match (field.reason, &field.unresolved_path) {
                    (Some(reason), Some(path)) => {
                        let _ = writeln!(
                            out,
                            "  {} : {} ({reason} at {path})",
                            field.path, field.source
                        );
                    }
                    _ => {
                        let _ = writeln!(out, "  {} : {}", field.path, field.source);
                    }
                },
            }
        }
    }
    out
}

fn run_volumes(args: &[OsString]) -> u8 {
    let mut format = QueryFormat::Text;
    let mut raw_roots: Vec<String> = Vec::new();
    let mut patterns: [Option<String>; 3] = [None, None, None];
    let mut spatial = VolumeSpatialFilter::default();
    let mut native_shapes: Vec<(String, ShapeKind)> = Vec::new();
    let mut compose = ComposeOptions::default();
    let mut project = None;
    let mut engine = None;
    let mut concurrency: Option<usize> = None;
    let mut quiet = false;
    let mut i = 0;
    while i < args.len() {
        let Some(text) = args[i].to_str() else {
            return usage_err("volumes argument is not valid UTF-8");
        };
        if text == "-h" || text == "--help" {
            return write_stdout(VOLUMES_HELP.as_bytes());
        } else if let Some(value) = option!(args, i, text, "--format") {
            match parse_format(
                &value,
                &[QueryFormat::Text, QueryFormat::Tsv, QueryFormat::Json],
            ) {
                Ok(parsed) => format = parsed,
                Err(error) => return usage_err(&error),
            }
        } else if let Some(value) = option!(args, i, text, "--class") {
            patterns[0] = Some(value);
        } else if let Some(value) = option!(args, i, text, "--name") {
            patterns[1] = Some(value);
        } else if let Some(value) = option!(args, i, text, "--shape-class") {
            match parse_shape_class(&value) {
                Ok(entry) => native_shapes.push(entry),
                Err(error) => return usage_err(&error),
            }
        } else if let Some(value) = option!(args, i, text, "--shape") {
            patterns[2] = Some(value);
        } else if let Some(value) = option!(args, i, text, "--box") {
            match parse_numbers(&value, "--box", &[4]) {
                Ok(numbers) => {
                    spatial.overlap_xy = Some([
                        numbers[0].min(numbers[1]),
                        numbers[0].max(numbers[1]),
                        numbers[2].min(numbers[3]),
                        numbers[2].max(numbers[3]),
                    ]);
                }
                Err(error) => return usage_err(&error),
            }
        } else if let Some(value) = option!(args, i, text, "--at") {
            match parse_numbers(&value, "--at", &[2, 3]) {
                Ok(numbers) => {
                    spatial.at = Some((numbers[0], numbers[1], numbers.get(2).copied()));
                }
                Err(error) => return usage_err(&error),
            }
        } else if let Some(value) = option!(args, i, text, "--project") {
            project = Some(PathBuf::from(value));
        } else if let Some(value) = option!(args, i, text, "--engine") {
            engine = Some(PathBuf::from(value));
        } else if let Some(value) = option!(args, i, text, "--concurrency") {
            match value.parse::<usize>().ok().filter(|&count| count > 0) {
                Some(count) => concurrency = Some(count),
                None => return usage_err("--concurrency requires a positive integer"),
            }
        } else if text == "--native-attach-root" {
            compose.native_subobjects_attach_to_root = true;
        } else if text == "--quiet" {
            quiet = true;
        } else if text.starts_with('-') {
            return usage_err(&format!("unknown volumes option {text:?}"));
        } else {
            raw_roots.push(text.to_owned());
        }
        i += 1;
    }
    if raw_roots.is_empty() {
        return usage_err("volumes requires at least one map file or directory");
    }
    let joined = raw_roots.join(", ");
    let flags = ["--class", "--name", "--shape"];
    let mut compiled = [None, None, None];
    for ((pattern, flag), slot) in patterns.iter().zip(flags).zip(compiled.iter_mut()) {
        if let Some(pattern) = pattern {
            match compile_query_regex(pattern, flag) {
                Ok(regex) => *slot = Some(regex),
                Err(error) => return emit_failure(format, &joined, error),
            }
        }
    }
    let [actor_class, name, shape] = compiled;
    let mut roots = Vec::with_capacity(raw_roots.len());
    for raw in &raw_roots {
        match resolve_package_path(raw, None) {
            Ok(path) => roots.push(path),
            Err(error) => return emit_failure(format, raw, error),
        }
    }
    let query = VolumesQuery {
        actor_class,
        name,
        shape,
        spatial,
        native_shapes,
        compose,
        project,
        engine,
    };
    let extensions = [".umap".to_owned()];
    match volumes(
        &roots,
        &extensions,
        &query,
        concurrency,
        &CancellationToken::new(),
    ) {
        Ok(result) => {
            let status = match format {
                QueryFormat::Json => write_json_line(&result),
                QueryFormat::Tsv => write_stdout(render_volumes_tsv(&result).as_bytes()),
                _ => write_stdout(render_volumes_text(&result).as_bytes()),
            };
            if format != QueryFormat::Json && !quiet {
                for error in &result.errors {
                    eprintln!("!ERR {} [{}] {}", error.path, error.code, error.message);
                }
                eprintln!(
                    "[volumes] {} maps, {} with volumes, {} volumes, {} unresolved, {} errors",
                    result.files_scanned,
                    result.files_matched,
                    result.total_volumes,
                    result.total_unresolved,
                    result.errors.len()
                );
            }
            status
        }
        Err(error) => emit_failure(format, &joined, error),
    }
}

/// `/Script/Module.Class=box|sphere|capsule`.
fn parse_shape_class(raw: &str) -> Result<(String, ShapeKind), String> {
    let invalid =
        || format!("--shape-class requires /Script/Module.Class=box|sphere|capsule, got {raw:?}");
    let (class, shape) = raw.split_once('=').ok_or_else(invalid)?;
    let shape = ShapeKind::parse(shape.trim()).ok_or_else(invalid)?;
    let class = class.trim();
    if !class.starts_with("/Script/") || !class.contains('.') {
        return Err(invalid());
    }
    Ok((class.to_owned(), shape))
}

fn parse_numbers(raw: &str, flag: &str, counts: &[usize]) -> Result<Vec<f64>, String> {
    let expected = match (flag, counts) {
        ("--box", _) => "x0,x1,y0,y1",
        _ => "x,y or x,y,z",
    };
    let numbers: Result<Vec<f64>, _> = raw
        .split(',')
        .map(|part| part.trim().parse::<f64>())
        .collect();
    match numbers {
        Ok(numbers) if counts.contains(&numbers.len()) && numbers.iter().all(|n| n.is_finite()) => {
            Ok(numbers)
        }
        _ => Err(format!("{flag} requires {expected}")),
    }
}

/// A coordinate rounded to whole units, with negative zero shown as zero.
fn unit(value: f64) -> String {
    let rounded = value.round();
    format!("{}", if rounded == 0.0 { 0.0 } else { rounded })
}

fn units(values: &[f64]) -> String {
    values
        .iter()
        .map(|value| unit(*value))
        .collect::<Vec<_>>()
        .join(",")
}

/// `?` marks a value a native constructor may have changed; `*` a size at the class default.
fn extent_marker(source: &str) -> &'static str {
    match source {
        "native_constructor" => "?",
        "class_default" => "*",
        _ => "",
    }
}

fn render_volumes_text(result: &VolumesResult) -> String {
    let mut out = String::new();
    for hit in &result.hits {
        for volume in &hit.volumes {
            let _ = writeln!(
                out,
                "{} | {}.{} ({}, {}) | {} at {}{} rot {} size {}{} | bounds {} .. {}",
                hit.path,
                volume.actor,
                volume.component,
                volume.actor_class,
                volume.component_class,
                volume.shape,
                units(&volume.location),
                if volume.depends_on_native_constructor {
                    "?"
                } else {
                    ""
                },
                units(&volume.rotation),
                units(&volume.extent.scaled),
                extent_marker(volume.extent.source),
                units(&volume.bounds_min),
                units(&volume.bounds_max),
            );
        }
        for unresolved in &hit.unresolved {
            let _ = writeln!(
                out,
                "{} | {}.{} ({}, {}) | {} unresolved: {}",
                hit.path,
                unresolved.actor,
                unresolved.component,
                unresolved.actor_class,
                unresolved.component_class,
                unresolved.shape,
                unresolved.issue,
            );
        }
    }
    out
}

fn render_volumes_tsv(result: &VolumesResult) -> String {
    let mut out = String::from(
        "map\tactor\tactor class\tcomponent\tcomponent class\tshape\tlocation\trotation\tscale\tscaled size\tsize source\tbounds min\tbounds max\tnative constructor\tissue\n",
    );
    let decimals = |values: &[f64]| {
        values
            .iter()
            .map(|value| format!("{value}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    for hit in &result.hits {
        for volume in &hit.volumes {
            let _ = writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t",
                sanitize_tsv(&hit.path),
                sanitize_tsv(&volume.actor),
                sanitize_tsv(&volume.actor_class),
                sanitize_tsv(&volume.component),
                sanitize_tsv(&volume.component_class),
                volume.shape,
                decimals(&volume.location),
                decimals(&volume.rotation),
                decimals(&volume.scale),
                decimals(&volume.extent.scaled),
                volume.extent.source,
                decimals(&volume.bounds_min),
                decimals(&volume.bounds_max),
                volume.depends_on_native_constructor,
            );
        }
        for unresolved in &hit.unresolved {
            let _ = writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}\t{}\t\t\t\t\t\t\t\t\t{}",
                sanitize_tsv(&hit.path),
                sanitize_tsv(&unresolved.actor),
                sanitize_tsv(&unresolved.actor_class),
                sanitize_tsv(&unresolved.component),
                sanitize_tsv(&unresolved.component_class),
                unresolved.shape,
                unresolved.issue,
            );
        }
    }
    out
}

const EFFECTIVE_HELP: &str = concat!(
    "Usage: uasset effective <path> --fields <a,b.c> [options]\n",
    "Effective property values of exports: each export's own saved value, else the value of the\n",
    "nearest archetype that saved it (Blueprint component templates, inherited component\n",
    "overrides, class default objects and their parents), found the way Unreal finds archetypes\n",
    "on load. A struct is resolved member by member. Values no package saves are reported as\n",
    "class_default, or native_constructor when a native constructor created the object.\n\n",
    "Options:\n",
    "  --fields <a,b.c>       Property paths to resolve (required, comma-separated).\n",
    "  --class <RE>           Filter exports by class name or full class path.\n",
    "  --name <RE>            Filter exports by object name or full object path.\n",
    "  --outer <RE>           Filter exports by outer object name or path.\n",
    "  --outer-class <RE>     Filter exports by outer export class.\n",
    "  --project <PATH>       Project root or its .uproject (default: nearest directory with a\n",
    "                         .uproject).\n",
    "  --engine <DIR>         Engine root, to follow archetypes into /Engine content.\n",
    "  --format text|json     Output format (default: text).\n"
);

const VOLUMES_HELP: &str = concat!(
    "Usage: uasset volumes <map|directory>... [options]\n",
    "World-space box, sphere and capsule components of the actors placed in saved maps: world\n",
    "location, rotation, scaled size and bounds, composed up each attach chain with unsaved\n",
    "fields taken from archetypes. Components whose transform depends on something no package\n",
    "saves (a native constructor's attachment, a socket, another package) are listed as\n",
    "unresolved with the reason. In text output `?` marks a value a native constructor may\n",
    "have changed and `*` a size at its class default.\n\n",
    "Options:\n",
    "  --class <RE>           Filter by actor class name or full class path.\n",
    "  --name <RE>            Filter by actor or component name.\n",
    "  --shape <RE>           Filter by shape: box, sphere or capsule.\n",
    "  --box <x0,x1,y0,y1>    Keep volumes whose world bounds overlap this XY rectangle.\n",
    "  --at <x,y[,z]>         Keep volumes that contain this point (XY footprint without z).\n",
    "  --shape-class <C=S>    Treat native class C (/Script/Module.Class) as shape S (repeatable).\n",
    "  --native-attach-root   Assume native default subobjects with no saved parent attach to\n",
    "                         their actor's root component.\n",
    "  --project <PATH>       Project root or its .uproject (default: nearest directory with a\n",
    "                         .uproject).\n",
    "  --engine <DIR>         Engine root, to follow archetypes into /Engine content.\n",
    "  --concurrency <N>      Worker thread count.\n",
    "  --quiet                Suppress stderr summary and per-file error lines.\n",
    "  --format text|tsv|json Output format (default: text).\n"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shape_classes_and_points_strictly() {
        assert_eq!(
            parse_shape_class("/Script/Game.TriggerBoxComponent=box").unwrap(),
            (
                "/Script/Game.TriggerBoxComponent".to_owned(),
                ShapeKind::Box
            )
        );
        assert!(parse_shape_class("TriggerBoxComponent=box").is_err());
        assert!(parse_shape_class("/Script/Game.Trigger=cone").is_err());
        assert_eq!(
            parse_numbers("1, 2", "--at", &[2, 3]).unwrap(),
            vec![1.0, 2.0]
        );
        assert!(parse_numbers("1,2,3,4", "--at", &[2, 3]).is_err());
        assert!(parse_numbers("1,2,nan,4", "--box", &[4]).is_err());
        assert_eq!(unit(-0.2), "0");
        assert_eq!(units(&[1.4, -2.6]), "1,-3");
    }
}
