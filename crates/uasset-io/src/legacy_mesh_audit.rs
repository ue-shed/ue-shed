//! Human-facing CLI adapters for the mesh audits: `uasset mesh-components`,
//! `uasset morph-targets`, `uasset body-setups` and `uasset curves`.
//!
//! One package file writes that package's JSON document. Several paths or a directory write one
//! batch document (see [`BatchOutput`]): files are listed and read on a worker pool, each file's
//! header picks the exports the audit decodes, a file with none is never read past its header,
//! and a matching file is read only through its last selected export. Exit codes: `0` complete,
//! `2` malformed, `3` unsupported, `4` IO, `6` partial, `64` usage.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;

use serde::Serialize;
use serde_json::json;
use uasset_inspection::body_setups::{
    BodySetupsOutput, COLLISION_TRACE_FLAGS, body_setup_exports, inspect_body_setups_from_package,
};
use uasset_inspection::mesh_components::{
    MeshComponentsOutput, MeshLodVertices, inspect_mesh_components_from_package,
    mesh_component_exports,
};
use uasset_inspection::morph_targets::{
    DEFAULT_POSITION_TOLERANCE, MorphTargetsOutput, inspect_morph_targets_from_package,
    morph_target_exports,
};
use uasset_inspection::rich_curve::{CurvesOutput, curve_exports, inspect_curves_from_package};
use uasset_parser::{Package, PackageError, PackageErrorKind};

use crate::cancellation::CancellationToken;
use crate::direct_executor::query::{
    QueryFileError, read_selected_exports, resolve_package_path, scan_selected_exports,
};

const EXIT_SUCCESS: u8 = 0;
const EXIT_MALFORMED: u8 = 2;
const EXIT_UNSUPPORTED: u8 = 3;
const EXIT_IO: u8 = 4;
const EXIT_INTERNAL: u8 = 5;
const EXIT_PARTIAL: u8 = 6;
const EXIT_RESOURCE_LIMIT: u8 = 7;
const EXIT_USAGE: u8 = 64;
const BATCH_SCHEMA_VERSION: u8 = 1;

/// The options and batch document every mesh audit shares.
macro_rules! batch_help {
    () => {
        concat!(
            "  --ext <.uasset,.umap>  Extensions scanned in directories (default .uasset,.umap).\n",
            "  -j, --concurrency <n>  Worker threads for several packages (default: every core).\n",
            "  --format json          The only format (default).\n\n",
            "A path may be a file, a directory or a /Game/... package path. One file writes that\n",
            "package's document. Several paths or a directory write one batch document:\n",
            "{ schema_version, status, files_scanned, files_matched, total_hits, packages, errors }\n",
            "where packages holds, in path order, each package document with results or\n",
            "diagnostics, and errors (left out when empty) each unreadable { path, code, message }.\n",
            "A file whose header names nothing to decode is never read past its header.\n"
        )
    };
}

const MESH_COMPONENTS_HELP: &str = concat!(
    "Usage: uasset mesh-components <package|dir>... [--mesh-vertices <mesh>=<lod0>[,<lod1>...]]...\n",
    "Static mesh components saved in packages: per-instance counts, custom data, cluster\n",
    "nodes and per-LOD override vertex colours, with findings from the engine's colour rules.\n\n",
    "  --mesh-vertices        Vertex counts per LOD of a static mesh (object path), which the\n",
    "                         component package doesn't hold; enables the colour-versus-mesh check.\n",
    batch_help!()
);

const MORPH_TARGETS_HELP: &str = concat!(
    "Usage: uasset morph-targets <package|dir>... [--position-tolerance <value>]\n",
    "Morph targets saved in packages: per-LOD deltas, sections and the deltas the engine's\n",
    "morph delta codec clamps or drops at the LOD's position error tolerance.\n\n",
    "  --position-tolerance   Tolerance for morph targets whose skeletal mesh isn't in their\n",
    "                         package (default 20, the engine's LOD default).\n",
    batch_help!()
);

const BODY_SETUPS_HELP: &str = concat!(
    "Usage: uasset body-setups <package|dir>... [--default-shape-complexity <flag>]\n",
    "Collision saved by each body setup in packages: simple shapes, trace flag, double-sided\n",
    "geometry and the default body's profile, collision and object type.\n\n",
    "  --default-shape-complexity <flag>\n",
    "                         The project's DefaultShapeComplexity (CTF_UseSimpleAndComplex,\n",
    "                         CTF_UseSimpleAsComplex or CTF_UseComplexAsSimple), which\n",
    "                         resolves CTF_UseDefault.\n",
    batch_help!()
);

const CURVES_HELP: &str = concat!(
    "Usage: uasset curves <package|dir>... [--at <time>[,<time>...]]...\n",
    "Rich curves saved in packages (float, vector and colour curves and other FRichCurve\n",
    "properties), evaluated with the engine's FRichCurve::Eval.\n\n",
    "  --at                   Times to evaluate every curve at (default: each curve's key times).\n",
    batch_help!()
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
    inputs: Vec<String>,
    options: Vec<(String, String)>,
    extensions: Vec<String>,
    concurrency: Option<usize>,
}

/// Parses `<package|dir>...` plus `--name value` or `--name=value` options from `allowed`, and
/// the shared `--ext`, `--concurrency`/`-j` and `--format json`.
fn parse(args: &[OsString], allowed: &[&str], help: &str) -> Result<Arguments, u8> {
    let mut parsed = Arguments {
        inputs: Vec::new(),
        options: Vec::new(),
        extensions: Vec::new(),
        concurrency: None,
    };
    let mut index = 0;
    while index < args.len() {
        let Some(text) = args[index].to_str() else {
            return Err(usage("argument is not valid UTF-8", help));
        };
        if text == "-h" || text == "--help" {
            return Err(write_stdout(help.as_bytes()));
        }
        let option = match text.strip_prefix("--") {
            Some(option) => Some(option),
            None if text == "-j" => Some("concurrency"),
            None => None,
        };
        if let Some(option) = option {
            let (name, value) = match option.split_once('=') {
                Some((name, value)) => (name, value.to_owned()),
                None => {
                    index += 1;
                    let Some(value) = args.get(index).and_then(|value| value.to_str()) else {
                        return Err(usage(&format!("{text} requires a value"), help));
                    };
                    (option, value.to_owned())
                }
            };
            match name {
                "format" if value != "json" => {
                    return Err(usage("only --format json is supported", help));
                }
                "format" => {}
                "ext" => parsed.extensions.extend(
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|ext| !ext.is_empty())
                        .map(str::to_owned),
                ),
                "concurrency" => match value.parse::<usize>() {
                    Ok(threads) if threads > 0 => parsed.concurrency = Some(threads),
                    _ => return Err(usage("--concurrency expects a positive integer", help)),
                },
                _ if allowed.contains(&name) => parsed.options.push((name.to_owned(), value)),
                _ => return Err(usage(&format!("unknown option --{name}"), help)),
            }
        } else {
            parsed.inputs.push(text.to_owned());
        }
        index += 1;
    }
    if parsed.inputs.is_empty() {
        return Err(usage("expected a package path", help));
    }
    Ok(parsed)
}

/// A package document an audit writes, as the batch envelope counts it.
trait AuditOutput: Serialize + Send {
    fn status(&self) -> &'static str;
    /// The results the document lists.
    fn found(&self) -> usize;
    fn has_diagnostics(&self) -> bool;
}

macro_rules! audit_output {
    ($output:ty, $results:ident) => {
        impl AuditOutput for $output {
            fn status(&self) -> &'static str {
                self.status
            }
            fn found(&self) -> usize {
                self.$results.len()
            }
            fn has_diagnostics(&self) -> bool {
                !self.diagnostics.is_empty()
            }
        }
    };
}

audit_output!(BodySetupsOutput, body_setups);
audit_output!(CurvesOutput, curves);
audit_output!(MeshComponentsOutput, components);
audit_output!(MorphTargetsOutput, morph_targets);

/// Several packages' audit: the files listed, the packages with results or diagnostics in path
/// order, and the files that couldn't be read.
#[derive(Serialize)]
struct BatchOutput<T> {
    schema_version: u8,
    /// `partial` when a package is partial or a file couldn't be read.
    status: &'static str,
    files_scanned: usize,
    files_matched: usize,
    total_hits: usize,
    packages: Vec<T>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    errors: Vec<QueryFileError>,
}

/// Picks the exports an audit decodes from a package header.
type Select = dyn Fn(&Package) -> Vec<usize> + Sync;
/// Audits one parsed package whose bytes hold every selected export.
type Inspect<'a, T> = dyn Fn(&str, &Package, &[u8]) -> T + Sync + 'a;

fn run<T: AuditOutput>(arguments: &Arguments, select: &Select, inspect: &Inspect<'_, T>) -> u8 {
    let mut roots = Vec::with_capacity(arguments.inputs.len());
    for raw in &arguments.inputs {
        match resolve_package_path(raw, None) {
            Ok(path) => roots.push(path),
            Err(error) => {
                let exit = if error.code == "invalid_request" {
                    EXIT_USAGE
                } else {
                    EXIT_IO
                };
                return failure(raw, &error.code, &error.message, exit);
            }
        }
    }
    if let [single] = roots.as_slice()
        && !single.is_dir()
    {
        return run_single(single, select, inspect);
    }
    let extensions = if arguments.extensions.is_empty() {
        vec![".uasset".to_owned(), ".umap".to_owned()]
    } else {
        arguments.extensions.clone()
    };
    let cancellation = CancellationToken::new();
    let scan = match scan_selected_exports(
        &roots,
        &extensions,
        arguments.concurrency,
        select,
        inspect,
        &cancellation,
    ) {
        Ok(scan) => scan,
        Err(error) => {
            return failure(
                &arguments.inputs.join(", "),
                &error.code,
                &error.message,
                EXIT_IO,
            );
        }
    };
    let mut packages = Vec::new();
    let mut errors = Vec::new();
    for (path, outcome) in scan.outcomes {
        match outcome {
            Ok(output) if output.found() > 0 || output.has_diagnostics() => packages.push(output),
            Ok(_) => {}
            Err(error) => errors.push(QueryFileError {
                path,
                code: error.code,
                message: error.message,
            }),
        }
    }
    let partial = !errors.is_empty() || packages.iter().any(|output| output.status() == "partial");
    let status = if partial { "partial" } else { "complete" };
    let batch = BatchOutput {
        schema_version: BATCH_SCHEMA_VERSION,
        status,
        files_scanned: scan.files_scanned,
        files_matched: packages.len(),
        total_hits: packages.iter().map(AuditOutput::found).sum(),
        packages,
        errors,
    };
    finish(&batch, status)
}

/// One package file: its header first, then the file only through its last selected export.
/// When the header reader refuses the file, the whole file is read and parsed as before, so a
/// failure reports the same error and exit code it always has.
fn run_single<T: AuditOutput>(input: &Path, select: &Select, inspect: &Inspect<'_, T>) -> u8 {
    let path = input.display().to_string();
    let mut scratch = Vec::new();
    let cancellation = CancellationToken::new();
    if let Ok((package, _, source_len)) =
        read_selected_exports(input, &mut scratch, select, &cancellation)
    {
        let output = inspect(&path, &package, &scratch[..source_len]);
        return finish(&output, output.status());
    }
    let bytes = match std::fs::read(input) {
        Ok(bytes) => bytes,
        Err(error) => return failure(&path, "io", &error.to_string(), EXIT_IO),
    };
    match Package::parse(&bytes) {
        Ok(package) => {
            let output = inspect(&path, &package, &bytes);
            finish(&output, output.status())
        }
        Err(error) => package_failure(&path, &error),
    }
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
    run(
        &arguments,
        &mesh_component_exports,
        &|path, package, bytes| {
            inspect_mesh_components_from_package(path, package, bytes, None, &vertices)
        },
    )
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
    run(
        &arguments,
        &morph_target_exports,
        &|path, package, bytes| {
            inspect_morph_targets_from_package(path, package, bytes, None, tolerance)
        },
    )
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
    run(&arguments, &body_setup_exports, &|path, package, bytes| {
        inspect_body_setups_from_package(path, package, bytes, None, complexity)
    })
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
    let times = (!arguments.options.is_empty()).then_some(times.as_slice());
    run(&arguments, &curve_exports, &|path, package, bytes| {
        inspect_curves_from_package(path, package, bytes, times)
    })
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
        assert_eq!(parsed.inputs, ["a.uasset"]);
        assert_eq!(parsed.options.len(), 2);
        assert_eq!(parsed.options[1].1, "/Game/B.B=9");
    }

    #[test]
    fn parses_several_paths_and_the_shared_scan_options() {
        let Ok(parsed) = parse(
            &args(&["a.uasset", "Maps", "--ext", ".umap,uasset", "-j", "3"]),
            &[],
            "",
        ) else {
            panic!("arguments should parse");
        };
        assert_eq!(parsed.inputs, ["a.uasset", "Maps"]);
        assert_eq!(parsed.extensions, [".umap", "uasset"]);
        assert_eq!(parsed.concurrency, Some(3));
        let Ok(parsed) = parse(&args(&["Maps", "--concurrency=2"]), &[], "") else {
            panic!("arguments should parse");
        };
        assert_eq!(parsed.concurrency, Some(2));
        assert_eq!(
            parse(&args(&["Maps", "-j", "0"]), &[], "").err(),
            Some(EXIT_USAGE)
        );
    }

    fn fixture_content() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/unreal-project/Content")
    }

    /// Each audit's document for every fixture package: read header-first through its
    /// selected exports, and from the whole file. The sparse read reuses a buffer of garbage, so
    /// a decode that read past its exports' spans would differ.
    fn documents(
        select: &Select,
        inspect: &Inspect<'_, serde_json::Value>,
    ) -> Vec<(String, serde_json::Value, serde_json::Value)> {
        let mut garbage = vec![0xA5; 32 * 1024 * 1024];
        let cancellation = CancellationToken::new();
        let files = crate::direct_executor::query::collect_query_files(
            &[fixture_content()],
            &[".uasset".to_owned(), ".umap".to_owned()],
            Some(2),
        )
        .expect("fixture files list");
        let mut documents = Vec::new();
        for file in files {
            let path = crate::direct_executor::query::slash_path(&file);
            let mut scratch = Vec::new();
            let Ok((package, _, source_len)) =
                read_selected_exports(&file, &mut scratch, select, &cancellation)
            else {
                continue;
            };
            let bounded = inspect(&path, &package, &scratch[..source_len]);
            let bytes = std::fs::read(&file).expect("fixture reads");
            let whole = inspect(&path, &package, &bytes);
            garbage.fill(0xA5);
            let (package, _, source_len) = crate::direct_executor::query::read_exports(
                &file,
                &mut garbage,
                select,
                &cancellation,
                true,
            )
            .expect("sparse read");
            let sparse = inspect(&path, &package, &garbage[..source_len]);
            assert_eq!(sparse, whole, "sparse read: {path}");
            documents.push((path, bounded, whole));
        }
        documents
    }

    #[test]
    fn bounded_reads_and_batches_match_whole_file_documents() {
        let vertices = MeshLodVertices::new();
        let audits: [(&str, &Select, &Inspect<'_, serde_json::Value>); 4] = [
            (
                "body_setups",
                &body_setup_exports,
                &|path, package, bytes| {
                    json!(inspect_body_setups_from_package(
                        path, package, bytes, None, None
                    ))
                },
            ),
            (
                "components",
                &mesh_component_exports,
                &|path, package, bytes| {
                    json!(inspect_mesh_components_from_package(
                        path, package, bytes, None, &vertices
                    ))
                },
            ),
            (
                "morph_targets",
                &morph_target_exports,
                &|path, package, bytes| {
                    json!(inspect_morph_targets_from_package(
                        path,
                        package,
                        bytes,
                        None,
                        DEFAULT_POSITION_TOLERANCE
                    ))
                },
            ),
            ("curves", &curve_exports, &|path, package, bytes| {
                json!(inspect_curves_from_package(path, package, bytes, None))
            }),
        ];
        for (results, select, inspect) in audits {
            let documents = documents(select, inspect);
            let mut found = Vec::new();
            for (path, bounded, whole) in &documents {
                assert_eq!(bounded, whole, "{results}: {path}");
                if whole[results]
                    .as_array()
                    .is_some_and(|list| !list.is_empty())
                {
                    found.push(path.clone());
                }
            }
            assert!(!found.is_empty(), "{results}: no fixture has results");
            let scan = scan_selected_exports(
                &[fixture_content()],
                &[".uasset".to_owned(), ".umap".to_owned()],
                Some(3),
                select,
                inspect,
                &CancellationToken::new(),
            )
            .expect("fixture scan");
            let scanned: Vec<&String> = scan
                .outcomes
                .iter()
                .filter_map(|(path, outcome)| {
                    let document = outcome.as_ref().ok()?;
                    let listed = document[results].as_array()?;
                    (!listed.is_empty()).then_some(path)
                })
                .collect();
            assert_eq!(scanned, found.iter().collect::<Vec<_>>(), "{results}");
            for (path, outcome) in &scan.outcomes {
                let whole = documents
                    .iter()
                    .find(|(listed, _, _)| listed == path)
                    .map(|(_, _, whole)| whole);
                if let (Ok(document), Some(whole)) = (outcome, whole) {
                    assert_eq!(document, whole, "{results}: {path} in the batch");
                }
            }
        }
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
