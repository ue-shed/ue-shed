//! Portable Project Index snapshot export, cross-machine seeding, and lock-free path listing for
//! background OS cache warm-up.

use super::*;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SnapshotExportReport {
    pub(crate) output_path: String,
    pub(crate) bytes: u64,
    pub(crate) package_count: u64,
    pub(crate) map_count: u64,
    pub(crate) generation: u64,
    pub(crate) profile_version: u32,
    pub(crate) format_version: u32,
    pub(crate) compacted_delta: bool,
    pub(crate) fingerprint: String,
    /// The zstd level of a compact transfer file; absent for a block-format snapshot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) compact_level: Option<i32>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SnapshotSeedReport {
    pub(crate) snapshot_path: String,
    pub(crate) generation: u64,
    pub(crate) bytes: u64,
    pub(crate) package_count: u64,
    pub(crate) map_count: u64,
    pub(crate) profile_version: u32,
    pub(crate) completeness: String,
    pub(crate) replaced_existing: bool,
    pub(crate) fingerprint: String,
}

/// A seed an import installed but has not published: the manifest still published on disk (the
/// generation it replaces, if any), and the installed file, removed unless a commit names it.
pub(super) struct PendingSeed {
    pub(super) replaced: Option<Manifest>,
    pub(super) file: Unpublished,
}

/// A checked snapshot installed in a Catalog directory under a name of its own, not yet named by a
/// manifest: its file (removed on drop unless published), and what its manifest summarizes.
struct InstalledSeed {
    name: String,
    file: Unpublished,
    bytes: u64,
    package_count: u64,
    map_count: u64,
    completeness: String,
    inventory: InventorySum,
    fingerprint: String,
}

/// A path next to `output` that no other export uses, for a file written before `output` is.
fn partial_path(output: &Path) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mut name = output.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".partial-{}-{nonce}", std::process::id()));
    output.with_file_name(name)
}

impl BinaryCatalog {
    /// Exports the committed Project Index generation as a single, self-contained, verified base
    /// `.catalog` snapshot suitable for CI/LAN distribution and cross-machine seeding.
    ///
    /// When the live catalog has a delta over its base, base + delta are compacted cleanly into
    /// the output file without mutating the live catalog. With `compact_level`, the output is a
    /// compact transfer file at that zstd level instead (see `transfer`), which seeding and
    /// importing recognise by its magic.
    pub(crate) fn export_snapshot(
        &self,
        output_path: &Path,
        compact_level: Option<i32>,
    ) -> Result<SnapshotExportReport, CatalogError> {
        let manifest = self
            .manifest
            .as_ref()
            .ok_or_else(|| CatalogError::Unavailable {
                message: "Project Index has no committed generation; run refresh first.".into(),
            })?;
        if let Some(level) = compact_level
            && !(1..=22).contains(&level)
        {
            return Err(CatalogError::InvalidRequest {
                message: format!("a compact export's zstd level must be 1 to 22, not {level}"),
            });
        }
        if let Some(parent) = output_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(io_unavailable("create export snapshot output directory"))?;
        }
        // A compact export packs a block-format snapshot written beside its output first.
        let partial = compact_level.map(|_| Unpublished {
            path: partial_path(output_path),
            published: false,
        });
        let block_output = partial
            .as_ref()
            .map_or(output_path, |partial| &partial.path);

        let (bytes, package_count, map_count, compacted_delta, fingerprint, source) =
            if manifest.delta_snapshot.is_none() {
                let source_path = self.directory.join(&manifest.physical_snapshot);
                let verified = Snapshot::open(&source_path, SnapshotCheck::Stored)?;
                let fp = format!("{:016x}", verified.fingerprint());
                let packages = verified.header.packages;
                let maps = verified.header.maps;
                drop(verified);

                if compact_level.is_some() {
                    (0, packages, maps, false, fp, source_path)
                } else {
                    let copied = copy_file_atomic(&source_path, output_path)?;
                    (copied, packages, maps, false, fp, source_path)
                }
            } else {
                self.load()?;
                let cached = self.committed.borrow();
                let committed = cached
                    .as_ref()
                    .ok_or_else(|| corrupt("binary Catalog snapshot is not loaded"))?;
                let mut dictionary = None;
                let mut delta_remap = None;
                shared_dictionary(
                    &mut dictionary,
                    &mut delta_remap,
                    WriteMode::Full,
                    Some(committed),
                )?;
                let carry = Carry::AllExcept(Vec::new());
                let source = Staging::kept_source(
                    &carry,
                    WriteMode::Full,
                    delta_remap.as_deref(),
                    dictionary.as_ref(),
                    Some(committed),
                );
                let mut builder = SnapshotBuilder::new(WriteMode::Full);
                let mut cursor = KeptCursor::default();
                builder.copy_kept(&source, &mut cursor, None)?;
                drop(cursor);
                let prior = mode_prior(WriteMode::Full, Some(committed));

                let atomic = AtomicWriteFile::open(block_output)
                    .map_err(io_unavailable("create atomic export snapshot"))?;
                let file = atomic
                    .as_file()
                    .try_clone()
                    .map_err(io_unavailable("clone atomic export snapshot handle"))?;
                let (_rows, header) =
                    builder.finish(file, dictionary, prior, &Tombstones::default())?;
                atomic
                    .commit()
                    .map_err(io_unavailable("commit atomic export snapshot"))?;
                verify_written(block_output, &header)?;

                let bytes = header.file_len()?;
                let fp = format!("{:016x}", checksum(&header.encode()));
                (
                    bytes,
                    header.packages,
                    header.maps,
                    true,
                    fp,
                    block_output.to_path_buf(),
                )
            };
        let bytes = match compact_level {
            Some(level) => {
                let atomic = AtomicWriteFile::open(output_path)
                    .map_err(io_unavailable("create the compact export"))?;
                let mut file = atomic
                    .as_file()
                    .try_clone()
                    .map_err(io_unavailable("clone the compact export handle"))?;
                let bytes = transfer::pack(&source, &mut file, level)?;
                atomic
                    .commit()
                    .map_err(io_unavailable("commit the compact export"))?;
                bytes
            }
            None => bytes,
        };
        drop(partial);

        Ok(SnapshotExportReport {
            output_path: output_path.to_string_lossy().replace('\\', "/"),
            bytes,
            package_count,
            map_count,
            generation: manifest.summary.generation,
            profile_version: manifest.summary.index_profile,
            format_version: SNAPSHOT_SCHEMA_VERSION,
            compacted_delta,
            fingerprint,
            compact_level,
        })
    }

    /// Validates a portable base `.catalog` snapshot, or a compact transfer file (unpacked into the
    /// block format), and atomically installs it into `cache_root` under `project_id` with a fresh
    /// local manifest (`change_journal: None`, `delta_snapshot: None`).
    ///
    /// Refuses to overwrite an existing committed generation unless `force` is `true`.
    pub(crate) fn seed_snapshot(
        cache_root: &Path,
        project_id: &ProjectId,
        mounts: &[MountPoint],
        snapshot_path: &Path,
        force: bool,
    ) -> Result<SnapshotSeedReport, CatalogError> {
        let mut catalog = Self::open(cache_root, project_id)?;
        let replaced_existing = catalog.manifest.is_some();
        if replaced_existing && !force {
            return Err(CatalogError::InvalidRequest {
                message: "Project Index already has a committed generation; pass --force to replace it with a seeded snapshot".to_owned(),
            });
        }
        let next_gen = Generation::new(
            catalog
                .manifest
                .as_ref()
                .map_or(1, |m| m.summary.generation + 1),
        );
        let mut installed = install_seed(&catalog.directory, next_gen, snapshot_path)?;
        let manifest = seed_manifest(
            project_id,
            mounts,
            next_gen,
            &installed,
            catalog.manifest.as_ref(),
        );
        // Once publication starts the manifest may name the file even if publishing then fails.
        installed.file.published = true;
        publish_manifest(&catalog.directory, &manifest)?;
        cleanup_retired_snapshots(&catalog.directory, &manifest);
        catalog.manifest = Some(manifest);
        *catalog.committed.borrow_mut() = None;
        *catalog.last_dependency_walk.borrow_mut() = None;

        Ok(SnapshotSeedReport {
            snapshot_path: snapshot_path.to_string_lossy().replace('\\', "/"),
            generation: next_gen.get(),
            bytes: installed.bytes,
            package_count: installed.package_count,
            map_count: installed.map_count,
            profile_version: INDEX_PROFILE_VERSION,
            completeness: installed.completeness,
            replaced_existing,
            fingerprint: installed.fingerprint,
        })
    }

    /// Installs the snapshot (or compact transfer file) at `snapshot_path` as this writer's
    /// committed generation without publishing it: queries and other writers still see the
    /// generation on disk, if any. The next commit publishes what the refresh made of it;
    /// [`BinaryCatalog::abandon_seed`] puts back the generation it replaced and removes the file.
    /// Refuses to stage over a committed generation unless `force`.
    pub(crate) fn stage_seed(
        &mut self,
        mounts: &[MountPoint],
        snapshot_path: &Path,
        force: bool,
    ) -> Result<SnapshotSeedReport, CatalogError> {
        if self.writer_lock.is_none() || self.staging.is_some() || self.pending_seed.is_some() {
            return Err(CatalogError::Unavailable {
                message: "only an idle Catalog writer can stage a seed".into(),
            });
        }
        let replaced_existing = self.manifest.is_some();
        if replaced_existing && !force {
            return Err(CatalogError::InvalidRequest {
                message: "Project Index already has a committed generation".to_owned(),
            });
        }
        let next_gen = Generation::new(
            self.manifest
                .as_ref()
                .map_or(1, |m| m.summary.generation + 1),
        );
        let installed = install_seed(&self.directory, next_gen, snapshot_path)?;
        let manifest = seed_manifest(
            &self.project_id,
            mounts,
            next_gen,
            &installed,
            self.manifest.as_ref(),
        );
        let report = SnapshotSeedReport {
            snapshot_path: snapshot_path.to_string_lossy().replace('\\', "/"),
            generation: next_gen.get(),
            bytes: installed.bytes,
            package_count: installed.package_count,
            map_count: installed.map_count,
            profile_version: INDEX_PROFILE_VERSION,
            completeness: installed.completeness.clone(),
            replaced_existing,
            fingerprint: installed.fingerprint.clone(),
        };
        self.pending_seed = Some(PendingSeed {
            replaced: self.manifest.replace(manifest),
            file: installed.file,
        });
        self.committed.take();
        self.last_dependency_walk.take();
        Ok(report)
    }

    /// Drops a seed [`BinaryCatalog::stage_seed`] installed and nothing published: the generation it
    /// replaced is this writer's again, and the installed file is removed.
    pub(crate) fn abandon_seed(&mut self) {
        if let Some(pending) = self.pending_seed.take() {
            self.staging = None;
            self.journal_plan = None;
            self.manifest = pending.replaced;
            self.committed.take();
            self.last_dependency_walk.take();
            drop(pending.file);
        }
    }

    /// Returns every live package's project-relative path in ascending alphabetical path order
    /// (optimal order for `CreateFileW` warming), without holding any writer lock.
    pub(crate) fn all_package_paths(&self) -> Result<Vec<String>, CatalogError> {
        self.load()?;
        let cached = self.committed.borrow();
        let committed = cached
            .as_ref()
            .ok_or_else(|| corrupt("binary Catalog snapshot is not loaded"))?;
        let hidden = committed.hidden();

        let mut base_paths = Vec::new();
        {
            let base = committed.base()?;
            base.load_all_chunks()?;
            let rows = base.rows()?;
            base_paths.reserve(base.header.packages as usize);
            for (chunk_idx, cell) in rows.chunks.iter().enumerate() {
                let Some(chunk) = cell.get() else {
                    return Err(corrupt("inventory chunk was not loaded"));
                };
                let base_id = chunk_idx * ROW_INDEX_INTERVAL;
                for (offset, entry) in chunk.entries.iter().enumerate() {
                    if entry.kind == EntryKind::Package && !hidden.hides(base_id + offset) {
                        base_paths.push(chunk.paths.get(offset).to_owned());
                    }
                }
            }
        }

        if let Some(delta) = &committed.delta {
            delta.load_all_chunks()?;
            let rows = delta.rows()?;
            let mut delta_paths = Vec::with_capacity(delta.header.packages as usize);
            for cell in &rows.chunks {
                let Some(chunk) = cell.get() else {
                    return Err(corrupt("delta inventory chunk was not loaded"));
                };
                for (offset, entry) in chunk.entries.iter().enumerate() {
                    if entry.kind == EntryKind::Package {
                        delta_paths.push(chunk.paths.get(offset).to_owned());
                    }
                }
            }
            if !delta_paths.is_empty() {
                let mut merged = Vec::with_capacity(base_paths.len() + delta_paths.len());
                let (mut i, mut j) = (0, 0);
                while i < base_paths.len() && j < delta_paths.len() {
                    if base_paths[i] <= delta_paths[j] {
                        merged.push(std::mem::take(&mut base_paths[i]));
                        i += 1;
                    } else {
                        merged.push(std::mem::take(&mut delta_paths[j]));
                        j += 1;
                    }
                }
                while i < base_paths.len() {
                    merged.push(std::mem::take(&mut base_paths[i]));
                    i += 1;
                }
                while j < delta_paths.len() {
                    merged.push(std::mem::take(&mut delta_paths[j]));
                    j += 1;
                }
                base_paths = merged;
            }
        }

        self.release_rows();
        Ok(base_paths)
    }
}

fn copy_file_atomic(src: &Path, dst: &Path) -> Result<u64, CatalogError> {
    let mut reader = File::open(src).map_err(io_unavailable("open source snapshot"))?;
    let mut writer =
        AtomicWriteFile::open(dst).map_err(io_unavailable("create atomic destination snapshot"))?;
    let copied = std::io::copy(&mut reader, &mut writer)
        .map_err(io_unavailable("copy binary snapshot bytes"))?;
    writer
        .commit()
        .map_err(io_unavailable("commit atomic snapshot copy"))?;
    Ok(copied)
}

/// Checks the snapshot or compact transfer file at `snapshot_path` and installs it in `directory`
/// as `generation`'s base, under a new name no manifest names yet. A transfer file is unpacked into
/// the block format first; either way the installed file is then checked as a seed is: a base
/// snapshot of this build's index profile whose every stored byte matches its checksums.
fn install_seed(
    directory: &Path,
    generation: Generation,
    snapshot_path: &Path,
) -> Result<InstalledSeed, CatalogError> {
    let name = snapshot_file_name(generation, WriteMode::Full);
    let path = directory.join(&name);
    let compact = transfer::is_transfer_file(snapshot_path)?;
    // A block-format snapshot is checked before anything is written.
    let checked = if compact {
        None
    } else {
        Some(check_seed(snapshot_path)?)
    };
    let (mut file, guard) = create_unpublished(&path)?;
    let bytes = if compact {
        transfer::unpack(snapshot_path, &mut file)?;
        drop(file);
        fs::metadata(&path)
            .map_err(io_unavailable("measure the unpacked snapshot"))?
            .len()
    } else {
        let mut reader =
            File::open(snapshot_path).map_err(io_unavailable("open source snapshot"))?;
        let copied = std::io::copy(&mut reader, &mut file)
            .map_err(io_unavailable("copy binary snapshot bytes"))?;
        file.sync_all()
            .map_err(io_unavailable("sync the installed snapshot"))?;
        drop(file);
        copied
    };
    let facts = match checked {
        Some(facts) => {
            verify_written(&path, &facts.header)?;
            facts
        }
        None => check_seed(&path)?,
    };
    Ok(InstalledSeed {
        name,
        file: guard,
        bytes,
        package_count: facts.header.packages,
        map_count: facts.header.maps,
        completeness: facts.completeness,
        inventory: facts.inventory,
        fingerprint: facts.fingerprint,
    })
}

/// What a seed's manifest says about a checked snapshot.
struct SeedFacts {
    header: SnapshotHeader,
    completeness: String,
    inventory: InventorySum,
    fingerprint: String,
}

/// Checks that the snapshot at `path` can seed: every stored byte against its checksums, a base
/// rather than a delta, and every entry read with this build's index profile.
fn check_seed(path: &Path) -> Result<SeedFacts, CatalogError> {
    let snapshot = Snapshot::open(path, SnapshotCheck::Stored)?;
    if snapshot.is_delta() {
        return Err(CatalogError::InvalidRequest {
            message: "cannot seed from a delta snapshot; export a full base snapshot instead"
                .to_owned(),
        });
    }
    snapshot.load_all_chunks()?;
    let rows = snapshot.rows()?;
    let mut walker = BundleWalker::default();
    let mut any_failure = false;
    for chunk_cell in &rows.chunks {
        let Some(chunk) = chunk_cell.get() else {
            return Err(corrupt("seeded snapshot inventory chunk was not loaded"));
        };
        for (offset, entry) in chunk.entries.iter().enumerate() {
            if let Some(profile) = entry.profile
                && profile != INDEX_PROFILE_VERSION
            {
                return Err(CatalogError::InvalidRequest {
                    message: format!(
                        "snapshot uses index profile {profile}, but this build requires profile {INDEX_PROFILE_VERSION}"
                    ),
                });
            }
            if entry.failure {
                any_failure = true;
            }
            let path = chunk.paths.get(offset);
            let package = entry.kind == EntryKind::Package;
            let stamp = (entry.size, entry.modified_nanos);
            walker.push(path, package, stamp, entry.header_data.as_ref());
        }
    }
    Ok(SeedFacts {
        header: snapshot.header.clone(),
        completeness: if any_failure {
            "partial".to_owned()
        } else {
            "complete".to_owned()
        },
        inventory: walker.finish(),
        fingerprint: format!("{:016x}", snapshot.fingerprint()),
    })
}

/// The manifest that names `installed` as `generation`, keeping `previous`'s files for readers.
fn seed_manifest(
    project_id: &ProjectId,
    mounts: &[MountPoint],
    generation: Generation,
    installed: &InstalledSeed,
    previous: Option<&Manifest>,
) -> Manifest {
    Manifest {
        manifest_schema_version: MANIFEST_SCHEMA_VERSION,
        snapshot_schema_version: SNAPSHOT_SCHEMA_VERSION,
        project_id: project_id.to_string(),
        physical_snapshot: installed.name.clone(),
        delta_snapshot: None,
        previous_snapshot: previous.map(|m| m.physical_snapshot.clone()),
        previous_delta: previous.and_then(|m| m.delta_snapshot.clone()),
        summary: ManifestSummary {
            changed_packages: installed.package_count,
            completeness: installed.completeness.clone(),
            diagnostics: Vec::new(),
            omitted_diagnostics: 0,
            generation: generation.get(),
            map_count: installed.map_count,
            package_count: installed.package_count,
            removed_packages: 0,
            mounts: mounts
                .iter()
                .map(|mount| ManifestMount {
                    name: mount.name.clone(),
                    path: mount.path.clone(),
                })
                .collect(),
            index_profile: INDEX_PROFILE_VERSION,
            inventory_sum: installed.inventory.to_hex(),
        },
        // Never carry another machine's volume-local USN journal position.
        change_journal: None,
        locally_verified: false,
    }
}

#[cfg(test)]
mod tests {
    use super::transfer::{DEFAULT_TRANSFER_LEVEL, TRANSFER_MAGIC};
    use super::*;
    use crate::direct_executor::catalog_conformance::{
        FakeScanner, completed_summary, header, package, sidecar,
    };
    use crate::direct_executor::project_index::{RefreshReach, refresh, refresh_changed_paths};
    use std::collections::{BTreeMap, BTreeSet};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ue_shed_portability_{name}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn add_pkg(
        scanner: &mut FakeScanner,
        path: &str,
        size: u64,
        mtime: u64,
        pkg_name: &str,
        classes: &[&str],
        names: &[&str],
    ) {
        let sig = package(path, size, mtime);
        scanner.entries.push(sig);
        scanner
            .entries
            .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        scanner
            .headers
            .insert(path.to_owned(), header(pkg_name, classes, names));
    }

    #[test]
    fn export_and_seed_base_and_delta_across_different_project_ids() {
        let root_a = temp_dir("cache_a");
        let root_b = temp_dir("cache_b");
        let export_file = root_a.join("exported.catalog");
        let export_compacted = root_a.join("exported_compacted.catalog");

        let project_a = project_id_for("C:/MachineA/SampleGame", IndexScope::Content);
        let project_b = project_id_for("D:/MachineB/OtherPath/SampleGame", IndexScope::Content);
        assert_ne!(project_a, project_b);

        let mut scanner = FakeScanner::default();
        add_pkg(
            &mut scanner,
            "Content/A.uasset",
            100,
            1,
            "/Game/A",
            &["/Script/Engine.StaticMesh"],
            &["StaticMesh"],
        );
        add_pkg(
            &mut scanner,
            "Content/Maps/L_Main.umap",
            200,
            1,
            "/Game/Maps/L_Main",
            &["/Script/Engine.World"],
            &["World", "StaticMesh"],
        );
        // Add extra packages so a 1-file mutation stays under delta ratio and writes a real delta.
        for n in 0..20 {
            add_pkg(
                &mut scanner,
                &format!("Content/Props/P_{n:02}.uasset"),
                128,
                1,
                &format!("/Game/Props/P_{n:02}"),
                &["/Script/Engine.StaticMesh"],
                &["PropName"],
            );
        }

        let mut cat_a = BinaryCatalog::open(&root_a, &project_a).expect("open cat A");
        let cancel = crate::cancellation::CancellationToken::new();
        refresh(
            &mut cat_a,
            &scanner,
            "C:/MachineA/SampleGame",
            &cancel,
            |_| {},
        )
        .expect("initial refresh A");

        // 1. Export base-only snapshot.
        let exp1 = cat_a
            .export_snapshot(&export_file, None)
            .expect("export base snapshot");
        assert!(!exp1.compacted_delta);
        assert_eq!(exp1.package_count, 22);
        assert_eq!(exp1.map_count, 1);

        // 2. Seed into a different project_id / cache root.
        let seeded1 = BinaryCatalog::seed_snapshot(
            &root_b,
            &project_b,
            &[MountPoint::game()],
            &export_file,
            false,
        )
        .expect("seed into B");
        assert_eq!(seeded1.generation, 1);
        assert_eq!(seeded1.package_count, 22);
        assert_eq!(seeded1.map_count, 1);
        assert!(!seeded1.replaced_existing);

        // Refusing to overwrite without --force.
        let err = BinaryCatalog::seed_snapshot(
            &root_b,
            &project_b,
            &[MountPoint::game()],
            &export_file,
            false,
        )
        .expect_err("must refuse overwrite without force");
        assert!(err.to_string().contains("--force"));

        // Immediate query on seeded B works without refreshing!
        let cat_b = BinaryCatalog::open_for_query(&root_b, &project_b).expect("open query B");
        let rx = regex::Regex::new("^StaticMesh$").expect("regex");
        let hits = cat_b.namegrep_regex(&rx).expect("namegrep on seeded B");
        assert_eq!(hits.len(), 2);
        let paths = cat_b.all_package_paths().expect("all_package_paths");
        assert_eq!(paths.len(), 22);
        assert_eq!(paths[0], "Content/A.uasset");

        // 3. Mutate A by 1 package (produces a real delta), export compacted base, and --force seed B.
        add_pkg(
            &mut scanner,
            "Content/B.uasset",
            300,
            2,
            "/Game/B",
            &["/Script/Engine.Texture2D"],
            &["Texture2D", "StaticMesh"],
        );
        refresh(
            &mut cat_a,
            &scanner,
            "C:/MachineA/SampleGame",
            &cancel,
            |_| {},
        )
        .expect("delta refresh A");
        let exp2 = cat_a
            .export_snapshot(&export_compacted, None)
            .expect("export compacted snapshot");
        assert!(exp2.compacted_delta);
        assert_eq!(exp2.package_count, 23);

        let seeded2 = BinaryCatalog::seed_snapshot(
            &root_b,
            &project_b,
            &[MountPoint::game()],
            &export_compacted,
            true,
        )
        .expect("force seed B");
        assert_eq!(seeded2.generation, 2);
        assert_eq!(seeded2.package_count, 23);
        assert!(seeded2.replaced_existing);

        let cat_b2 = BinaryCatalog::open_for_query(&root_b, &project_b).expect("open query B2");
        assert_eq!(cat_b2.namegrep_regex(&rx).expect("hits").len(), 3);
        assert!(cat_b2.committed_change_journal().is_none());

        // Subsequent refresh on B reconciles cleanly against local scanner.
        let mut cat_b_writer = BinaryCatalog::open(&root_b, &project_b).expect("open writer B");
        let events = refresh(
            &mut cat_b_writer,
            &scanner,
            "D:/MachineB/OtherPath/SampleGame",
            &cancel,
            |_| {},
        )
        .expect("refresh after seed");
        let completed = events.iter().find_map(|ev| match ev {
            crate::direct_executor::project_index::RefreshEvent::Completed { summary, .. } => {
                Some(summary)
            }
            _ => None,
        });
        assert_eq!(completed.expect("completed event").package_count, 23);

        let _ = fs::remove_dir_all(&root_a);
        let _ = fs::remove_dir_all(&root_b);
    }

    #[test]
    fn seeded_workspace_checks_unhinted_changes_before_trusting_a_watcher() {
        let cache = temp_dir("seeded_workspace");
        let snapshot = cache.join("portable.catalog");
        let source = "C:/Source";
        let target = "D:/Target";
        let id = project_id_for(target, IndexScope::Content);
        let cancel = crate::cancellation::CancellationToken::new();
        let unchanged = "Content/A.uasset";
        let edited = "Content/B.uasset";
        let mut scanner = FakeScanner::default();
        add_pkg(&mut scanner, unchanged, 10, 1, "/Game/A", &[], &["Stable"]);
        add_pkg(&mut scanner, edited, 20, 1, "/Game/B", &[], &["Old"]);
        add_pkg(
            &mut scanner,
            "Content/Gone.uasset",
            30,
            1,
            "/Game/Gone",
            &[],
            &[],
        );
        scanner.entries.push(sidecar("Content/B.uexp", 50, 1));
        let mut original =
            BinaryCatalog::open(&cache, &project_id_for(source, IndexScope::Content)).unwrap();
        refresh(&mut original, &scanner, source, &cancel, |_| {}).unwrap();
        original.export_snapshot(&snapshot, None).unwrap();
        drop(original);
        BinaryCatalog::seed_snapshot(&cache, &id, &[MountPoint::game()], &snapshot, false).unwrap();

        // Pre-upgrade seeds have neither a local verification marker nor a journal.
        let reader = BinaryCatalog::open_for_query(&cache, &id).unwrap();
        let path = reader.directory.join(MANIFEST_FILE);
        drop(reader);
        let mut manifest: serde_json::Map<String, serde_json::Value> =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        manifest.remove("locally_verified");
        fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();

        // The watcher sees A only. B has the same size but different bytes and a new
        // timestamp. Its sidecar changed too, and another package has disappeared.
        scanner.entries = vec![
            package(unchanged, 10, 1),
            package(edited, 20, 2),
            sidecar("Content/B.uexp", 50, 3),
        ];
        scanner
            .headers
            .insert(edited.into(), header("/Game/B", &[], &["New"]));
        add_pkg(
            &mut scanner,
            "Content/Added.uasset",
            12,
            4,
            "/Game/Added",
            &[],
            &[],
        );
        scanner.header_reads.set(0);
        let hinted = |catalog: &mut BinaryCatalog| {
            refresh_changed_paths(
                catalog,
                &scanner,
                target,
                &[unchanged.to_owned()],
                10,
                &cancel,
                |_| {},
            )
            .unwrap()
        };
        let mut local = BinaryCatalog::open(&cache, &id).unwrap();
        let (events, reach) = hinted(&mut local);
        let summary = completed_summary(&events);
        assert_eq!(summary.changed_packages, 2);
        assert_eq!(summary.removed_packages, 1);
        assert_eq!(scanner.header_reads.get(), 2);
        assert_eq!(
            reach,
            RefreshReach::Walked(Some("unverified_local_inventory"))
        );
        assert_eq!(
            local
                .namegrep_regex(&regex::Regex::new("^New$").unwrap())
                .unwrap()
                .len(),
            1
        );
        let mut clean = BinaryCatalog::open(&cache.join("clean"), &id).unwrap();
        let fresh = refresh(&mut clean, &scanner, target, &cancel, |_| {}).unwrap();
        assert_eq!(
            summary.inventory_digest,
            completed_summary(&fresh).inventory_digest
        );
        assert_eq!(
            local.committed_entries().unwrap(),
            clean.committed_entries().unwrap()
        );
        drop((clean, local));

        // Local verification is durable even on volumes without a journal.
        let mut reopened = BinaryCatalog::open(&cache, &id).unwrap();
        scanner.header_reads.set(0);
        assert_eq!(hinted(&mut reopened).1, RefreshReach::Targeted);
        assert_eq!(scanner.header_reads.get(), 0);
        drop(reopened);
        fs::remove_dir_all(cache).unwrap();
    }

    #[test]
    fn seeded_plugin_headers_are_checked_under_the_local_mounts() {
        let cache = temp_dir("plugin_seed");
        let snapshot = cache.join("portable.catalog");
        let source = "C:/Source";
        let target = "D:/Target";
        let scope = IndexScope::ContentAndPlugins;
        let id = project_id_for(target, scope);
        let cancel = crate::cancellation::CancellationToken::new();
        let plugin = "Plugins/Tools/Content/Asset.uasset";
        let mut scanner = FakeScanner {
            scope,
            plugin_mounts: vec![MountPoint {
                name: "/SourceTools/".into(),
                path: "Plugins/Tools/Content/".into(),
            }],
            ..FakeScanner::default()
        };
        add_pkg(&mut scanner, "Content/A.uasset", 10, 1, "/Game/A", &[], &[]);
        add_pkg(&mut scanner, plugin, 10, 1, "/Tools/Asset", &[], &[]);
        let mut original = BinaryCatalog::open(&cache, &project_id_for(source, scope)).unwrap();
        refresh(&mut original, &scanner, source, &cancel, |_| {}).unwrap();
        original.export_snapshot(&snapshot, None).unwrap();
        drop(original);

        // Same relative path and file stamp. A different descriptor maps it differently.
        scanner.plugin_mounts[0].name = "/TargetTools/".into();
        let target_dependency = PackageDependency::from_properties("/TargetTools/World".into(), 3);
        scanner.headers.get_mut(plugin).unwrap().dependencies = vec![target_dependency.clone()];
        let mounts = [MountPoint::game(), scanner.plugin_mounts[0].clone()];
        BinaryCatalog::seed_snapshot(&cache, &id, &mounts, &snapshot, false).unwrap();
        let mut local = BinaryCatalog::open(&cache, &id).unwrap();
        scanner.header_reads.set(0);
        refresh(&mut local, &scanner, target, &cancel, |_| {}).unwrap();
        assert_eq!(scanner.header_reads.get(), 1);
        let (_, evidence) = local.lookup_committed(plugin).unwrap();
        assert_eq!(evidence.unwrap().dependencies, [target_dependency]);
        refresh(&mut local, &scanner, target, &cancel, |_| {}).unwrap();
        assert_eq!(scanner.header_reads.get(), 1);
        scanner.plugin_mounts[0].name = "/RenamedTools/".into();
        refresh(&mut local, &scanner, target, &cancel, |_| {}).unwrap();
        assert_eq!(scanner.header_reads.get(), 2);
        drop(local);
        fs::remove_dir_all(cache).unwrap();
    }

    /// A seed whose manifest became visible before publishing failed keeps the base it names.
    #[test]
    fn a_seed_whose_publication_is_uncertain_keeps_the_snapshot_its_manifest_names() {
        let dir = temp_dir("uncertain_seed");
        let mut scanner = FakeScanner::default();
        add_pkg(&mut scanner, "Content/A.uasset", 10, 1, "/Game/A", &[], &[]);
        let id = project_id_for("C:/Source", IndexScope::Content);
        let mut source = BinaryCatalog::open(&dir.join("source"), &id).unwrap();
        refresh(
            &mut source,
            &scanner,
            "C:/Source",
            &crate::cancellation::CancellationToken::new(),
            |_| {},
        )
        .unwrap();
        let exported = dir.join("export.catalog");
        source.export_snapshot(&exported, None).unwrap();
        let cache = dir.join("cache");
        FAILURE_POINT.with(|point| point.set(Some("manifest_committed")));
        let result =
            BinaryCatalog::seed_snapshot(&cache, &id, &[MountPoint::game()], &exported, false);
        FAILURE_POINT.with(|point| point.set(None));
        assert!(result.is_err());
        let recovered = BinaryCatalog::open(&cache, &id).unwrap();
        assert_eq!(recovered.committed_generation(), Some(Generation::new(1)));
        assert!(recovered.quarantined_from().is_none());
        assert_eq!(recovered.all_package_paths().unwrap(), ["Content/A.uasset"]);
        drop((source, recovered));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn seed_rejects_corrupt_snapshot_file() {
        let dir = temp_dir("corrupt");
        let bad = dir.join("bad.catalog");
        fs::write(&bad, b"not a catalog").expect("write bad file");
        let project = project_id_for("C:/Sample", IndexScope::Content);
        let err = BinaryCatalog::seed_snapshot(&dir, &project, &[MountPoint::game()], &bad, true)
            .expect_err("must reject corrupt file");
        assert!(matches!(err, CatalogError::Corrupt { .. }));
        let _ = fs::remove_dir_all(&dir);
    }

    /// A project of `count` packages, every fifth with a sidecar, all modified at `stamp`.
    fn import_scanner(count: usize, stamp: u64) -> FakeScanner {
        let mut scanner = FakeScanner::default();
        for n in 0..count {
            let path = format!("Content/Props/P_{n:03}.uasset");
            scanner.entries.push(package(&path, 100 + n as u64, stamp));
            if n % 5 == 0 {
                scanner
                    .entries
                    .push(sidecar(&format!("Content/Props/P_{n:03}.uexp"), 7, stamp));
            }
            scanner.headers.insert(
                path,
                header(
                    &format!("/Game/Props/P_{n:03}"),
                    &["/Script/Engine.StaticMesh"],
                    &["PropName", &format!("Unique{n}")],
                ),
            );
        }
        scanner
            .entries
            .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        scanner
    }

    /// The scanner's files as another workspace synced them: later, and read-only.
    fn synced_copy(scanner: &FakeScanner, shift: u64) -> FakeScanner {
        let mut local = FakeScanner {
            entries: scanner.entries.clone(),
            headers: scanner.headers.clone(),
            ..FakeScanner::default()
        };
        for entry in &mut local.entries {
            entry.modified_nanos += shift;
            local.read_only.insert(entry.relative_path.clone());
        }
        local
    }

    /// Exports a Catalog built from `scanner` to `output` (compacted at `level`).
    fn export_from(
        scanner: &FakeScanner,
        cache: &Path,
        output: &Path,
        level: Option<i32>,
    ) -> SnapshotExportReport {
        let mut catalog =
            BinaryCatalog::open(cache, &project_id_for("C:/Exporter", IndexScope::Content))
                .unwrap();
        refresh(
            &mut catalog,
            scanner,
            "C:/Exporter",
            &crate::cancellation::CancellationToken::new(),
            |_| {},
        )
        .unwrap();
        catalog.export_snapshot(output, level).unwrap()
    }

    fn import_into(
        catalog: &mut BinaryCatalog,
        scanner: &FakeScanner,
        changed: &[&str],
    ) -> Result<
        Vec<crate::direct_executor::project_index::RefreshEvent>,
        crate::direct_executor::project_index::CoordinatorError,
    > {
        crate::direct_executor::project_index::import_listing_changes(
            catalog,
            scanner,
            "D:/Importer",
            &crate::direct_executor::project_import::Vouching {
                changed: crate::direct_executor::project_import::ChangedPathSet::from_paths(
                    changed.iter().copied(),
                )
                .unwrap(),
                only_read_only: true,
            },
            PROJECT_INDEX_MAX_REPORTED_CHANGES,
            &crate::cancellation::CancellationToken::new(),
            |_| {},
        )
    }

    fn directory_files(directory: &Path) -> BTreeMap<String, Vec<u8>> {
        fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .map(|path| {
                (
                    path.file_name().unwrap().to_string_lossy().into_owned(),
                    fs::read(&path).unwrap_or_default(),
                )
            })
            .collect()
    }

    fn snapshot_names(directory: &Path) -> BTreeSet<String> {
        directory_files(directory)
            .into_keys()
            .filter(|name| name.ends_with(".catalog"))
            .collect()
    }

    fn manifest_on_disk(directory: &Path) -> Option<Manifest> {
        fs::read(directory.join(MANIFEST_FILE))
            .ok()
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
    }

    /// A staged import is invisible on disk: no manifest names it until the refresh commits, and
    /// abandoning it puts back the generation it would replace (none, or a local index, kept
    /// byte for byte) and removes its file.
    #[test]
    fn an_import_publishes_nothing_until_it_commits() {
        let root = temp_dir("import_publish");
        let snapshot = root.join("export.catalog");
        let exporter = import_scanner(30, 1);
        export_from(&exporter, &root.join("exporter"), &snapshot, None);
        let local = synced_copy(&exporter, 1_000);
        let id = project_id_for("D:/Importer", IndexScope::Content);
        let cache = root.join("importer");

        let mut catalog = BinaryCatalog::open(&cache, &id).unwrap();
        let directory = catalog.directory.clone();
        let report = catalog
            .stage_seed(&[MountPoint::game()], &snapshot, false)
            .unwrap();
        assert!(!report.replaced_existing);
        assert_eq!(catalog.committed_generation(), Some(Generation::new(1)));
        assert!(
            manifest_on_disk(&directory).is_none(),
            "nothing is published"
        );
        assert!(matches!(
            BinaryCatalog::open_for_query(&cache, &id).map(|reader| reader.status()),
            Ok(CatalogStatus::Absent) | Err(_)
        ));
        assert_eq!(snapshot_names(&directory).len(), 1, "the staged seed file");
        catalog.abandon_seed();
        assert_eq!(catalog.committed_generation(), None);
        assert!(
            snapshot_names(&directory).is_empty(),
            "the seed file is removed"
        );
        assert!(manifest_on_disk(&directory).is_none());

        // Over a local index: refused without force; with force, abandoning keeps it.
        refresh(
            &mut catalog,
            &local,
            "D:/Importer",
            &crate::cancellation::CancellationToken::new(),
            |_| {},
        )
        .unwrap();
        let before = directory_files(&directory);
        let error = catalog
            .stage_seed(&[MountPoint::game()], &snapshot, false)
            .expect_err("a committed index is not replaced without force");
        assert!(matches!(error, CatalogError::InvalidRequest { .. }));
        let report = catalog
            .stage_seed(&[MountPoint::game()], &snapshot, true)
            .unwrap();
        assert!(report.replaced_existing);
        assert_eq!(report.generation, 2);
        let reader = BinaryCatalog::open_for_query(&cache, &id).unwrap();
        assert_eq!(reader.committed_generation(), Some(Generation::new(1)));
        assert!(reader.committed_inventory_is_local());
        drop(reader);
        catalog.abandon_seed();
        assert_eq!(catalog.committed_generation(), Some(Generation::new(1)));
        assert_eq!(
            directory_files(&directory),
            before,
            "the local index is untouched"
        );
        let error = import_into(&mut catalog, &local, &[]).expect_err("not a seed any more");
        assert!(matches!(
            error,
            crate::direct_executor::project_index::CoordinatorError::InvalidRequest { .. }
        ));

        // A forced import that commits replaces it; the replaced generation stays readable.
        catalog
            .stage_seed(&[MountPoint::game()], &snapshot, true)
            .unwrap();
        let events = import_into(&mut catalog, &local, &["Content/Props/P_003.uasset"]).unwrap();
        let summary = completed_summary(&events);
        assert_eq!(summary.generation, Generation::new(3));
        assert_eq!(summary.changed_packages, 1);
        let manifest = manifest_on_disk(&directory).unwrap();
        assert_eq!(manifest.summary.generation, 3);
        assert!(manifest.locally_verified);
        let named = [
            Some(manifest.physical_snapshot.clone()),
            manifest.delta_snapshot.clone(),
            manifest.previous_snapshot.clone(),
            manifest.previous_delta.clone(),
        ]
        .into_iter()
        .flatten()
        .collect::<BTreeSet<_>>();
        assert_eq!(snapshot_names(&directory), named, "no stray seed file");
        let previous = manifest.previous_snapshot.expect("the replaced generation");
        assert!(
            before.contains_key(&previous),
            "the local index it replaced"
        );
        drop(catalog);
        let reader = BinaryCatalog::open_for_query(&cache, &id).unwrap();
        assert!(reader.committed_inventory_is_local());
        drop(reader);
        let _ = fs::remove_dir_all(&root);
    }

    /// An import restamps entries, so it writes a base; one whose times already match writes the
    /// delta any refresh would, and keeps the seed as its base.
    #[test]
    fn an_import_writes_a_base_unless_only_contents_changed() {
        let root = temp_dir("import_modes");
        let snapshot = root.join("export.catalog");
        let exporter = import_scanner(40, 1);
        export_from(&exporter, &root.join("exporter"), &snapshot, None);
        let id = project_id_for("D:/Importer", IndexScope::Content);

        let mut restamped = BinaryCatalog::open(&root.join("restamped"), &id).unwrap();
        restamped
            .stage_seed(&[MountPoint::game()], &snapshot, false)
            .unwrap();
        import_into(
            &mut restamped,
            &synced_copy(&exporter, 1_000),
            &["Content/Props/P_007.uasset"],
        )
        .unwrap();
        assert!(
            !restamped.write_counts().delta,
            "restamped entries need a base"
        );

        let mut same_times = BinaryCatalog::open(&root.join("same_times"), &id).unwrap();
        let seeded = same_times
            .stage_seed(&[MountPoint::game()], &snapshot, false)
            .unwrap();
        let mut local = synced_copy(&exporter, 0);
        local
            .entries
            .iter_mut()
            .find(|entry| entry.relative_path == "Content/Props/P_007.uasset")
            .unwrap()
            .size += 1;
        let events = import_into(&mut same_times, &local, &[]).unwrap();
        assert_eq!(completed_summary(&events).changed_packages, 1);
        assert!(
            same_times.write_counts().delta,
            "one change of forty is a delta"
        );
        let manifest = manifest_on_disk(&same_times.directory).unwrap();
        assert_eq!(manifest.summary.generation, seeded.generation + 1);
        assert!(
            same_times
                .directory
                .join(&manifest.physical_snapshot)
                .is_file(),
            "the seed is the delta's base"
        );
        drop(restamped);
        drop(same_times);
        let _ = fs::remove_dir_all(&root);
    }

    /// A compact export unpacks, by seed or import, into the very snapshot the block export is,
    /// for a base and for a base with a delta, at the default level and others.
    #[test]
    fn compact_exports_unpack_to_the_block_export() {
        let root = temp_dir("compact_round_trip");
        let mut scanner = import_scanner(60, 1);
        let id = project_id_for("D:/Importer", IndexScope::Content);
        let cache = root.join("exporter");
        let mut exporter =
            BinaryCatalog::open(&cache, &project_id_for("C:/Exporter", IndexScope::Content))
                .unwrap();
        let cancel = crate::cancellation::CancellationToken::new();
        refresh(&mut exporter, &scanner, "C:/Exporter", &cancel, |_| {}).unwrap();
        let installed = |name: &str, file: &Path| {
            let mut catalog = BinaryCatalog::open(&root.join(name), &id).unwrap();
            let report = catalog
                .stage_seed(&[MountPoint::game()], file, false)
                .unwrap();
            let manifest = catalog.manifest.clone().unwrap();
            let bytes = fs::read(catalog.directory.join(&manifest.physical_snapshot)).unwrap();
            catalog.abandon_seed();
            (report, manifest.summary.inventory_sum, bytes)
        };
        for round in ["base", "delta"] {
            if round == "delta" {
                scanner.entries[3].size += 1;
                scanner.entries[3].modified_nanos += 1;
                refresh(&mut exporter, &scanner, "C:/Exporter", &cancel, |_| {}).unwrap();
                assert!(exporter.manifest.as_ref().unwrap().delta_snapshot.is_some());
            }
            let block = root.join(format!("{round}.catalog"));
            let block_report = exporter.export_snapshot(&block, None).unwrap();
            let (want, want_sum, want_bytes) = installed(&format!("{round}-block"), &block);
            assert_eq!(want_bytes, fs::read(&block).unwrap());
            for level in [1, DEFAULT_TRANSFER_LEVEL, 19] {
                let compact = root.join(format!("{round}-{level}.ueshz"));
                let report = exporter.export_snapshot(&compact, Some(level)).unwrap();
                assert_eq!(report.compact_level, Some(level));
                assert_eq!(report.bytes, fs::metadata(&compact).unwrap().len());
                assert_eq!(
                    (
                        report.fingerprint.as_str(),
                        report.package_count,
                        report.generation
                    ),
                    (
                        block_report.fingerprint.as_str(),
                        block_report.package_count,
                        block_report.generation
                    )
                );
                let (got, got_sum, got_bytes) =
                    installed(&format!("{round}-compact-{level}"), &compact);
                assert_eq!(got_bytes, want_bytes, "{round} at level {level}");
                assert_eq!(got_sum, want_sum);
                assert_eq!(got.fingerprint, want.fingerprint);
                assert_eq!(got.package_count, want.package_count);
            }
            // Seeding takes a compact file too.
            let compact = root.join(format!("{round}-{DEFAULT_TRANSFER_LEVEL}.ueshz"));
            let seeded = BinaryCatalog::seed_snapshot(
                &root.join(format!("{round}-seeded")),
                &id,
                &[MountPoint::game()],
                &compact,
                false,
            )
            .unwrap();
            assert_eq!(seeded.fingerprint, block_report.fingerprint);
        }
        assert!(matches!(
            exporter.export_snapshot(&root.join("bad.ueshz"), Some(23)),
            Err(CatalogError::InvalidRequest { .. })
        ));
        assert!(!root.join("bad.ueshz").exists());
        // No partial file is left beside the outputs.
        assert!(fs::read_dir(&root).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".partial-")
        }));
        drop(exporter);
        let _ = fs::remove_dir_all(&root);
    }

    /// A damaged compact file (truncated anywhere, a changed byte, bytes after its frame, a frame
    /// that asks for a larger window than a transfer file may use) is refused as corrupt, and
    /// nothing is left installed.
    #[test]
    fn damaged_compact_files_are_refused() {
        let root = temp_dir("compact_damage");
        let compact = root.join("export.ueshz");
        export_from(
            &import_scanner(40, 1),
            &root.join("exporter"),
            &compact,
            Some(DEFAULT_TRANSFER_LEVEL),
        );
        let good = fs::read(&compact).unwrap();
        let mut flipped = good.clone();
        let middle = good.len() / 2;
        flipped[middle] ^= 0x5a;
        let mut trailing = good.clone();
        trailing.push(0);
        let mut doubled = good.clone();
        doubled.extend_from_slice(&good[8..]);
        // A frame that declares a 1 GiB window.
        let mut wide = TRANSFER_MAGIC.to_vec();
        {
            let mut encoder = zstd::stream::write::Encoder::new(&mut wide, 3).unwrap();
            encoder.window_log(30).unwrap();
            encoder.long_distance_matching(true).unwrap();
            encoder.write_all(&vec![7; 4096]).unwrap();
            encoder.finish().unwrap();
        }
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("magic only", TRANSFER_MAGIC.to_vec()),
            ("truncated header", good[..40].to_vec()),
            ("truncated in the middle", good[..middle].to_vec()),
            ("truncated at the end", good[..good.len() - 1].to_vec()),
            ("a changed byte", flipped),
            ("a trailing byte", trailing),
            ("a second frame", doubled),
            ("a window over the limit", wide),
        ];
        let id = project_id_for("D:/Importer", IndexScope::Content);
        for (index, (what, bytes)) in cases.into_iter().enumerate() {
            let file = root.join(format!("damaged-{index}.ueshz"));
            fs::write(&file, bytes).unwrap();
            let mut catalog =
                BinaryCatalog::open(&root.join(format!("cache-{index}")), &id).unwrap();
            let error = catalog
                .stage_seed(&[MountPoint::game()], &file, false)
                .expect_err(what);
            assert!(
                matches!(error, CatalogError::Corrupt { .. }),
                "{what}: {error:?}"
            );
            assert_eq!(catalog.committed_generation(), None, "{what}");
            assert!(snapshot_names(&catalog.directory).is_empty(), "{what}");
            let seeded = BinaryCatalog::seed_snapshot(
                &root.join(format!("seed-{index}")),
                &id,
                &[MountPoint::game()],
                &file,
                false,
            );
            assert!(
                matches!(seeded, Err(CatalogError::Corrupt { .. })),
                "{what}"
            );
        }
        let _ = fs::remove_dir_all(&root);
    }
}
