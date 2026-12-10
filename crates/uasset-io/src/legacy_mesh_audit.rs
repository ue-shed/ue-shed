//! Human-facing CLI adapters for the single-package mesh audits: `uasset mesh-components`,
//! `uasset morph-targets`, `uasset body-setups` and `uasset curves`.
//!
//! Each command reads one package and writes one JSON document. Exit codes: `0` complete,
//! `2` malformed, `3` unsupported, `4` IO, `6` partial, `64` usage.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;

use serde::Serialize;
use serde_json::json;
use uasset_inspection::body_setups::{COLLISION_TRACE_FLAGS, inspect_body_setups_bytes};
use uasset_inspection::mesh_components::{MeshLodVertices, inspect_mesh_components_bytes};
use uasset_inspection::morph_targets::{DEFAULT_POSITION_TOLERANCE, inspect_morph_targets_bytes};
use uasset_inspection::rich_curve::inspect_curves_bytes;
use uasset_parser::{PackageError, PackageErrorKind};

const EXIT_SUCCESS: u8 = 0;
const EXIT_MALFORMED: u8 = 2;
const EXIT_UNSUPPORTED: u8 = 3;
const EXIT_IO: u8 = 4;
const EXIT_INTERNAL: u8 = 5;
const EXIT_PARTIAL: u8 = 6;
const EXIT_RESOURCE_LIMIT: u8 = 7;
const EXIT_USAGE: u8 = 64;

const MESH_COMPONENTS_HELP: &str = concat!(
    "Usage: uasset mesh-components <package> [--mesh-vertices <mesh>=<lod0>[,<lod1>...]]...\n",
    "Static mesh components saved in one package: per-instance counts, custom data, cluster\n",
    "nodes and per-LOD override vertex colours, with findings from the engine's colour rules.\n\n",
    "  --mesh-vertices  Vertex counts per LOD of a static mesh (object path), which the\n",
    "                   component package doesn't hold; enables the colour-versus-mesh check.\n",
    "  --format json    The only format (default).\n"
);

const MORPH_TARGETS_HELP: &str = concat!(
    "Usage: uasset morph-targets <package> [--position-tolerance <value>]\n",
    "Morph targets saved in one package: per-LOD deltas, sections and the deltas the engine's\n",
    "morph delta codec clamps or drops at the LOD's position error tolerance.\n\n",
    "  --position-tolerance  Tolerance for morph targets whose skeletal mesh isn't in this\n",
    "                        package (default 20, the engine's LOD default).\n",
    "  --format json         The only format (default).\n"
);

const BODY_SETUPS_HELP: &str = concat!(
    "Usage: uasset body-setups <package> [--default-shape-complexity <flag>]\n",
    "Collision saved by each body setup in one package: simple shapes, trace flag, double-sided\n",
    "geometry and the default body's profile, collision and object type.\n\n",
    "  --default-shape-complexity  The project's DefaultShapeComplexity (CTF_UseSimpleAndComplex,\n",
    "                              CTF_UseSimpleAsComplex or CTF_UseComplexAsSimple), which\n",
    "                              resolves CTF_UseDefault.\n",
    "  --format json               The only format (default).\n"
);

const CURVES_HELP: &str = concat!(
    "Usage: uasset curves <package> [--at <time>[,<time>...]]...\n",
    "Rich curves saved in one package (float, vector and colour curves and other FRichCurve\n",
    "properties), evaluated with the engine's FRichCurve::Eval.\n\n",
    "  --at           Times to evaluate every curve at (default: each curve's key times).\n",
    "  --format json  The only format (default).\n"
);

/// Runs a mesh audit command, or returns `None` when `command` isn't one.
pub(crate) fn try_run(command: &str, args: &[OsString]) -> Option<u8> {
    match command {
        "mesh-components" => Some(mesh_components(args)),
        "morph-targets" => Some(morph_targets(args)),
        "body-setups" => Some(body_setups(args)),
        "curves" => Some(curves(args)),
        _ => None,
    }
}

struct Arguments {
    input: PathBuf,
    options: Vec<(String, String)>,
}

/// Parses `<package>` plus `--name value` or `--name=value` options from `allowed`.
fn parse(args: &[OsString], allowed: &[&str], help: &str) -> Result<Arguments, u8> {
    let mut input = None;
    let mut options = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let Some(text) = args[index].to_str() else {
            return Err(usage("argument is not valid UTF-8", help));
        };
        if text == "-h" || text == "--help" {
            return Err(write_stdout(help.as_bytes()));
        }
        if let Some(option) = text.strip_prefix("--") {
            let (name, value) = match option.split_once('=') {
                Some((name, value)) => (name, value.to_owned()),
                None => {
                    index += 1;
                    let Some(value) = args.get(index).and_then(|value| value.to_str()) else {
                        return Err(usage(&format!("--{option} requires a value"), help));
                    };
                    (option, value.to_owned())
                }
            };
            if name == "format" {
                if value != "json" {
                    return Err(usage("only --format json is supported", help));
                }
            } else if allowed.contains(&name) {
                options.push((name.to_owned(), value));
            } else {
                return Err(usage(&format!("unknown option --{name}"), help));
            }
        } else if input.is_some() {
            return Err(usage("expected exactly one package", help));
        } else {
            input = Some(PathBuf::from(text));
        }
        index += 1;
    }
    let Some(input) = input else {
        return Err(usage("expected a package path", help));
    };
    Ok(Arguments { input, options })
}

fn mesh_components(args: &[OsString]) -> u8 {
    let arguments = match parse(args, &["mesh-vertices"], MESH_COMPONENTS_HELP) {
        Ok(arguments) => arguments,
        Err(code) => return code,
    };
    let mut vertices = MeshLodVertices::new();
    for (_, value) in &arguments.options {
        let parsed = value.rsplit_once('=').and_then(|(mesh, counts)| {
            let counts: Option<Vec<u32>> = counts
                .split(',')
                .map(|count| count.trim().parse().ok())
                .collect();
            Some((mesh.to_owned(), counts?))
        });
        let Some((mesh, counts)) = parsed.filter(|(mesh, _)| !mesh.is_empty()) else {
            return usage(
                "--mesh-vertices expects <mesh>=<count>[,<count>...]",
                MESH_COMPONENTS_HELP,
            );
        };
        vertices.insert(mesh, counts);
    }
    let path = arguments.input.display().to_string();
    let bytes = match std::fs::read(&arguments.input) {
        Ok(bytes) => bytes,
        Err(error) => return failure(&path, "io", &error.to_string(), EXIT_IO),
    };
    match inspect_mesh_components_bytes(&path, &bytes, &vertices) {
        Ok(output) => finish(&output, output.status),
        Err(error) => package_failure(&path, &error),
    }
}

fn morph_targets(args: &[OsString]) -> u8 {
    let arguments = match parse(args, &["position-tolerance"], MORPH_TARGETS_HELP) {
        Ok(arguments) => arguments,
        Err(code) => return code,
    };
    let mut tolerance = DEFAULT_POSITION_TOLERANCE;
    for (_, value) in &arguments.options {
        match value.parse::<f32>() {
            Ok(value) if value.is_finite() && value > 0.0 => tolerance = value,
            _ => {
                return usage(
                    "--position-tolerance expects a positive number",
                    MORPH_TARGETS_HELP,
                );
            }
        }
    }
    let path = arguments.input.display().to_string();
    let bytes = match std::fs::read(&arguments.input) {
        Ok(bytes) => bytes,
        Err(error) => return failure(&path, "io", &error.to_string(), EXIT_IO),
    };
    match inspect_morph_targets_bytes(&path, &bytes, tolerance) {
        Ok(output) => finish(&output, output.status),
        Err(error) => package_failure(&path, &error),
    }
}

fn body_setups(args: &[OsString]) -> u8 {
    let arguments = match parse(args, &["default-shape-complexity"], BODY_SETUPS_HELP) {
        Ok(arguments) => arguments,
        Err(code) => return code,
    };
    let mut complexity = None;
    for (_, value) in &arguments.options {
        if !COLLISION_TRACE_FLAGS[1..].contains(&value.as_str()) {
            return usage(
                "--default-shape-complexity expects a CTF_ flag other than CTF_UseDefault",
                BODY_SETUPS_HELP,
            );
        }
        complexity = Some(value.as_str());
    }
    let path = arguments.input.display().to_string();
    let bytes = match std::fs::read(&arguments.input) {
        Ok(bytes) => bytes,
        Err(error) => return failure(&path, "io", &error.to_string(), EXIT_IO),
    };
    match inspect_body_setups_bytes(&path, &bytes, complexity) {
        Ok(output) => finish(&output, output.status),
        Err(error) => package_failure(&path, &error),
    }
}

fn curves(args: &[OsString]) -> u8 {
    let arguments = match parse(args, &["at"], CURVES_HELP) {
        Ok(arguments) => arguments,
        Err(code) => return code,
    };
    let mut times = Vec::new();
    for (_, value) in &arguments.options {
        for time in value.split(',') {
            match time.trim().parse::<f32>() {
                Ok(time) if time.is_finite() => times.push(time),
                _ => return usage("--at expects finite times separated by commas", CURVES_HELP),
            }
        }
    }
    let path = arguments.input.display().to_string();
    let bytes = match std::fs::read(&arguments.input) {
        Ok(bytes) => bytes,
        Err(error) => return failure(&path, "io", &error.to_string(), EXIT_IO),
    };
    let times = (!arguments.options.is_empty()).then_some(times.as_slice());
    match inspect_curves_bytes(&path, &bytes, times) {
        Ok(output) => finish(&output, output.status),
        Err(error) => package_failure(&path, &error),
    }
}

fn finish<T: Serialize>(output: &T, status: &str) -> u8 {
    let mut line = match serde_json::to_vec(output) {
        Ok(line) => line,
        Err(error) => return failure("", "internal", &error.to_string(), EXIT_INTERNAL),
    };
    line.push(b'\n');
    let code = write_stdout(&line);
    if code == EXIT_SUCCESS && status == "partial" {
        EXIT_PARTIAL
    } else {
        code
    }
}

fn package_failure(path: &str, error: &PackageError) -> u8 {
    let (code, exit) = match error.kind() {
        PackageErrorKind::MalformedData => ("malformed_data", EXIT_MALFORMED),
        PackageErrorKind::UnsupportedFormat => ("unsupported_format", EXIT_MALFORMED),
        PackageErrorKind::UnsupportedVersion => ("unsupported_version", EXIT_MALFORMED),
        PackageErrorKind::UnsupportedCapability => ("unsupported_capability", EXIT_UNSUPPORTED),
        PackageErrorKind::ResourceLimit => ("resource_limit", EXIT_RESOURCE_LIMIT),
    };
    failure(path, code, &error.to_string(), exit)
}

fn failure(path: &str, code: &str, message: &str, exit: u8) -> u8 {
    let document = json!({ "error": { "code": code, "message": message, "path": path } });
    let _ = writeln!(io::stdout().lock(), "{document}");
    eprintln!("uasset: {code}: {message}");
    exit
}

fn usage(message: &str, help: &str) -> u8 {
    eprintln!("uasset: {message}\n\n{help}");
    EXIT_USAGE
}

fn write_stdout(bytes: &[u8]) -> u8 {
    let mut stdout = io::stdout().lock();
    match stdout.write_all(bytes).and_then(|()| stdout.flush()) {
        Ok(()) => EXIT_SUCCESS,
        Err(_) => EXIT_IO,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_repeated_options_in_both_spellings() {
        let Ok(parsed) = parse(
            &args(&[
                "a.uasset",
                "--mesh-vertices",
                "/Game/A.A=4,2",
                "--mesh-vertices=/Game/B.B=9",
            ]),
            &["mesh-vertices"],
            "",
        ) else {
            panic!("arguments should parse");
        };
        assert_eq!(parsed.input, PathBuf::from("a.uasset"));
        assert_eq!(parsed.options.len(), 2);
        assert_eq!(parsed.options[1].1, "/Game/B.B=9");
    }

    #[test]
    fn rejects_unknown_options_and_text_format() {
        assert_eq!(
            parse(&args(&["a.uasset", "--nope", "1"]), &[], "").err(),
            Some(EXIT_USAGE)
        );
        assert_eq!(
            parse(&args(&["a.uasset", "--format", "text"]), &[], "").err(),
            Some(EXIT_USAGE)
        );
        assert_eq!(parse(&args(&[]), &[], "").err(), Some(EXIT_USAGE));
    }
}
