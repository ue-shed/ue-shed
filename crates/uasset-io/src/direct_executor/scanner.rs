//! Filesystem-backed package discovery and Project Index scanning.

mod discovery;
mod open_ahead;
mod plugins;

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use rayon::prelude::*;
use uasset_inspection::package_header::{
    LeadingHeader, MAX_HEADER_BYTES, MAX_SUMMARY_BYTES, PackageHeaderData, parse_leading_header,
};
use uasset_parser::dependencies::PackageDependency;
use uasset_parser::package::{Package, PackageError, PackageErrorKind};
use uasset_parser::{HeaderIndex, PackageSummary};

use super::catalog::{
    EntryKind, EvidencePreparer, HeaderEvidence, INDEX_PROFILE_VERSION, IndexScope, MountPoint,
    PROJECT_INDEX_MAX_CLASSES, PROJECT_INDEX_MAX_DEPENDENCIES, PROJECT_INDEX_MAX_NAMES,
    PackageSignature, project_relative_path,
};
use super::catalog_dependencies::package_name_for_path;
use super::project_index::{
    BundleListing, CoordinatorError, HeaderEvidenceSink, HeaderObservation, ProjectScanner,
    SignatureCheck,
};
pub(crate) use super::signature_arena::SignatureArena;
use super::{Failure, checkpoint};
use crate::cancellation::CancellationToken;

pub(crate) const PACKAGE_EXTENSIONS: &[&str] = &["uasset", "umap"];
pub(crate) const SIDECAR_EXTENSIONS: &[&str] = &["uexp", "ubulk", "uptnl"];

/// The first read of a package: most saved headers end within it, so one read holds the whole
/// header. Larger headers read the rest once the summary gives their size.
const HEADER_PROBE_BYTES: usize = 16 * 1024;
/// An index read leaves out unused header bytes, nearly all thumbnail images, when there are at
/// least this many; fewer are not worth a second read.
const HEADER_SKIP_MIN_BYTES: usize = 16 * 1024;
/// A header worker keeps a read buffer this large between packages; one that grew past it for a
/// very large header gives the memory back.
const HEADER_SCRATCH_RETAIN_BYTES: usize = 4 * 1024 * 1024;
// Header parsing and post-read signature checks share these workers. Keep the same global
// read-ahead bound when scaling up, and respect smaller hosts' available parallelism.
const MAX_HEADER_WORKERS: usize = 32;
/// Keep read-ahead bounded while preventing head-of-line stalls when one worker hits a large map
/// or cold NTFS sector while the remaining workers are ready to claim more chunks.
const HEADER_RESULT_BUFFER: usize = 4_096;
/// Packages a worker claims at once. Small enough that one slow package (a very large map)
/// holds back only its own chunk while the other workers keep claiming.
const HEADER_CHUNK: usize = 16;

thread_local! {
    /// Each header worker's read buffer, reused across the packages it reads. Its length is the
    /// part already initialized, so reuse never zero-fills again.
    static HEADER_SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone)]
pub(crate) struct FileSignature {
    pub(crate) modified_nanos: u64,
    pub(crate) path: PathBuf,
    pub(crate) size: u64,
}

struct OpenPackage {
    path: PathBuf,
    file: File,
    file_len: usize,
}

/// Filesystem adapter for the storage-neutral Project Index coordinator.
#[derive(Debug)]
pub(crate) struct FilesystemProjectScanner {
    scope: IndexScope,
    /// `/Game/` first, then plugin content mount points for a plugin-inclusive scope.
    mounts: Vec<MountPoint>,
}

impl FilesystemProjectScanner {
    /// A scanner for one index scope of a project, with the mount points Unreal would give it.
    pub(crate) fn new(
        project_root: &str,
        scope: IndexScope,
        cancellation: &CancellationToken,
    ) -> Result<Self, Failure> {
        let mut mounts = vec![MountPoint::game()];
        if scope == IndexScope::ContentAndPlugins {
            mounts.extend(plugins::content_mount_points(
                Path::new(project_root),
                cancellation,
            )?);
        }
        Ok(Self { scope, mounts })
    }

    /// A scanner for the project's `Content` alone.
    #[cfg(test)]
    pub(crate) fn content() -> Self {
        Self {
            scope: IndexScope::Content,
            mounts: vec![MountPoint::game()],
        }
    }
}

impl ProjectScanner for FilesystemProjectScanner {
    fn scope(&self) -> IndexScope {
        self.scope
    }

    fn mount_points(&self) -> Vec<MountPoint> {
        self.mounts.clone()
    }

    fn enumerate(
        &self,
        project_root: &str,
        cancellation: &CancellationToken,
    ) -> Result<SignatureArena, CoordinatorError> {
        let further_roots = self.mounts[1..]
            .iter()
            .map(|mount| Path::new(project_root).join(&mount.path))
            .collect::<Vec<_>>();
        discovery::enumerate(project_root, &further_roots, cancellation).map_err(Into::into)
    }

    /// Reads the evidence and then the signature from the same open file, so a package costs one
    /// open: the signature is the file's metadata after its header was read.
    fn read_header_observation(
        &self,
        project_root: &str,
        signature: &PackageSignature,
        cancellation: &CancellationToken,
    ) -> Result<HeaderObservation, CoordinatorError> {
        let opened = self.open_package(project_root, signature, cancellation)?;
        self.observe_open_package(project_root, signature, opened, cancellation)
    }

    fn stream_header_evidence<P: EvidencePreparer>(
        &self,
        project_root: &str,
        signatures: &SignatureArena,
        entries: &[u32],
        cancellation: &CancellationToken,
        preparer: &P,
        on_header: &mut HeaderEvidenceSink<'_, P::Prepared>,
    ) -> Result<(), CoordinatorError> {
        if entries.is_empty() {
            return Ok(());
        }
        let worker_count = std::thread::available_parallelism()
            .map_or(4, std::num::NonZeroUsize::get)
            .min(MAX_HEADER_WORKERS)
            .min(entries.len().div_ceil(HEADER_CHUNK));
        // Workers claim chunks in order from a shared cursor, never more than the read-ahead
        // window past the first package not yet delivered, so a chunk held up by one slow
        // package stalls neither the others nor memory. Results are delivered in order.
        let claims = Mutex::new(HeaderClaims {
            next: 0,
            delivered: 0,
            stopped: false,
        });
        let stop = AtomicBool::new(false);
        let claimed = Condvar::new();
        let window_chunks = HEADER_RESULT_BUFFER.div_ceil(HEADER_CHUNK);
        // One slot per chunk the window allows, so a send never waits for the consumer.
        let (sender, receiver) = sync_channel(window_chunks + worker_count);
        let openers = open_ahead::Openers::new(worker_count, entries.len());
        let open = |entry: u32| {
            let signature = signatures.signature(entry as usize);
            let opened = self.open_package(project_root, &signature, cancellation);
            (signature, opened)
        };
        let observe = |signature: &PackageSignature, package| {
            self.observe_open_package(project_root, signature, package, cancellation)
        };
        let mut callback_error = None;
        std::thread::scope(|scope| {
            for index in 0..worker_count {
                let mut opens = openers.worker(index);
                let sender = sender.clone();
                let (claims, claimed, stop) = (&claims, &claimed, &stop);
                scope.spawn(move || {
                    // A worker that unwinds stops the others, so none waits on a window that
                    // will never move.
                    let _stop_on_unwind = StopOnDrop {
                        claims,
                        claimed,
                        stop,
                    };
                    // Chunks are claimed in order and delivered in order, so this worker's
                    // prepared values reach the sink in the order it prepares them.
                    let mut worker = preparer.worker();
                    while let Some(start) = claim_chunk(claims, claimed, entries.len()) {
                        let end = (start + HEADER_CHUNK).min(entries.len());
                        let mut results = Vec::with_capacity(end - start);
                        opens.for_each(&entries[start..end], stop, open, |(signature, opened)| {
                            let observed = opened
                                .and_then(|package| observe(&signature, package))
                                .map(|observation| observation.prepare(preparer, &mut worker));
                            results.push((signature, observed));
                        });
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        if sender.send((start, results)).is_err() {
                            return;
                        }
                    }
                });
            }
            drop(sender);
            let mut ready = HashMap::new();
            let mut next = 0;
            'deliver: while next < entries.len() {
                let results = match ready.remove(&next) {
                    Some(results) => results,
                    None => match receiver.recv() {
                        Ok((start, results)) => {
                            ready.insert(start, results);
                            continue;
                        }
                        Err(_) => {
                            callback_error = Some(CoordinatorError::Unavailable {
                                message: "a Project Index header worker stopped unexpectedly"
                                    .to_owned(),
                            });
                            break;
                        }
                    },
                };
                for (signature, result) in results {
                    if let Err(error) = on_header(&signature, result) {
                        callback_error = Some(error);
                        break 'deliver;
                    }
                    next += 1;
                }
                claims
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .delivered = next;
                claimed.notify_all();
            }
            // Stop and release every worker before joining: one may wait on the window and
            // another in a send.
            stop_claims(&claims, &claimed, &stop);
            drop(receiver);
        });
        match callback_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Lists each hinted bundle's directory once, as the walk lists it, after checking every
    /// directory on the way down exists with exactly the hinted spelling.
    fn list_bundles(
        &self,
        project_root: &str,
        stems: &[String],
        cancellation: &CancellationToken,
    ) -> Result<BundleListing, CoordinatorError> {
        let mut directories: std::collections::BTreeMap<&str, Vec<&str>> =
            std::collections::BTreeMap::new();
        for stem in stems {
            let Some((directory, name)) = stem.rsplit_once('/') else {
                return Ok(BundleListing::Walk("changed_path_outside_content"));
            };
            directories.entry(directory).or_default().push(name);
        }
        let mut verified = BTreeSet::new();
        let mut entries = Vec::new();
        for (directory, mut names) in directories {
            checkpoint(cancellation, "discovery")?;
            if let Some(reason) = verify_directory(project_root, directory, &mut verified) {
                return Ok(BundleListing::Walk(reason));
            }
            names.sort_unstable();
            let Ok(listing) = fs::read_dir(Path::new(project_root).join(directory)) else {
                return Ok(BundleListing::Walk("changed_directory_unreadable"));
            };
            for entry in listing {
                let Ok(entry) = entry else {
                    return Ok(BundleListing::Walk("changed_directory_unreadable"));
                };
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let Some((stem, _)) = name.rsplit_once('.') else {
                    continue;
                };
                let kind = if is_package_path(Path::new(name.as_ref())) {
                    EntryKind::Package
                } else if is_sidecar_path(Path::new(name.as_ref())) {
                    EntryKind::Sidecar
                } else {
                    continue;
                };
                if names.binary_search(&stem).is_err() {
                    if names.iter().any(|hinted| hinted.eq_ignore_ascii_case(stem)) {
                        return Ok(BundleListing::Walk("changed_path_case_differs"));
                    }
                    continue;
                }
                let Ok(file_type) = entry.file_type() else {
                    return Ok(BundleListing::Walk("changed_directory_unreadable"));
                };
                if file_type.is_dir() {
                    return Ok(BundleListing::Walk("changed_path_is_a_directory"));
                }
                if !file_type.is_file() {
                    continue;
                }
                let Ok(metadata) = entry.metadata() else {
                    return Ok(BundleListing::Walk("changed_directory_unreadable"));
                };
                entries.push(PackageSignature {
                    relative_path: format!("{directory}/{}", name.replace('\\', "/")),
                    kind,
                    size: metadata.len(),
                    modified_nanos: metadata_modified_nanos(&metadata),
                });
            }
        }
        checkpoint(cancellation, "discovery")?;
        entries.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        Ok(BundleListing::Entries(entries))
    }

    /// Lists each directory as the walk lists it: files only (directories are listed on their
    /// own; symbolic links and junctions are not followed), packages and sidecars by name, with
    /// the listing's metadata.
    fn list_directories(
        &self,
        project_root: &str,
        directories: &[String],
        cancellation: &CancellationToken,
    ) -> Result<BundleListing, CoordinatorError> {
        let mut entries = Vec::new();
        for directory in directories {
            checkpoint(cancellation, "discovery")?;
            let Ok(listing) = fs::read_dir(Path::new(project_root).join(directory)) else {
                return Ok(BundleListing::Walk("changed_directory_unreadable"));
            };
            for entry in listing {
                let Ok(entry) = entry else {
                    return Ok(BundleListing::Walk("changed_directory_unreadable"));
                };
                let Ok(file_type) = entry.file_type() else {
                    return Ok(BundleListing::Walk("changed_directory_unreadable"));
                };
                if !file_type.is_file() {
                    continue;
                }
                let name = entry.file_name();
                let kind = if is_package_path(Path::new(&name)) {
                    EntryKind::Package
                } else if is_sidecar_path(Path::new(&name)) {
                    EntryKind::Sidecar
                } else {
                    continue;
                };
                let Ok(metadata) = entry.metadata() else {
                    return Ok(BundleListing::Walk("changed_directory_unreadable"));
                };
                entries.push(PackageSignature {
                    relative_path: format!(
                        "{directory}/{}",
                        name.to_string_lossy().replace('\\', "/")
                    ),
                    kind,
                    size: metadata.len(),
                    modified_nanos: metadata_modified_nanos(&metadata),
                });
            }
        }
        checkpoint(cancellation, "discovery")?;
        entries.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        entries.dedup_by(|a, b| a.relative_path == b.relative_path);
        Ok(BundleListing::Entries(entries))
    }

    fn is_ignored_file(&self, project_root: &str, relative_path: &str) -> bool {
        fs::symlink_metadata(Path::new(project_root).join(relative_path))
            .is_ok_and(|metadata| metadata.is_file())
    }
}

/// Why a hinted directory cannot be listed alone, or `None` when every directory from the project
/// root down to it exists with exactly this spelling and the walk would enter it (a real
/// directory, not a link). `verified` holds the directories already checked.
fn verify_directory(
    project_root: &str,
    directory: &str,
    verified: &mut BTreeSet<String>,
) -> Option<&'static str> {
    let mut parent = String::new();
    for part in directory.split('/') {
        let path = if parent.is_empty() {
            part.to_owned()
        } else {
            format!("{parent}/{part}")
        };
        if !verified.contains(&path) {
            let Ok(listing) = fs::read_dir(Path::new(project_root).join(&parent)) else {
                return Some("changed_directory_missing");
            };
            let mut found = None;
            for entry in listing.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name == part {
                    found = Some(entry.file_type().is_ok_and(|kind| kind.is_dir()));
                    break;
                }
                if name.eq_ignore_ascii_case(part) {
                    found = Some(false);
                }
            }
            match found {
                Some(true) => {
                    verified.insert(path.clone());
                }
                Some(false) => return Some("changed_path_case_differs"),
                None => return Some("changed_directory_missing"),
            }
        }
        parent = path;
    }
    None
}

impl FilesystemProjectScanner {
    fn open_package(
        &self,
        project_root: &str,
        signature: &PackageSignature,
        cancellation: &CancellationToken,
    ) -> Result<OpenPackage, CoordinatorError> {
        let path = self.package_path(project_root, signature)?;
        checkpoint(cancellation, "read")?;
        let file_len = header_file_len(signature.size)?;
        let file = fast_fs::open_parts_no_atime(&path).map_err(|_| header_failure("asset_io"))?;
        Ok(OpenPackage {
            path,
            file_len,
            file,
        })
    }

    fn observe_open_package(
        &self,
        project_root: &str,
        signature: &PackageSignature,
        opened: OpenPackage,
        cancellation: &CancellationToken,
    ) -> Result<HeaderObservation, CoordinatorError> {
        let OpenPackage {
            path,
            mut file,
            file_len,
        } = opened;
        let evidence = HEADER_SCRATCH.with_borrow_mut(|scratch| {
            let evidence =
                self.header_evidence(&mut file, file_len, signature, scratch, cancellation);
            release_large_scratch(scratch);
            evidence
        })?;
        checkpoint(cancellation, "read")?;
        let check = match fast_fs::file_signature(&file) {
            Ok(Some((size, modified_nanos))) => {
                let relative = observed_relative_path(project_root, signature, &path);
                Ok(check_signature(signature, relative, size, modified_nanos))
            }
            Ok(None) => Ok(SignatureCheck::Missing),
            Err(error) => Err(CoordinatorError::Unavailable {
                message: format!(
                    "could not verify package after header read: {} ({error})",
                    signature.relative_path
                ),
            }),
        };
        drop(file);
        checkpoint(cancellation, "read")?;
        Ok(HeaderObservation {
            evidence,
            signature: check,
        })
    }

    fn package_path(
        &self,
        project_root: &str,
        signature: &PackageSignature,
    ) -> Result<PathBuf, CoordinatorError> {
        if signature.kind == EntryKind::Sidecar {
            return Err(CoordinatorError::InvalidRequest {
                message: format!(
                    "sidecar entries do not have package header evidence: {}",
                    signature.relative_path
                ),
            });
        }
        Ok(Path::new(project_root).join(&signature.relative_path))
    }

    /// A package's index evidence from its open file, read into `scratch`.
    fn header_evidence(
        &self,
        file: &mut File,
        file_len: usize,
        signature: &PackageSignature,
        scratch: &mut Vec<u8>,
        cancellation: &CancellationToken,
    ) -> Result<HeaderEvidence, Failure> {
        // Unreal names a package from its file location; the saved name can be stale.
        let mounted_name = package_name_for_path(&self.mounts, &signature.relative_path);
        let package_name = |summary: &PackageSummary| {
            mounted_name
                .clone()
                .unwrap_or_else(|| summary.package_name.clone())
        };
        let (summary, prefix_len) = read_summary_into(file, file_len, scratch, cancellation)?;
        let header_len = header_length(&summary)?;
        let unread = summary
            .unindexed_span()
            .map(|span| span.start.max(prefix_len)..span.end)
            .filter(|span| span.len() >= HEADER_SKIP_MIN_BYTES);
        if let Some(unread) = unread {
            read_span(file, scratch, prefix_len, unread.start)?;
            seek_to(file, unread.end)?;
            read_span(file, scratch, unread.end, header_len)?;
            checkpoint(cancellation, "inspection")?;
            if let Ok((index, dependencies)) = HeaderIndex::parse_around(
                &scratch[..header_len],
                unread.clone(),
                file_len,
                summary.clone(),
                package_name,
            ) {
                return index_evidence(index, dependencies);
            }
            // The whole header decides what the package holds, or how it is malformed.
            seek_to(file, unread.start)?;
            read_span(file, scratch, unread.start, unread.end)?;
        } else if header_len > prefix_len {
            read_span(file, scratch, prefix_len, header_len)?;
        }
        checkpoint(cancellation, "inspection")?;
        let header = &scratch[..header_len];
        let index = HeaderIndex::parse_with_summary(header, file_len, summary)
            .map_err(|error| header_failure(package_error_code(&error)))?;
        let dependencies = index
            .asset_registry_dependencies(header, &package_name(&index.summary))
            .map_err(|error| header_failure(package_error_code(&error)))?;
        index_evidence(index, dependencies)
    }
}

/// What the Project Index keeps of a header.
fn index_evidence(
    index: HeaderIndex<'_>,
    dependencies: Vec<PackageDependency>,
) -> Result<HeaderEvidence, Failure> {
    let dependencies = within_dependency_limit(dependencies)?;
    let classes = index
        .export_class_paths()
        .map_err(|error| header_failure(package_error_code(&error)))?;
    let classes = bounded_header_values(classes, PROJECT_INDEX_MAX_CLASSES);
    // Sort borrowed names so discarded duplicates never need owned strings.
    let names = index
        .names()
        .iter()
        .map(AsRef::as_ref)
        .collect::<Vec<&str>>();
    let serialized_names = bounded_header_values(names, PROJECT_INDEX_MAX_NAMES)
        .into_iter()
        .map(str::to_owned)
        .collect();
    Ok(HeaderEvidence {
        header_data: Some(PackageHeaderData::from_header_index(&index)),
        profile_version: INDEX_PROFILE_VERSION,
        package_name: index.summary.package_name,
        classes,
        serialized_names,
        dependencies,
        failure_code: None,
    })
}

/// Claims of a parallel header stream: the next chunk to claim, the packages delivered so far,
/// and whether the stream stopped.
struct HeaderClaims {
    next: usize,
    delivered: usize,
    stopped: bool,
}

/// The next chunk's first package, once it is inside the read-ahead window; `None` when the
/// stream is done or stopped.
fn claim_chunk(claims: &Mutex<HeaderClaims>, claimed: &Condvar, len: usize) -> Option<usize> {
    let mut state = claims.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if state.stopped || state.next >= len {
            return None;
        }
        if state.next < state.delivered + HEADER_RESULT_BUFFER {
            let start = state.next;
            state.next += HEADER_CHUNK;
            return Some(start);
        }
        state = claimed.wait(state).unwrap_or_else(PoisonError::into_inner);
    }
}

fn stop_claims(claims: &Mutex<HeaderClaims>, claimed: &Condvar, stop: &AtomicBool) {
    stop.store(true, Ordering::Relaxed);
    claims
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .stopped = true;
    claimed.notify_all();
}

/// Stops a header stream when a worker unwinds, so no other worker waits on a window that
/// will never move.
struct StopOnDrop<'a> {
    claims: &'a Mutex<HeaderClaims>,
    claimed: &'a Condvar,
    stop: &'a AtomicBool,
}

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            stop_claims(self.claims, self.claimed, self.stop);
        }
    }
}

fn header_file_len(size: u64) -> Result<usize, Failure> {
    let file_len = usize::try_from(size).map_err(|_| header_failure("asset_resource_limit"))?;
    if file_len == 0 {
        return Err(header_failure("asset_malformed_data"));
    }
    Ok(file_len)
}

/// Gives back a header buffer that grew for an unusually large header.
fn release_large_scratch(scratch: &mut Vec<u8>) {
    if scratch.len() > HEADER_SCRATCH_RETAIN_BYTES {
        scratch.truncate(HEADER_PROBE_BYTES);
        scratch.shrink_to(HEADER_PROBE_BYTES);
    }
}

/// Fills `scratch[from..to]` from the file, growing (and zero-filling) the buffer only past
/// what earlier reads already initialized.
fn read_span(
    file: &mut File,
    scratch: &mut Vec<u8>,
    from: usize,
    to: usize,
) -> Result<(), Failure> {
    if scratch.len() < to {
        scratch.resize(to, 0);
    }
    file.read_exact(&mut scratch[from..to])
        .map_err(|_| header_failure("asset_io"))
}

fn seek_to(file: &mut File, offset: usize) -> Result<(), Failure> {
    file.seek(SeekFrom::Start(offset as u64))
        .map(|_| ())
        .map_err(|_| header_failure("asset_io"))
}

/// Reads a package's summary into `scratch`, and returns it with how many leading bytes were
/// read: the probe window, or a doubling window while the summary does not yet parse (up to
/// [`MAX_SUMMARY_BYTES`]).
fn read_summary_into(
    file: &mut File,
    file_len: usize,
    scratch: &mut Vec<u8>,
    cancellation: &CancellationToken,
) -> Result<(PackageSummary, usize), Failure> {
    checkpoint(cancellation, "read")?;
    let mut prefix_len = HEADER_PROBE_BYTES.min(file_len);
    read_span(file, scratch, 0, prefix_len)?;
    checkpoint(cancellation, "read")?;
    let summary = loop {
        checkpoint(cancellation, "parsing")?;
        match PackageSummary::parse_with_file_len(&scratch[..prefix_len], file_len) {
            Ok(summary) => break summary,
            Err(error)
                if error.kind() == PackageErrorKind::MalformedData
                    && prefix_len < MAX_SUMMARY_BYTES.min(file_len) =>
            {
                let next_len = (prefix_len * 2).min(MAX_SUMMARY_BYTES).min(file_len);
                read_span(file, scratch, prefix_len, next_len)?;
                checkpoint(cancellation, "read")?;
                prefix_len = next_len;
            }
            Err(error) => return Err(header_failure(package_error_code(&error))),
        }
    };
    checkpoint(cancellation, "parsing")?;
    Ok((summary, prefix_len))
}

fn header_length(summary: &PackageSummary) -> Result<usize, Failure> {
    usize::try_from(summary.total_header_size)
        .ok()
        .filter(|header_len| *header_len <= MAX_HEADER_BYTES)
        .ok_or_else(|| header_failure("asset_resource_limit"))
}

/// Reads a package's summary and then its whole header into `scratch[..header_len]`: one read
/// of the probe window, then the rest of a larger header.
fn read_header_into(
    file: &mut File,
    file_len: usize,
    scratch: &mut Vec<u8>,
    cancellation: &CancellationToken,
) -> Result<(PackageSummary, usize, usize), Failure> {
    let (summary, prefix_len) = read_summary_into(file, file_len, scratch, cancellation)?;
    let header_len = header_length(&summary)?;
    if header_len > prefix_len {
        read_span(file, scratch, prefix_len, header_len)?;
    }
    let bytes_read = prefix_len.max(header_len);
    checkpoint(cancellation, "read")?;
    Ok((summary, header_len, bytes_read))
}

/// Opens `path`, reads only the package header into `scratch`, parses the header, and returns
/// `(package, open_file, bytes_read, file_len)` so callers that need the full package body can
/// finish reading from the same file handle without re-opening or re-reading the header.
pub(crate) fn open_and_parse_header(
    path: &Path,
    scratch: &mut Vec<u8>,
    cancellation: &CancellationToken,
) -> Result<(Package, File, usize, usize), Failure> {
    checkpoint(cancellation, "read")?;
    let mut file = fast_fs::open_read_no_atime(path).map_err(|_| header_failure("asset_io"))?;
    let metadata = file.metadata().map_err(|_| header_failure("asset_io"))?;
    let file_len = header_file_len(metadata.len())?;
    let (summary, header_len, bytes_read) =
        read_header_into(&mut file, file_len, scratch, cancellation)?;
    checkpoint(cancellation, "inspection")?;
    let package = Package::parse_header_with_summary(&scratch[..header_len], file_len, summary)
        .map_err(|error| header_failure(package_error_code(&error)))?;
    Ok((package, file, bytes_read, file_len))
}

/// Finishes reading the remainder of an already-opened package into `scratch[..file_len]`.
pub(crate) fn read_remaining_package_bytes(
    file: &mut File,
    scratch: &mut Vec<u8>,
    bytes_read: usize,
    file_len: usize,
) -> Result<(), Failure> {
    if bytes_read < file_len {
        read_span(file, scratch, bytes_read, file_len)?;
    }
    Ok(())
}

/// [`open_and_parse_header`] that first reads the header as a [`HeaderIndex`] and parses it in
/// full only when `wanted` accepts it, so skipped packages build no object paths. `Ok(None)` is
/// a header `wanted` declined; malformed headers fail as [`open_and_parse_header`] fails them.
pub(crate) fn open_and_parse_header_if(
    path: &Path,
    scratch: &mut Vec<u8>,
    cancellation: &CancellationToken,
    wanted: impl FnOnce(&HeaderIndex<'_>) -> bool,
) -> Result<Option<(Package, File, usize, usize)>, Failure> {
    checkpoint(cancellation, "read")?;
    let mut file = fast_fs::open_read_no_atime(path).map_err(|_| header_failure("asset_io"))?;
    let metadata = file.metadata().map_err(|_| header_failure("asset_io"))?;
    let file_len = header_file_len(metadata.len())?;
    let (summary, header_len, bytes_read) =
        read_header_into(&mut file, file_len, scratch, cancellation)?;
    checkpoint(cancellation, "inspection")?;
    let header = &scratch[..header_len];
    let index = HeaderIndex::parse_with_summary(header, file_len, summary.clone())
        .map_err(|error| header_failure(package_error_code(&error)))?;
    if !wanted(&index) {
        return Ok(None);
    }
    drop(index);
    let package = Package::parse_header_with_summary(header, file_len, summary)
        .map_err(|error| header_failure(package_error_code(&error)))?;
    Ok(Some((package, file, bytes_read, file_len)))
}

/// Opens a package and says whether `wanted` accepts its [`HeaderIndex`], reading only the bytes
/// that index is built from: a header's thumbnails and later sections stay unread unless the
/// tables cannot be read without them. An accepted package comes back as `(open_file,
/// bytes_read, file_len)` with its leading bytes in `scratch`; `Ok(None)` is one `wanted`
/// declined. Malformed headers fail as [`open_and_parse_header`] fails them.
pub(crate) fn open_if_header(
    path: &Path,
    scratch: &mut Vec<u8>,
    cancellation: &CancellationToken,
    wanted: impl Fn(&HeaderIndex<'_>) -> bool,
) -> Result<Option<(File, usize, usize)>, Failure> {
    checkpoint(cancellation, "read")?;
    let mut file = fast_fs::open_parts_no_atime(path).map_err(|_| header_failure("asset_io"))?;
    let metadata = file.metadata().map_err(|_| header_failure("asset_io"))?;
    let file_len = header_file_len(metadata.len())?;
    let (summary, mut bytes_read) = read_summary_into(&mut file, file_len, scratch, cancellation)?;
    let header_len = header_length(&summary)?;
    let tables_end = summary
        .unindexed_span()
        .map_or(header_len, |unread| unread.start)
        .max(bytes_read);
    // A header longer than its file is left to the whole read below, which reports it.
    if tables_end < header_len && header_len <= file_len {
        read_package_prefix(&mut file, scratch, bytes_read, tables_end)?;
        bytes_read = tables_end;
        checkpoint(cancellation, "inspection")?;
        // Tables that do not fit these bytes fail to parse, so an index never holds a guess.
        if let Ok(index) =
            HeaderIndex::parse_with_summary(&scratch[..tables_end], file_len, summary.clone())
        {
            return Ok(wanted(&index).then_some((file, bytes_read, file_len)));
        }
    }
    read_package_prefix(&mut file, scratch, bytes_read, header_len)?;
    bytes_read = bytes_read.max(header_len);
    checkpoint(cancellation, "inspection")?;
    let index = HeaderIndex::parse_with_summary(&scratch[..header_len], file_len, summary)
        .map_err(|error| header_failure(package_error_code(&error)))?;
    Ok(wanted(&index).then_some((file, bytes_read, file_len)))
}

/// Continues an [`open_and_parse_header`] read up to byte `to`, so `scratch[..to]` holds the
/// package's leading bytes without reading the rest of the file.
pub(crate) fn read_package_prefix(
    file: &mut File,
    scratch: &mut Vec<u8>,
    bytes_read: usize,
    to: usize,
) -> Result<(), Failure> {
    if bytes_read < to {
        read_span(file, scratch, bytes_read, to)?;
    }
    Ok(())
}

/// Reads each `[start, end)` span (sorted, disjoint, past `filled`) of an already-opened package
/// into the same range of `scratch`, which grows to `len`. Every other byte past `filled` is
/// zero, never left from an earlier package. A buffer that must grow is allocated zeroed rather
/// than filled, so pages no span touches are never written.
pub(crate) fn read_package_spans(
    file: &mut File,
    scratch: &mut Vec<u8>,
    filled: usize,
    spans: &[(usize, usize)],
    len: usize,
) -> Result<(), Failure> {
    let reused = scratch.capacity() >= len;
    if reused {
        scratch.resize(scratch.len().max(len), 0);
    } else {
        let mut grown = vec![0; len];
        grown[..filled].copy_from_slice(&scratch[..filled]);
        *scratch = grown;
    }
    let mut cursor = filled;
    for &(start, end) in spans {
        if reused {
            scratch[cursor..start].fill(0);
        }
        file.seek(SeekFrom::Start(start as u64))
            .map_err(|_| header_failure("asset_io"))?;
        file.read_exact(&mut scratch[start..end])
            .map_err(|_| header_failure("asset_io"))?;
        cursor = end;
    }
    Ok(())
}

pub(crate) fn trim_header_scratch(scratch: &mut Vec<u8>) {
    release_large_scratch(scratch);
}

/// Every package and sidecar under the project's `Content`, as the Project Index enumerates them
/// (directory-listing metadata, path order), walked on at most `maximum_workers` threads.
pub(crate) fn enumerate_content(
    project_root: &str,
    cancellation: &CancellationToken,
    maximum_workers: usize,
) -> Result<SignatureArena, Failure> {
    discovery::enumerate_bounded(project_root, cancellation, maximum_workers)
}

/// The packages (and sidecars, when asked for) at or below `roots`, each once, in path order.
pub(crate) fn discover_paths(
    roots: &[PathBuf],
    include_sidecars: bool,
    cancellation: &CancellationToken,
) -> Result<(Vec<PathBuf>, Vec<PathBuf>), Failure> {
    let files = discover_files(roots, include_sidecars, cancellation)?;
    let paths = |files: Vec<ListedFile>| files.into_iter().map(|file| file.path).collect();
    Ok((paths(files.packages), paths(files.sidecars)))
}

/// A file and its size as its directory was listed, so nothing has to look it up again. `None`
/// when the size could not be read: the file is still listed, and reading it reports why.
pub(crate) struct ListedFile {
    pub(crate) path: PathBuf,
    pub(crate) size: Option<u64>,
}

#[derive(Default)]
pub(crate) struct ListedFiles {
    pub(crate) packages: Vec<ListedFile>,
    sidecars: Vec<ListedFile>,
}

/// [`discover_paths`] with each file's size.
pub(crate) fn discover_files(
    roots: &[PathBuf],
    include_sidecars: bool,
    cancellation: &CancellationToken,
) -> Result<ListedFiles, Failure> {
    let mut found = ListedFiles::default();
    for root in roots {
        checkpoint(cancellation, "discovery")?;
        match fs::metadata(root) {
            Ok(metadata) if metadata.is_file() => found.packages.push(ListedFile {
                path: root.clone(),
                size: Some(metadata.len()),
            }),
            _ => list_files_below(root, include_sidecars, cancellation, &mut found)?,
        }
    }
    checkpoint(cancellation, "discovery")?;
    for files in [&mut found.packages, &mut found.sidecars] {
        files.par_sort_by(|left, right| left.path.cmp(&right.path));
        files.dedup_by(|left, right| left.path == right.path);
    }
    Ok(found)
}

/// Lists `directory`, then every directory in it side by side. Links are not followed.
fn list_files_below(
    directory: &Path,
    include_sidecars: bool,
    cancellation: &CancellationToken,
    found: &mut ListedFiles,
) -> Result<(), Failure> {
    checkpoint(cancellation, "discovery")?;
    let mut directories = Vec::new();
    // Why the listing stops early; the listing itself only reports its own errors.
    let mut failure = None;
    fast_fs::visit_dir_entries(directory, |entry| {
        let mut visit = || {
            checkpoint(cancellation, "discovery")?;
            let kind = entry
                .kind()
                .map_err(|error| discovery_failure(&entry.path(), error))?;
            let files = match kind {
                fast_fs::DirEntryKind::Directory => {
                    directories.push(entry.path());
                    return Ok(());
                }
                fast_fs::DirEntryKind::Other => return Ok(()),
                fast_fs::DirEntryKind::File => {
                    let name = Path::new(entry.file_name());
                    if is_package_path(name) {
                        &mut found.packages
                    } else if include_sidecars && is_sidecar_path(name) {
                        &mut found.sidecars
                    } else {
                        return Ok(());
                    }
                }
            };
            files.push(ListedFile {
                path: entry.path(),
                size: entry.signature().ok().map(|(size, _)| size),
            });
            Ok(())
        };
        failure = visit().err();
        Ok(failure.is_none())
    })
    .map_err(|error| discovery_failure(directory, error))?;
    if let Some(failure) = failure {
        return Err(failure);
    }
    let below = directories
        .par_iter()
        .map(|directory| {
            let mut found = ListedFiles::default();
            list_files_below(directory, include_sidecars, cancellation, &mut found)?;
            Ok(found)
        })
        .collect::<Result<Vec<_>, Failure>>()?;
    for files in below {
        found.packages.extend(files.packages);
        found.sidecars.extend(files.sidecars);
    }
    Ok(())
}

/// One thread listing each directory in turn: what the parallel walks are checked against.
#[cfg(test)]
fn visit_scan_files(
    directory: &Path,
    cancellation: &CancellationToken,
    on_file: &mut impl FnMut(fs::DirEntry, PathBuf) -> Result<(), Failure>,
) -> Result<(), Failure> {
    checkpoint(cancellation, "discovery")?;
    let entries = fs::read_dir(directory).map_err(|error| discovery_failure(directory, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| discovery_failure(directory, error))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| discovery_failure(&path, error))?;
        if file_type.is_dir() {
            visit_scan_files(&path, cancellation, on_file)?;
        } else if file_type.is_file() {
            on_file(entry, path)?;
        }
    }
    Ok(())
}

fn discovery_failure(path: &Path, error: std::io::Error) -> Failure {
    Failure {
        code: "discovery".to_owned(),
        message: format!("could not enumerate {}: {error}", path.display()),
        retry_safe: true,
        ..Default::default()
    }
}

pub(crate) fn is_package_path(path: &Path) -> bool {
    has_extension(path, PACKAGE_EXTENSIONS)
}

pub(crate) fn is_sidecar_path(path: &Path) -> bool {
    has_extension(path, SIDECAR_EXTENSIONS)
}

pub(crate) fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extensions
                .iter()
                .any(|candidate| extension.eq_ignore_ascii_case(candidate))
        })
}

pub(crate) fn read_asset_signature(path: &Path) -> Option<FileSignature> {
    let metadata = fs::metadata(path).ok()?;
    Some(FileSignature {
        modified_nanos: metadata_modified_nanos(&metadata),
        path: path.to_owned(),
        size: metadata.len(),
    })
}

pub(crate) fn metadata_modified_nanos(metadata: &fs::Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| {
            u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
        })
}

pub(crate) fn read_asset_signature_with_cancellation(
    path: &Path,
    cancellation: &CancellationToken,
) -> Result<Option<FileSignature>, Failure> {
    checkpoint(cancellation, "read")?;
    let signature = read_asset_signature(path);
    checkpoint(cancellation, "read")?;
    Ok(signature)
}

pub(crate) fn read_package_header(
    path: &Path,
    size: u64,
    cancellation: &CancellationToken,
) -> Result<Package, Failure> {
    read_package_header_bytes(path, size, cancellation).map(|(package, _)| package)
}

/// Reads and parses a package header, returning the header bytes for later header sections.
pub(crate) fn read_package_header_bytes(
    path: &Path,
    size: u64,
    cancellation: &CancellationToken,
) -> Result<(Package, Vec<u8>), Failure> {
    checkpoint(cancellation, "read")?;
    let file_len = header_file_len(size)?;
    let mut file = fast_fs::open_read_no_atime(path).map_err(|_| header_failure("asset_io"))?;
    let mut bytes = Vec::new();
    let (summary, header_len, _) = read_header_into(&mut file, file_len, &mut bytes, cancellation)?;
    bytes.truncate(header_len);
    checkpoint(cancellation, "inspection")?;
    Package::parse_header_with_summary(&bytes, file_len, summary)
        .map(|package| (package, bytes))
        .map_err(|error| header_failure(package_error_code(&error)))
}

/// Reads a package header from a file holding the package's first bytes, given the size of the
/// whole package, or says how many leading bytes the header needs. This is the read
/// [`read_package_header_bytes`] makes, with the file length declared instead of measured. It
/// reads the summary window and then the header, never export data the file may also hold.
pub(crate) fn read_leading_package_header(
    path: &Path,
    file_bytes: u64,
    cancellation: &CancellationToken,
) -> Result<LeadingHeader, Failure> {
    checkpoint(cancellation, "read")?;
    let io_failure = |error: std::io::Error| {
        Failure::new(
            "io",
            format!(
                "could not read the package's leading bytes from {}: {error}",
                path.display()
            ),
            true,
        )
    };
    let mut file = fast_fs::open_read_no_atime(path).map_err(io_failure)?;
    let supplied = file.metadata().map_err(io_failure)?.len();
    if file_bytes == 0 || supplied > file_bytes {
        return Err(Failure::new(
            "invalid_request",
            format!(
                "the package's declared size ({file_bytes} bytes) must be positive and at least \
                 the {supplied} leading bytes in {}",
                path.display()
            ),
            false,
        ));
    }
    let supplied = usize::try_from(supplied).unwrap_or(usize::MAX);
    let mut bytes = Vec::new();
    let mut wanted = MAX_SUMMARY_BYTES.min(supplied);
    loop {
        let previous_len = bytes.len();
        bytes.resize(wanted, 0);
        file.read_exact(&mut bytes[previous_len..])
            .map_err(io_failure)?;
        checkpoint(cancellation, "read")?;
        checkpoint(cancellation, "parsing")?;
        let read = parse_leading_header(&bytes, file_bytes)
            .map_err(|error| Failure::new(error.code(), error.to_string(), false))?;
        checkpoint(cancellation, "parsing")?;
        match read {
            LeadingHeader::NeedsBytes(required)
                if required <= supplied as u64 && required > bytes.len() as u64 =>
            {
                // The file holds more than was read; read what the header asked for.
                wanted = usize::try_from(required).unwrap_or(usize::MAX);
            }
            read => return Ok(read),
        }
    }
}

/// A stable read needs no second copy of the path. Only a retry needs an owned signature.
fn check_signature(
    expected: &PackageSignature,
    relative_path: Cow<'_, str>,
    size: u64,
    modified_nanos: u64,
) -> SignatureCheck {
    if expected.size == size
        && expected.modified_nanos == modified_nanos
        && expected.relative_path == relative_path
    {
        return SignatureCheck::Unchanged;
    }
    SignatureCheck::Changed(PackageSignature {
        relative_path: relative_path.into_owned(),
        kind: expected.kind,
        size,
        modified_nanos,
    })
}

/// Borrow ordinary relative paths. Reconstruct paths that joining to the root can rewrite.
fn observed_relative_path<'a>(
    project_root: &str,
    signature: &'a PackageSignature,
    path: &Path,
) -> Cow<'a, str> {
    let relative = signature.relative_path.as_str();
    let plain = !relative.is_empty()
        && !relative.starts_with('/')
        && !relative.contains(['\\', ':'])
        && !project_root.ends_with(':')
        // `Path::join` rewrites what it appends to a verbatim (`\\?\`) root.
        && !project_root.starts_with(r"\\?\");
    if plain {
        Cow::Borrowed(relative)
    } else {
        Cow::Owned(project_relative_path(project_root, &path.to_string_lossy()))
    }
}

fn header_failure(code: &'static str) -> Failure {
    Failure {
        code: code.to_owned(),
        message: format!("could not inspect package header ({code})"),
        retry_safe: matches!(code, "asset_io"),
        ..Default::default()
    }
}

/// A package's dependencies, or a header failure when there are more than one page can carry:
/// the index records them as unknown rather than keeping part of them.
fn within_dependency_limit<T>(dependencies: Vec<T>) -> Result<Vec<T>, Failure> {
    if dependencies.len() > PROJECT_INDEX_MAX_DEPENDENCIES {
        return Err(header_failure("dependencies_over_limit"));
    }
    Ok(dependencies)
}

/// Keep the lexicographically first distinct values allowed by the evidence profile.
fn bounded_header_values<T: Ord>(mut values: Vec<T>, limit: usize) -> Vec<T> {
    values.sort_unstable();
    values.dedup();
    values.truncate(limit);
    values
}

fn package_error_code(error: &PackageError) -> &'static str {
    match error.kind() {
        PackageErrorKind::MalformedData => "asset_malformed_data",
        PackageErrorKind::ResourceLimit => "asset_resource_limit",
        PackageErrorKind::UnsupportedFormat => "asset_unsupported_format",
        PackageErrorKind::UnsupportedVersion => "asset_unsupported_version",
        PackageErrorKind::UnsupportedCapability => "asset_unsupported_capability",
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{
        FilesystemProjectScanner, PROJECT_INDEX_MAX_DEPENDENCIES, ProjectScanner, SignatureArena,
        bounded_header_values, discover_files, open_if_header, read_package_header,
        within_dependency_limit,
    };

    /// The filter read accepts, rejects and fails each fixture as a full header read does, whole
    /// and cut short, and hands back a file whose remaining bytes complete the package.
    #[test]
    fn a_filter_read_agrees_with_the_full_header_read_on_every_fixture() {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        let cancellation = CancellationToken::new();
        let packages = discover_files(&[fixtures], false, &cancellation)
            .unwrap()
            .packages;
        assert!(packages.len() > 20, "found {} fixtures", packages.len());
        let cut = std::env::temp_dir().join(format!(
            "ue-shed-filter-read-{}-{}.uasset",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (mut accepted, mut left_unread, mut failed) = (0, 0, 0);
        // Reused across packages, as the workers reuse theirs.
        let mut scratch = Vec::new();
        for package in &packages {
            let bytes = fs::read(&package.path).unwrap();
            for len in [bytes.len(), bytes.len() / 2, bytes.len() / 5, 40] {
                let path = if len == bytes.len() {
                    &package.path
                } else {
                    fs::write(&cut, &bytes[..len]).unwrap();
                    &cut
                };
                let context = format!("{} at {len} bytes", package.path.display());
                let full = read_package_header(path, len as u64, &cancellation);
                let names = std::cell::RefCell::new(Vec::new());
                let opened = open_if_header(path, &mut scratch, &cancellation, |index| {
                    names.replace(index.names().iter().map(ToString::to_string).collect());
                    true
                });
                let (full, opened) = match (full, opened) {
                    (Ok(full), Ok(Some(opened))) => (full, opened),
                    (Err(full), Err(opened)) => {
                        assert_eq!(full.code, opened.code, "{context}");
                        failed += 1;
                        continue;
                    }
                    (full, opened) => panic!(
                        "{context}: full {:?}, filter {:?}",
                        full.map(|_| ()).map_err(|error| error.code),
                        opened.map(|_| ()).map_err(|error| error.code)
                    ),
                };
                assert_eq!(names.into_inner(), full.names, "{context}");
                let (mut file, bytes_read, file_len) = opened;
                assert_eq!(file_len, len, "{context}");
                left_unread += usize::from(bytes_read < full.summary.total_header_size as usize);
                super::read_package_prefix(&mut file, &mut scratch, bytes_read, file_len).unwrap();
                assert_eq!(scratch[..file_len], bytes[..len], "{context}");
                assert!(
                    open_if_header(path, &mut scratch, &cancellation, |_| false)
                        .unwrap()
                        .is_none()
                );
                accepted += 1;
            }
        }
        let _ = fs::remove_file(&cut);
        assert!(accepted > 20, "{accepted} accepted");
        assert!(failed > 20, "{failed} failed");
        assert!(left_unread > 0, "no fixture left header bytes unread");
    }

    #[test]
    fn a_package_over_the_dependency_limit_records_a_failure() {
        assert_eq!(
            within_dependency_limit(vec![(); PROJECT_INDEX_MAX_DEPENDENCIES])
                .ok()
                .map(|d| d.len()),
            Some(PROJECT_INDEX_MAX_DEPENDENCIES)
        );
        let failure = within_dependency_limit(vec![(); PROJECT_INDEX_MAX_DEPENDENCIES + 1])
            .expect_err("over the limit");
        assert_eq!(failure.code, "dependencies_over_limit");
    }

    #[test]
    fn stable_reads_borrow_the_path_and_changes_preserve_the_new_signature() {
        use super::{Cow, SignatureCheck, check_signature, observed_relative_path};
        let entry = PackageSignature {
            relative_path: "Content/Test.uasset".to_owned(),
            kind: EntryKind::Package,
            size: 10,
            modified_nanos: 15,
        };
        let path = std::path::Path::new("Project").join(&entry.relative_path);
        let relative = observed_relative_path("Project", &entry, &path);
        assert!(matches!(relative, Cow::Borrowed(_)));
        assert_eq!(
            check_signature(&entry, relative, 10, 15),
            SignatureCheck::Unchanged
        );
        for (name, size, modified_nanos) in [
            (entry.relative_path.as_str(), 11, 15),
            (entry.relative_path.as_str(), 10, 16),
            ("Content/Other.uasset", 10, 15),
        ] {
            assert_eq!(
                check_signature(&entry, Cow::Borrowed(name), size, modified_nanos),
                SignatureCheck::Changed(PackageSignature {
                    relative_path: name.to_owned(),
                    kind: entry.kind,
                    size,
                    modified_nanos
                })
            );
        }
    }

    #[test]
    fn an_observed_relative_path_is_what_project_relative_path_gives() {
        let roots = [
            "",
            ".",
            "/",
            "C:",
            "C:/",
            "C:\\",
            "C:/Project",
            "C:\\Project\\",
            "c:/project//",
            "/project",
            "relative/project/",
            "\\\\?\\C:\\Project",
            "\\\\?\\UNC\\server\\share\\Project",
            "//?/C:/Project",
            "\\\\.\\C:\\Project",
            "\\\\server\\share\\Project",
        ];
        let relatives = [
            "",
            "Content/Asset.uasset",
            "Content//Maps/L_Level.umap",
            "./Content/Asset.uasset",
            "Content/../Asset.uasset",
            "Content\\Asset.uasset",
            "/Content/Asset.uasset",
            "C:/Elsewhere/Asset.uasset",
            "C:Content/Asset.uasset",
            "Content/Ünïcödé ✓.uasset",
        ];
        for root in roots {
            for relative in relatives {
                let signature = PackageSignature {
                    relative_path: relative.to_owned(),
                    kind: EntryKind::Package,
                    size: 0,
                    modified_nanos: 0,
                };
                let path = std::path::Path::new(root).join(relative);
                assert_eq!(
                    super::observed_relative_path(root, &signature, &path),
                    super::project_relative_path(root, &path.to_string_lossy()),
                    "root {root:?}, relative {relative:?}"
                );
            }
        }
    }
    use crate::cancellation::CancellationToken;
    use crate::direct_executor::catalog::{EntryKind, PackageSignature, PlainEvidence};

    #[test]
    fn bounded_header_sample_preserves_order_uniqueness_and_late_small_values() {
        let mut names: Vec<_> = (0..4096).rev().map(|i| format!("Name{i:04}")).collect();
        names.extend(["".to_owned(), "Ångström".to_owned(), "名前".to_owned()]);
        names.extend(names.clone());
        let mut expected = names.clone();
        expected.sort();
        expected.dedup();
        for limit in [0, 1, 64, 4096, 8192] {
            assert_eq!(
                bounded_header_values(names.iter().map(String::as_str).collect(), limit),
                expected.iter().take(limit).cloned().collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn filesystem_scanner_enumerates_content_packages_and_sidecars() {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time after epoch")
            .as_nanos();
        let project_root = std::env::temp_dir().join(format!("ue-shed-scanner-{suffix}"));
        let content = project_root.join("Content");
        let package = content.join("Data").join("DT_Items.uasset");
        let sidecar = content.join("Data").join("DT_Items.uexp");
        fs::create_dir_all(package.parent().expect("package parent")).expect("create Content");
        fs::write(&package, [1, 2, 3]).expect("write package");
        fs::write(&sidecar, [4, 5]).expect("write sidecar");
        fs::write(content.join("Ignored.txt"), [6]).expect("write unrelated file");

        let scanner = FilesystemProjectScanner::content();
        let entries = scanner
            .enumerate(&project_root.to_string_lossy(), &CancellationToken::new())
            .expect("enumerate Content")
            .to_signatures();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].relative_path, "Content/Data/DT_Items.uasset");
        assert_eq!(entries[0].kind, EntryKind::Package);
        assert_eq!(entries[1].relative_path, "Content/Data/DT_Items.uexp");
        assert_eq!(entries[1].kind, EntryKind::Sidecar);
        for entry in &entries {
            let file = fs::File::open(project_root.join(&entry.relative_path)).expect("open entry");
            assert_eq!(
                fast_fs::file_signature(&file).expect("check discovered signature"),
                Some((entry.size, entry.modified_nanos))
            );
        }
        assert_eq!(entries[0].size, 3);
        assert_eq!(entries[1].size, 2);
        fs::remove_dir_all(&project_root).expect("remove temporary project");
    }

    fn saved_packages(directory: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in fs::read_dir(directory)
            .expect("fixture directory")
            .flatten()
        {
            let path = entry.path();
            if path.is_dir() {
                saved_packages(&path, found);
            } else if super::is_package_path(&path) {
                found.push(path);
            }
        }
    }

    /// `bytes` with `images` inserted where Unreal saves thumbnails, just before the asset registry
    /// data, and where that data now starts. `None` for a header without dependency data.
    fn with_images(bytes: &[u8], images: &[u8]) -> Option<(Vec<u8>, usize)> {
        let summary = super::PackageSummary::parse(bytes).ok()?;
        let registry = summary.asset_registry_data_offset.get() as usize;
        (registry > 0).then_some(())?;
        let mut saved = bytes[..registry].to_vec();
        saved.extend_from_slice(images);
        saved.extend_from_slice(&bytes[registry..]);
        // Every offset saved as one of these moves with the data it points at.
        let span = &bytes[..summary.span.end() as usize];
        for value in [registry as u32, summary.total_header_size] {
            for at in (0..span.len() - 3).filter(|at| span[*at..at + 4] == value.to_le_bytes()) {
                saved[at..at + 4].copy_from_slice(&(value + images.len() as u32).to_le_bytes());
            }
        }
        let moved = registry + images.len();
        let dependencies = i64::from_le_bytes(saved[moved..moved + 8].try_into().ok()?);
        (dependencies > 0).then_some(())?;
        saved[moved..moved + 8]
            .copy_from_slice(&(dependencies + images.len() as i64).to_le_bytes());
        Some((saved, moved))
    }

    #[test]
    fn index_reads_leave_thumbnails_unread_and_still_find_data_saved_among_them() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        let mut packages = Vec::new();
        saved_packages(&root, &mut packages);
        packages.sort();
        let path = std::env::temp_dir().join(format!(
            "ue-shed-index-images-{}.uasset",
            std::process::id()
        ));
        let scanner = FilesystemProjectScanner::content();
        let evidence = |saved: &[u8]| {
            fs::write(&path, saved).expect("write package");
            let signature = PackageSignature {
                relative_path: "Content/Fixture/Asset.uasset".to_owned(),
                kind: EntryKind::Package,
                size: saved.len() as u64,
                modified_nanos: 1,
            };
            let mut scratch = Vec::new();
            let result = scanner
                .header_evidence(
                    &mut fs::File::open(&path).expect("open package"),
                    saved.len(),
                    &signature,
                    &mut scratch,
                    &CancellationToken::new(),
                )
                .map_err(|failure| failure.code);
            (result, scratch)
        };
        let images = [0xCD; 64 * 1024];
        let mut checked = 0;
        for package in packages.iter().step_by(3) {
            let bytes = fs::read(package).expect("fixture bytes");
            let Some((saved, registry)) = with_images(&bytes, &images) else {
                continue;
            };
            let expected = evidence(&bytes).0;
            assert!(expected.is_ok(), "{}", package.display());
            let (actual, scratch) = evidence(&saved);
            assert_eq!(actual, expected, "{}", package.display());
            // All but the end of the first read is left alone.
            let first = registry - images.len();
            let unread = first.max(super::HEADER_PROBE_BYTES)..registry;
            assert!(
                scratch[unread].iter().all(|byte| *byte == 0),
                "{}",
                package.display()
            );

            // Dependency data saved among the images is still found, and garbage there still fails.
            let start = i64::from_le_bytes(saved[registry..registry + 8].try_into().unwrap());
            let header_len = super::PackageSummary::parse(&saved)
                .unwrap()
                .total_header_size;
            let dependencies = saved[start as usize..header_len as usize].to_vec();
            let among = registry - dependencies.len() - 16;
            let mut odd = saved.clone();
            odd[registry..registry + 8].copy_from_slice(&(among as i64).to_le_bytes());
            assert_eq!(
                evidence(&odd).0,
                Err("asset_malformed_data".to_owned()),
                "{}",
                package.display()
            );
            odd[among..among + dependencies.len()].copy_from_slice(&dependencies);
            assert_eq!(evidence(&odd).0, expected, "{}", package.display());
            checked += 1;
        }
        fs::remove_file(&path).expect("remove package");
        assert!(checked > 10, "{checked} packages checked");
    }

    #[test]
    fn parallel_header_stream_preserves_signature_order() {
        let scanner = FilesystemProjectScanner::content();
        for count in [1, 31, 129, super::HEADER_RESULT_BUFFER as u32 + 3] {
            let signatures = (0..count)
                .map(|index| PackageSignature {
                    relative_path: format!("Content/Missing/A_{index:02}.uasset"),
                    kind: EntryKind::Package,
                    size: 1,
                    modified_nanos: 1,
                })
                .collect::<Vec<_>>();
            let mut observed = Vec::new();
            let arena = signatures.iter().collect::<SignatureArena>();
            let entries = (0..count).collect::<Vec<u32>>();
            scanner
                .stream_header_evidence(
                    "C:/Missing",
                    &arena,
                    &entries,
                    &CancellationToken::new(),
                    &PlainEvidence,
                    &mut |signature, _| {
                        observed.push(signature.relative_path.clone());
                        Ok(())
                    },
                )
                .expect("stream headers");
            assert_eq!(
                observed,
                signatures
                    .iter()
                    .map(|signature| signature.relative_path.clone())
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn parallel_header_stream_stops_when_the_sink_fails() {
        let count = (super::HEADER_RESULT_BUFFER + super::HEADER_CHUNK) as u32;
        let signatures = (0..count)
            .map(|index| PackageSignature {
                relative_path: format!("Content/Missing/A_{index:04}.uasset"),
                kind: EntryKind::Package,
                size: 1,
                modified_nanos: 1,
            })
            .collect::<Vec<_>>();
        let mut calls = 0;
        let arena = signatures.iter().collect::<SignatureArena>();
        let entries = (0..count).collect::<Vec<u32>>();
        let error = FilesystemProjectScanner::content()
            .stream_header_evidence(
                "C:/Missing",
                &arena,
                &entries,
                &CancellationToken::new(),
                &PlainEvidence,
                &mut |_, _| {
                    calls += 1;
                    Err(super::CoordinatorError::Unavailable {
                        message: "sink stopped".to_owned(),
                    })
                },
            )
            .expect_err("propagate the sink failure without waiting on blocked senders");
        assert_eq!(calls, 1);
        assert_eq!(error.to_string(), "sink stopped");
    }
}
