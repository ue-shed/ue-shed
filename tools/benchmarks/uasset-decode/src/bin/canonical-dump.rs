//! Prints the complete decoded model of saved packages in the canonical form defined by
//! `blood/uasset/docs/canonical-dump.md`, so another parser can be compared byte for byte.
#![forbid(unsafe_code)]

use std::error::Error;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::ops::Range;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Mutex;

use uasset_inspection::projection::TextDecodeFilter;
use uasset_parser::Package;
use uasset_parser::asset::{
    AssetDecodeContext, AssetDecodeSession, DecodedAsset, PropertyDecodeFilter,
};
use uasset_parser::gatherable_text::read_gatherable_text;
use uasset_parser::package::PackageError;
use uasset_parser::schema::embedded_source_model;

#[path = "canonical-dump/canon.rs"]
mod canon;
#[path = "canonical-dump/list.rs"]
mod list;
#[path = "canonical-dump/model.rs"]
mod model;

use sha2::{Digest, Sha256};

use canon::{Canon, Coverage, Encode, digest};
use list::{Entry, Mutation};
use model::Named;

type Fallible<T> = Result<T, Box<dyn Error + Send + Sync>>;

const FORMAT_VERSION: u32 = 2;
/// Nested values are decoded and written recursively; a stack overflow cannot be caught.
const STACK_BYTES: usize = 256 * 1024 * 1024;
const USAGE: &str = "canonical-dump --list <file> [--mode hash|full] [--text-filter] \
[--start <index>] [--end <index>] [--package <index> [--export <index>]] [--coverage <file>]";

struct Args {
    list: PathBuf,
    full: bool,
    start: Option<usize>,
    /// Exclusive.
    end: Option<usize>,
    package: Option<usize>,
    export: Option<usize>,
    text_filter: bool,
    coverage: Option<PathBuf>,
}

impl Args {
    fn parse(mut arguments: impl Iterator<Item = String>) -> Fallible<Self> {
        let mut list = None;
        let mut args = Self {
            list: PathBuf::new(),
            full: false,
            start: None,
            end: None,
            package: None,
            export: None,
            text_filter: false,
            coverage: None,
        };
        while let Some(flag) = arguments.next() {
            let mut value = || {
                arguments
                    .next()
                    .ok_or_else(|| format!("{flag} requires a value\n{USAGE}"))
            };
            match flag.as_str() {
                "--list" => list = Some(PathBuf::from(value()?)),
                "--mode" => {
                    args.full = match value()?.as_str() {
                        "hash" => false,
                        "full" => true,
                        other => return Err(format!("unknown mode: {other}\n{USAGE}").into()),
                    }
                }
                "--start" => args.start = Some(value()?.parse()?),
                "--end" => args.end = Some(value()?.parse()?),
                "--package" => args.package = Some(value()?.parse()?),
                "--export" => args.export = Some(value()?.parse()?),
                "--coverage" => args.coverage = Some(PathBuf::from(value()?)),
                "--text-filter" => args.text_filter = true,
                _ => return Err(format!("unknown argument: {flag}\n{USAGE}").into()),
            }
        }
        args.list = list.ok_or(USAGE)?;
        if args.export.is_some() && args.package.is_none() {
            return Err("--export requires --package".into());
        }
        if args.package.is_some() && (args.start.is_some() || args.end.is_some()) {
            return Err("--package cannot be combined with --start or --end".into());
        }
        Ok(args)
    }

    /// The selected list indexes. Selecting nothing is an error, so no run can pass by accident.
    fn selection(&self, lines: usize) -> Fallible<Range<usize>> {
        let selected = match self.package {
            Some(package) => package..package.saturating_add(1),
            None => self.start.unwrap_or(0)..self.end.unwrap_or(lines),
        };
        if selected.is_empty() || selected.end > lines {
            return Err(format!(
                "the selection {}..{} is empty or outside the list of {lines} lines",
                selected.start, selected.end
            )
            .into());
        }
        Ok(selected)
    }
}

/// A record's value: `["ok",v]`, `["decoded",v]`, `["skipped"]`, `["error",e]` or `["panic"]`.
struct Outcome<'a> {
    result: &'static str,
    error_kind: Option<&'static str>,
    value: Option<&'a dyn Encode>,
}

impl<'a> Outcome<'a> {
    fn ok(value: &'a dyn Encode) -> Self {
        Self {
            result: "ok",
            error_kind: None,
            value: Some(value),
        }
    }

    fn error(kind: &'static str, error: &'a dyn Encode) -> Self {
        Self {
            result: "error",
            error_kind: Some(kind),
            value: Some(error),
        }
    }

    fn panic() -> Self {
        Self {
            result: "panic",
            error_kind: None,
            value: None,
        }
    }

    fn package_result<T: Encode>(result: &'a Option<Result<T, PackageError>>) -> Self {
        match result {
            Some(Ok(value)) => Self::ok(value),
            Some(Err(error)) => Self::error(error.kind().name(), error),
            None => Self::panic(),
        }
    }
}

impl Encode for Outcome<'_> {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.array(|canon| {
            canon.string(self.result);
            if let Some(value) = self.value {
                canon.enter("Outcome.value");
                value.encode(canon);
            }
        });
    }
}

/// The message of the panic just caught. The hook stores it instead of printing a backtrace.
static PANIC: Mutex<String> = Mutex::new(String::new());

fn quiet_panics() {
    panic::set_hook(Box::new(|info| {
        if let Ok(mut message) = PANIC.lock() {
            *message = info.to_string().replace('\n', " ");
        }
    }));
}

/// Runs parser code; `None` is a panic, reported as one line on stderr.
fn guarded<T>(place: std::fmt::Arguments<'_>, run: impl FnOnce() -> T) -> Option<T> {
    match panic::catch_unwind(AssertUnwindSafe(run)) {
        Ok(value) => Some(value),
        Err(_) => {
            let message = PANIC.lock().map(|message| message.clone());
            eprintln!("panic in {place}: {}", message.unwrap_or_default());
            None
        }
    }
}

struct Dump<'a> {
    args: &'a Args,
    out: BufWriter<io::StdoutLock<'static>>,
    coverage: Option<Coverage>,
}

impl Dump<'_> {
    /// Writes `[prefix...,result,error_kind,bytes,sha256]`, with the value appended in full mode.
    fn record(&mut self, prefix: &[&dyn Encode], outcome: &Outcome<'_>) -> io::Result<()> {
        let (hash, bytes) = digest(outcome, self.coverage.as_mut());
        self.out.write_all(b"[")?;
        for field in prefix {
            canon::print(field, &mut self.out)?;
            self.out.write_all(b",")?;
        }
        canon::print(&outcome.result, &mut self.out)?;
        self.out.write_all(b",")?;
        canon::print(&outcome.error_kind, &mut self.out)?;
        write!(self.out, ",{bytes},\"{hash}\"")?;
        if self.args.full {
            self.out.write_all(b",")?;
            canon::print(outcome, &mut self.out)?;
        }
        self.out.write_all(b"]\n")
    }

    fn line(&mut self, fields: &[&dyn Encode]) -> io::Result<()> {
        self.out.write_all(b"[")?;
        for (position, field) in fields.iter().enumerate() {
            if position > 0 {
                self.out.write_all(b",")?;
            }
            canon::print(field, &mut self.out)?;
        }
        self.out.write_all(b"]\n")
    }

    fn package_line(
        &mut self,
        index: usize,
        entry: &Entry,
        source: Option<&[u8]>,
        status: &str,
        error_kind: Option<&str>,
        exports: Option<usize>,
    ) -> io::Result<()> {
        let size = source.map(<[u8]>::len);
        let hash = source.map(|bytes| format!("{:x}", Sha256::digest(bytes)));
        self.line(&[
            &"package",
            &index,
            &entry.path,
            &entry.mutation,
            &size,
            &hash,
            &status,
            &error_kind,
            &exports,
        ])
    }

    fn package(&mut self, index: usize, entry: &Entry, source: Option<&[u8]>) -> Fallible<()> {
        let exports = match source {
            None => {
                self.package_line(index, entry, None, "unreadable", None, None)?;
                0
            }
            Some(source) => self.parsed(index, entry, source)?,
        };
        if let Some(export) = self.args.export.filter(|export| *export >= exports) {
            return Err(
                format!("package {index} has {exports} exports; no export {export}").into(),
            );
        }
        self.line(&[&"end", &index, &"done"])?;
        Ok(self.out.flush()?)
    }

    /// Writes the package, header and export lines and returns the number of exports.
    fn parsed(&mut self, index: usize, entry: &Entry, source: &[u8]) -> io::Result<usize> {
        let bytes = Some(source);
        let parsed = guarded(format_args!("package {index} header"), || {
            Package::parse(source)
        });
        let package = match &parsed {
            Some(Ok(package)) => package,
            Some(Err(error)) => {
                let kind = error.kind().name();
                self.package_line(index, entry, bytes, "error", Some(kind), None)?;
                if self.args.export.is_none() {
                    let outcome = Outcome::error(kind, error);
                    self.record(&[&"header", &index, &"parse_error"], &outcome)?;
                }
                return Ok(0);
            }
            None => {
                self.package_line(index, entry, bytes, "panic", None, None)?;
                return Ok(0);
            }
        };
        self.package_line(index, entry, bytes, "ok", None, Some(package.exports.len()))?;
        if self.args.export.is_none() {
            self.header(index, package, source)?;
        }
        self.exports(index, package, source)?;
        Ok(package.exports.len())
    }

    fn header(&mut self, index: usize, package: &Package, source: &[u8]) -> io::Result<()> {
        // `decode_memo` is private to the parser and never changes a result; a new public field
        // must be added here by hand because `..` is unavoidable for it.
        let Package {
            summary,
            names,
            soft_object_paths,
            imports,
            exports,
            ..
        } = package;
        let metadata = guarded(format_args!("package {index} metadata"), || {
            package.read_metadata(source)
        });
        let dependencies = guarded(format_args!("package {index} dependencies"), || {
            package.asset_registry_dependencies(source, &summary.package_name)
        });
        let gatherable = guarded(format_args!("package {index} gatherable text"), || {
            read_gatherable_text(source, summary)
        });
        let sections = [
            ("summary", Outcome::ok(summary)),
            ("names", Outcome::ok(names)),
            ("soft_object_paths", Outcome::ok(soft_object_paths)),
            ("imports", Outcome::ok(imports)),
            ("exports", Outcome::ok(exports)),
            ("metadata", Outcome::package_result(&metadata)),
            ("dependencies", Outcome::package_result(&dependencies)),
            ("gatherable_text", Outcome::package_result(&gatherable)),
        ];
        for (section, outcome) in &sections {
            self.record(&[&"header", &index, section], outcome)?;
        }
        Ok(())
    }

    fn exports(&mut self, index: usize, package: &Package, source: &[u8]) -> io::Result<()> {
        let filter: Option<&dyn PropertyDecodeFilter> = if self.args.text_filter {
            Some(&TextDecodeFilter)
        } else {
            None
        };
        let context = AssetDecodeContext {
            source,
            package,
            schemas: embedded_source_model(),
            property_filter: filter,
        };
        // A panic can leave a session half updated, so the exports after one get a new session.
        let mut session = None;
        for (position, export) in package.exports.iter().enumerate() {
            // Earlier exports are still decoded: they fill the session this one may reuse.
            if self.args.export.is_some_and(|wanted| position > wanted) {
                break;
            }
            let decoded = guarded(format_args!("package {index} export {position}"), || {
                session
                    .get_or_insert_with(|| AssetDecodeSession::new(&context))
                    .decode(export)
            });
            if decoded.is_none() {
                session = None;
            }
            if self.args.export.is_some_and(|wanted| position != wanted) {
                continue;
            }
            let asset: DecodedAsset;
            let error;
            let outcome = match decoded {
                Some(Ok(Some(value))) => {
                    asset = value;
                    Outcome {
                        result: "decoded",
                        ..Outcome::ok(&asset)
                    }
                }
                Some(Ok(None)) => Outcome {
                    result: "skipped",
                    ..Outcome::panic()
                },
                Some(Err(value)) => {
                    error = value;
                    Outcome::error(error.kind().name(), &error)
                }
                None => Outcome::panic(),
            };
            self.record(
                &[&"export", &index, &position, &export.class_path],
                &outcome,
            )?;
        }
        Ok(())
    }
}

/// Reads packages, keeping the last file's bytes because a mutation list repeats its base.
#[derive(Default)]
struct Files {
    path: String,
    base: Option<Vec<u8>>,
    mutated: Vec<u8>,
}

impl Files {
    fn read(&mut self, path: &str, mutation: Option<Mutation>) -> Option<&[u8]> {
        if self.path != path {
            self.base = fs::read(path)
                .map_err(|error| eprintln!("{path}: {error}"))
                .ok();
            path.clone_into(&mut self.path);
        }
        let base = self.base.as_ref()?;
        let Some(mutation) = mutation else {
            return Some(base);
        };
        self.mutated.clone_from(base);
        mutation.apply(&mut self.mutated);
        Some(&self.mutated)
    }
}

fn run() -> Fallible<()> {
    let args = Args::parse(std::env::args().skip(1))?;
    let entries = list::read(&fs::read_to_string(&args.list)?)?;
    let selected = args.selection(entries.len())?;
    quiet_panics();
    let mut dump = Dump {
        args: &args,
        out: BufWriter::new(io::stdout().lock()),
        coverage: args
            .coverage
            .is_some()
            .then(|| Coverage::new(model::FAMILIES)),
    };
    let filter = if args.text_filter { "text" } else { "all" };
    dump.line(&[&"dump", &FORMAT_VERSION, &filter])?;
    // A driver tells a crash in the first package from a process that never started by this line.
    dump.out.flush()?;
    let mut files = Files::default();
    for (index, entry) in selected.clone().zip(&entries[selected]) {
        dump.package(index, entry, files.read(&entry.path, entry.mutation))?;
    }
    if let (Some(path), Some(coverage)) = (&args.coverage, &dump.coverage) {
        let mut file = BufWriter::new(File::create(path)?);
        coverage.write(&mut file)?;
        file.flush()?;
    }
    Ok(())
}

fn main() -> Fallible<()> {
    std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(run)?
        .join()
        .map_err(|_| {
            let message = PANIC.lock().map(|message| message.clone());
            format!("canonical-dump failed: {}", message.unwrap_or_default())
        })?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection(options: &str, lines: usize) -> Option<Range<usize>> {
        let arguments = format!("--list l {options}");
        Args::parse(arguments.split_whitespace().map(str::to_owned))
            .and_then(|args| args.selection(lines))
            .ok()
    }

    #[test]
    fn selections_are_exclusive_ranges_inside_the_list() {
        assert_eq!(selection("", 5), Some(0..5));
        assert_eq!(selection("--start 2", 5), Some(2..5));
        assert_eq!(selection("--start 2 --end 4", 5), Some(2..4));
        assert_eq!(selection("--end 1", 5), Some(0..1));
        assert_eq!(selection("--package 4 --export 0", 5), Some(4..5));
    }

    #[test]
    fn empty_and_contradictory_selections_are_rejected() {
        for options in [
            "--start 5",
            "--start 3 --end 3",
            "--end 6",
            "--package 5",
            "--export 0",
            "--package 1 --start 0",
            "--package 1 --end 2",
            "--mode",
            "--mode both",
        ] {
            assert_eq!(selection(options, 5), None, "{options}");
        }
        assert_eq!(selection("", 0), None);
    }
}
