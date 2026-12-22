//! Native file IO and parallel two-side execution for semantic package diff (`uasset diff`).

use std::fs;
use std::path::Path;

use regex::Regex;
use uasset_inspection::package_diff::{
    DiffSide, PackageDiff, PackageDiffOptions, PackageDiffSnapshot, diff_snapshots,
};
use uasset_parser::{PackageError, PackageErrorKind};

use super::Failure;
use crate::cancellation::CancellationToken;

/// Compiled filter and section options for [`diff_package_files`].
#[derive(Debug)]
pub(crate) struct CompiledPackageDiffOptions {
    pub class: Option<Regex>,
    pub rows: Option<Regex>,
    pub filter: Option<Regex>,
    pub include_imports: bool,
    pub include_exports: bool,
    pub include_names: bool,
    pub include_flags: bool,
}

impl Default for CompiledPackageDiffOptions {
    fn default() -> Self {
        Self {
            class: None,
            rows: None,
            filter: None,
            include_imports: true,
            include_exports: true,
            include_names: true,
            include_flags: true,
        }
    }
}

/// Computes a semantic diff between two saved `.uasset` / `.umap` files.
///
/// Reads both files (and when bytes differ, parses/decodes left and right snapshots) in parallel
/// using scoped threads so multi-megabyte maps and sequences run at ~1× single-package latency.
pub(crate) fn diff_package_files(
    left_path: &Path,
    right_path: &Path,
    left_label: &str,
    right_label: &str,
    options: &CompiledPackageDiffOptions,
    cancel: &CancellationToken,
) -> Result<PackageDiff, Failure> {
    if cancel.is_cancelled() {
        return Err(Failure::new("cancelled", "diff cancelled", true));
    }

    let (left_res, right_res) = std::thread::scope(|scope| {
        let left_handle = scope.spawn(|| read_package_bytes(left_path, DiffSide::Left));
        let right_bytes = read_package_bytes(right_path, DiffSide::Right);
        let left_bytes = left_handle.join().unwrap_or_else(|_| {
            Err(Failure::new(
                "internal",
                "left package reader thread panicked",
                false,
            ))
        });
        (left_bytes, right_bytes)
    });

    let left_bytes = left_res?;
    let right_bytes = right_res?;

    if cancel.is_cancelled() {
        return Err(Failure::new("cancelled", "diff cancelled", true));
    }

    if left_bytes == right_bytes {
        return Ok(PackageDiff::identical_bytes(
            left_label,
            right_label,
            left_bytes.len(),
        ));
    }

    let class_pred = |short: &str, full: &str| {
        options
            .class
            .as_ref()
            .is_none_or(|rx| rx.is_match(short) || rx.is_match(full))
    };
    let row_pred = |row_name: &str| options.rows.as_ref().is_none_or(|rx| rx.is_match(row_name));
    let key_pred = |key: &str| options.filter.as_ref().is_none_or(|rx| rx.is_match(key));

    let diff_opts = PackageDiffOptions {
        class_matches: options.class.as_ref().map(|_| &class_pred as _),
        row_matches: options.rows.as_ref().map(|_| &row_pred as _),
        key_matches: options.filter.as_ref().map(|_| &key_pred as _),
        include_imports: options.include_imports,
        include_exports: options.include_exports,
        include_names: options.include_names,
        include_flags: options.include_flags,
    };

    let (left_snap_res, right_snap_res) = std::thread::scope(|scope| {
        let left_handle = scope.spawn(|| {
            PackageDiffSnapshot::from_bytes(&left_bytes, &diff_opts)
                .map_err(|err| failure_from_package_error(left_path, DiffSide::Left, err))
        });
        let right_snap = PackageDiffSnapshot::from_bytes(&right_bytes, &diff_opts)
            .map_err(|err| failure_from_package_error(right_path, DiffSide::Right, err));
        let left_snap = left_handle.join().unwrap_or_else(|_| {
            Err(Failure::new(
                "internal",
                "left package decode thread panicked",
                false,
            ))
        });
        (left_snap, right_snap)
    });

    let left_snap = left_snap_res?;
    let right_snap = right_snap_res?;

    Ok(diff_snapshots(
        left_label,
        &left_snap,
        right_label,
        &right_snap,
    ))
}

fn read_package_bytes(path: &Path, side: DiffSide) -> Result<Vec<u8>, Failure> {
    let side_label = match side {
        DiffSide::Left => "left",
        DiffSide::Right => "right",
    };
    fs::read(path).map_err(|err| {
        Failure::new(
            "io",
            format!(
                "could not read {side_label} package {}: {err}",
                path.display()
            ),
            false,
        )
    })
}

fn failure_from_package_error(path: &Path, side: DiffSide, error: PackageError) -> Failure {
    let side_label = match side {
        DiffSide::Left => "left",
        DiffSide::Right => "right",
    };
    let code = match error.kind() {
        PackageErrorKind::UnsupportedFormat => "unsupported_format",
        PackageErrorKind::UnsupportedVersion => "unsupported_version",
        _ => "malformed_data",
    };
    Failure::new(
        code,
        format!(
            "could not parse {side_label} package {}: {error}",
            path.display()
        ),
        false,
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::direct_executor::query::compile_query_regex;

    #[test]
    fn diffs_identical_and_distinct_fixture_files() {
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/unreal-project/Content/Fixture");
        let dt = fixtures.join("Authoring/DT_Scalars.uasset");
        let da = fixtures.join("ParserNative/DA_Native.uasset");
        let cancel = CancellationToken::new();

        let same = diff_package_files(
            &dt,
            &dt,
            "DT_Scalars.uasset",
            "DT_Scalars.uasset",
            &CompiledPackageDiffOptions::default(),
            &cancel,
        )
        .expect("identical diff succeeds");
        assert!(same.identical_bytes);
        assert_eq!(same.total_changes, 0);

        let distinct = diff_package_files(
            &dt,
            &da,
            "DT_Scalars.uasset",
            "DA_Native.uasset",
            &CompiledPackageDiffOptions {
                filter: Some(compile_query_regex("^row:", "--filter").expect("regex")),
                include_imports: false,
                include_exports: false,
                include_names: false,
                include_flags: false,
                ..CompiledPackageDiffOptions::default()
            },
            &cancel,
        )
        .expect("filtered distinct diff succeeds");
        assert!(!distinct.identical_bytes);
        assert!(distinct.total_changes > 0);
        assert!(
            distinct
                .properties
                .iter()
                .all(|p| p.path.starts_with("row:"))
        );
    }
}
