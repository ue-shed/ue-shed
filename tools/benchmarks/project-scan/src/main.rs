//! `scan <folder> <out>`: reads the header of every package below a folder and writes what a project
//! index keeps of each, or with `-` only makes it. `blood/scan` is the same program in Blood and
//! writes the same bytes.

use std::fs::{self, File};
use std::io;
use std::os::windows::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use uasset_parser::package::{PackageError, PackageErrorKind};
use uasset_parser::{HeaderIndex, PackageSummary};

#[global_allocator]
static HEAP: mimalloc::MiMalloc = mimalloc::MiMalloc;

const PROBE: usize = 16 * 1024;
const MIN_SKIP: usize = 16 * 1024;
const MAX_SUMMARY: usize = 1024 * 1024;
const MAX_HEADER: usize = 256 * 1024 * 1024;
const CLAIM: usize = 16;

/// Package files below `root` in byte order, relative to it with forward slashes.
fn find(root: &Path) -> io::Result<Vec<String>> {
    let mut files = Vec::new();
    let mut level = vec![String::new()];
    while !level.is_empty() {
        let found = level
            .par_iter()
            .map(|folder| {
                let mut folders = Vec::new();
                let mut files = Vec::new();
                for entry in fs::read_dir(root.join(folder))? {
                    let entry = entry?;
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    let path = if folder.is_empty() {
                        name.into_owned()
                    } else {
                        format!("{folder}/{name}")
                    };
                    if entry.file_type()?.is_dir() {
                        folders.push(path);
                    } else if stem(&path).is_some() {
                        files.push(path);
                    }
                }
                Ok((folders, files))
            })
            .collect::<io::Result<Vec<_>>>()?;
        level.clear();
        for (folders, found) in found {
            level.extend(folders);
            files.extend(found);
        }
    }
    files.sort_unstable();
    Ok(files)
}

fn stem(path: &str) -> Option<&str> {
    path.strip_suffix(".uasset")
        .or_else(|| path.strip_suffix(".umap"))
}

fn kind_code(error: &PackageError) -> u32 {
    match error.kind() {
        PackageErrorKind::MalformedData => 1,
        PackageErrorKind::ResourceLimit => 2,
        PackageErrorKind::UnsupportedFormat => 3,
        PackageErrorKind::UnsupportedVersion => 4,
        PackageErrorKind::UnsupportedCapability => 5,
    }
}

const UNREADABLE: u32 = 6;

#[derive(Default)]
struct Worker {
    input: Vec<u8>,
    out: Vec<u8>,
    /// The file, and where its record starts in `out`.
    rows: Vec<(usize, usize)>,
    bytes_read: u64,
    /// Where the thread's time went: opening, reading and closing files, and the rest.
    files: Duration,
    parse: Duration,
}

impl Worker {
    fn load(&mut self, file: &File, from: usize, to: usize) -> Result<(), u32> {
        if self.input.len() < to {
            self.input.resize(to, 0);
        }
        let started = Instant::now();
        let mut at = from;
        let mut failed = false;
        while at < to && !failed {
            match file.seek_read(&mut self.input[at..to], at as u64) {
                Ok(0) | Err(_) => failed = true,
                Ok(read) => at += read,
            }
        }
        self.files += started.elapsed();
        if failed {
            return Err(UNREADABLE);
        }
        self.bytes_read += (to - from) as u64;
        Ok(())
    }

    fn package(&mut self, path: &Path, mounted: &str) -> Result<(), u32> {
        let started = Instant::now();
        let file = File::open(path).map_err(|_| UNREADABLE)?;
        let file_len = file.metadata().map_err(|_| UNREADABLE)?.len() as usize;
        self.files += started.elapsed();
        let made = self.package_open(&file, file_len, mounted);
        let ending = Instant::now();
        drop(file);
        self.files += ending.elapsed();
        made
    }

    fn package_open(&mut self, file: &File, file_len: usize, mounted: &str) -> Result<(), u32> {
        let mut loaded = PROBE.min(file_len);
        self.load(file, 0, loaded)?;
        let summary = loop {
            match PackageSummary::parse_with_file_len(&self.input[..loaded], file_len) {
                Ok(summary) => break summary,
                Err(error)
                    if error.kind() == PackageErrorKind::MalformedData
                        && loaded < MAX_SUMMARY.min(file_len) =>
                {
                    let next = (loaded * 2).min(MAX_SUMMARY).min(file_len);
                    self.load(file, loaded, next)?;
                    loaded = next;
                }
                Err(error) => return Err(kind_code(&error)),
            }
        };
        let header = summary.total_header_size as usize;
        if header > MAX_HEADER {
            return Err(2);
        }
        let unread = summary
            .unindexed_span()
            .map(|span| span.start.max(loaded)..span.end)
            .filter(|span| span.len() >= MIN_SKIP);
        if let Some(unread) = unread {
            self.load(file, loaded, unread.start)?;
            self.load(file, unread.end, header)?;
            if let Ok((index, dependencies)) = HeaderIndex::parse_around(
                &self.input[..header],
                unread.clone(),
                file_len,
                summary.clone(),
                |_| mounted.to_owned(),
            ) {
                return write_record(&mut self.out, &index, &dependencies);
            }
            self.load(file, unread.start, unread.end)?;
        } else if header > loaded {
            self.load(file, loaded, header)?;
        }
        let input = &self.input[..header];
        let index = HeaderIndex::parse_with_summary(input, file_len, summary)
            .map_err(|error| kind_code(&error))?;
        let dependencies = index
            .asset_registry_dependencies(input, mounted)
            .map_err(|error| kind_code(&error))?;
        write_record(&mut self.out, &index, &dependencies)
    }
}

fn write_record(
    out: &mut Vec<u8>,
    index: &HeaderIndex<'_>,
    dependencies: &[uasset_parser::dependencies::PackageDependency],
) -> Result<(), u32> {
    let mut classes = index
        .export_class_paths()
        .map_err(|error| kind_code(&error))?;
    classes.sort_unstable();
    classes.dedup();
    let mut names: Vec<&str> = index.names().iter().map(AsRef::as_ref).collect();
    let has_text = names.contains(&"TextProperty");
    names.sort_unstable();
    names.dedup();
    let summary = &index.summary;
    let gathered = summary.gatherable_text_data;
    push_number(out, 0);
    push_number(out, summary.versions.package_flags.bits());
    push_number(out, gathered.map_or(0, |table| table.count));
    push_number(out, gathered.map_or(0, |table| table.offset.get() as u32));
    push_number(out, has_text.into());
    push_text(out, &summary.package_name);
    push_number(out, classes.len() as u32);
    for class in &classes {
        push_text(out, class);
    }
    push_number(out, names.len() as u32);
    for name in names {
        push_text(out, name);
    }
    push_number(out, dependencies.len() as u32);
    for dependency in dependencies {
        push_number(out, dependency.properties().into());
        push_text(out, &dependency.package);
    }
    Ok(())
}

fn push_number(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_text(out: &mut Vec<u8>, text: &str) {
    push_number(out, text.len() as u32);
    out.extend_from_slice(text.as_bytes());
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [root, target] = args.as_slice() else {
        return Err(io::Error::other("scan <folder> <out>"));
    };
    let started = Instant::now();
    let root = Path::new(root);
    let files = find(root)?;
    let found = started.elapsed();
    let next = AtomicUsize::new(0);
    let width = match std::env::var("SCAN_THREADS") {
        Ok(count) => count.parse().map_err(io::Error::other)?,
        Err(_) => std::thread::available_parallelism()?.get(),
    };
    let parts: Vec<Worker> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..width)
            .map(|_| {
                scope.spawn(|| {
                    let mut worker = Worker::default();
                    loop {
                        let from = next.fetch_add(CLAIM, Ordering::Relaxed);
                        if from >= files.len() {
                            return worker;
                        }
                        for at in from..(from + CLAIM).min(files.len()) {
                            let path = &files[at];
                            let start = worker.out.len();
                            worker.rows.push((at, start));
                            push_text(&mut worker.out, path);
                            let recorded = worker.out.len();
                            let mounted = format!("/Game/{}", stem(path).unwrap_or(path));
                            let started = Instant::now();
                            let files_before = worker.files;
                            if let Err(code) = worker.package(&root.join(path), &mounted) {
                                worker.out.truncate(recorded);
                                push_number(&mut worker.out, code);
                            }
                            worker.parse += started.elapsed() - (worker.files - files_before);
                        }
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect()
    });
    let read = started.elapsed();
    let mut places = vec![(0, 0, 0); files.len()];
    for (part, worker) in parts.iter().enumerate() {
        for (row, &(file, from)) in worker.rows.iter().enumerate() {
            let to = worker
                .rows
                .get(row + 1)
                .map_or(worker.out.len(), |next| next.1);
            places[file] = (part, from, to);
        }
    }
    let mut out = Vec::with_capacity(parts.iter().map(|part| part.out.len()).sum());
    for (part, from, to) in places {
        out.extend_from_slice(&parts[part].out[from..to]);
    }
    let done = started.elapsed();
    if target != "-" {
        fs::write(target, &out)?;
    }
    let bytes: u64 = parts.iter().map(|part| part.bytes_read).sum();
    println!(
        "{{\"packages\":{},\"bytesRead\":{bytes},\"indexBytes\":{},\"findMs\":{:.1},\"readMs\":{:.1},\"totalMs\":{:.1},\"threadFilesMs\":{:.1},\"threadParseMs\":{:.1}}}",
        files.len(),
        out.len(),
        found.as_secs_f64() * 1e3,
        (read - found).as_secs_f64() * 1e3,
        done.as_secs_f64() * 1e3,
        parts
            .iter()
            .map(|part| part.files)
            .sum::<Duration>()
            .as_secs_f64()
            * 1e3,
        parts
            .iter()
            .map(|part| part.parse)
            .sum::<Duration>()
            .as_secs_f64()
            * 1e3
    );
    Ok(())
}
