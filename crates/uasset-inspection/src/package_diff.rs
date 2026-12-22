//! Portable semantic diff between two saved Unreal Engine packages (`.uasset` / `.umap`).
//!
//! Compares decoded imports, exports, names, export object flags, DataTable rows, StringTable
//! entries, and UObject tagged properties keyed by package-relative object path + property path,
//! making the diff immune to export reordering and binary/padding churn.
//!
//! This module is intentionally free of filesystem access, threads, child processes, and regex
//! engines so it remains portable across native IO and WebAssembly.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use uasset_parser::Package;
use uasset_parser::asset::{AssetDecodeContext, AssetDecodeSession, DecodedAsset};
use uasset_parser::package::PackageError;
use uasset_parser::property::PropertyStream;
use uasset_parser::schema::embedded_source_model;

use crate::query::{
    PairPredicate, StrPredicate, flatten_property_stream, flatten_property_value,
    local_object_path, short_class_name,
};

pub const PACKAGE_DIFF_SCHEMA_VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Removed,
    Changed,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffSide {
    Left,
    Right,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct SetChange {
    pub kind: ChangeKind,
    pub entry: String,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct FlagChange {
    pub object_path: String,
    pub left_flags: u32,
    pub right_flags: u32,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct PropertyChange {
    pub kind: ChangeKind,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<String>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct DiffDecodeError {
    pub side: DiffSide,
    pub object_path: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct PackageDiffCounts {
    pub imports_added: usize,
    pub imports_removed: usize,
    pub exports_added: usize,
    pub exports_removed: usize,
    pub names_added: usize,
    pub names_removed: usize,
    pub flags_changed: usize,
    pub properties_added: usize,
    pub properties_removed: usize,
    pub properties_changed: usize,
    pub decode_errors: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PackageDiff {
    pub schema_version: u8,
    pub left_label: String,
    pub right_label: String,
    pub left_bytes: usize,
    pub right_bytes: usize,
    pub identical_bytes: bool,
    pub total_changes: usize,
    pub counts: PackageDiffCounts,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub imports: Vec<SetChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exports: Vec<SetChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<SetChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<FlagChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub properties: Vec<PropertyChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub decode_errors: Vec<DiffDecodeError>,
}

impl PackageDiff {
    /// Fast-path result when two package byte buffers are byte-for-byte identical.
    #[must_use]
    pub fn identical_bytes(left_label: &str, right_label: &str, byte_len: usize) -> Self {
        Self {
            schema_version: PACKAGE_DIFF_SCHEMA_VERSION,
            left_label: left_label.to_owned(),
            right_label: right_label.to_owned(),
            left_bytes: byte_len,
            right_bytes: byte_len,
            identical_bytes: true,
            total_changes: 0,
            counts: PackageDiffCounts::default(),
            imports: Vec::new(),
            exports: Vec::new(),
            names: Vec::new(),
            flags: Vec::new(),
            properties: Vec::new(),
            decode_errors: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub struct PackageDiffError {
    pub side: DiffSide,
    pub error: PackageError,
}

impl std::fmt::Display for PackageDiffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let side = match self.side {
            DiffSide::Left => "left",
            DiffSide::Right => "right",
        };
        write!(f, "{side} package parse failed: {}", self.error)
    }
}

impl std::error::Error for PackageDiffError {}

/// Filter and section toggles for [`diff_package_bytes`] and [`PackageDiffSnapshot::from_bytes`].
pub struct PackageDiffOptions<'a> {
    /// Optional filter on export `(short_class_name, full_class_path)`.
    pub class_matches: Option<PairPredicate<'a>>,
    /// Optional filter on DataTable row name.
    pub row_matches: Option<StrPredicate<'a>>,
    /// Optional filter applied to every emitted diff entry / key.
    pub key_matches: Option<StrPredicate<'a>>,
    pub include_imports: bool,
    pub include_exports: bool,
    pub include_names: bool,
    pub include_flags: bool,
}

impl Default for PackageDiffOptions<'_> {
    fn default() -> Self {
        Self {
            class_matches: None,
            row_matches: None,
            key_matches: None,
            include_imports: true,
            include_exports: true,
            include_names: true,
            include_flags: true,
        }
    }
}

/// Extracted, order-independent semantic snapshot of one package.
///
/// Native callers can build left and right snapshots in parallel before calling [`diff_snapshots`].
#[derive(Debug, Default)]
pub struct PackageDiffSnapshot {
    pub byte_len: usize,
    pub imports: HashSet<String>,
    pub exports: HashSet<String>,
    pub names: HashSet<String>,
    pub flags: HashMap<String, u32>,
    pub properties: HashMap<String, String>,
    /// Export local paths that failed to decode, keyed by local path -> error message.
    pub decode_errors: HashMap<String, String>,
    /// Property key prefix for each export that failed to decode, so the opposite side's
    /// properties on that export are not misreported as added/removed.
    unread_prefixes: Vec<String>,
}

impl PackageDiffSnapshot {
    /// Parses `bytes` and extracts a semantic snapshot according to `options`.
    pub fn from_bytes(
        bytes: &[u8],
        options: &PackageDiffOptions<'_>,
    ) -> Result<Self, PackageError> {
        let package = Package::parse(bytes)?;
        Ok(Self::from_package(&package, bytes, options))
    }

    /// Extracts a semantic snapshot from an already-parsed [`Package`] and its raw bytes.
    #[must_use]
    pub fn from_package(package: &Package, bytes: &[u8], options: &PackageDiffOptions<'_>) -> Self {
        let mut snap = Self {
            byte_len: bytes.len(),
            ..Self::default()
        };

        if options.include_imports {
            snap.imports.reserve(package.imports.len());
            for import in &package.imports {
                let class_name = short_class_name(Some(import.class_path.as_str()));
                let entry = format!("{class_name} {}", import.object_path);
                if key_passes(options, &entry) {
                    snap.imports.insert(entry);
                }
            }
        }

        if options.include_names {
            snap.names.reserve(package.names.len());
            for name in &package.names {
                if key_passes(options, name) {
                    snap.names.insert(name.clone());
                }
            }
        }

        // Determine matching exports once so exports/flags/properties stay aligned under `--class`.
        let mut selected_indices = Vec::with_capacity(package.exports.len());
        let mut datatable_count = 0usize;
        for (idx, export) in package.exports.iter().enumerate() {
            let class_path = export.class_path.as_ref().map(|p| p.as_str());
            let class_short = short_class_name(class_path);
            let class_full = class_path.unwrap_or(class_short);
            if let Some(pred) = options.class_matches
                && !pred(class_short, class_full)
            {
                continue;
            }
            if class_short == "DataTable" {
                datatable_count += 1;
            }
            let local = export_diff_path(package, idx);
            if options.include_exports {
                let entry = format!("{class_short} {local}");
                if key_passes(options, &entry) {
                    snap.exports.insert(entry);
                }
            }
            if options.include_flags && key_passes(options, &local) {
                snap.flags.insert(local.clone(), export.object_flags);
            }
            selected_indices.push((idx, local));
        }

        let context = AssetDecodeContext {
            source: bytes,
            package,
            schemas: embedded_source_model(),
            property_filter: None,
        };
        let mut decoder = AssetDecodeSession::new(&context);
        let mut scratch: Vec<(String, String)> = Vec::new();
        for (idx, local) in selected_indices {
            scratch.clear();
            let export = &package.exports[idx];
            match decoder.decode(export) {
                Ok(Some(decoded)) => {
                    flatten_for_diff(
                        package,
                        &decoded,
                        &local,
                        datatable_count > 1,
                        options.row_matches,
                        &mut scratch,
                    );
                    for (k, v) in scratch.drain(..) {
                        if key_passes(options, &k) {
                            snap.properties.insert(k, v);
                        }
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    if key_passes(options, &local) {
                        snap.decode_errors.insert(local.clone(), error.to_string());
                    }
                    snap.unread_prefixes.push(format!("{local}."));
                }
            }
        }

        snap
    }
}

/// Computes a deterministic semantic diff from two raw package byte slices.
pub fn diff_package_bytes(
    left_label: &str,
    left_bytes: &[u8],
    right_label: &str,
    right_bytes: &[u8],
    options: &PackageDiffOptions<'_>,
) -> Result<PackageDiff, PackageDiffError> {
    if left_bytes == right_bytes {
        return Ok(PackageDiff::identical_bytes(
            left_label,
            right_label,
            left_bytes.len(),
        ));
    }
    let left =
        PackageDiffSnapshot::from_bytes(left_bytes, options).map_err(|error| PackageDiffError {
            side: DiffSide::Left,
            error,
        })?;
    let right = PackageDiffSnapshot::from_bytes(right_bytes, options).map_err(|error| {
        PackageDiffError {
            side: DiffSide::Right,
            error,
        }
    })?;
    Ok(diff_snapshots(left_label, &left, right_label, &right))
}

/// Computes a deterministic semantic diff from two pre-extracted [`PackageDiffSnapshot`]s.
#[must_use]
pub fn diff_snapshots(
    left_label: &str,
    left: &PackageDiffSnapshot,
    right_label: &str,
    right: &PackageDiffSnapshot,
) -> PackageDiff {
    let mut counts = PackageDiffCounts::default();

    let (imports, imports_added, imports_removed) = diff_string_sets(&left.imports, &right.imports);
    counts.imports_added = imports_added;
    counts.imports_removed = imports_removed;

    let (exports, exports_added, exports_removed) = diff_string_sets(&left.exports, &right.exports);
    counts.exports_added = exports_added;
    counts.exports_removed = exports_removed;

    let (names, names_added, names_removed) = diff_string_sets(&left.names, &right.names);
    counts.names_added = names_added;
    counts.names_removed = names_removed;

    let mut flags = Vec::new();
    for (path, &left_flags) in &left.flags {
        if let Some(&right_flags) = right.flags.get(path)
            && left_flags != right_flags
        {
            flags.push(FlagChange {
                object_path: path.clone(),
                left_flags,
                right_flags,
            });
        }
    }
    flags.sort_unstable();
    counts.flags_changed = flags.len();

    let mut decode_errors = Vec::new();
    for (object_path, message) in &left.decode_errors {
        decode_errors.push(DiffDecodeError {
            side: DiffSide::Left,
            object_path: object_path.clone(),
            message: message.clone(),
        });
    }
    for (object_path, message) in &right.decode_errors {
        decode_errors.push(DiffDecodeError {
            side: DiffSide::Right,
            object_path: object_path.clone(),
            message: message.clone(),
        });
    }
    decode_errors.sort_unstable();
    counts.decode_errors = decode_errors.len();

    let mut properties = Vec::new();
    for (key, left_val) in &left.properties {
        if is_under_any_prefix(key, &right.unread_prefixes) {
            continue;
        }
        match right.properties.get(key) {
            None => {
                properties.push(PropertyChange {
                    kind: ChangeKind::Removed,
                    path: key.clone(),
                    left: Some(left_val.clone()),
                    right: None,
                });
                counts.properties_removed += 1;
            }
            Some(right_val) if right_val != left_val => {
                properties.push(PropertyChange {
                    kind: ChangeKind::Changed,
                    path: key.clone(),
                    left: Some(left_val.clone()),
                    right: Some(right_val.clone()),
                });
                counts.properties_changed += 1;
            }
            Some(_) => {}
        }
    }
    for (key, right_val) in &right.properties {
        if is_under_any_prefix(key, &left.unread_prefixes) {
            continue;
        }
        if !left.properties.contains_key(key) {
            properties.push(PropertyChange {
                kind: ChangeKind::Added,
                path: key.clone(),
                left: None,
                right: Some(right_val.clone()),
            });
            counts.properties_added += 1;
        }
    }
    properties.sort_unstable_by(|a, b| a.path.cmp(&b.path).then_with(|| a.kind.cmp(&b.kind)));

    let total_changes = counts.imports_added
        + counts.imports_removed
        + counts.exports_added
        + counts.exports_removed
        + counts.names_added
        + counts.names_removed
        + counts.flags_changed
        + counts.properties_added
        + counts.properties_removed
        + counts.properties_changed;

    PackageDiff {
        schema_version: PACKAGE_DIFF_SCHEMA_VERSION,
        left_label: left_label.to_owned(),
        right_label: right_label.to_owned(),
        left_bytes: left.byte_len,
        right_bytes: right.byte_len,
        identical_bytes: false,
        total_changes,
        counts,
        imports,
        exports,
        names,
        flags,
        properties,
        decode_errors,
    }
}

fn key_passes(options: &PackageDiffOptions<'_>, candidate: &str) -> bool {
    options
        .key_matches
        .is_none_or(|predicate| predicate(candidate))
}

fn is_under_any_prefix(key: &str, prefixes: &[String]) -> bool {
    prefixes.iter().any(|prefix| key.starts_with(prefix))
}

fn diff_string_sets(
    left: &HashSet<String>,
    right: &HashSet<String>,
) -> (Vec<SetChange>, usize, usize) {
    let mut changes = Vec::new();
    let mut added = 0usize;
    let mut removed = 0usize;
    for item in left {
        if !right.contains(item) {
            changes.push(SetChange {
                kind: ChangeKind::Removed,
                entry: item.clone(),
            });
            removed += 1;
        }
    }
    for item in right {
        if !left.contains(item) {
            changes.push(SetChange {
                kind: ChangeKind::Added,
                entry: item.clone(),
            });
            added += 1;
        }
    }
    changes.sort_unstable_by(|a, b| a.entry.cmp(&b.entry).then_with(|| a.kind.cmp(&b.kind)));
    (changes, added, removed)
}

fn export_diff_path(package: &Package, idx: usize) -> String {
    let export = &package.exports[idx];
    let raw = export.object_path.to_string();
    let local = local_object_path(&package.summary.package_name, &raw);
    let trimmed = local.strip_prefix("None.").unwrap_or(&local);
    if !trimmed.is_empty() {
        return trimmed.to_owned();
    }
    package
        .resolve_name(export.object_name)
        .unwrap_or_else(|| format!("Export#{}", idx + 1))
}

fn asset_property_stream(decoded: &DecodedAsset) -> Option<&PropertyStream> {
    match decoded {
        DecodedAsset::DataTable(v) => Some(&v.properties),
        DecodedAsset::CurveTable(v) => Some(&v.properties),
        DecodedAsset::StringTable(_) => None,
        DecodedAsset::DataAsset(v) => Some(&v.properties),
        DecodedAsset::UObject(v) => Some(&v.properties),
        DecodedAsset::Enum(v) => Some(&v.properties),
        DecodedAsset::Struct(v) => Some(&v.properties),
        DecodedAsset::Skeleton(v) => Some(&v.properties),
        DecodedAsset::AnimSequence(v) => Some(&v.properties),
        DecodedAsset::BlueprintGraphNode(v) => Some(&v.properties),
        DecodedAsset::Function(v) => Some(&v.object.properties),
    }
}

fn flatten_for_diff(
    package: &Package,
    decoded: &DecodedAsset,
    local_prefix: &str,
    qualify_datatable_rows: bool,
    row_matches: Option<StrPredicate<'_>>,
    out: &mut Vec<(String, String)>,
) {
    if let Some(stream) = asset_property_stream(decoded) {
        flatten_property_stream(package, stream, local_prefix, out);
    }
    match decoded {
        DecodedAsset::DataTable(dt) => {
            for row in &dt.rows {
                let row_name = package
                    .resolve_name(row.name)
                    .unwrap_or_else(|| format!("Row#{:?}", row.name.index()));
                if let Some(pred) = row_matches
                    && !pred(&row_name)
                {
                    continue;
                }
                let prefix = if qualify_datatable_rows {
                    format!("{local_prefix}.row:{row_name}")
                } else {
                    format!("row:{row_name}")
                };
                flatten_property_stream(package, &row.properties, &prefix, out);
            }
        }
        DecodedAsset::StringTable(st) => {
            if !st.namespace.is_empty() {
                out.push((format!("{local_prefix}.Namespace"), st.namespace.clone()));
            }
            for entry in &st.entries {
                out.push((
                    format!("{local_prefix}.st:{}", entry.key),
                    entry.source.clone(),
                ));
            }
        }
        DecodedAsset::UObject(obj) => {
            if let Some(native) = &obj.native_data {
                flatten_property_value(package, native, &format!("{local_prefix}.$native"), out);
            }
        }
        DecodedAsset::Struct(st) => {
            flatten_property_stream(
                package,
                &st.default_values,
                &format!("{local_prefix}.$defaults"),
                out,
            );
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT_SCALARS: &[u8] = include_bytes!(
        "../../../fixtures/unreal-project/Content/Fixture/Authoring/DT_Scalars.uasset"
    );
    const DA_NATIVE: &[u8] = include_bytes!(
        "../../../fixtures/unreal-project/Content/Fixture/ParserNative/DA_Native.uasset"
    );
    const L_CAMERA_LOAD: &[u8] = include_bytes!(
        "../../../fixtures/unreal-project/Content/Fixture/Cameras/L_CameraLoad.umap"
    );

    #[test]
    fn identical_bytes_fast_path_reports_zero_changes() {
        let diff = diff_package_bytes(
            "left.uasset",
            DT_SCALARS,
            "right.uasset",
            DT_SCALARS,
            &PackageDiffOptions::default(),
        )
        .expect("diff succeeds");
        assert!(diff.identical_bytes);
        assert_eq!(diff.total_changes, 0);
        assert_eq!(diff.left_bytes, DT_SCALARS.len());
        assert_eq!(diff.right_bytes, DT_SCALARS.len());
        assert!(diff.properties.is_empty());
    }

    #[test]
    fn identical_snapshots_report_zero_semantic_changes_even_without_byte_shortcut() {
        let left = PackageDiffSnapshot::from_bytes(L_CAMERA_LOAD, &PackageDiffOptions::default())
            .expect("left snapshot");
        let right = PackageDiffSnapshot::from_bytes(L_CAMERA_LOAD, &PackageDiffOptions::default())
            .expect("right snapshot");
        let diff = diff_snapshots("left.umap", &left, "right.umap", &right);
        assert!(!diff.identical_bytes);
        assert_eq!(diff.total_changes, 0);
        assert!(diff.imports.is_empty());
        assert!(diff.exports.is_empty());
        assert!(diff.names.is_empty());
        assert!(diff.flags.is_empty());
        assert!(diff.properties.is_empty());
    }

    #[test]
    fn diff_detects_added_removed_changed_properties_and_flags() {
        let mut left = PackageDiffSnapshot::from_bytes(DT_SCALARS, &PackageDiffOptions::default())
            .expect("left snapshot");
        let mut right = PackageDiffSnapshot::from_bytes(DT_SCALARS, &PackageDiffOptions::default())
            .expect("right snapshot");

        let some_key = left
            .properties
            .keys()
            .next()
            .cloned()
            .expect("at least one property");
        right
            .properties
            .insert(some_key.clone(), "MODIFIED_VALUE".to_owned());
        right
            .properties
            .insert("row:NewRow.Amount".to_owned(), "42".to_owned());
        left.properties
            .insert("row:DeletedRow.Amount".to_owned(), "7".to_owned());

        let flag_key = left
            .flags
            .keys()
            .next()
            .cloned()
            .expect("at least one export");
        let old_flags = left.flags[&flag_key];
        right.flags.insert(flag_key.clone(), old_flags ^ 0x4);

        let diff = diff_snapshots("left", &left, "right", &right);
        assert_eq!(diff.counts.properties_changed, 1);
        assert_eq!(diff.counts.properties_added, 1);
        assert_eq!(diff.counts.properties_removed, 1);
        assert_eq!(diff.counts.flags_changed, 1);
        assert_eq!(diff.total_changes, 4);
        assert!(
            diff.properties
                .iter()
                .any(|p| p.kind == ChangeKind::Changed && p.path == some_key)
        );
        assert!(
            diff.properties
                .iter()
                .any(|p| p.kind == ChangeKind::Added && p.path == "row:NewRow.Amount")
        );
        assert!(
            diff.properties
                .iter()
                .any(|p| p.kind == ChangeKind::Removed && p.path == "row:DeletedRow.Amount")
        );
        assert_eq!(diff.flags[0].object_path, flag_key);
    }

    #[test]
    fn diff_between_distinct_packages_respects_filters_and_section_toggles() {
        let full = diff_package_bytes(
            "DT_Scalars.uasset",
            DT_SCALARS,
            "DA_Native.uasset",
            DA_NATIVE,
            &PackageDiffOptions::default(),
        )
        .expect("diff succeeds");
        assert!(full.total_changes > 0);
        assert!(!full.imports.is_empty());
        assert!(!full.exports.is_empty());
        assert!(!full.names.is_empty());
        assert!(!full.properties.is_empty());

        let props_only = diff_package_bytes(
            "DT_Scalars.uasset",
            DT_SCALARS,
            "DA_Native.uasset",
            DA_NATIVE,
            &PackageDiffOptions {
                include_imports: false,
                include_exports: false,
                include_names: false,
                include_flags: false,
                ..PackageDiffOptions::default()
            },
        )
        .expect("props-only diff succeeds");
        assert!(props_only.imports.is_empty());
        assert!(props_only.exports.is_empty());
        assert!(props_only.names.is_empty());
        assert!(props_only.flags.is_empty());
        assert_eq!(props_only.properties, full.properties);

        let row_only_key = |k: &str| k.starts_with("row:");
        let filtered = diff_package_bytes(
            "DT_Scalars.uasset",
            DT_SCALARS,
            "DA_Native.uasset",
            DA_NATIVE,
            &PackageDiffOptions {
                key_matches: Some(&row_only_key),
                include_imports: false,
                include_exports: false,
                include_names: false,
                include_flags: false,
                ..PackageDiffOptions::default()
            },
        )
        .expect("filtered diff succeeds");
        assert!(!filtered.properties.is_empty());
        assert!(
            filtered
                .properties
                .iter()
                .all(|p| p.path.starts_with("row:"))
        );
    }

    #[test]
    fn unread_export_suppresses_bogus_property_add_remove_on_other_side() {
        let mut left = PackageDiffSnapshot::default();
        left.decode_errors
            .insert("Actor_0".to_owned(), "truncated".to_owned());
        left.unread_prefixes.push("Actor_0.".to_owned());

        let mut right = PackageDiffSnapshot::default();
        right
            .properties
            .insert("Actor_0.Health".to_owned(), "100".to_owned());
        right
            .properties
            .insert("Actor_1.Health".to_owned(), "50".to_owned());

        let diff = diff_snapshots("left", &left, "right", &right);
        assert_eq!(diff.counts.decode_errors, 1);
        assert_eq!(diff.properties.len(), 1);
        assert_eq!(diff.properties[0].path, "Actor_1.Health");
    }
}
