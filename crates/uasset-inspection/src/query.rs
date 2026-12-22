//! Portable package summary, name-table, export-filtered property query, and DataTable row query
//! projections over decoded Unreal Engine packages.
//!
//! This module is intentionally free of filesystem access, threads, and regex engines so it
//! remains portable across native IO and WebAssembly. Native callers supply compiled matchers
//! and perform header-first file skipping before passing bytes here.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use serde::Serialize;
use uasset_parser::Package;
use uasset_parser::archive::NameRef;
use uasset_parser::asset::{
    AssetDecodeContext, AssetDecodeSession, DecodedAsset, PropertyDecodeFilter,
};
use uasset_parser::package::{Export, PackageError, PackageIndex};
use uasset_parser::property::{
    PropertyRecord, PropertyStream, PropertyValue, RangeBoundKind, TextHistory, TextValue,
};
use uasset_parser::schema::embedded_source_model;

pub const QUERY_SCHEMA_VERSION: u8 = 1;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PackageVersionInfo {
    pub legacy_file: i32,
    pub legacy_ue3: Option<i32>,
    pub ue4: i32,
    pub ue5: i32,
    pub licensee: i32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ImportSummary {
    pub index: i32,
    pub class_path: String,
    pub object_path: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ExportSummary {
    pub index: usize,
    pub name: String,
    pub object_path: String,
    pub local_path: String,
    pub class_path: Option<String>,
    pub class_name: String,
    pub outer_path: Option<String>,
    pub object_flags: u32,
    pub serial_offset: u64,
    pub serial_size: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PackageInfo {
    pub schema_version: u8,
    pub path: String,
    pub package_name: String,
    pub version: PackageVersionInfo,
    pub package_flags: u32,
    pub total_header_size: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub localization_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_localization_namespace: Option<String>,
    pub name_count: usize,
    pub soft_object_paths: Vec<String>,
    pub imports: Vec<ImportSummary>,
    pub exports: Vec<ExportSummary>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PackageNameEntry {
    pub index: usize,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct KeyValueField {
    pub path: String,
    pub value: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct QueriedExport {
    pub index: usize,
    pub name: String,
    pub object_path: String,
    pub local_path: String,
    pub class_path: Option<String>,
    pub class_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outer_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_component: Option<String>,
    pub properties: Vec<KeyValueField>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub child_properties: Vec<KeyValueField>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decode_error: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct QueriedDataTableRow {
    pub name: String,
    pub fields: Vec<KeyValueField>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct QueriedDataTable {
    pub export_index: usize,
    pub object_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_struct: Option<String>,
    pub total_rows: usize,
    pub rows: Vec<QueriedDataTableRow>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoundingBox2D {
    pub min_x: f64,
    pub max_x: f64,
    pub min_y: f64,
    pub max_y: f64,
}

impl BoundingBox2D {
    #[must_use]
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.min_x && x <= self.max_x && y >= self.min_y && y <= self.max_y
    }
}

/// Predicate over a single string value (e.g. a row name or property value).
pub type StrPredicate<'a> = &'a (dyn Fn(&str) -> bool + Sync);

/// Predicate over a `(short_name, full_path)` pair (e.g. class name vs class path).
pub type PairPredicate<'a> = &'a (dyn Fn(&str, &str) -> bool + Sync);

/// Predicate over one flattened `(path, value)` field.
pub struct WhereClause<'a> {
    pub path_pattern: &'a str,
    pub value_matches: StrPredicate<'a>,
}

/// Export header filter evaluated before decoding any export payload.
#[derive(Default)]
pub struct ExportHeaderFilter<'a> {
    pub class_matches: Option<PairPredicate<'a>>,
    pub name_matches: Option<PairPredicate<'a>>,
    pub outer_matches: Option<PairPredicate<'a>>,
    pub outer_class_matches: Option<PairPredicate<'a>>,
}

pub struct ExportQueryOptions<'a> {
    pub root_only: bool,
    pub include_all_properties: bool,
    pub fields: &'a [String],
    pub child_fields: &'a [String],
    pub where_clauses: &'a [WhereClause<'a>],
    pub bounds_xy: Option<BoundingBox2D>,
}

impl Default for ExportQueryOptions<'_> {
    fn default() -> Self {
        Self {
            root_only: false,
            include_all_properties: true,
            fields: &[],
            child_fields: &[],
            where_clauses: &[],
            bounds_xy: None,
        }
    }
}

impl ExportQueryOptions<'_> {
    /// Returns `false` when the query can be answered solely from the package header
    /// without reading or decoding any export body.
    #[must_use]
    pub fn needs_body_decode(&self) -> bool {
        self.include_all_properties
            || !self.fields.is_empty()
            || !self.child_fields.is_empty()
            || !self.where_clauses.is_empty()
            || self.bounds_xy.is_some()
            || self.root_only
    }
}

#[derive(Default)]
pub struct DataTableQueryOptions<'a> {
    pub row_matches: Option<StrPredicate<'a>>,
    pub fields: &'a [String],
    pub where_clauses: &'a [WhereClause<'a>],
}

/// Short class name after the last `.` (or full string when unqualified).
#[must_use]
pub fn short_class_name(class_path: Option<&str>) -> &str {
    match class_path {
        Some(path) => path.rsplit('.').next().unwrap_or(path),
        None => "Class",
    }
}

/// Object path stripped of the package prefix (e.g. `PersistentLevel.PlayerStart_0`).
#[must_use]
pub fn local_object_path(package_name: &str, object_path: &str) -> String {
    let mut rest = object_path;
    if !package_name.is_empty()
        && package_name != "None"
        && let Some(stripped) = rest.strip_prefix(package_name)
    {
        rest = stripped.strip_prefix('.').unwrap_or(stripped);
    }
    if let Some((_, after_colon)) = rest.split_once(':') {
        return after_colon.to_owned();
    }
    rest.to_owned()
}

/// Extracts the leading top-level property name before `.`, `[`, or `{`.
#[must_use]
pub fn top_level_property_name(path: &str) -> &str {
    let end = path.find(['.', '[', '{']).unwrap_or(path.len());
    &path[..end]
}

/// Matches a flattened property path against a user pattern with dot segments, `[idx]`, `{key}`,
/// and `*` wildcards (matching any single array index or map key).
///
/// A pattern like `RelativeLocation` matches both `RelativeLocation` and `RelativeLocation.X`
/// (prefix boundary at `.`, `[`, or `{`) so `--fields StructProp` includes nested fields.
#[must_use]
pub fn path_matches(path: &str, pattern: &str) -> bool {
    if pattern == "*" || path.eq_ignore_ascii_case(pattern) {
        return true;
    }
    let path_tokens = tokenize_path(path);
    let pat_tokens = tokenize_path(pattern);
    if pat_tokens.is_empty() || path_tokens.len() < pat_tokens.len() {
        return false;
    }
    for (p_tok, pat_tok) in path_tokens.iter().zip(pat_tokens.iter()) {
        if !token_matches(p_tok, pat_tok) {
            return false;
        }
    }
    true
}

/// Exact-length path match (with `*` wildcards), used for `--where` leaf or composite predicates.
#[must_use]
pub fn path_matches_exact(path: &str, pattern: &str) -> bool {
    if pattern == "*" || path.eq_ignore_ascii_case(pattern) {
        return true;
    }
    let path_tokens = tokenize_path(path);
    let pat_tokens = tokenize_path(pattern);
    if pat_tokens.len() != path_tokens.len() {
        return false;
    }
    path_tokens
        .iter()
        .zip(pat_tokens.iter())
        .all(|(p_tok, pat_tok)| token_matches(p_tok, pat_tok))
}

#[derive(Debug, Eq, PartialEq)]
enum PathToken<'a> {
    Field(&'a str),
    Index(&'a str),
    Key(&'a str),
}

fn tokenize_path(input: &str) -> Vec<PathToken<'_>> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'.' => i += 1,
            b'[' => {
                let start = i + 1;
                let end = input[start..]
                    .find(']')
                    .map_or(bytes.len(), |rel| start + rel);
                tokens.push(PathToken::Index(&input[start..end]));
                i = (end + 1).min(bytes.len());
            }
            b'{' => {
                let start = i + 1;
                let end = input[start..]
                    .find('}')
                    .map_or(bytes.len(), |rel| start + rel);
                tokens.push(PathToken::Key(&input[start..end]));
                i = (end + 1).min(bytes.len());
            }
            _ => {
                let start = i;
                while i < bytes.len() && !matches!(bytes[i], b'.' | b'[' | b'{') {
                    i += 1;
                }
                if start < i {
                    tokens.push(PathToken::Field(&input[start..i]));
                }
            }
        }
    }
    tokens
}

fn token_matches(actual: &PathToken<'_>, pattern: &PathToken<'_>) -> bool {
    match (actual, pattern) {
        (PathToken::Field(a), PathToken::Field(p)) => *p == "*" || a.eq_ignore_ascii_case(p),
        (PathToken::Index(a), PathToken::Index(p)) => *p == "*" || a.eq_ignore_ascii_case(p),
        (PathToken::Key(a), PathToken::Key(p)) => *p == "*" || a.eq_ignore_ascii_case(p),
        (_, PathToken::Field("*")) => true,
        _ => false,
    }
}

/// Parses package header/metadata into a compact [`PackageInfo`].
pub fn inspect_package_info(path: &str, bytes: &[u8]) -> Result<PackageInfo, PackageError> {
    let package = Package::parse(bytes)?;
    Ok(package_info_from_package(path, &package, Some(bytes)))
}

/// Builds [`PackageInfo`] from an already-parsed header-only or full [`Package`].
#[must_use]
pub fn package_info_from_package(
    path: &str,
    package: &Package,
    full_bytes: Option<&[u8]>,
) -> PackageInfo {
    let package_localization_namespace = full_bytes.and_then(|bytes| {
        package
            .read_metadata(bytes)
            .ok()
            .flatten()
            .and_then(|meta| meta.root.get("PackageLocalizationNamespace").cloned())
    });

    let imports = package
        .imports
        .iter()
        .enumerate()
        .map(|(i, import)| ImportSummary {
            index: -(i as i32 + 1),
            class_path: import.class_path.to_string(),
            object_path: import.object_path.to_string(),
        })
        .collect();

    let exports = package
        .exports
        .iter()
        .enumerate()
        .map(|(i, export)| export_summary(package, i, export))
        .collect();

    let v = &package.summary.versions;
    PackageInfo {
        schema_version: QUERY_SCHEMA_VERSION,
        path: path.to_owned(),
        package_name: package.summary.package_name.clone(),
        version: PackageVersionInfo {
            legacy_file: v.legacy_file_version,
            legacy_ue3: v.legacy_ue3,
            ue4: v.ue4,
            ue5: v.ue5,
            licensee: v.licensee,
        },
        package_flags: v.package_flags.bits(),
        total_header_size: package.summary.total_header_size,
        localization_id: package.summary.localization_id.clone(),
        package_localization_namespace,
        name_count: package.names.len(),
        soft_object_paths: package.soft_object_paths.clone(),
        imports,
        exports,
    }
}

fn export_summary(package: &Package, index: usize, export: &Export) -> ExportSummary {
    let name = package
        .resolve_name(export.object_name)
        .unwrap_or_else(|| format!("Name#{:?}", export.object_name.index()));
    let object_path = export.object_path.to_string();
    let local_path = local_object_path(&package.summary.package_name, &object_path);
    let class_path = export.class_path.as_ref().map(ToString::to_string);
    let class_name = short_class_name(class_path.as_deref()).to_owned();
    let outer_path = if matches!(export.outer_index, PackageIndex::Null) {
        None
    } else {
        package
            .resolve_index_str(export.outer_index)
            .map(ToOwned::to_owned)
    };
    ExportSummary {
        index: index + 1,
        name,
        object_path,
        local_path,
        class_path,
        class_name,
        outer_path,
        object_flags: export.object_flags,
        serial_offset: export.serial_offset.get(),
        serial_size: export.serial_size,
    }
}

/// Reads the full package name table without truncation.
pub fn inspect_package_names(bytes: &[u8]) -> Result<Vec<PackageNameEntry>, PackageError> {
    let package = Package::parse_header(bytes, bytes.len())?;
    Ok(package_names_from_package(&package))
}

#[must_use]
pub fn package_names_from_package(package: &Package) -> Vec<PackageNameEntry> {
    package
        .names
        .iter()
        .enumerate()
        .map(|(index, name)| PackageNameEntry {
            index,
            name: name.clone(),
        })
        .collect()
}

/// Evaluates header-level filters (`--class`, `--name`, `--outer`, `--outer-class`) against
/// `package.exports` without reading or decoding any export body.
///
/// Returns 0-based export indices into `package.exports`.
#[must_use]
pub fn select_matching_exports(package: &Package, filter: &ExportHeaderFilter<'_>) -> Vec<usize> {
    let mut matched = Vec::new();
    for (idx, export) in package.exports.iter().enumerate() {
        if export_matches_header(package, export, filter) {
            matched.push(idx);
        }
    }
    matched
}

fn export_matches_header(
    package: &Package,
    export: &Export,
    filter: &ExportHeaderFilter<'_>,
) -> bool {
    if let Some(check) = filter.class_matches {
        let full = export
            .class_path
            .as_ref()
            .map(uasset_parser::package::ObjectPath::as_str)
            .unwrap_or("Class");
        let short = short_class_name(Some(full));
        if !check(short, full) {
            return false;
        }
    }
    if let Some(check) = filter.name_matches {
        let name = package
            .resolve_name_cow(export.object_name)
            .unwrap_or_default();
        let full = export.object_path.as_str();
        if !check(name.as_ref(), full) {
            return false;
        }
    }
    if let Some(check) = filter.outer_matches {
        let outer_full = if matches!(export.outer_index, PackageIndex::Null) {
            ""
        } else {
            package.resolve_index_str(export.outer_index).unwrap_or("")
        };
        let outer_short = outer_full.rsplit(['.', ':']).next().unwrap_or(outer_full);
        if !check(outer_short, outer_full) {
            return false;
        }
    }
    if let Some(check) = filter.outer_class_matches {
        let outer_class_full = outer_export_class(package, export.outer_index).unwrap_or("");
        let outer_class_short = if outer_class_full.is_empty() {
            ""
        } else {
            short_class_name(Some(outer_class_full))
        };
        if !check(outer_class_short, outer_class_full) {
            return false;
        }
    }
    true
}

fn outer_export_class(package: &Package, outer_index: PackageIndex) -> Option<&str> {
    let PackageIndex::Export(export_idx) = outer_index else {
        return None;
    };
    let outer = package.exports.get(export_idx as usize)?;
    outer
        .class_path
        .as_ref()
        .map(uasset_parser::package::ObjectPath::as_str)
}

/// Property decode filter that skips top-level properties not needed by `--fields` / `--where` /
/// `--box` / `--root`, dramatically reducing decode work on large exports.
struct SelectivePropertyFilter {
    allowed_top_names: BTreeSet<String>,
}

impl SelectivePropertyFilter {
    fn from_options(options: &ExportQueryOptions<'_>) -> Option<Self> {
        if options.include_all_properties && options.fields.is_empty() {
            return None;
        }
        let mut allowed = BTreeSet::new();
        for f in options.fields {
            let root = top_level_property_name(f);
            if root == "*" || root.is_empty() {
                return None;
            }
            allowed.insert(root.to_ascii_lowercase());
        }
        for w in options.where_clauses {
            let root = top_level_property_name(w.path_pattern);
            if root == "*" || root.is_empty() {
                return None;
            }
            allowed.insert(root.to_ascii_lowercase());
        }
        if options.root_only || options.bounds_xy.is_some() {
            allowed.insert("rootcomponent".to_owned());
            allowed.insert("relativelocation".to_owned());
        }
        Some(Self {
            allowed_top_names: allowed,
        })
    }

    fn from_child_fields(
        child_fields: &[String],
        bounds_xy: Option<BoundingBox2D>,
    ) -> Option<Self> {
        let mut allowed = BTreeSet::new();
        for f in child_fields {
            let root = top_level_property_name(f);
            if root == "*" || root.is_empty() {
                return None;
            }
            allowed.insert(root.to_ascii_lowercase());
        }
        if bounds_xy.is_some() {
            allowed.insert("relativelocation".to_owned());
        }
        if allowed.is_empty() {
            return None;
        }
        Some(Self {
            allowed_top_names: allowed,
        })
    }

    fn from_datatable_options(options: &DataTableQueryOptions<'_>) -> Option<Self> {
        if options.fields.is_empty() {
            return None;
        }
        let mut allowed = BTreeSet::new();
        for f in options.fields {
            let root = top_level_property_name(f);
            if root == "*" || root.is_empty() {
                return None;
            }
            allowed.insert(root.to_ascii_lowercase());
        }
        for w in options.where_clauses {
            let root = top_level_property_name(w.path_pattern);
            if root == "*" || root.is_empty() {
                return None;
            }
            allowed.insert(root.to_ascii_lowercase());
        }
        Some(Self {
            allowed_top_names: allowed,
        })
    }
}

impl PropertyDecodeFilter for SelectivePropertyFilter {
    fn decode(&self, package: &Package, record: &PropertyRecord) -> bool {
        let Some(name) = package.resolve_name_str(record.name) else {
            return true;
        };
        self.allowed_top_names.contains(&name.to_ascii_lowercase())
    }

    fn depends_only_on_record_header(&self) -> bool {
        true
    }

    fn omit_unrequested_records(&self) -> bool {
        true
    }

    fn may_decode_tag(&self, package: &Package, name: NameRef, _top_type: NameRef) -> bool {
        let Some(raw) = package.resolve_name_str(name) else {
            return true;
        };
        self.allowed_top_names.contains(&raw.to_ascii_lowercase())
    }
}

/// Projects header-only [`QueriedExport`] rows directly from a header-parsed [`Package`]
/// without reading or decoding any export body.
#[must_use]
pub fn query_package_exports_header_only(
    package: &Package,
    selected_indices: &[usize],
) -> Vec<QueriedExport> {
    selected_indices
        .iter()
        .filter_map(|&exp_idx| {
            let export = package.exports.get(exp_idx)?;
            let summary = export_summary(package, exp_idx, export);
            Some(QueriedExport {
                index: summary.index,
                name: summary.name,
                object_path: summary.object_path,
                local_path: summary.local_path,
                class_path: summary.class_path,
                class_name: summary.class_name,
                outer_path: summary.outer_path,
                root_component: None,
                properties: Vec::new(),
                child_properties: Vec::new(),
                decode_error: None,
            })
        })
        .collect()
}

/// Decodes ONLY the header-matched exports of `package` (plus root components / direct child
/// subobjects when requested) and applies `--where`, `--box`, `--fields`, and `--child-fields`.
#[must_use]
pub fn query_package_exports(
    package: &Package,
    bytes: &[u8],
    selected_indices: &[usize],
    options: &ExportQueryOptions<'_>,
) -> Vec<QueriedExport> {
    if selected_indices.is_empty() {
        return Vec::new();
    }
    if !options.needs_body_decode() {
        return query_package_exports_header_only(package, selected_indices);
    }

    let filter = SelectivePropertyFilter::from_options(options);
    let context = AssetDecodeContext {
        source: bytes,
        package,
        schemas: embedded_source_model(),
        property_filter: filter.as_ref().map(|f| f as &dyn PropertyDecodeFilter),
    };
    let mut decoder = AssetDecodeSession::new(&context);

    // Optional separate decoder for child subobjects (may request different property names).
    let child_filter =
        SelectivePropertyFilter::from_child_fields(options.child_fields, options.bounds_xy);
    let child_context = AssetDecodeContext {
        source: bytes,
        package,
        schemas: embedded_source_model(),
        property_filter: child_filter
            .as_ref()
            .map(|f| f as &dyn PropertyDecodeFilter),
    };
    let mut child_decoder = if !options.child_fields.is_empty() || options.bounds_xy.is_some() {
        Some(AssetDecodeSession::new(&child_context))
    } else {
        None
    };

    // Pre-index direct children per parent export only if `--child-fields` is requested.
    let children_by_outer: Vec<Vec<usize>> = if !options.child_fields.is_empty() {
        let mut map = vec![Vec::new(); package.exports.len()];
        for (idx, exp) in package.exports.iter().enumerate() {
            if let PackageIndex::Export(parent_idx) = exp.outer_index
                && (parent_idx as usize) < map.len()
            {
                map[parent_idx as usize].push(idx);
            }
        }
        map
    } else {
        Vec::new()
    };

    let mut results = Vec::new();
    for &exp_idx in selected_indices {
        let Some(export) = package.exports.get(exp_idx) else {
            continue;
        };
        let summary = export_summary(package, exp_idx, export);
        let (mut flat_props, root_comp_idx, decode_error) = match decoder.decode(export) {
            Ok(Some(decoded)) => {
                let root_idx = find_root_component_in_package(package, &decoded);
                let mut flat = Vec::new();
                flatten_decoded_asset(package, &decoded, &mut flat);
                (flat, root_idx, None)
            }
            Ok(None) => (Vec::new(), None, None),
            Err(error) => (Vec::new(), None, Some(error.message().to_owned())),
        };

        // If `--root` is requested and the matched export has a RootComponent, inspect that export instead.
        let mut target_summary = summary;
        let mut root_component_path = root_comp_idx
            .and_then(|i| package.exports.get(i))
            .map(|e| local_object_path(&package.summary.package_name, e.object_path.as_str()));
        let mut effective_decode_error = decode_error;

        if options.root_only
            && let Some(rc_idx) = root_comp_idx
            && let Some(rc_export) = package.exports.get(rc_idx)
        {
            target_summary = export_summary(package, rc_idx, rc_export);
            root_component_path = Some(target_summary.local_path.clone());
            flat_props.clear();
            match decoder.decode(rc_export) {
                Ok(Some(decoded)) => {
                    flatten_decoded_asset(package, &decoded, &mut flat_props);
                    effective_decode_error = None;
                }
                Ok(None) => {
                    effective_decode_error = None;
                }
                Err(error) => {
                    effective_decode_error = Some(error.message().to_owned());
                }
            }
        }

        // Bounding-box check (`--box`): look at RelativeLocation on self, else on RootComponent.
        if let Some(bounds) = options.bounds_xy {
            let mut loc = extract_xy_from_flat(&flat_props);
            if loc.is_none()
                && !options.root_only
                && let Some(rc_idx) = root_comp_idx
                && let Some(rc_export) = package.exports.get(rc_idx)
                && let Some(cdec) = child_decoder.as_mut()
                && let Ok(Some(rc_decoded)) = cdec.decode(rc_export)
            {
                let mut rc_flat = Vec::new();
                flatten_decoded_asset(package, &rc_decoded, &mut rc_flat);
                loc = extract_xy_from_flat(&rc_flat);
            }
            let Some((x, y)) = loc else {
                continue;
            };
            if !bounds.contains(x, y) {
                continue;
            }
        }

        // Direct subobject `--child-fields` join (formatted as `ChildName.field = value`).
        let mut child_props = Vec::new();
        if !options.child_fields.is_empty()
            && let Some(child_indices) = children_by_outer.get(exp_idx)
            && let Some(cdec) = child_decoder.as_mut()
        {
            for &c_idx in child_indices {
                let Some(child_export) = package.exports.get(c_idx) else {
                    continue;
                };
                let child_name = package
                    .resolve_name(child_export.object_name)
                    .unwrap_or_else(|| format!("Export#{c_idx}"));
                if let Ok(Some(decoded)) = cdec.decode(child_export) {
                    let mut c_flat = Vec::new();
                    flatten_decoded_asset(package, &decoded, &mut c_flat);
                    for (path, val) in c_flat {
                        if options
                            .child_fields
                            .iter()
                            .any(|pat| path_matches(&path, pat))
                        {
                            child_props.push(KeyValueField {
                                path: format!("{child_name}.{path}"),
                                value: val,
                            });
                        }
                    }
                }
            }
        }

        // Evaluate `--where` predicates against both own properties and joined child properties.
        if !where_clauses_match(options.where_clauses, &flat_props, &child_props) {
            continue;
        }

        // Project `--fields` if specified; when `include_all_properties` is false and `--fields`
        // is empty, emit only `RelativeLocation` if `--box` was requested.
        let projected_props: Vec<KeyValueField> = if !options.fields.is_empty() {
            flat_props
                .into_iter()
                .filter(|(path, _)| options.fields.iter().any(|pat| path_matches(path, pat)))
                .map(|(path, value)| KeyValueField { path, value })
                .collect()
        } else if options.include_all_properties {
            flat_props
                .into_iter()
                .map(|(path, value)| KeyValueField { path, value })
                .collect()
        } else if options.bounds_xy.is_some() {
            flat_props
                .into_iter()
                .filter(|(path, _)| path.eq_ignore_ascii_case("RelativeLocation"))
                .map(|(path, value)| KeyValueField { path, value })
                .collect()
        } else {
            Vec::new()
        };

        results.push(QueriedExport {
            index: target_summary.index,
            name: target_summary.name,
            object_path: target_summary.object_path,
            local_path: target_summary.local_path,
            class_path: target_summary.class_path,
            class_name: target_summary.class_name,
            outer_path: target_summary.outer_path,
            root_component: root_component_path,
            properties: projected_props,
            child_properties: child_props,
            decode_error: effective_decode_error,
        });
    }

    results
}

/// Queries DataTable (and CompositeDataTable) exports inside `package`.
#[must_use]
pub fn query_package_datatables(
    package: &Package,
    bytes: &[u8],
    options: &DataTableQueryOptions<'_>,
) -> Vec<QueriedDataTable> {
    let filter = SelectivePropertyFilter::from_datatable_options(options);
    let context = AssetDecodeContext {
        source: bytes,
        package,
        schemas: embedded_source_model(),
        property_filter: filter.as_ref().map(|f| f as &dyn PropertyDecodeFilter),
    };
    let mut decoder = AssetDecodeSession::new(&context);
    let mut tables = Vec::new();

    for (idx, export) in package.exports.iter().enumerate() {
        let cls = export
            .class_path
            .as_ref()
            .map(uasset_parser::package::ObjectPath::as_str)
            .unwrap_or("");
        if !cls.ends_with("DataTable") && !cls.contains("DataTable") {
            continue;
        }
        let Ok(Some(DecodedAsset::DataTable(dt))) = decoder.decode(export) else {
            continue;
        };
        let total_rows = dt.rows.len();
        let mut rows = Vec::new();
        for row in &dt.rows {
            let row_name = package
                .resolve_name(row.name)
                .unwrap_or_else(|| format!("Row#{:?}", row.name.index()));
            if let Some(check) = options.row_matches
                && !check(&row_name)
            {
                continue;
            }
            let mut flat = Vec::new();
            flatten_property_stream(package, &row.properties, "", &mut flat);
            if !where_clauses_match(options.where_clauses, &flat, &[]) {
                continue;
            }
            let fields: Vec<KeyValueField> = if options.fields.is_empty() {
                flat.into_iter()
                    .map(|(path, value)| KeyValueField { path, value })
                    .collect()
            } else {
                flat.into_iter()
                    .filter(|(path, _)| options.fields.iter().any(|pat| path_matches(path, pat)))
                    .map(|(path, value)| KeyValueField { path, value })
                    .collect()
            };
            rows.push(QueriedDataTableRow {
                name: row_name,
                fields,
            });
        }
        tables.push(QueriedDataTable {
            export_index: idx + 1,
            object_path: dt.object_path.to_string(),
            row_struct: dt.row_struct.map(|s| s.to_string()),
            total_rows,
            rows,
        });
    }

    tables
}

fn where_clauses_match(
    clauses: &[WhereClause<'_>],
    own_props: &[(String, String)],
    child_props: &[KeyValueField],
) -> bool {
    for clause in clauses {
        let mut any_match = false;
        for (path, val) in own_props {
            if (path_matches_exact(path, clause.path_pattern)
                || path_matches(path, clause.path_pattern))
                && (clause.value_matches)(val)
            {
                any_match = true;
                break;
            }
        }
        if !any_match {
            for field in child_props {
                let stripped = field
                    .path
                    .split_once('.')
                    .map_or(field.path.as_str(), |(_, rest)| rest);
                if (path_matches_exact(&field.path, clause.path_pattern)
                    || path_matches(&field.path, clause.path_pattern)
                    || path_matches_exact(stripped, clause.path_pattern))
                    && (clause.value_matches)(&field.value)
                {
                    any_match = true;
                    break;
                }
            }
        }
        if !any_match {
            return false;
        }
    }
    true
}

pub(crate) fn asset_property_stream(decoded: &DecodedAsset) -> Option<&PropertyStream> {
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

fn find_root_component_in_package(package: &Package, decoded: &DecodedAsset) -> Option<usize> {
    let stream = asset_property_stream(decoded)?;
    for record in &stream.records {
        if package
            .resolve_name_str(record.name)
            .is_some_and(|n| n.eq_ignore_ascii_case("RootComponent"))
            && let PropertyValue::ObjectRef(PackageIndex::Export(exp_idx)) = record.value
        {
            return Some(exp_idx as usize);
        }
    }
    None
}

fn extract_xy_from_flat(flat: &[(String, String)]) -> Option<(f64, f64)> {
    for (path, value) in flat {
        if path.eq_ignore_ascii_case("RelativeLocation") {
            let mut parts = value.split(',');
            let x = parts.next()?.trim().parse::<f64>().ok()?;
            let y = parts.next()?.trim().parse::<f64>().ok()?;
            return Some((x, y));
        }
    }
    None
}

/// Flattens a decoded asset's properties (plus DataTable rows or StringTable entries when present)
/// into canonical `(path, compact_value)` pairs.
pub fn flatten_decoded_asset(
    package: &Package,
    decoded: &DecodedAsset,
    out: &mut Vec<(String, String)>,
) {
    if let Some(stream) = asset_property_stream(decoded) {
        flatten_property_stream(package, stream, "", out);
    }
    match decoded {
        DecodedAsset::DataTable(dt) => {
            for row in &dt.rows {
                let row_name = package
                    .resolve_name(row.name)
                    .unwrap_or_else(|| format!("Row#{:?}", row.name.index()));
                let prefix = format!("row:{row_name}");
                flatten_property_stream(package, &row.properties, &prefix, out);
            }
        }
        DecodedAsset::StringTable(st) => {
            if !st.namespace.is_empty() {
                out.push(("Namespace".to_owned(), st.namespace.clone()));
            }
            for entry in &st.entries {
                out.push((format!("st:{}", entry.key), entry.source.clone()));
            }
        }
        DecodedAsset::UObject(obj) => {
            if let Some(native) = &obj.native_data {
                flatten_property_value(package, native, "$native", out);
            }
        }
        DecodedAsset::Struct(st) => {
            flatten_property_stream(package, &st.default_values, "$defaults", out);
        }
        _ => {}
    }
}

/// Flattens a [`PropertyStream`] into canonical `(path, compact_value)` pairs.
pub fn flatten_property_stream(
    package: &Package,
    stream: &PropertyStream,
    prefix: &str,
    out: &mut Vec<(String, String)>,
) {
    for record in &stream.records {
        let name = package
            .resolve_name(record.name)
            .unwrap_or_else(|| format!("Name#{:?}", record.name.index()));
        let key = if record.array_index > 0 {
            if prefix.is_empty() {
                format!("{name}[{}]", record.array_index)
            } else {
                format!("{prefix}.{name}[{}]", record.array_index)
            }
        } else if prefix.is_empty() {
            name
        } else {
            format!("{prefix}.{name}")
        };
        flatten_property_value(package, &record.value, &key, out);
    }
}

/// Flattens a [`PropertyValue`] recursively into canonical `(path, compact_value)` pairs.
pub fn flatten_property_value(
    package: &Package,
    value: &PropertyValue,
    prefix: &str,
    out: &mut Vec<(String, String)>,
) {
    match value {
        PropertyValue::Array(items) | PropertyValue::Set(items) => {
            if items.is_empty() {
                out.push((prefix.to_owned(), "[]".to_owned()));
            } else {
                for (i, item) in items.iter().enumerate() {
                    let child = format!("{prefix}[{i}]");
                    flatten_property_value(package, item, &child, out);
                }
            }
        }
        PropertyValue::Map(entries) => {
            if entries.is_empty() {
                out.push((prefix.to_owned(), "{}".to_owned()));
            } else {
                for entry in entries {
                    let k = format_property_value(package, &entry.key);
                    let child = format!("{prefix}{{{k}}}");
                    flatten_property_value(package, &entry.value, &child, out);
                }
            }
        }
        PropertyValue::Struct(stream) => {
            if stream.records.is_empty() {
                out.push((prefix.to_owned(), "{}".to_owned()));
            } else {
                flatten_property_stream(package, stream, prefix, out);
            }
        }
        PropertyValue::NativeStruct { fields } => {
            if fields.is_empty() {
                out.push((prefix.to_owned(), "{}".to_owned()));
            } else {
                for field in fields {
                    let child = if prefix.is_empty() {
                        field.name.to_string()
                    } else {
                        format!("{prefix}.{}", field.name)
                    };
                    flatten_property_value(package, &field.value, &child, out);
                }
            }
        }
        PropertyValue::InstancedStruct(inst) => {
            let type_str = format_package_index(package, inst.struct_type);
            if let Some(inner) = &inst.value {
                out.push((format!("{prefix}.$type"), type_str));
                flatten_property_value(package, inner, prefix, out);
            } else {
                out.push((
                    prefix.to_owned(),
                    format!("<instanced:{type_str}:{}B>", inst.payload.len()),
                ));
            }
        }
        _ => {
            out.push((prefix.to_owned(), format_property_value(package, value)));
        }
    }
}

/// Renders any [`PropertyValue`] as a compact, deterministic single-line string.
#[must_use]
pub fn format_property_value(package: &Package, value: &PropertyValue) -> String {
    match value {
        PropertyValue::Bool(b) => {
            if *b {
                "true".to_owned()
            } else {
                "false".to_owned()
            }
        }
        PropertyValue::Float(v) => format_float(f64::from(*v)),
        PropertyValue::Double(v) => format_float(*v),
        PropertyValue::Int(v) => v.to_string(),
        PropertyValue::UInt(v) => v.to_string(),
        PropertyValue::Name(n) | PropertyValue::Enum(n) => package
            .resolve_name(*n)
            .unwrap_or_else(|| format!("Name#{:?}", n.index())),
        PropertyValue::String(s) => s.clone(),
        PropertyValue::Text(t) => format_text_value(t),
        PropertyValue::Vector(v) => format!(
            "{},{},{}",
            format_float(v.x),
            format_float(v.y),
            format_float(v.z)
        ),
        PropertyValue::IntPoint(p) => format!("{},{}", p.x, p.y),
        PropertyValue::Rotator(r) => format!(
            "{},{},{}",
            format_float(r.pitch),
            format_float(r.yaw),
            format_float(r.roll)
        ),
        PropertyValue::Color(c) => format!("{},{},{},{}", c.r, c.g, c.b, c.a),
        PropertyValue::LinearColor(c) => format!(
            "{},{},{},{}",
            format_float(f64::from(c.r)),
            format_float(f64::from(c.g)),
            format_float(f64::from(c.b)),
            format_float(f64::from(c.a))
        ),
        PropertyValue::DataTableRowHandle(h) => {
            let tbl = format_package_index(package, h.table);
            let row = package
                .resolve_name(h.row_name)
                .unwrap_or_else(|| format!("Name#{:?}", h.row_name.index()));
            format!("{tbl}:{row}")
        }
        PropertyValue::DateTime(ticks) => format!("DateTime({ticks})"),
        PropertyValue::FrameRange(r) => {
            let mut s = String::new();
            match r.lower.kind {
                RangeBoundKind::Open => s.push_str("(-inf"),
                RangeBoundKind::Exclusive => {
                    let _ = write!(s, "({}", r.lower.value);
                }
                RangeBoundKind::Inclusive => {
                    let _ = write!(s, "[{}", r.lower.value);
                }
            }
            s.push_str(", ");
            match r.upper.kind {
                RangeBoundKind::Open => s.push_str("inf)"),
                RangeBoundKind::Exclusive => {
                    let _ = write!(s, "{})", r.upper.value);
                }
                RangeBoundKind::Inclusive => {
                    let _ = write!(s, "{}]", r.upper.value);
                }
            }
            s
        }
        PropertyValue::ObjectRef(idx) => format_package_index(package, *idx),
        PropertyValue::Guid(g) => g.to_string(),
        PropertyValue::SoftObjectPath(s) => s.clone(),
        PropertyValue::Array(items) | PropertyValue::Set(items) => {
            let parts: Vec<String> = items
                .iter()
                .map(|i| format_property_value(package, i))
                .collect();
            format!("[{}]", parts.join(", "))
        }
        PropertyValue::Map(entries) => {
            let parts: Vec<String> = entries
                .iter()
                .map(|e| {
                    format!(
                        "{}={}",
                        format_property_value(package, &e.key),
                        format_property_value(package, &e.value)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        PropertyValue::Struct(stream) => {
            let mut flat = Vec::new();
            flatten_property_stream(package, stream, "", &mut flat);
            let parts: Vec<String> = flat.into_iter().map(|(k, v)| format!("{k}={v}")).collect();
            format!("({})", parts.join(", "))
        }
        PropertyValue::NativeStruct { fields } => {
            let parts: Vec<String> = fields
                .iter()
                .map(|f| format!("{}={}", f.name, format_property_value(package, &f.value)))
                .collect();
            format!("({})", parts.join(", "))
        }
        PropertyValue::InstancedStruct(inst) => {
            let t = format_package_index(package, inst.struct_type);
            match &inst.value {
                Some(inner) => format!("{t}({})", format_property_value(package, inner)),
                None => format!("<instanced:{t}:{}B>", inst.payload.len()),
            }
        }
        PropertyValue::Raw { reason } => format!("<raw:{reason:?}>"),
    }
}

fn format_package_index(package: &Package, idx: PackageIndex) -> String {
    match idx {
        PackageIndex::Null => "None".to_owned(),
        _ => package.resolve_index_str(idx).map_or_else(
            || match idx {
                PackageIndex::Null => "None".to_owned(),
                PackageIndex::Import(i) => format!("Import({})", i + 1),
                PackageIndex::Export(e) => format!("Export({})", e + 1),
            },
            ToOwned::to_owned,
        ),
    }
}

fn format_text_value(text: &TextValue) -> String {
    match &text.history {
        TextHistory::StringTableEntry { table_id, key } => {
            format!("LOCTABLE(\"{table_id}\", \"{key}\")")
        }
        TextHistory::Base { namespace, key, .. } => {
            if !key.is_empty() && !namespace.is_empty() {
                format!("{namespace}/{key}: {}", text.source)
            } else if !key.is_empty() {
                format!("{key}: {}", text.source)
            } else {
                text.source.clone()
            }
        }
        _ => text.source.clone(),
    }
}

fn format_float(v: f64) -> String {
    if v == 0.0 {
        return "0".to_owned();
    }
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{v:.0}");
    }
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT_SCALARS: &[u8] = include_bytes!(
        "../../../fixtures/unreal-project/Content/Fixture/Authoring/DT_Scalars.uasset"
    );
    const L_CAMERA_LOAD: &[u8] = include_bytes!(
        "../../../fixtures/unreal-project/Content/Fixture/Cameras/L_CameraLoad.umap"
    );
    const DA_NATIVE: &[u8] = include_bytes!(
        "../../../fixtures/unreal-project/Content/Fixture/ParserNative/DA_Native.uasset"
    );

    #[test]
    fn path_matching_handles_wildcards_and_prefixes() {
        assert!(path_matches("RelativeLocation.X", "RelativeLocation"));
        assert!(path_matches("Items[3].RowName", "Items[*].RowName"));
        assert!(path_matches("Map{Alpha}.Value", "Map{*}.Value"));
        assert!(path_matches("Map{Alpha}.Value", "map{alpha}"));
        assert!(!path_matches("RelativeRotation.X", "RelativeLocation"));
        assert!(path_matches_exact("Items[0].Name", "Items[*].Name"));
        assert!(!path_matches_exact("Items[0].Name.Sub", "Items[*].Name"));
    }

    #[test]
    fn package_info_and_names_decode_fixtures() {
        let info = inspect_package_info("DT_Scalars.uasset", DT_SCALARS).expect("info succeeds");
        assert!(info.name_count > 0);
        assert!(!info.exports.is_empty());
        assert!(info.exports.iter().any(|e| e.class_name == "DataTable"));

        let names = inspect_package_names(DT_SCALARS).expect("names succeeds");
        assert_eq!(names.len(), info.name_count);
    }

    #[test]
    fn query_datatable_filters_rows_and_fields() {
        let pkg = Package::parse(DT_SCALARS).expect("parse DT");
        let all_tables =
            query_package_datatables(&pkg, DT_SCALARS, &DataTableQueryOptions::default());
        assert_eq!(all_tables.len(), 1);
        assert!(all_tables[0].total_rows > 0);
        assert_eq!(all_tables[0].rows.len(), all_tables[0].total_rows);

        let first_row = all_tables[0].rows[0].name.clone();
        let row_pred = |name: &str| name == first_row;
        let filtered = query_package_datatables(
            &pkg,
            DT_SCALARS,
            &DataTableQueryOptions {
                row_matches: Some(&row_pred),
                fields: &[],
                where_clauses: &[],
            },
        );
        assert_eq!(filtered[0].rows.len(), 1);
        assert_eq!(filtered[0].rows[0].name, first_row);
    }

    #[test]
    fn header_first_export_selection_skips_unmatched_exports_in_map() {
        let pkg = Package::parse(L_CAMERA_LOAD).expect("parse map");
        let class_pred = |short: &str, _full: &str| short == "WorldSettings";
        let selected = select_matching_exports(
            &pkg,
            &ExportHeaderFilter {
                class_matches: Some(&class_pred),
                ..Default::default()
            },
        );
        assert_eq!(selected.len(), 1);

        let results = query_package_exports(
            &pkg,
            L_CAMERA_LOAD,
            &selected,
            &ExportQueryOptions::default(),
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].class_name, "WorldSettings");
    }

    #[test]
    fn query_dataasset_works_with_field_projection() {
        let pkg = Package::parse(DA_NATIVE).expect("parse DA");
        let selected: Vec<usize> = (0..pkg.exports.len()).collect();
        let all = query_package_exports(&pkg, DA_NATIVE, &selected, &ExportQueryOptions::default());
        assert!(!all.is_empty());
        assert!(all.iter().any(|e| !e.properties.is_empty()));
    }
}
