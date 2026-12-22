//! Bounded parallel discovery; directory work is shared, signatures stay worker-local until
//! each worker's arena joins the result.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};

use fast_fs::DirEntryKind;

use super::{
    CancellationToken, EntryKind, Failure, SignatureArena, checkpoint, discovery_failure,
    is_package_path, is_sidecar_path, project_relative_path,
};

const MAX_WORKERS: usize = 32;
const MAX_QUEUED_DIRECTORIES: usize = 1_024;

/// A directory to list, with its project-relative path (`/`-separated, ending in `/`): the
/// prefix of every entry below it.
type Directory = (PathBuf, String);

struct Work {
    pending: Vec<Directory>,
    active: usize,
    workers: usize,
    failure: Option<Failure>,
}

struct DirectoryQueue {
    work: Mutex<Work>,
    changed: Condvar,
    stopped: AtomicBool,
    capacity: usize,
    maximum_workers: usize,
}

impl DirectoryQueue {
    fn take(&self) -> Option<Directory> {
        let mut work = self.work.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if work.failure.is_some() {
                return None;
            }
            if let Some(path) = work.pending.pop() {
                work.active += 1;
                return Some(path);
            }
            if work.active == 0 {
                return None;
            }
            work = self
                .changed
                .wait(work)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Never wait for queue capacity: a full queue is traversed locally, avoiding producer deadlock.
    fn offer(&self, path: Directory) -> Result<bool, Directory> {
        let mut work = self.work.lock().unwrap_or_else(PoisonError::into_inner);
        if work.pending.len() == self.capacity {
            return Err(path);
        }
        work.pending.push(path);
        let spawn = work.failure.is_none()
            && work.workers < self.maximum_workers
            && work.pending.len() > work.workers - work.active;
        if spawn {
            work.workers += 1;
        }
        self.changed.notify_one();
        Ok(spawn)
    }

    fn finish(&self, result: Result<(), Failure>) {
        let mut work = self.work.lock().unwrap_or_else(PoisonError::into_inner);
        work.active -= 1;
        if let Err(error) = result
            && work.failure.is_none()
        {
            work.failure = Some(error);
            self.stopped.store(true, Ordering::Relaxed);
        }
        self.changed.notify_all();
    }
}

/// The project's `Content`, and each further content root (plugin `Content` directories), walked
/// together. Further roots that do not exist hold no packages.
pub(super) fn enumerate(
    project_root: &str,
    further_roots: &[PathBuf],
    cancellation: &CancellationToken,
) -> Result<SignatureArena, Failure> {
    let workers = std::thread::available_parallelism()
        .map_or(4, std::num::NonZeroUsize::get)
        .min(MAX_WORKERS);
    let mut roots = vec![Path::new(project_root).join("Content")];
    roots.extend(further_roots.iter().filter(|root| root.is_dir()).cloned());
    enumerate_roots(
        project_root,
        roots,
        cancellation,
        workers,
        MAX_QUEUED_DIRECTORIES,
    )
}

/// The same walk on at most `maximum_workers` threads, for checks that run beside other work.
pub(super) fn enumerate_bounded(
    project_root: &str,
    cancellation: &CancellationToken,
    maximum_workers: usize,
) -> Result<SignatureArena, Failure> {
    let workers = std::thread::available_parallelism()
        .map_or(4, std::num::NonZeroUsize::get)
        .min(maximum_workers)
        .max(1);
    enumerate_with_limits(project_root, cancellation, workers, MAX_QUEUED_DIRECTORIES)
}

fn enumerate_with_limits(
    project_root: &str,
    cancellation: &CancellationToken,
    workers: usize,
    queue_capacity: usize,
) -> Result<SignatureArena, Failure> {
    enumerate_roots(
        project_root,
        vec![Path::new(project_root).join("Content")],
        cancellation,
        workers,
        queue_capacity,
    )
}

fn enumerate_roots(
    project_root: &str,
    roots: Vec<PathBuf>,
    cancellation: &CancellationToken,
    workers: usize,
    queue_capacity: usize,
) -> Result<SignatureArena, Failure> {
    checkpoint(cancellation, "discovery")?;
    // Each root's relative path is derived once; entries below it extend it by their names.
    let roots = roots
        .into_iter()
        .map(|root| {
            let mut prefix = project_relative_path(project_root, &root.to_string_lossy());
            if !prefix.ends_with('/') {
                prefix.push('/');
            }
            (root, prefix)
        })
        .collect();
    let queue = DirectoryQueue {
        work: Mutex::new(Work {
            pending: roots,
            active: 0,
            workers: 1,
            failure: None,
        }),
        changed: Condvar::new(),
        stopped: AtomicBool::new(false),
        capacity: queue_capacity,
        maximum_workers: workers,
    };
    let output = Mutex::new(SignatureArena::default());
    std::thread::scope(|scope| {
        // Start on the caller. Additional workers are created only when queued directories
        // outnumber idle workers, so a tiny or flat tree pays no fixed pool startup cost.
        work_directories(scope, cancellation, &queue, &output);
    });
    if let Some(error) = queue
        .work
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .failure
    {
        return Err(error);
    }
    checkpoint(cancellation, "discovery")?;
    let mut signatures = output.into_inner().unwrap_or_else(PoisonError::into_inner);
    signatures.sort_by_path();
    Ok(signatures)
}

fn work_directories<'scope, 'env: 'scope>(
    scope: &'scope std::thread::Scope<'scope, 'env>,
    cancellation: &'scope CancellationToken,
    queue: &'scope DirectoryQueue,
    output: &'scope Mutex<SignatureArena>,
) {
    let mut signatures = SignatureArena::default();
    let spawn_worker = || {
        scope.spawn(move || work_directories(scope, cancellation, queue, output));
    };
    while let Some((directory, prefix)) = queue.take() {
        queue.finish(visit_directory(
            &directory,
            &prefix,
            cancellation,
            queue,
            &mut signatures,
            &spawn_worker,
        ));
    }
    output
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .append(signatures);
}

fn visit_directory(
    directory: &Path,
    prefix: &str,
    cancellation: &CancellationToken,
    queue: &DirectoryQueue,
    signatures: &mut SignatureArena,
    spawn_worker: &impl Fn(),
) -> Result<(), Failure> {
    checkpoint(cancellation, "discovery")?;
    // The directory's path is stored once, with its first package or sidecar.
    let mut stored = None;
    // Why the walk stops; the listing itself only reports its own errors.
    let mut failure = None;
    fast_fs::visit_dir_entries(directory, |entry| {
        let visited = visit_entry(
            &entry,
            prefix,
            cancellation,
            queue,
            signatures,
            spawn_worker,
            &mut stored,
        );
        Ok(visited.unwrap_or_else(|error| {
            failure = Some(error);
            false
        }))
    })
    .map_err(|error| discovery_failure(directory, error))?;
    failure.map_or(Ok(()), Err)
}

/// One entry of a listed directory; `Ok(false)` once the walk has stopped elsewhere.
fn visit_entry(
    entry: &fast_fs::DirEntryInfo<'_>,
    prefix: &str,
    cancellation: &CancellationToken,
    queue: &DirectoryQueue,
    signatures: &mut SignatureArena,
    spawn_worker: &impl Fn(),
    stored: &mut Option<u32>,
) -> Result<bool, Failure> {
    checkpoint(cancellation, "discovery")?;
    if queue.stopped.load(Ordering::Relaxed) {
        return Ok(false);
    }
    let kind = entry
        .kind()
        .map_err(|error| discovery_failure(&entry.path(), error))?;
    // Decide from the name alone; most files are neither packages nor sidecars.
    let name = entry.file_name();
    match kind {
        DirEntryKind::Directory => {
            let child = (entry.path(), directory_prefix(prefix, name));
            match queue.offer(child) {
                Ok(true) => spawn_worker(),
                Ok(false) => {}
                Err((path, child_prefix)) => visit_directory(
                    &path,
                    &child_prefix,
                    cancellation,
                    queue,
                    signatures,
                    spawn_worker,
                )?,
            }
        }
        DirEntryKind::File => {
            let kind = if is_package_path(Path::new(name)) {
                EntryKind::Package
            } else if is_sidecar_path(Path::new(name)) {
                EntryKind::Sidecar
            } else {
                return Ok(true);
            };
            // Windows listings carry size, modification time and the read-only attribute; do not
            // reopen a file to stat it.
            let (size, modified_nanos, read_only) = entry
                .signature_and_read_only()
                .map_err(|error| discovery_failure(&entry.path(), error))?;
            let directory = *stored.get_or_insert_with(|| signatures.directory(prefix));
            signatures.push_named(
                directory,
                &name.to_string_lossy(),
                kind,
                size,
                modified_nanos,
            );
            if read_only {
                signatures.mark_last_read_only();
            }
        }
        // Symbolic links and junctions are not followed.
        DirEntryKind::Other => {}
    }
    Ok(true)
}

/// A child directory's project-relative prefix from its parent's: what `project_relative_path`
/// gives for its full path, with a trailing `/`, built in one allocation.
fn directory_prefix(prefix: &str, name: &std::ffi::OsStr) -> String {
    let name = name.to_string_lossy();
    let mut path = String::with_capacity(prefix.len() + name.len() + 1);
    path.push_str(prefix);
    if name.contains('\\') {
        path.push_str(&name.replace('\\', "/"));
    } else {
        path.push_str(&name);
    }
    path.push('/');
    path
}

#[cfg(test)]
mod tests {
    use super::super::metadata_modified_nanos;
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TemporaryProject(PathBuf);
    impl TemporaryProject {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!("ue-shed-discovery-{unique}"));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for TemporaryProject {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn parallel_discovery_matches_serial_with_a_saturated_queue() {
        let project = TemporaryProject::new();
        let content = project.0.join("Content");
        for i in 0..96 {
            let directory = content.join(format!("Tree/Branch{i}/Nested"));
            fs::create_dir_all(&directory).unwrap();
            for name in [
                "Asset.UASSET",
                "Map.umap",
                "Asset.uexp",
                "Asset.ubulk",
                "Asset.uptnl",
                "Ignore.txt",
            ] {
                fs::write(directory.join(name), [1, 2, 3]).unwrap();
            }
        }
        let root = project.0.to_string_lossy();
        let mut expected = Vec::new();
        super::super::visit_scan_files(&content, &CancellationToken::new(), &mut |entry, path| {
            let kind = if is_package_path(&path) {
                EntryKind::Package
            } else if is_sidecar_path(&path) {
                EntryKind::Sidecar
            } else {
                return Ok(());
            };
            let metadata = entry.metadata().unwrap();
            expected.push(super::super::PackageSignature {
                relative_path: project_relative_path(&root, &path.to_string_lossy()),
                kind,
                size: metadata.len(),
                modified_nanos: metadata_modified_nanos(&metadata),
            });
            Ok(())
        })
        .unwrap();
        expected.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        for workers in [1, 4, 32] {
            for capacity in [1, 4] {
                let actual =
                    enumerate_with_limits(&root, &CancellationToken::new(), workers, capacity)
                        .unwrap();
                assert_eq!(actual.to_signatures(), expected);
                assert_eq!(actual.len(), 96 * 5);
            }
        }
    }

    #[test]
    fn listed_files_match_a_serial_walk_and_carry_their_sizes() {
        use super::super::{discover_files, visit_scan_files};
        let project = TemporaryProject::new();
        let content = project.0.join("Content");
        for i in 0..40 {
            let directory = content.join(format!("Tree{}/Branch{i}/Nested", i % 7));
            fs::create_dir_all(&directory).unwrap();
            for (extra, name) in ["Asset.UASSET", "Map.umap", "Asset.uexp", "Ignore.txt"]
                .into_iter()
                .enumerate()
            {
                fs::write(directory.join(name), vec![7; i * 10 + extra]).unwrap();
            }
        }
        let token = CancellationToken::new();
        let (mut packages, mut sidecars) = (Vec::new(), Vec::new());
        visit_scan_files(&content, &token, &mut |entry, path| {
            let file = (path.clone(), Some(entry.metadata().unwrap().len()));
            if is_package_path(&path) {
                packages.push(file);
            } else if is_sidecar_path(&path) {
                sidecars.push(file);
            }
            Ok(())
        })
        .unwrap();
        packages.sort();
        sidecars.sort();
        assert_eq!((packages.len(), sidecars.len()), (80, 40));
        // Overlapping roots and a root that is itself a file still name each package once.
        let single = content.join("Tree0/Branch0/Nested/Map.umap");
        let roots = [content.join("Tree3"), content.clone(), single];
        let pairs = |files: Vec<super::super::ListedFile>| {
            files
                .into_iter()
                .map(|file| (file.path, file.size))
                .collect::<Vec<_>>()
        };
        let found = discover_files(&roots, true, &token).unwrap();
        assert_eq!(pairs(found.packages), packages);
        assert_eq!(pairs(found.sidecars), sidecars);
        let found = discover_files(&roots, false, &token).unwrap();
        assert_eq!(pairs(found.packages), packages);
        assert!(found.sidecars.is_empty());

        let missing = discover_files(&[project.0.join("Missing")], false, &token);
        assert_eq!(missing.map(|_| ()).unwrap_err().code, "discovery");
        token.cancel();
        let cancelled = discover_files(&roots, false, &token);
        assert_eq!(cancelled.map(|_| ()).unwrap_err().code, "cancelled");
    }

    #[test]
    fn discovery_failure_releases_waiting_workers_and_cancellation_is_typed() {
        let project = TemporaryProject::new();
        // A file where a directory is required must fail cleanly with multiple discovery workers.
        fs::write(project.0.join("Content"), [1]).unwrap();
        let error = enumerate_with_limits(
            &project.0.to_string_lossy(),
            &CancellationToken::new(),
            8,
            1,
        )
        .unwrap_err();
        assert_eq!(error.code, "discovery");
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let error =
            enumerate_with_limits(&project.0.to_string_lossy(), &cancelled, 8, 1).unwrap_err();
        assert_eq!(error.code, "cancelled");
    }

    /// A folder that can be listed but not entered: its files are named, their sizes are not.
    #[cfg(unix)]
    #[test]
    fn a_file_whose_size_cannot_be_read_is_still_listed() {
        use std::os::unix::fs::PermissionsExt;
        let project = TemporaryProject::new();
        let content = project.0.join("Content");
        let closed = content.join("Closed");
        fs::create_dir_all(&closed).unwrap();
        fs::write(content.join("Open.uasset"), [1, 2, 3]).unwrap();
        fs::write(closed.join("Hidden.uasset"), [1, 2, 3]).unwrap();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o400)).unwrap();
        // A user the permission does not bind (root) reads the size anyway.
        let bound = fs::metadata(closed.join("Hidden.uasset")).is_err();
        let listed = super::super::discover_files(
            std::slice::from_ref(&content),
            false,
            &CancellationToken::new(),
        );
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        let listed = listed
            .unwrap()
            .packages
            .into_iter()
            .map(|file| (file.path, file.size))
            .collect::<Vec<_>>();
        assert_eq!(
            listed,
            [
                (closed.join("Hidden.uasset"), (!bound).then_some(3)),
                (content.join("Open.uasset"), Some(3)),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn discovery_does_not_follow_directory_symlinks() {
        let project = TemporaryProject::new();
        fs::create_dir(project.0.join("Content")).unwrap();
        fs::create_dir(project.0.join("Outside")).unwrap();
        fs::write(project.0.join("Outside/Ignore.uasset"), [1]).unwrap();
        std::os::unix::fs::symlink(project.0.join("Outside"), project.0.join("Content/Link"))
            .unwrap();
        assert!(
            enumerate(&project.0.to_string_lossy(), &[], &CancellationToken::new())
                .unwrap()
                .is_empty()
        );
        let content = project.0.join("Content");
        let listed = super::super::discover_files(&[content], false, &CancellationToken::new());
        assert!(listed.unwrap().packages.is_empty());
    }
}
