//! Adapter-neutral conformance for imports: a generation another workspace exported, seeded here
//! and refreshed once with what the host vouches for.
//!
//! Every scenario takes `make`, which opens an empty Catalog, and `seed`, which gives a Catalog
//! holding an exporter Catalog's committed generation as an unrefreshed seed. Like the Catalog
//! conformance suite, it names no storage.

use std::collections::BTreeSet;

use crate::cancellation::CancellationToken;

use super::catalog::{
    CatalogStatus, MountPoint, PROJECT_INDEX_MAX_REPORTED_CHANGES, QueryItem, QueryKind, item_path,
};
use super::catalog_conformance::{
    FIXTURE_PROJECT_ROOT, FakeScanner, collect_pages, completed_changes, completed_summary,
    dependency_fixture, every_page, header, package, sidecar,
};
use super::project_import::{ChangedPathSet, Vouching};
use super::project_index::{
    CatalogSnapshot, CoordinatorError, ProjectScanner, RefreshEvent, import_listing_changes,
    refresh,
};

/// How long after the exporter's sync this workspace synced: every file's modified time moves by
/// this much, as source control stamps files at sync time.
const SYNC_SHIFT: u64 = 1_000_000;

const TEXTURE: &str = "/Script/Engine.Texture2D";
const TABLE: &str = "/Script/Engine.DataTable";

/// A scanner with `scanner`'s files, headers and settings, and a header-read count of its own.
fn copy(scanner: &FakeScanner) -> FakeScanner {
    FakeScanner {
        entries: scanner.entries.clone(),
        headers: scanner.headers.clone(),
        reread: scanner.reread.clone(),
        header_reads: Default::default(),
        fail_after_header: scanner.fail_after_header.clone(),
        unstable: scanner.unstable.clone(),
        plugin_mounts: scanner.plugin_mounts.clone(),
        scope: scanner.scope,
        ignored_files: scanner.ignored_files.clone(),
        read_only: scanner.read_only.clone(),
    }
}

/// `exporter` as another workspace synced to the same revision sees it: the same files, each
/// stamped later and read-only.
fn synced(exporter: &FakeScanner) -> FakeScanner {
    let mut local = copy(exporter);
    for entry in &mut local.entries {
        entry.modified_nanos += SYNC_SHIFT;
    }
    local.read_only = local
        .entries
        .iter()
        .map(|entry| entry.relative_path.clone())
        .collect();
    local
}

/// A Catalog seeded with the generation an exporter workspace built from `exporter`.
fn exported<C: CatalogSnapshot>(
    make: &impl Fn() -> C,
    seed: &impl Fn(&C, &[MountPoint]) -> C,
    exporter: &FakeScanner,
) -> C {
    let mut catalog = make();
    refresh(
        &mut catalog,
        exporter,
        FIXTURE_PROJECT_ROOT,
        &CancellationToken::new(),
        |_| {},
    )
    .expect("exporter refresh");
    seed(&catalog, &exporter.mount_points())
}

fn vouching(changed: &[&str], only_read_only: bool) -> Vouching {
    Vouching {
        changed: ChangedPathSet::from_paths(changed.iter().copied()).expect("changed paths"),
        only_read_only,
    }
}

fn import<C: CatalogSnapshot>(
    catalog: &mut C,
    scanner: &FakeScanner,
    changed: &[&str],
    only_read_only: bool,
) -> Result<Vec<RefreshEvent>, CoordinatorError> {
    import_listing_changes(
        catalog,
        scanner,
        FIXTURE_PROJECT_ROOT,
        &vouching(changed, only_read_only),
        PROJECT_INDEX_MAX_REPORTED_CHANGES,
        &CancellationToken::new(),
        |_| {},
    )
}

fn plain_refresh<C: CatalogSnapshot>(catalog: &mut C, scanner: &FakeScanner) -> Vec<RefreshEvent> {
    refresh(
        catalog,
        scanner,
        FIXTURE_PROJECT_ROOT,
        &CancellationToken::new(),
        |_| {},
    )
    .expect("refresh")
}

fn digest<C: CatalogSnapshot>(catalog: &C) -> String {
    match catalog.status() {
        CatalogStatus::Ready { summary } => summary.inventory_digest.expect("complete digest"),
        CatalogStatus::Absent => panic!("no committed generation"),
    }
}

/// `catalog` answers exactly as an index this workspace built from `local` alone: the same digest,
/// summary counts, mounts, entries and query pages.
fn assert_matches_a_local_index<C: CatalogSnapshot>(
    catalog: &C,
    make: &impl Fn() -> C,
    local: &FakeScanner,
) {
    let mut fresh = make();
    plain_refresh(&mut fresh, &copy(local));
    assert_eq!(digest(catalog), digest(&fresh), "inventory digest");
    let (CatalogStatus::Ready { summary: got }, CatalogStatus::Ready { summary: want }) =
        (catalog.status(), fresh.status())
    else {
        panic!("both indexes are committed");
    };
    assert_eq!(
        (
            got.package_count,
            got.map_count,
            got.completeness,
            got.mounts
        ),
        (
            want.package_count,
            want.map_count,
            want.completeness,
            want.mounts
        )
    );
    assert_eq!(every_page(catalog), every_page(&fresh), "entries and pages");
}

/// After an import, a plain refresh of the same files reads nothing and reports no change.
fn assert_next_refresh_changes_nothing<C: CatalogSnapshot>(catalog: &mut C, local: &FakeScanner) {
    let scanner = copy(local);
    let events = plain_refresh(catalog, &scanner);
    let summary = completed_summary(&events);
    assert_eq!(
        (summary.changed_packages, summary.removed_packages),
        (0, 0),
        "the refresh after an import"
    );
    assert_eq!(scanner.header_reads.get(), 0);
    let changes = completed_changes(&events);
    assert!(changes.changed.is_empty() && changes.removed.is_empty());
}

fn classes_of<C: CatalogSnapshot>(catalog: &C, path: &str) -> Vec<String> {
    let generation = catalog
        .committed_generation()
        .expect("committed generation");
    collect_pages(
        catalog,
        generation,
        QueryKind::ClassPrefixes {
            values: vec![String::new()],
        },
        50,
    )
    .into_iter()
    .find(|item| item_path(item) == path)
    .map(|item| match item {
        QueryItem::Header { classes, .. } => classes,
        _ => panic!("header item expected"),
    })
    .unwrap_or_else(|| panic!("{path} is indexed"))
}

/// Packages (with their sidecars) named for what the import scenario does to them.
fn import_fixture() -> FakeScanner {
    let packages: &[(&str, &[&str])] = &[
        ("Content/Case/Mixed.uasset", &[]),
        ("Content/Gone.uasset", &[]),
        ("Content/Kept.uasset", &[]),
        ("Content/KeptBundle.uasset", &["uexp", "ubulk"]),
        ("Content/Listed.uasset", &[]),
        ("Content/Maps/L_Kept.umap", &["uexp"]),
        ("Content/Resized.uasset", &[]),
        ("Content/SidecarAdded.uasset", &[]),
        ("Content/SidecarGone.uasset", &["uexp"]),
        ("Content/SidecarListed.uasset", &["uexp"]),
        ("Content/SidecarResized.uasset", &["uexp"]),
        ("Content/Writable.uasset", &[]),
    ];
    let mut scanner = FakeScanner::default();
    for (index, (path, sidecars)) in packages.iter().enumerate() {
        let stamp = 100 + index as u64;
        scanner
            .entries
            .push(package(path, 10 + index as u64, stamp));
        for extension in *sidecars {
            let stem = path.rsplit_once('.').unwrap().0;
            scanner
                .entries
                .push(sidecar(&format!("{stem}.{extension}"), 3, stamp));
        }
        let name = format!(
            "/Game/{}",
            path.strip_prefix("Content/")
                .unwrap()
                .rsplit_once('.')
                .unwrap()
                .0
        );
        let mut evidence = header(&name, &[TEXTURE], &["Name"]);
        if path.ends_with("Kept.uasset") {
            evidence.header_data = Some(uasset_inspection::package_header::PackageHeaderData {
                package_flags: 0x0004_0000,
                gatherable_text_data_count: 1,
                gatherable_text_data_offset: 64,
                has_text_property: false,
            });
        }
        scanner.headers.insert((*path).to_owned(), evidence);
    }
    scanner
        .entries
        .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    scanner
}

fn entry_mut<'a>(
    scanner: &'a mut FakeScanner,
    path: &str,
) -> &'a mut super::catalog::PackageSignature {
    scanner
        .entries
        .iter_mut()
        .find(|entry| entry.relative_path == path)
        .unwrap_or_else(|| panic!("{path} is listed"))
}

/// An import whose files differ from the exporter's only in their modified times reads no header
/// and reports nothing, yet answers exactly as a local index does; so does the refresh after it.
pub(crate) fn an_import_carries_files_whose_times_alone_differ<C: CatalogSnapshot>(
    make: impl Fn() -> C,
    seed: impl Fn(&C, &[MountPoint]) -> C,
) {
    let exporter = import_fixture();
    let local = synced(&exporter);
    let mut catalog = exported(&make, &seed, &exporter);
    let seeded = catalog.committed_generation().expect("seed generation");
    let events = import(&mut catalog, &local, &[], true).expect("import");
    let summary = completed_summary(&events);
    assert_eq!(summary.generation, seeded.next());
    assert_eq!((summary.changed_packages, summary.removed_packages), (0, 0));
    assert_eq!(local.header_reads.get(), 0, "no header is read again");
    let changes = completed_changes(&events);
    assert_eq!(changes.base_generation, Some(seeded));
    assert!(changes.changed.is_empty() && changes.removed.is_empty());
    assert!(changes.complete);
    assert_matches_a_local_index(&catalog, &make, &local);
    assert_next_refresh_changes_nothing(&mut catalog, &local);

    // Times that match leave nothing to restamp; a listed file is read even then.
    let mut catalog = exported(&make, &seed, &exporter);
    let same = copy(&exporter);
    let summary = completed_summary(&import(&mut catalog, &same, &[], false).expect("import"));
    assert_eq!(summary.changed_packages, 0);
    assert_eq!(same.header_reads.get(), 0);
    assert_matches_a_local_index(&catalog, &make, &same);
    let mut catalog = exported(&make, &seed, &exporter);
    let same = copy(&exporter);
    let events = import(&mut catalog, &same, &["content/kept.UASSET"], false).expect("import");
    assert_eq!(completed_summary(&events).changed_packages, 1);
    assert_eq!(same.header_reads.get(), 1);
    assert_eq!(
        completed_changes(&events).changed,
        vec!["Content/Kept.uasset"]
    );
    assert_matches_a_local_index(&catalog, &make, &same);
}

/// An import reads again every file it cannot carry: listed (in any case, with either separator,
/// twice, beside paths that name nothing), resized, writable when only read-only files may be
/// carried, and new; a bundle goes with any member it cannot carry, and gone files are removed.
/// Only what it read again counts and is reported, and the result is a local index.
pub(crate) fn an_import_reads_what_it_cannot_carry<C: CatalogSnapshot>(
    make: impl Fn() -> C,
    seed: impl Fn(&C, &[MountPoint]) -> C,
) {
    let exporter = import_fixture();
    let mut local = synced(&exporter);
    entry_mut(&mut local, "Content/Resized.uasset").size += 1;
    entry_mut(&mut local, "Content/SidecarResized.uexp").size += 1;
    local.read_only.remove("Content/Writable.uasset");
    local.entries.retain(|entry| {
        entry.relative_path != "Content/Gone.uasset"
            && entry.relative_path != "Content/SidecarGone.uexp"
    });
    local
        .entries
        .push(package("Content/New.uasset", 5, 5 + SYNC_SHIFT));
    local
        .entries
        .push(sidecar("Content/SidecarAdded.ubulk", 4, 5 + SYNC_SHIFT));
    local
        .entries
        .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    local.read_only.insert("Content/New.uasset".to_owned());
    local
        .read_only
        .insert("Content/SidecarAdded.ubulk".to_owned());
    // What the files read again now hold.
    local.headers.insert(
        "Content/New.uasset".to_owned(),
        header("/Game/New", &[TEXTURE], &[]),
    );
    for path in ["Content/Listed.uasset", "Content/SidecarResized.uasset"] {
        local.headers.get_mut(path).unwrap().classes = vec![TABLE.to_owned()];
    }
    let changed = [
        "content\\case\\MIXED.UASSET",
        "Content/Listed.uasset",
        "./Content/Listed.uasset",
        "Content\\SidecarListed.uexp",
        "Content/Nowhere.uasset",
    ];

    let mut catalog = exported(&make, &seed, &exporter);
    let events = import(&mut catalog, &local, &changed, true).expect("import");
    let summary = completed_summary(&events);
    let read_again = [
        "Content/Case/Mixed.uasset",
        "Content/Listed.uasset",
        "Content/New.uasset",
        "Content/Resized.uasset",
        "Content/SidecarAdded.uasset",
        "Content/SidecarGone.uasset",
        "Content/SidecarListed.uasset",
        "Content/SidecarResized.uasset",
        "Content/Writable.uasset",
    ];
    assert_eq!(summary.changed_packages, read_again.len() as u64);
    assert_eq!(summary.removed_packages, 1);
    assert_eq!(local.header_reads.get(), read_again.len() as u64);
    let changes = completed_changes(&events);
    let mut reported = read_again
        .iter()
        .map(|path| (*path).to_owned())
        .chain(
            [
                "Content/SidecarAdded.ubulk",
                "Content/SidecarListed.uexp",
                "Content/SidecarResized.uexp",
            ]
            .map(str::to_owned),
        )
        .collect::<Vec<_>>();
    reported.sort();
    assert_eq!(changes.changed, reported);
    assert_eq!(
        changes.removed,
        vec!["Content/Gone.uasset", "Content/SidecarGone.uexp"]
    );
    assert_eq!(changes.total, (reported.len() + 2) as u64);
    for path in ["Content/Listed.uasset", "Content/SidecarResized.uasset"] {
        assert_eq!(
            classes_of(&catalog, path),
            vec![TABLE],
            "{path} was read again"
        );
    }
    assert_matches_a_local_index(&catalog, &make, &local);
    assert_next_refresh_changes_nothing(&mut catalog, &local);

    // A writable file is carried when any file may be.
    let mut catalog = exported(&make, &seed, &exporter);
    let scanner = copy(&local);
    let events = import(&mut catalog, &scanner, &changed, false).expect("import");
    assert_eq!(
        completed_summary(&events).changed_packages,
        read_again.len() as u64 - 1
    );
    assert_eq!(scanner.header_reads.get(), read_again.len() as u64 - 1);
    assert!(
        !completed_changes(&events)
            .changed
            .contains(&"Content/Writable.uasset".to_owned())
    );
    assert_matches_a_local_index(&catalog, &make, &local);
}

/// A file whose time matches the exporter's gets no pass: a writable one is read when only read-only
/// files may be carried, and a package is read when its sidecar is listed or writable.
pub(crate) fn matching_times_do_not_stand_in_for_the_hosts_word<C: CatalogSnapshot>(
    make: impl Fn() -> C,
    seed: impl Fn(&C, &[MountPoint]) -> C,
) {
    let exporter = import_fixture();
    let mut local = synced(&exporter);
    for entry in &mut local.entries {
        entry.modified_nanos -= SYNC_SHIFT;
    }
    local.read_only.remove("Content/Writable.uasset");
    local.read_only.remove("Content/KeptBundle.ubulk");
    let read_again = [
        "Content/KeptBundle.uasset",
        "Content/SidecarListed.uasset",
        "Content/Writable.uasset",
    ];
    for path in read_again {
        local.headers.get_mut(path).unwrap().classes = vec![TABLE.to_owned()];
    }
    let mut catalog = exported(&make, &seed, &exporter);
    let changed = ["Content/SidecarListed.uexp"];
    let events = import(&mut catalog, &local, &changed, true).expect("import");
    assert_eq!(completed_summary(&events).changed_packages, 3);
    assert_eq!(local.header_reads.get(), 3);
    for path in read_again {
        assert_eq!(classes_of(&catalog, path), vec![TABLE], "{path}");
    }
    assert_matches_a_local_index(&catalog, &make, &local);
    assert_next_refresh_changes_nothing(&mut catalog, &local);
}

/// An import believes the host: a file it does not list keeps the exporter's entry even when its
/// content differs, until the file next changes and a refresh reads it.
pub(crate) fn an_import_keeps_what_the_host_wrongly_vouches_for_until_it_changes<
    C: CatalogSnapshot,
>(
    make: impl Fn() -> C,
    seed: impl Fn(&C, &[MountPoint]) -> C,
) {
    let exporter = import_fixture();
    let mut local = synced(&exporter);
    local
        .headers
        .get_mut("Content/Kept.uasset")
        .unwrap()
        .classes = vec![TABLE.to_owned()];
    let mut catalog = exported(&make, &seed, &exporter);
    import(&mut catalog, &local, &[], true).expect("import");
    assert_eq!(classes_of(&catalog, "Content/Kept.uasset"), vec![TEXTURE]);
    assert_eq!(local.header_reads.get(), 0);

    entry_mut(&mut local, "Content/Kept.uasset").modified_nanos += 1;
    let scanner = copy(&local);
    let summary = completed_summary(&plain_refresh(&mut catalog, &scanner));
    assert_eq!(summary.changed_packages, 1);
    assert_eq!(classes_of(&catalog, "Content/Kept.uasset"), vec![TABLE]);
    assert_matches_a_local_index(&catalog, &make, &local);
}

fn assert_refused<C: CatalogSnapshot>(catalog: &mut C, scanner: &FakeScanner, why: &str) {
    let before = catalog.committed_generation();
    let reads = scanner.header_reads.get();
    match import(catalog, scanner, &[], false) {
        Err(CoordinatorError::InvalidRequest { message }) => {
            assert!(message.contains("seeded"), "{why}: {message}");
        }
        other => panic!("{why}: import was not refused: {other:?}"),
    }
    assert_eq!(catalog.committed_generation(), before, "{why}");
    assert_eq!(scanner.header_reads.get(), reads, "{why}");
}

/// Only a seed no refresh has committed over may carry vouched entries: an empty Catalog, a local
/// index, an imported one and a seed refreshed plainly refuse, and nothing is read or committed.
pub(crate) fn imports_are_refused_unless_the_index_is_an_unrefreshed_seed<C: CatalogSnapshot>(
    make: impl Fn() -> C,
    seed: impl Fn(&C, &[MountPoint]) -> C,
) {
    let exporter = import_fixture();
    let local = synced(&exporter);
    assert_refused(&mut make(), &local, "an empty Catalog");

    let mut built = make();
    plain_refresh(&mut built, &copy(&local));
    assert_refused(&mut built, &local, "a local index");

    let mut imported = exported(&make, &seed, &exporter);
    import(&mut imported, &local, &[], true).expect("import");
    assert_refused(&mut imported, &local, "an index already imported");

    // A plain refresh of a seed is today's refresh: every time differs, so every header is read.
    let mut refreshed = exported(&make, &seed, &exporter);
    let scanner = copy(&local);
    let summary = completed_summary(&plain_refresh(&mut refreshed, &scanner));
    assert_eq!(summary.changed_packages, summary.package_count);
    assert_eq!(scanner.header_reads.get(), summary.package_count);
    assert_refused(&mut refreshed, &local, "a seed refreshed plainly");
}

/// An import that fails or is cancelled commits nothing: the seed is still the committed
/// generation and can still be imported. (A header that cannot be read is no failure: as in any
/// refresh, the package is committed as failed and read again by the next refresh.)
pub(crate) fn a_failed_or_cancelled_import_leaves_the_seed_importable<C: CatalogSnapshot>(
    make: impl Fn() -> C,
    seed: impl Fn(&C, &[MountPoint]) -> C,
) {
    let exporter = import_fixture();
    let local = synced(&exporter);
    let mut catalog = exported(&make, &seed, &exporter);
    let seeded = catalog.committed_generation();

    // A file that keeps changing under its header read fails the whole refresh.
    let mut failing = copy(&local);
    failing.unstable.insert("Content/Listed.uasset".to_owned());
    let failed = import(&mut catalog, &failing, &["Content/Listed.uasset"], true);
    assert!(
        matches!(failed, Err(CoordinatorError::Unavailable { .. })),
        "{failed:?}"
    );
    assert_eq!(catalog.committed_generation(), seeded);
    assert!(catalog.accepts_vouched_entries());

    let cancellation = CancellationToken::new();
    let cancelled = import_listing_changes(
        &mut catalog,
        &local,
        FIXTURE_PROJECT_ROOT,
        &vouching(&["Content/Listed.uasset"], true),
        PROJECT_INDEX_MAX_REPORTED_CHANGES,
        &cancellation,
        |_| cancellation.cancel(),
    );
    assert!(
        matches!(cancelled, Err(CoordinatorError::Cancelled { .. })),
        "{cancelled:?}"
    );
    assert_eq!(catalog.committed_generation(), seeded);
    assert!(catalog.accepts_vouched_entries());

    let scanner = copy(&local);
    let summary = completed_summary(
        &import(&mut catalog, &scanner, &["Content/Listed.uasset"], true).expect("retry"),
    );
    assert_eq!(summary.changed_packages, 1);
    assert_matches_a_local_index(&catalog, &make, &local);
}

/// A seed carries no mount table a plugin's package names can be trusted with, so an import reads
/// plugin headers again, as any refresh of a seed does, without reporting them as changed.
pub(crate) fn an_import_reads_plugin_headers_again<C: CatalogSnapshot>(
    make: impl Fn() -> C,
    seed: impl Fn(&C, &[MountPoint]) -> C,
) {
    let exporter = dependency_fixture();
    let local = synced(&exporter);
    let mut catalog = exported(&make, &seed, &exporter);
    let events = import(&mut catalog, &local, &[], true).expect("import");
    let plugin_packages = local
        .entries
        .iter()
        .filter(|entry| entry.relative_path.starts_with("Plugins/"))
        .count() as u64;
    assert!(plugin_packages > 0);
    assert_eq!(local.header_reads.get(), plugin_packages);
    assert_eq!(completed_summary(&events).changed_packages, plugin_packages);
    let changes = completed_changes(&events);
    assert!(changes.changed.is_empty() && changes.removed.is_empty());
    assert_matches_a_local_index(&catalog, &make, &local);
    assert_next_refresh_changes_nothing(&mut catalog, &local);
}

/// Imports of every size of change answer as a local index does: none, one, most and all files
/// listed, with every bundle shape.
pub(crate) fn imports_of_any_size_match_a_local_index<C: CatalogSnapshot>(
    make: impl Fn() -> C,
    seed: impl Fn(&C, &[MountPoint]) -> C,
) {
    let exporter = import_fixture();
    let local = synced(&exporter);
    let paths = local
        .entries
        .iter()
        .map(|entry| entry.relative_path.clone())
        .collect::<Vec<_>>();
    let packages = local
        .entries
        .iter()
        .filter(|entry| entry.kind == super::catalog::EntryKind::Package)
        .count() as u64;
    let stems = |listed: &[String]| {
        listed
            .iter()
            .map(|path| path.rsplit_once('.').unwrap().0.to_owned())
            .collect::<BTreeSet<_>>()
    };
    for count in [0, 1, paths.len() / 2, paths.len()] {
        let listed = paths.iter().take(count).cloned().collect::<Vec<_>>();
        let mut catalog = exported(&make, &seed, &exporter);
        let scanner = copy(&local);
        let changed = listed.iter().map(String::as_str).collect::<Vec<_>>();
        let summary =
            completed_summary(&import(&mut catalog, &scanner, &changed, true).expect("import"));
        let read = local
            .entries
            .iter()
            .filter(|entry| {
                entry.kind == super::catalog::EntryKind::Package
                    && stems(&listed).contains(entry.relative_path.rsplit_once('.').unwrap().0)
            })
            .count() as u64;
        assert_eq!(summary.changed_packages, read, "{count} listed");
        assert_eq!(scanner.header_reads.get(), read, "{count} listed");
        assert!(read <= packages);
        assert_matches_a_local_index(&catalog, &make, &local);
        assert_next_refresh_changes_nothing(&mut catalog, &local);
    }
}

macro_rules! import_conformance_tests {
    ($module:ident, $make:expr, $seed:expr) => {
        mod $module {
            #[allow(unused_imports)]
            use super::*;
            use crate::direct_executor::import_conformance as conformance;

            #[test]
            fn an_import_carries_files_whose_times_alone_differ() {
                conformance::an_import_carries_files_whose_times_alone_differ($make, $seed);
            }

            #[test]
            fn an_import_reads_what_it_cannot_carry() {
                conformance::an_import_reads_what_it_cannot_carry($make, $seed);
            }

            #[test]
            fn matching_times_do_not_stand_in_for_the_hosts_word() {
                conformance::matching_times_do_not_stand_in_for_the_hosts_word($make, $seed);
            }

            #[test]
            fn an_import_keeps_what_the_host_wrongly_vouches_for_until_it_changes() {
                conformance::an_import_keeps_what_the_host_wrongly_vouches_for_until_it_changes(
                    $make, $seed,
                );
            }

            #[test]
            fn imports_are_refused_unless_the_index_is_an_unrefreshed_seed() {
                conformance::imports_are_refused_unless_the_index_is_an_unrefreshed_seed(
                    $make, $seed,
                );
            }

            #[test]
            fn a_failed_or_cancelled_import_leaves_the_seed_importable() {
                conformance::a_failed_or_cancelled_import_leaves_the_seed_importable($make, $seed);
            }

            #[test]
            fn an_import_reads_plugin_headers_again() {
                conformance::an_import_reads_plugin_headers_again($make, $seed);
            }

            #[test]
            fn imports_of_any_size_match_a_local_index() {
                conformance::imports_of_any_size_match_a_local_index($make, $seed);
            }
        }
    };
}

pub(crate) use import_conformance_tests;
