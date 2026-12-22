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

impl BinaryCatalog {
    /// Exports the committed Project Index generation as a single, self-contained, verified base
    /// `.catalog` snapshot suitable for CI/LAN distribution and cross-machine seeding.
    ///
    /// When the live catalog has a delta over its base, base + delta are compacted cleanly into
    /// the output file without mutating the live catalog.
    pub(crate) fn export_snapshot(
        &self,
        output_path: &Path,
    ) -> Result<SnapshotExportReport, CatalogError> {
        let manifest = self
            .manifest
            .as_ref()
            .ok_or_else(|| CatalogError::Unavailable {
                message: "Project Index has no committed generation; run refresh first.".into(),
            })?;
        if let Some(parent) = output_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(io_unavailable("create export snapshot output directory"))?;
        }

        let (bytes, package_count, map_count, compacted_delta, fingerprint) =
            if manifest.delta_snapshot.is_none() {
                let source_path = self.directory.join(&manifest.physical_snapshot);
                let verified = Snapshot::open(&source_path, SnapshotCheck::Stored)?;
                let fp = format!("{:016x}", verified.fingerprint());
                let packages = verified.header.packages;
                let maps = verified.header.maps;
                drop(verified);

                let copied = copy_file_atomic(&source_path, output_path)?;
                (copied, packages, maps, false, fp)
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

                let atomic = AtomicWriteFile::open(output_path)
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
                verify_written(output_path, &header)?;

                let bytes = header.file_len()?;
                let fp = format!("{:016x}", checksum(&header.encode()));
                (bytes, header.packages, header.maps, true, fp)
            };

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
        })
    }

    /// Validates a portable base `.catalog` snapshot and atomically installs it into `cache_root`
    /// under `project_id` with a fresh local manifest (`change_journal: None`, `delta_snapshot: None`).
    ///
    /// Refuses to overwrite an existing committed generation unless `force` is `true`.
    pub(crate) fn seed_snapshot(
        cache_root: &Path,
        project_id: &ProjectId,
        mounts: &[MountPoint],
        snapshot_path: &Path,
        force: bool,
    ) -> Result<SnapshotSeedReport, CatalogError> {
        let snapshot = Snapshot::open(snapshot_path, SnapshotCheck::Stored)?;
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
        let inventory = walker.finish();
        let package_count = snapshot.header.packages;
        let map_count = snapshot.header.maps;
        let header = snapshot.header.clone();
        let fingerprint = format!("{:016x}", snapshot.fingerprint());
        let completeness = if any_failure {
            "partial".to_owned()
        } else {
            "complete".to_owned()
        };
        drop(snapshot);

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
        let dest_name = snapshot_file_name(next_gen, WriteMode::Full);
        let dest_path = catalog.directory.join(&dest_name);
        let bytes = copy_file_atomic(snapshot_path, &dest_path)?;
        verify_written(&dest_path, &header)?;

        let previous = catalog.manifest.as_ref();
        let manifest = Manifest {
            manifest_schema_version: MANIFEST_SCHEMA_VERSION,
            snapshot_schema_version: SNAPSHOT_SCHEMA_VERSION,
            project_id: project_id.to_string(),
            physical_snapshot: dest_name,
            delta_snapshot: None,
            previous_snapshot: previous.map(|m| m.physical_snapshot.clone()),
            previous_delta: previous.and_then(|m| m.delta_snapshot.clone()),
            summary: ManifestSummary {
                changed_packages: package_count,
                completeness: completeness.clone(),
                diagnostics: Vec::new(),
                omitted_diagnostics: 0,
                generation: next_gen.get(),
                map_count,
                package_count,
                removed_packages: 0,
                mounts: mounts
                    .iter()
                    .map(|mount| ManifestMount {
                        name: mount.name.clone(),
                        path: mount.path.clone(),
                    })
                    .collect(),
                index_profile: INDEX_PROFILE_VERSION,
                inventory_sum: inventory.to_hex(),
            },
            // Never carry another machine's volume-local USN journal position.
            change_journal: None,
            locally_verified: false,
        };
        publish_manifest(&catalog.directory, &manifest)?;
        cleanup_retired_snapshots(&catalog.directory, &manifest);
        catalog.manifest = Some(manifest);
        *catalog.committed.borrow_mut() = None;
        *catalog.last_dependency_walk.borrow_mut() = None;

        Ok(SnapshotSeedReport {
            snapshot_path: snapshot_path.to_string_lossy().replace('\\', "/"),
            generation: next_gen.get(),
            bytes,
            package_count,
            map_count,
            profile_version: INDEX_PROFILE_VERSION,
            completeness,
            replaced_existing,
            fingerprint,
        })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direct_executor::catalog_conformance::{
        FakeScanner, completed_summary, header, package, sidecar,
    };
    use crate::direct_executor::project_index::{RefreshReach, refresh, refresh_changed_paths};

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
            .export_snapshot(&export_file)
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
            .export_snapshot(&export_compacted)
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
        original.export_snapshot(&snapshot).unwrap();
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
        original.export_snapshot(&snapshot).unwrap();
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
}
