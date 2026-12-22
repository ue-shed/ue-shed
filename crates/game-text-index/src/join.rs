//! Native columnar join. Policies remain independently testable; authored rows stay numeric.
use crate::join_columns::*;
use crate::join_policy::*;
use crate::store::{Store, dictionary_bytes, digest};
use crate::{Result, require};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};

pub(crate) const LINE_FIELDS: [&str; 21] = [
    "namespace",
    "key",
    "source",
    "source_words",
    "source_visible",
    "occ_start",
    "occ_end",
    "manifest_start",
    "manifest_end",
    "reasons",
    "facts",
    "origins",
    "editing",
    "notes",
    "key_change",
    "folder_start",
    "folder_end",
    "file_start",
    "file_end",
    "split_unit",
    "audience",
];
pub(crate) const CULTURE_FIELDS: [&str; 8] = [
    "state",
    "facts",
    "reasons",
    "archive",
    "po",
    "review",
    "review_record",
    "locres",
];
/// A culture's compiled-resource row (plus one) in `c{ci}.locres`, for a culture that reads its
/// translations from its `.locres` because it has no archive.
pub(crate) const C_LOCRES: usize = 7;
pub(crate) const L_NS: usize = 0;
pub(crate) const L_KEY: usize = 1;
pub(crate) const L_SOURCE: usize = 2;
pub(crate) const L_SOURCE_WORDS: usize = 3;
pub(crate) const L_SOURCE_VISIBLE: usize = 4;
pub(crate) const L_OCC_START: usize = 5;
pub(crate) const L_OCC_END: usize = 6;
pub(crate) const L_MANIFEST_START: usize = 7;
pub(crate) const L_MANIFEST_END: usize = 8;
pub(crate) const L_REASONS: usize = 9;
pub(crate) const L_FACTS: usize = 10;
pub(crate) const L_ORIGINS: usize = 11;
pub(crate) const L_EDITING: usize = 12;
pub(crate) const L_NOTES: usize = 13;
pub(crate) const L_KEY_CHANGE: usize = 14;
pub(crate) const L_FOLDER_START: usize = 15;
pub(crate) const L_FOLDER_END: usize = 16;
pub(crate) const L_FILE_START: usize = 17;
pub(crate) const L_FILE_END: usize = 18;
pub(crate) const L_SPLIT_UNIT: usize = 19;
pub(crate) const L_AUDIENCE: usize = 20;
/// v8 drops the persisted `line.problems` column and the retired shared, duplicate source and long
/// signals; queries classify problems per request. v10 keeps a missing String Table entry's line
/// and places visible.
pub(crate) const JOINED_KEY_PREFIX: &str = "joined-native-v10:";
/// The `string_table_entry_missing` reason's bit. Unreal saves a reference to a String Table
/// entry with no source text, so a line with this reason, and its places, stay visible: without
/// them the review and the check could not show a reference to a missing entry.
pub(crate) const MISSING_TABLE_ENTRY: u32 = 1 << 17;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JoinInput {
    pub project_root: String,
    pub target: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_errors: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_provenances: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_diagnostics: Option<Value>,
    /// The review file's path, and its size and time when it was read; descriptive like
    /// `fileProvenances`, so a disk check can tell whether it changed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_file: Option<crate::disk_changes::ReviewFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_change_pairs: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub string_code_units: Option<BTreeMap<String, Vec<u16>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JoinOutcome {
    pub rebuilt: bool,
    pub strategy: Option<String>,
    pub key: String,
    pub bytes: u64,
    pub count: Option<u32>,
    pub key_changes: Option<u32>,
    pub affected_lines: Option<u32>,
}
#[derive(Clone, Copy)]
pub(crate) struct Group {
    pub os: usize,
    pub oe: usize,
    pub ms: usize,
    pub me: usize,
    pub ns: u32,
    pub key: u32,
}
/// Unit strings are formatted once per resolved identity, then referenced by occurrence.
pub(crate) struct UnitIds {
    values: Vec<String>,
    rows: Vec<usize>,
}
impl std::ops::Index<usize> for UnitIds {
    type Output = str;
    fn index(&self, row: usize) -> &str {
        &self.values[self.rows[row]]
    }
}

pub(crate) struct Joined {
    pub line: Vec<Vec<u32>>,
    pub cultures: Vec<Vec<Vec<u32>>>,
    pub groups: Vec<Group>,
    pub order: Vec<u32>,
    pub raw_order: Vec<u32>,
    pub package_order: Vec<u32>,
    pub unit: Vec<u32>,
    pub next: Vec<u32>,
    pub package_files: Vec<u32>,
    pub empty: u32,
    pub packages: PackageColumns,
    pub manifest: FileColumns,
    pub archives: Vec<FileColumns>,
    pub pos: Vec<FileColumns>,
    /// Each culture's compiled resource, loaded only for a culture without an archive.
    pub resources: Vec<FileColumns>,
    pub strings: Vec<String>,
    pub unit_ids: UnitIds,
}
impl Joined {
    pub fn string(&self, id: u32) -> &str {
        &self.strings[id as usize]
    }
    pub fn saved(&self, row: usize) -> bool {
        self.groups[row].os < self.groups[row].oe
    }
    pub fn resolved(&self, row: usize) -> bool {
        self.line[L_REASONS][row] & ((1 << 9) | (1 << 10) | (1 << 17)) == 0
    }
    pub fn matches(&self, row: usize, state: u32) -> bool {
        self.cultures.iter().any(|c| c[0][row] == state)
    }
    pub fn manifest_source(&self, row: usize) -> u32 {
        let g = self.groups[row];
        if g.ms == g.me {
            self.line[L_SOURCE][row]
        } else {
            self.manifest.columns[SOURCE][self.manifest.order[g.ms] as usize]
        }
    }
    /// Whether a manifest entry of the line carries translator notes: its developer notes or its
    /// metadata's `Info.Comment`, as `localizationManifestNotes` reads them.
    pub fn manifest_notes(&self, row: usize) -> bool {
        let g = self.groups[row];
        let m = &self.manifest.columns;
        self.manifest.order[g.ms..g.me].iter().any(|index| {
            let index = *index as usize;
            (m[OPTIONS][index] & 4 != 0 && !trim(self.string(m[NOTES][index])).is_empty())
                || (m[OPTIONS][index] & 8 != 0 && {
                    let metadata =
                        serde_json::from_slice::<Value>(self.string(m[METADATA][index]).as_bytes())
                            .unwrap_or(Value::Null);
                    !trim(metadata["Info"]["Comment"].as_str().unwrap_or("")).is_empty()
                })
        })
    }
    /// The translation the culture ships: the PO's pending edit when not synced, else the
    /// archive's, else, for a culture without an archive, its compiled resource's.
    pub fn translation(&self, row: usize, ci: usize) -> Option<u32> {
        let marks = &self.cultures[ci];
        let po = marks[1][row] & (1 << 3) != 0;
        let (column, file) = if po {
            (4, &self.pos[ci])
        } else if marks[3][row] != 0 {
            (3, &self.archives[ci])
        } else {
            (C_LOCRES, &self.resources[ci])
        };
        let index = marks[column][row].checked_sub(1)? as usize;
        let c = &file.columns;
        Some(
            c[if c[OPTIONS][index] & 128 != 0 {
                SOURCE
            } else {
                TRANSLATION
            }][index],
        )
    }
}
/// The text a localization row shows: its translation, or its source when they are equal.
fn shown_text(file: &FileColumns, row: usize) -> u32 {
    let c = &file.columns;
    c[if c[OPTIONS][row] & 128 != 0 {
        SOURCE
    } else {
        TRANSLATION
    }][row]
}
pub(crate) fn ordinal(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        return a.as_bytes().cmp(b.as_bytes());
    }
    if !a.as_bytes().contains(&0xf3) && !b.as_bytes().contains(&0xf3) {
        return a.encode_utf16().cmp(b.encode_utf16());
    }
    if !a.chars().any(|c| ('\u{f0000}'..='\u{f0800}').contains(&c))
        && !b.chars().any(|c| ('\u{f0000}'..='\u{f0800}').contains(&c))
    {
        return a.encode_utf16().cmp(b.encode_utf16());
    }
    crate::wtf8::Wtf8Buf::from_view(a)
        .to_utf16()
        .cmp(&crate::wtf8::Wtf8Buf::from_view(b).to_utf16())
}
/// Match the scanner and TypeScript: separators end a component before filename suffixes.
pub(crate) fn package_path_order(a: &[u8], b: &[u8]) -> Ordering {
    let min = a.len().min(b.len());
    let mut i = 0;
    while i + 8 <= min && a[i..i + 8] == b[i..i + 8] {
        i += 8;
    }
    while i < min {
        let ba = a[i];
        let bb = b[i];
        if ba != bb {
            let na = if matches!(ba, b'/' | b'\\') { 0 } else { ba };
            let nb = if matches!(bb, b'/' | b'\\') { 0 } else { bb };
            if na != nb {
                return na.cmp(&nb);
            }
        }
        i += 1;
    }
    a.len().cmp(&b.len())
}
#[expect(
    clippy::expect_used,
    reason = "ICU ships compiled default collation data; no external locale or provider is accepted"
)]
fn collator() -> &'static icu_collator::CollatorBorrowed<'static> {
    static COLLATOR: std::sync::OnceLock<icu_collator::CollatorBorrowed<'static>> =
        std::sync::OnceLock::new();
    COLLATOR.get_or_init(|| {
        icu_collator::Collator::try_new(Default::default(), Default::default())
            .expect("compiled collation data")
    })
}
/// Text holding a WTF-8 escaped lone surrogate collates as UTF-16, as JavaScript does.
fn has_surrogate_escape(value: &str) -> bool {
    value
        .chars()
        .any(|c| ('\u{f0000}'..='\u{f0800}').contains(&c))
}
pub(crate) fn locale(a: &str, b: &str) -> Ordering {
    let collator = collator();
    if has_surrogate_escape(a) || has_surrogate_escape(b) {
        collator.compare_utf16(
            &crate::wtf8::Wtf8Buf::from_view(a).to_utf16(),
            &crate::wtf8::Wtf8Buf::from_view(b).to_utf16(),
        )
    } else {
        collator.compare(a, b)
    }
}
/// The collation sort key of `value`: comparing two keys' bytes orders their texts as `locale`.
pub(crate) fn locale_key(value: &str) -> Vec<u8> {
    let mut key = Vec::new();
    let Ok(()) = if has_surrogate_escape(value) {
        collator()
            .write_sort_key_utf16_to(&crate::wtf8::Wtf8Buf::from_view(value).to_utf16(), &mut key)
    } else {
        collator().write_sort_key_to(value, &mut key)
    };
    key
}
/// Stably sorts row indexes by the `locale` order of their texts. A large sort compares each
/// text many times, so each text's sort key is built once, in parallel, and compared as bytes.
pub(crate) fn sort_by_locale<T: AsRef<str> + Sync>(order: &mut [u32], texts: &[T]) {
    use rayon::prelude::*;
    let keys = texts
        .par_iter()
        .map(|text| locale_key(text.as_ref()))
        .collect::<Vec<_>>();
    order.par_sort_by(|a, b| keys[*a as usize].cmp(&keys[*b as usize]));
}
/// Orders occurrences by unit. `unit_ns` is each row's unit namespace: resolved keys outside
/// String Tables without their package marker, so one key in several packages is one unit.
fn compare_unit(p: &PackageColumns, unit_ns: &[u32], a: usize, b: usize, empty: u32) -> Ordering {
    let c = &p.occurrence;
    let kind = |row: usize| {
        if c[O_KEY][row] == empty {
            2
        } else {
            c[O_IDENTITY][row].min(2)
        }
    };
    let order = kind(a).cmp(&kind(b));
    if order != Ordering::Equal {
        return order;
    }
    if kind(a) < 2 {
        (unit_ns[a], c[O_KEY][a]).cmp(&(unit_ns[b], c[O_KEY][b]))
    } else {
        (
            c[O_OBJECT][a],
            c[O_LOCATION][a],
            c[O_ROW][a],
            c[O_PROPERTY][a],
            p.package_row[a],
        )
            .cmp(&(
                c[O_OBJECT][b],
                c[O_LOCATION][b],
                c[O_ROW][b],
                c[O_PROPERTY][b],
                p.package_row[b],
            ))
    }
}
fn unique(values: impl IntoIterator<Item = u32>) -> Vec<u32> {
    let mut seen = HashSet::new();
    values.into_iter().filter(|v| seen.insert(*v)).collect()
}
pub(crate) fn intern(
    store: &mut Store,
    strings: &mut Vec<String>,
    domain: &str,
    values: &[String],
) -> Result<Vec<u32>> {
    let mut result = Vec::new();
    for batch in values.chunks(8192) {
        result.extend(
            store.intern_bytes(
                domain,
                &batch
                    .iter()
                    .map(|s| crate::wtf8::Wtf8Buf::from_view(s).into_bytes())
                    .collect::<Vec<_>>(),
            )?,
        );
    }
    for (id, value) in result.iter().zip(values) {
        let index = *id as usize;
        if index >= strings.len() {
            strings.resize(index + 1, String::new());
        }
        strings[index] = value.clone();
    }
    Ok(result)
}
fn status_reason(status: Option<u32>) -> u32 {
    1 << match status {
        Some(1) => 6,
        Some(3) => 7,
        _ => 8,
    }
}
fn same_extra(a: &str, b: &str) -> bool {
    a == b
        || serde_json::from_slice::<Value>(if a.is_empty() { b"{}" } else { a.as_bytes() }).ok()
            == serde_json::from_slice::<Value>(if b.is_empty() { b"{}" } else { b.as_bytes() }).ok()
}

pub(crate) fn metadata_bytes(meta: &Value) -> Result<Vec<u8>> {
    Ok(format!(
        "{{{}}}",
        meta.as_object()
            .ok_or("join metadata object")?
            .iter()
            .map(|(name, value)| Ok(format!(
                "{}:{}",
                serde_json::to_string(name)?,
                if name == "input" {
                    policy_input_json(value)?
                } else if name == "pairs" {
                    crate::wtf8::view_json(value)?
                } else {
                    serde_json::to_string(value)?
                }
            )))
            .collect::<Result<Vec<_>>>()?
            .join(",")
    )
    .into_bytes())
}
fn policy_input_json(input: &Value) -> Result<String> {
    Ok(format!(
        "{{{}}}",
        input
            .as_object()
            .ok_or("join input object")?
            .iter()
            .map(|(key, value)| Ok(format!(
                "{}:{}",
                serde_json::to_string(key)?,
                if matches!(
                    key.as_str(),
                    "review"
                        | "fileErrors"
                        | "fileProvenances"
                        | "fileDiagnostics"
                        | "keyChangePairs"
                ) {
                    crate::wtf8::view_json(value)?
                } else {
                    serde_json::to_string(value)?
                }
            )))
            .collect::<Result<Vec<_>>>()?
            .join(",")
    ))
}
pub(crate) fn policy_view(value: &Value, fields: &BTreeMap<String, Vec<u16>>) -> Value {
    match value {
        Value::String(text) => Value::String(crate::wtf8::expand_utf16(text, fields).into_view()),
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| policy_view(value, fields))
                .collect(),
        ),
        Value::Object(values) => Value::Object(
            values
                .iter()
                .map(|(key, value)| {
                    (
                        crate::wtf8::expand_utf16(key, fields).into_view(),
                        policy_view(value, fields),
                    )
                })
                .collect(),
        ),
        value => value.clone(),
    }
}
fn expand_policy(input: &JoinInput) -> Result<JoinInput> {
    let empty = BTreeMap::new();
    let fields = input.string_code_units.as_ref().unwrap_or(&empty);
    require(
        fields.keys().all(|key| !key.is_empty()),
        crate::Error::new(crate::ErrorCode::InvalidInput, "empty UTF-16 policy handle"),
    )?;
    let mut result = input.clone();
    result.review = input
        .review
        .as_ref()
        .map(|value| policy_view(value, fields));
    result.key_change_pairs = input
        .key_change_pairs
        .as_ref()
        .map(|value| policy_view(value, fields));
    result.file_provenances = input
        .file_provenances
        .as_ref()
        .map(|value| policy_view(value, fields));
    result.file_diagnostics = input
        .file_diagnostics
        .as_ref()
        .map(|value| policy_view(value, fields));
    result.file_errors = input.file_errors.as_ref().map(|values| {
        values
            .iter()
            .map(|(key, value)| {
                (
                    crate::wtf8::expand_utf16(key, fields).into_view(),
                    crate::wtf8::expand_utf16(value, fields).into_view(),
                )
            })
            .collect()
    });
    result.string_code_units = None;
    Ok(result)
}
pub fn refresh(store: &mut Store, input: &JoinInput) -> Result<JoinOutcome> {
    let mut measure = crate::scan_timings::Cursor::new();
    crate::join_incremental::reset();
    let expanded = expand_policy(input)?;
    let input = &expanded;
    let generation = store.root["generation"].clone();
    let target = &input.target;
    let cultures = target["cultures"]
        .as_array()
        .ok_or("target cultures absent")?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| "culture must be text".into())
        })
        .collect::<Result<Vec<_>>>()?;
    let paths = input_paths(target, input.file_errors.as_ref())?;
    let resource_paths = resource_inputs(target, input.file_errors.as_ref())?;
    let native_culture = target["nativeCulture"].as_str();
    let native_path =
        native_culture.and_then(|culture| target["outputPaths"]["archives"][culture].as_str());
    let mut dependencies = serde_json::Map::new();
    let mut names = store.root["active"]
        .as_object()
        .ok_or("active")?
        .keys()
        .filter(|name| {
            name.starts_with("package-text.")
                || paths.contains(name)
                || target["name"].as_str().map(code_layer).as_ref() == Some(*name)
        })
        .cloned()
        .collect::<Vec<_>>();
    names.sort_unstable_by(|a, b| ordinal(a, b));
    for name in names {
        dependencies.insert(name.clone(), store.root["active"][&name].clone());
    }
    let mut keyed = json!([
        generation,
        input.project_root,
        dependencies,
        target,
        input.review.clone().unwrap_or(Value::Null),
        input.key_change_pairs.clone().unwrap_or(Value::Null),
        input.file_errors.clone().unwrap_or_default(),
        input.file_provenances.clone().unwrap_or(json!({})),
        input.file_diagnostics.clone().unwrap_or(json!({})),
        "native-summary-v3"
    ]);
    // Only a join that records its review file keys it, so other keys stay as they were.
    if let Some(review) = &input.review_file {
        keyed
            .as_array_mut()
            .ok_or("join key values")?
            .push(serde_json::to_value(review)?);
    }
    let key = format!(
        "{JOINED_KEY_PREFIX}{}",
        digest(
            format!(
                "[{}]",
                keyed
                    .as_array()
                    .ok_or("join key values")?
                    .iter()
                    .enumerate()
                    .map(|(index, value)| if index < 4 {
                        Ok(serde_json::to_string(value)?)
                    } else {
                        crate::wtf8::view_json(value)
                    })
                    .collect::<Result<Vec<_>>>()?
                    .join(",")
            )
            .as_bytes()
        )
    );
    if input.force != Some(true) && store.root["active"]["joined"] == key {
        let record = &store.root["layers"][&key];
        let reader = crate::snapshot::Reader::open(
            &store
                .directory
                .join(record["file"].as_str().ok_or("joined file")?),
        )?;
        crate::store::section(&reader, "shared.meta")?;
        return Ok(JoinOutcome {
            rebuilt: false,
            strategy: None,
            key,
            bytes: record["bytes"].as_u64().ok_or("joined bytes")?,
            count: None,
            key_changes: None,
            affected_lines: None,
        });
    }
    if input.force != Some(true)
        && let Some(result) = crate::join_incremental::refresh(
            store,
            input,
            &key,
            &Value::Object(dependencies.clone()),
        )?
    {
        return Ok(result);
    }
    crate::join_incremental::full();
    measure.mark("join.inputs");
    let mut stage = std::time::Instant::now();
    let empty = store.intern("identity", &[String::new()])?[0];
    let mut strings = {
        use rayon::prelude::*;
        dictionary_bytes(&store.directory, &store.root)?
            .into_par_iter()
            .map(|bytes| crate::wtf8::Wtf8Buf::from_bytes(bytes).map(|value| value.into_view()))
            .collect::<Result<Vec<_>>>()?
    };
    let load = |path: &str| {
        FileColumns::load(
            store,
            path.to_owned(),
            input
                .file_errors
                .as_ref()
                .and_then(|v| v.get(path))
                .map(String::as_str),
        )
    };
    let manifest = load(&paths[0])?;
    let mut archives = Vec::new();
    let mut pos = Vec::new();
    for ci in 0..cultures.len() {
        archives.push(load(&paths[ci * 2 + 1])?);
        pos.push(load(&paths[ci * 2 + 2])?);
    }
    let native_archive = load(native_path.unwrap_or("<native archive>"))?;
    let resources = resource_paths
        .iter()
        .zip(&cultures)
        .map(|(path, culture)| {
            path.as_deref()
                .map_or_else(|| load(&format!("<resource:{culture}>")), load)
        })
        .collect::<Result<Vec<_>>>()?;
    measure.mark("join.resources");
    crate::join_incremental::note_stage("dictionary", &mut stage);
    measure.mark("join.dictionary");
    let packages = PackageColumns::load(store, &strings, &input.project_root, target)?;
    crate::join_incremental::note_stage("load", &mut stage);
    measure.mark("join.load");
    let c = &packages.occurrence;
    let count = c[O_SOURCE].len();
    let package_order = {
        use rayon::prelude::*;
        use std::borrow::Cow;
        let path_bytes = packages
            .paths
            .par_iter()
            .map(|&id| {
                let s = &strings[id as usize];
                if !s.as_bytes().contains(&0xf3) {
                    Cow::Borrowed(s.as_bytes())
                } else {
                    Cow::Owned(crate::wtf8::Wtf8Buf::from_view(s).into_bytes())
                }
            })
            .collect::<Vec<_>>();
        let mut order = (0..packages.paths.len() as u32).collect::<Vec<_>>();
        order.par_sort_unstable_by(|&a, &b| {
            package_path_order(
                path_bytes[a as usize].as_ref(),
                path_bytes[b as usize].as_ref(),
            )
        });
        order
    };
    let mut rank = vec![0usize; package_order.len()];
    for (i, &row) in package_order.iter().enumerate() {
        rank[row as usize] = i;
    }
    let emission = |a: usize, b: usize| {
        (rank[packages.package_row[a] as usize], a)
            .cmp(&(rank[packages.package_row[b] as usize], b))
    };
    let namespaces = c[O_NS]
        .iter()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let normalized_values = namespaces
        .iter()
        .map(|id| strip_namespace(&strings[*id as usize]).to_owned())
        .collect::<Vec<_>>();
    let normalized_ids = intern(store, &mut strings, "identity", &normalized_values)?;
    let namespace_map = namespaces
        .into_iter()
        .zip(normalized_ids)
        .collect::<HashMap<_, _>>();
    let unit_ns = (0..count)
        .map(|row| {
            if c[O_IDENTITY][row] == 0 && !keeps_namespace(c[O_LOCATION][row]) {
                namespace_map[&c[O_NS][row]]
            } else {
                c[O_NS][row]
            }
        })
        .collect::<Vec<_>>();
    let mut unit_ids = UnitIds {
        values: Vec::new(),
        rows: Vec::with_capacity(count),
    };
    let mut resolved = rustc_hash::FxHashMap::default();
    for row in 0..count {
        let identity = (c[O_IDENTITY][row] < 2 && c[O_KEY][row] != empty).then_some((
            c[O_IDENTITY][row],
            unit_ns[row],
            c[O_KEY][row],
        ));
        let existing = identity.and_then(|key| resolved.get(&key).copied());
        let index = if let Some(index) = existing {
            index
        } else {
            let index = unit_ids.values.len();
            unit_ids
                .values
                .push(packages.unit_id(row, &strings, empty)?);
            if let Some(key) = identity {
                resolved.insert(key, index);
            }
            index
        };
        unit_ids.rows.push(index);
    }
    crate::scan_timings::count(
        "join.unit_identity_reuse",
        (count - unit_ids.values.len()) as u64,
    );
    drop(resolved);
    let mut tables = HashMap::<(u32, u32), usize>::new();
    let mut known_tables = HashSet::new();
    for row in 0..count {
        if let Some(key) = packages.table_entry(row, &strings, empty) {
            known_tables.insert(key.0);
            let select = tables.get(&key).is_none_or(|previous| {
                (c[O_NS][row], c[O_KEY][row]) == (c[O_NS][*previous], c[O_KEY][*previous])
                    || locale(&unit_ids[row], &unit_ids[*previous]) != Ordering::Less
            });
            if select {
                tables.insert(key, row);
            }
        }
    }
    let mut gathered_ns = vec![ABSENT; count];
    let mut gathered_key = vec![ABSENT; count];
    for row in 0..count {
        if c[O_KEY][row] == empty {
            continue;
        }
        if c[O_IDENTITY][row] == 0 {
            gathered_ns[row] = if keeps_namespace(c[O_LOCATION][row]) {
                c[O_NS][row]
            } else {
                namespace_map[&c[O_NS][row]]
            };
            gathered_key[row] = c[O_KEY][row];
        } else if c[O_IDENTITY][row] == 1
            && let Some(entry) = tables.get(&(c[O_NS][row], c[O_KEY][row]))
        {
            gathered_ns[row] = c[O_NS][*entry];
            gathered_key[row] = c[O_KEY][*entry];
        }
    }
    let compare = |a: usize, b: usize| {
        (gathered_ns[a], gathered_key[a])
            .cmp(&(gathered_ns[b], gathered_key[b]))
            .then_with(|| {
                if gathered_ns[a] == ABSENT {
                    compare_unit(&packages, &unit_ns, a, b, empty)
                } else {
                    Ordering::Equal
                }
            })
    };
    let (order, raw_order) = {
        use rayon::prelude::*;
        let mut order = (0..count as u32).collect::<Vec<_>>();
        let mut raw_order = (0..count as u32).collect::<Vec<_>>();
        rayon::join(
            || {
                order.par_sort_unstable_by(|a, b| {
                    compare(*a as usize, *b as usize)
                        .then_with(|| emission(*a as usize, *b as usize))
                });
            },
            || {
                raw_order.par_sort_unstable_by(|a, b| {
                    compare_unit(&packages, &unit_ns, *a as usize, *b as usize, empty)
                        .then_with(|| emission(*a as usize, *b as usize))
                });
            },
        );
        (order, raw_order)
    };
    let mut unit = vec![0; count];
    let mut next = vec![ABSENT; count];
    let mut start = 0;
    while start < count {
        let mut end = start + 1;
        let first = raw_order[start];
        while end < count
            && compare_unit(
                &packages,
                &unit_ns,
                first as usize,
                raw_order[end] as usize,
                empty,
            ) == Ordering::Equal
        {
            end += 1;
        }
        for i in start..end {
            unit[raw_order[i] as usize] = first;
            if i + 1 < end {
                next[raw_order[i] as usize] = raw_order[i + 1];
            }
        }
        start = end;
    }
    measure.mark("join.order");
    let mut groups = Vec::new();
    let mut oi = 0;
    let mut mi = 0;
    let mo = &manifest.order;
    let m = &manifest.columns;
    while oi < order.len() || mi < mo.len() {
        let orow = order.get(oi).copied();
        let mrow = mo.get(mi).copied();
        let ons = orow.map_or(ABSENT, |r| gathered_ns[r as usize]);
        let oks = orow.map_or(ABSENT, |r| gathered_key[r as usize]);
        let mns = mrow.map_or(ABSENT, |r| m[NS][r as usize]);
        let mks = mrow.map_or(ABSENT, |r| m[KEY][r as usize]);
        let comparison = if orow.is_none() {
            Ordering::Greater
        } else if mrow.is_none() {
            Ordering::Less
        } else {
            (ons, oks).cmp(&(mns, mks))
        };
        let os = oi;
        let ms = mi;
        if comparison != Ordering::Greater {
            oi += 1;
            while oi < order.len()
                && compare(orow.ok_or("occurrence")? as usize, order[oi] as usize)
                    == Ordering::Equal
            {
                oi += 1;
            }
        }
        if comparison != Ordering::Less {
            mi += 1;
            while mi < mo.len() && (m[NS][mo[mi] as usize], m[KEY][mo[mi] as usize]) == (mns, mks) {
                mi += 1;
            }
        }
        groups.push(Group {
            os,
            oe: oi,
            ms,
            me: mi,
            ns: if comparison != Ordering::Greater {
                ons
            } else {
                mns
            },
            key: if comparison != Ordering::Greater {
                oks
            } else {
                mks
            },
        });
    }
    measure.mark("join.groups");
    let mut package_files = vec![0; packages.paths.len()];
    let mut package_folders = vec![0; packages.paths.len()];
    let mut folder_values = Vec::<String>::new();
    let mut folder_ids = HashMap::<String, u32>::new();
    let add_folder =
        |value: String, values: &mut Vec<String>, ids: &mut HashMap<String, u32>| -> u32 {
            if let Some(id) = ids.get(&value) {
                *id
            } else {
                let id = values.len() as u32;
                values.push(value.clone());
                ids.insert(value, id);
                id
            }
        };
    let mut rows = unique(packages.package_row.iter().copied());
    let labels = rows
        .iter()
        .map(|row| file_label(&packages.relative_paths[*row as usize]))
        .collect::<Vec<_>>();
    let ids = intern(store, &mut strings, "paths", &labels)?;
    for ((row, label), id) in rows.drain(..).zip(labels).zip(ids) {
        package_files[row as usize] = id;
        package_folders[row as usize] =
            add_folder(folder(&label).into(), &mut folder_values, &mut folder_ids);
    }
    let mut manifest_files = vec![0; mo.len()];
    let evidence_rows = groups
        .iter()
        .filter(|g| g.os == g.oe)
        .flat_map(|g| mo[g.ms..g.me].iter().copied())
        .collect::<Vec<_>>();
    let labels = evidence_rows
        .iter()
        .map(|row| {
            manifest
                .path(*row as usize, &strings)
                .map(|p| file_label(&p))
        })
        .collect::<Result<Vec<_>>>()?;
    let ids = intern(store, &mut strings, "paths", &labels)?;
    for (row, id) in evidence_rows.iter().zip(ids) {
        manifest_files[*row as usize] = id;
    }
    measure.mark("join.folders");
    let mut joined = Joined {
        line: vec![vec![0; groups.len()]; LINE_FIELDS.len()],
        cultures: vec![vec![vec![0; groups.len()]; CULTURE_FIELDS.len()]; cultures.len()],
        groups,
        order,
        raw_order,
        package_order,
        unit,
        next,
        package_files,
        empty,
        packages,
        manifest,
        archives,
        pos,
        resources,
        strings,
        unit_ids,
    };
    let mut folder_rows = Vec::new();
    let mut file_rows = Vec::new();
    let mut cursors = vec![[0; 3]; cultures.len()];
    let native_ci = native_culture.and_then(|native| cultures.iter().position(|c| c == native));
    let mut native_resource_cursor = 0;
    let mut native_cursor = 0;
    let collapsed = target["collapseMode"] == "IdenticalNamespaceAndSource";
    let collapsed_pos = joined
        .pos
        .iter()
        .map(|file| {
            let mut groups = HashMap::<(u32, u32), Vec<u32>>::new();
            if collapsed && file.has_source {
                for row in &file.order {
                    let row = *row as usize;
                    let c = &file.columns;
                    if c[OPTIONS][row] & 16 == 0 && c[KEY][row] == empty {
                        groups
                            .entry((c[NS][row], c[SOURCE][row]))
                            .or_default()
                            .push(row as u32);
                    }
                }
            }
            groups
        })
        .collect::<Vec<_>>();
    let mut pending_sources = Vec::new();
    let mut pending_rows = Vec::new();
    for row in 0..joined.groups.len() {
        let g = joined.groups[row];
        let c = &joined.packages.occurrence;
        let m = &joined.manifest.columns;
        let mo = &joined.manifest.order;
        let mut reasons = 0;
        let mut structural = 0;
        let mut origins = 0;
        let mut editing = 0;
        // A line's notes are its places' dev notes and its manifest entries' notes, wherever it is.
        let mut notes = u32::from(joined.manifest_notes(row));
        let occurrence_rows = &joined.order[g.os..g.oe];
        let authored = occurrence_rows
            .iter()
            .any(|i| c[O_IDENTITY][*i as usize] != 1 || c[O_KEY][*i as usize] == empty);
        let has_reference = occurrence_rows
            .iter()
            .any(|i| c[O_IDENTITY][*i as usize] == 1 && c[O_KEY][*i as usize] != empty);
        let unresolved = (g.ns == ABSENT).then(|| {
            if !has_reference {
                9
            } else if occurrence_rows.iter().any(|i| {
                c[O_IDENTITY][*i as usize] == 1 && known_tables.contains(&c[O_NS][*i as usize])
            }) {
                17
            } else {
                10
            }
        });
        // A missing String Table entry is saved without source; its line and places stay visible.
        let missing_entry = unresolved == Some(17);
        let mut sources = Vec::new();
        let mut source_set = HashSet::new();
        let mut inside_packages = HashSet::new();
        let mut row_units = HashSet::new();
        let mut row_folders = Vec::new();
        let mut row_files = Vec::new();
        let mut inside = false;
        let mut outside = true;
        let mut editor_only_outside = true;
        let mut code_left_out = true;
        let mut audience = 0;
        let mut out_of_scope = 0;
        let mut coverage_reasons = 0;
        for i in occurrence_rows {
            let i = *i as usize;
            let pkg = joined.packages.package_row[i] as usize;
            let representative = joined.unit[i] as usize;
            if row_units.insert(representative) {
                let mut members = Vec::new();
                let mut values = HashSet::new();
                let mut searchable = false;
                let mut member = representative as u32;
                while member != ABSENT {
                    let index = member as usize;
                    member = joined.next[index];
                    if c[O_IDENTITY][index] == 0
                        && c[O_KEY][index] != empty
                        && (gathered_ns[index] != g.ns || gathered_key[index] != g.key)
                    {
                        continue;
                    }
                    members.push(index);
                    let source = c[O_SOURCE][index];
                    if values.insert(source) {
                        searchable |= !trim(joined.string(source)).is_empty();
                    }
                }
                if searchable || missing_entry {
                    for member in members {
                        origins |= 1
                            << place_origin(c[O_LOCATION][member], || {
                                joined.string(c[O_OBJECT][member])
                            });
                        editing |= if c[O_EDITABLE][member] != 0 { 1 } else { 2 };
                        audience |= crate::package_evidence::audience(c[O_AUDIENCE][member]);
                        if !trim(joined.string(c[O_NOTES][member])).is_empty() {
                            notes = 1;
                        }
                        let pkg = joined.packages.package_row[member] as usize;
                        row_folders.push(package_folders[pkg]);
                        row_files.push(joined.package_files[pkg]);
                    }
                }
            }
            if authored && c[O_IDENTITY][i] == 1 && c[O_KEY][i] != empty {
                continue;
            }
            if source_set.insert(c[O_SOURCE][i]) {
                sources.push(c[O_SOURCE][i]);
            }
            inside_packages.insert(pkg);
            let coverage = joined.packages.coverage[i];
            inside |= coverage == 1;
            outside &= coverage == 0;
            editor_only_outside &=
                coverage == 0 || crate::package_evidence::editor_only(c[O_AUDIENCE][i]);
            code_left_out &= c[O_LOCATION][i] == CODE_PLACE && c[O_GATHER][i] == CODE_LEFT_OUT;
            if coverage >= 2 {
                coverage_reasons |= 1 << (coverage + 10);
            }
        }
        if let Some(reason) = unresolved {
            reasons |= 1 << reason;
        }
        if !joined.manifest.loaded {
            reasons |= 1;
        }
        if g.me - g.ms > 1 {
            reasons |= 1 << 3;
        }
        if sources.len() > 1 {
            reasons |= 1 << 11;
        }
        let first = if g.ms == g.me { ABSENT } else { mo[g.ms] };
        let source = sources.first().copied().unwrap_or_else(|| {
            if first == ABSENT {
                empty
            } else {
                m[SOURCE][first as usize]
            }
        });
        joined.line[L_SOURCE][row] = source;
        let initial = joined.string(source);
        let initial_words = words(initial);
        let initial_visible = u32::from(!trim(initial).is_empty() || missing_entry);
        joined.line[L_SOURCE_WORDS][row] = initial_words;
        joined.line[L_SOURCE_VISIBLE][row] = initial_visible;
        if sources.len() > 1 {
            let mut occurrences = occurrence_rows.to_vec();
            occurrences.sort_by(|a, b| {
                locale(&joined.unit_ids[*a as usize], &joined.unit_ids[*b as usize]).then_with(
                    || {
                        let a = *a as usize;
                        let b = *b as usize;
                        (rank[joined.packages.package_row[a] as usize], a)
                            .cmp(&(rank[joined.packages.package_row[b] as usize], b))
                    },
                )
            });
            let ordered = unique(
                occurrences
                    .iter()
                    .filter(|i| !authored || c[O_IDENTITY][**i as usize] != 1)
                    .map(|i| c[O_SOURCE][*i as usize]),
            );
            let value = ordered
                .iter()
                .map(|id| joined.string(*id))
                .collect::<Vec<_>>()
                .join(" ");
            require(value.len() <= 1024 * 1024, "joined source exceeds bound")?;
            joined.line[3][row] = words(&value);
            joined.line[L_SOURCE_VISIBLE][row] =
                u32::from(!trim(&value).is_empty() || missing_entry);
            pending_rows.push(row);
            pending_sources.push(value);
        }
        if g.oe > g.os {
            if outside {
                structural |= 1 << 8;
                // Code text is out only when it is editor-only and the target skips that.
                out_of_scope = if code_left_out { 2 } else { 1 };
            } else if !inside {
                reasons |= coverage_reasons;
            } else if first == ABSENT && joined.manifest.loaded && g.ns != ABSENT {
                if crate::package_evidence::skips_editor(target) && editor_only_outside {
                    structural |= 1 << 8;
                    out_of_scope = 2;
                } else {
                    structural |= 1 << 4;
                }
            }
            if first != ABSENT && sources.len() == 1 && source != m[SOURCE][first as usize] {
                structural |= 1 << 5;
            }
            for manifest_row in &mo[g.ms..g.me] {
                if let Some(file) = manifest_package(
                    &joined
                        .manifest
                        .path(*manifest_row as usize, &joined.strings)?,
                ) {
                    let wanted = normalized(&file).to_lowercase();
                    let alternative = wanted
                        .strip_suffix(".uasset")
                        .map_or_else(|| wanted.clone(), |s| format!("{s}.umap"));
                    let present = inside_packages.iter().any(|pkg| {
                        let saved =
                            normalized(&joined.packages.relative_paths[*pkg]).to_lowercase();
                        saved == wanted || saved == alternative
                    });
                    if !present {
                        let status = joined.packages.status(&file);
                        if joined.packages.absence_is_known(&file) {
                            structural |= 1 << 6;
                        } else {
                            reasons |= status_reason(status);
                        }
                    }
                }
            }
        } else if first != ABSENT {
            let mut gathered_only = true;
            for manifest_row in &mo[g.ms..g.me] {
                let index = *manifest_row as usize;
                let value = joined.manifest.path(index, &joined.strings)?;
                if manifest_package(&value).is_some() || normalized(&value).starts_with('/') {
                    gathered_only = false;
                }
                row_folders.push(add_folder(
                    folder(&file_label(&value)).into(),
                    &mut folder_values,
                    &mut folder_ids,
                ));
                row_files.push(manifest_files[index]);
                origins |= 1 << origin(&value);
            }
            if gathered_only {
                structural |= 1 << 7;
            } else {
                for manifest_row in &mo[g.ms..g.me] {
                    let file = manifest_package(
                        &joined
                            .manifest
                            .path(*manifest_row as usize, &joined.strings)?,
                    );
                    let status = file.as_ref().and_then(|f| joined.packages.status(f));
                    if !file
                        .as_ref()
                        .is_some_and(|f| joined.packages.absence_is_known(f))
                    {
                        reasons |= status_reason(status);
                    }
                }
                if reasons == 0 {
                    structural |= 1 << 6;
                }
            }
            editing = 2;
        }
        joined.line[L_NS][row] = if g.ns == ABSENT { empty } else { g.ns };
        joined.line[L_KEY][row] = if g.ns == ABSENT { empty } else { g.key };
        joined.line[L_OCC_START][row] = g.os as u32;
        joined.line[L_OCC_END][row] = g.oe as u32;
        joined.line[L_MANIFEST_START][row] = g.ms as u32;
        joined.line[L_MANIFEST_END][row] = g.me as u32;
        joined.line[L_REASONS][row] = reasons;
        joined.line[L_FACTS][row] = structural;
        joined.line[L_ORIGINS][row] = origins;
        joined.line[L_EDITING][row] = editing;
        joined.line[L_NOTES][row] = notes;
        joined.line[L_AUDIENCE][row] = audience | (out_of_scope << 4);
        joined.line[L_FOLDER_START][row] = folder_rows.len() as u32;
        folder_rows.extend(unique(row_folders));
        joined.line[L_FOLDER_END][row] = folder_rows.len() as u32;
        joined.line[L_FILE_START][row] = file_rows.len() as u32;
        file_rows.extend(unique(row_files));
        joined.line[L_FILE_END][row] = file_rows.len() as u32;
        let native_override = if g.ns == ABSENT {
            None
        } else {
            let (entry, count) = native_archive.lookup(g.ns, g.key, &mut native_cursor);
            if count == 1 {
                let entry = entry as usize;
                let c = &native_archive.columns;
                let translation = c[if c[OPTIONS][entry] & 128 != 0 {
                    SOURCE
                } else {
                    TRANSLATION
                }][entry];
                // FLocTextHelper::GetExportText/GetRuntimeText use IsExactMatch, including metadata.
                (c[SOURCE][entry] != translation
                    || !same_extra(
                        joined.string(c[SOURCE_EXTRA][entry]),
                        joined.string(c[TRANSLATION_EXTRA][entry]),
                    ))
                .then_some((translation, c[TRANSLATION_EXTRA][entry]))
            } else {
                None
            }
        };
        // A compiled resource holds the hash of the manifest source it was compiled from; without
        // a manifest, the line's saved source is the source the game would compile.
        let resource_source = if first == ABSENT {
            source
        } else {
            m[SOURCE][first as usize]
        };
        let mut resource_source_hash = None;
        // Unreal compiles an untranslated foreign entry with the native culture's text.
        let native_resource_text = native_ci
            .filter(|ci| joined.resources[*ci].loaded && g.ns != ABSENT)
            .and_then(|ci| {
                let file = &joined.resources[ci];
                let (entry, count) = file.lookup(g.ns, g.key, &mut native_resource_cursor);
                (count == 1).then(|| shown_text(file, entry as usize))
            });
        for (ci, cursor) in cursors.iter_mut().enumerate() {
            let af = &joined.archives[ci];
            let pf = &joined.pos[ci];
            let rf = &joined.resources[ci];
            let (ar, ac) = if g.ns == ABSENT {
                (ABSENT, 0)
            } else {
                af.lookup(g.ns, g.key, &mut cursor[0])
            };
            let expected_source = (first != ABSENT).then(|| {
                native_override
                    .filter(|_| Some(cultures[ci].as_str()) != native_culture)
                    .unwrap_or((m[SOURCE][first as usize], m[SOURCE_EXTRA][first as usize]))
            });
            let (mut pr, mut pc) = if g.ns == ABSENT {
                (ABSENT, 0)
            } else {
                pf.lookup(g.ns, g.key, &mut cursor[1])
            };
            if pc == 0
                && let Some(expected) = expected_source
                && let Some(entries) = collapsed_pos[ci].get(&(g.ns, expected.0))
            {
                pr = entries[0];
                pc = entries.len();
            }
            let a = &af.columns;
            let p = &pf.columns;
            let mut unknown = reasons;
            let mut facts = structural;
            if !af.loaded {
                unknown |= 1 << 1;
            }
            if !pf.loaded {
                unknown |= 1 << 2;
            }
            if ac > 1 {
                unknown |= 1 << 4;
            }
            if pc > 1 {
                unknown |= 1 << 5;
            }
            let at = if ar == ABSENT {
                empty
            } else {
                let r = ar as usize;
                a[if a[OPTIONS][r] & 128 != 0 {
                    SOURCE
                } else {
                    TRANSLATION
                }][r]
            };
            let pt = if pr == ABSENT || p[OPTIONS][pr as usize] & 64 == 0 {
                empty
            } else {
                let r = pr as usize;
                p[if p[OPTIONS][r] & 128 != 0 {
                    SOURCE
                } else {
                    TRANSLATION
                }][r]
            };
            if (af.loaded || af.missing) && ac <= 1 && pc == 1 && pt != empty && pt != at {
                facts |= 1 << 3;
            }
            let matches = ac == 1 && g.me - g.ms == 1 && {
                let expected = expected_source.ok_or("manifest source missing")?;
                a[SOURCE][ar as usize] == expected.0
                    && same_extra(
                        joined.string(a[SOURCE_EXTRA][ar as usize]),
                        joined.string(expected.1),
                    )
            };
            if ac == 1 && g.me - g.ms == 1 && !matches {
                facts |= 1 << 2;
            }
            let rr = if rf.loaded && g.ns != ABSENT {
                rf.lookup(g.ns, g.key, &mut cursor[2]).0
            } else {
                ABSENT
            };
            let mut operative = unknown;
            // The culture's resource stands in for a missing archive but could not be read
            // (malformed, unsupported or unreadable): its translations are unknown, so nothing is
            // decided and the missing archive stays an operative reason. A culture with no
            // resource has a placeholder that counts as missing.
            let resource_failed = !rf.loaded && !rf.missing;
            if rf.loaded {
                // The culture has no archive: its compiled resource decides what it can.
                if rr != ABSENT {
                    let r = rr as usize;
                    let shown = shown_text(rf, r);
                    let hash = *resource_source_hash.get_or_insert_with(|| {
                        crate::localization::locres::source_hash_of_view(
                            joined.string(resource_source),
                        )
                    });
                    // Unreal counts the native culture's entries as translated.
                    let untranslated = Some(ci) != native_ci
                        && (shown == resource_source
                            || Some(shown)
                                == native_override
                                    .map(|value| value.0)
                                    .or(native_resource_text));
                    if rf.verified && rf.hashes[r] != hash {
                        facts |= 1 << 2;
                    } else if untranslated {
                        facts |= 1 << 1;
                    } else {
                        facts |= 1;
                    }
                    // The resource answers what a missing manifest would leave unknown.
                    operative &= !1;
                } else if joined.manifest.loaded {
                    facts |= 1 << 1;
                }
            } else if resource_failed {
                // Decided by nothing: see `resource_failed`.
            } else if (af.loaded || af.missing) && ac <= 1 {
                if ar == ABSENT || at == empty {
                    facts |= 1 << 1;
                } else if matches {
                    facts |= 1;
                }
            }
            if !af.loaded && af.missing && !resource_failed {
                operative &= !(1 << 1);
            }
            if !pf.loaded && pf.missing {
                operative &= !(1 << 2);
            }
            if operative != 0 {
                facts |= 1 << 9;
            }
            let marks = &mut joined.cultures[ci];
            marks[0][row] = [8, 4, 6, 7, 5, 9, 3, 2, 1, 0]
                .into_iter()
                .find(|state| facts & (1 << state) != 0)
                .unwrap_or(9);
            marks[1][row] = facts;
            marks[2][row] = unknown;
            marks[3][row] = ar.wrapping_add(1);
            marks[4][row] = pr.wrapping_add(1);
            marks[C_LOCRES][row] = rr.wrapping_add(1);
        }
    }
    measure.mark("join.line_values");
    let ids = intern(store, &mut joined.strings, "source", &pending_sources)?;
    for (row, id) in pending_rows.into_iter().zip(ids) {
        joined.line[L_SOURCE][row] = id;
    }
    let mut unit_first = HashMap::<u32, usize>::new();
    for row in 0..joined.groups.len() {
        let g = joined.groups[row];
        for i in &joined.order[g.os..g.oe] {
            let representative = joined.unit[*i as usize];
            if let Some(previous) = unit_first.get(&representative).copied() {
                if previous != row {
                    joined.line[L_SPLIT_UNIT][row] = 1;
                    joined.line[L_SPLIT_UNIT][previous] = 1;
                }
            } else {
                unit_first.insert(representative, row);
            }
        }
    }
    let folder_global = intern(store, &mut joined.strings, "paths", &folder_values)?;
    let folder_column = folder_rows
        .iter()
        .map(|id| folder_global[*id as usize])
        .collect::<Vec<_>>();
    crate::join_incremental::note_stage("lines", &mut stage);
    measure.mark("join.lines");
    let marks = crate::join_marks::finish(store, input, &mut joined, &cultures)?;
    store.release_dictionary();
    crate::join_incremental::note_stage("marks", &mut stage);
    measure.mark("join.marks");
    let (query_columns, path_columns) = rayon::join(
        || crate::join_query::columns(&joined, target["name"].as_str().ok_or("target name")?),
        || {
            let mut measure = crate::scan_timings::Cursor::new();
            let result = crate::join_places::prepare_paths(&joined);
            measure.mark("join.query_paths_prepare");
            result
        },
    );
    let mut query_columns = query_columns?;
    let path_columns = path_columns?;
    measure.mark("join.query_columns");
    // Finished marks feed independent query and path preparation. Query columns then feed
    // places, summary and graph, each writing disjoint outputs.
    // All three finish before columns are moved and the graph and joined snapshot are committed.
    let (places, (summary, (graph, graph_seconds))) = rayon::join(
        || {
            let mut measure = crate::scan_timings::Cursor::new();
            let result =
                crate::join_places::columns(&joined, &query_columns, &file_rows, path_columns);
            measure.mark("join.query_places");
            result
        },
        || {
            rayon::join(
                || {
                    let mut measure = crate::scan_timings::Cursor::new();
                    let result = build_summary(store, &joined, &query_columns);
                    measure.mark("join.query");
                    result
                },
                || {
                    let started = std::time::Instant::now();
                    let mut measure = crate::scan_timings::Cursor::new();
                    let result =
                        crate::dependency_graph::Graph::rebuild(store, &joined, &query_columns);
                    measure.mark("join.graph");
                    (result, started.elapsed().as_secs_f64())
                },
            )
        },
    );
    query_columns.extend(places?);
    let summary = summary?;
    let graph = graph?;
    crate::join_incremental::note("dependencyGraphBuildSeconds", json!(graph_seconds));
    crate::join_incremental::note_stage("query", &mut stage);
    measure.mark("join.query_parallel");
    let first_folders = joined.line[L_FOLDER_START]
        .iter()
        .enumerate()
        .map(|(row, start)| {
            if *start == joined.line[L_FOLDER_END][row] {
                empty
            } else {
                folder_column[*start as usize]
            }
        })
        .collect::<Vec<_>>();
    let mut columns = Vec::new();
    for (field, name) in LINE_FIELDS.iter().enumerate() {
        columns.push((
            format!("line.{name}"),
            match *name {
                "namespace" | "key" => "identity",
                "source" => "source",
                _ => "",
            }
            .into(),
            std::mem::take(&mut joined.line[field]),
        ));
    }
    for (ci, culture) in joined.cultures.iter_mut().enumerate() {
        for (field, name) in CULTURE_FIELDS.iter().enumerate() {
            columns.push((
                format!("c{ci}.{name}"),
                String::new(),
                std::mem::take(&mut culture[field]),
            ));
        }
    }
    columns.extend(query_columns);
    columns.push((
        "occurrence.rows".into(),
        String::new(),
        joined.order.clone(),
    ));
    columns.push((
        "manifest.rows".into(),
        String::new(),
        joined.manifest.order.clone(),
    ));
    columns.push((
        "facet.folders".into(),
        "paths".into(),
        folder_column.clone(),
    ));
    columns.push(("facet.files".into(), "paths".into(), file_rows));
    columns.push(("line.folder".into(), "paths".into(), first_folders));
    let mut aliases = serde_json::Map::new();
    let mut chunks = serde_json::Map::new();
    let mut unique_columns: Vec<(String, String, Vec<u32>)> = Vec::new();
    let mut identical = HashMap::<(String, usize, u64), Vec<usize>>::new();
    for column in columns {
        if column.2.len() > crate::snapshot::MAX_SECTION / 4 {
            let mut names = Vec::new();
            for (index, part) in column
                .2
                .chunks(crate::snapshot::MAX_SECTION / 4)
                .enumerate()
            {
                let name = format!("{}.chunk{index}", column.0);
                names.push(name.clone());
                unique_columns.push((name, column.1.clone(), part.to_vec()));
            }
            chunks.insert(column.0, json!(names));
            continue;
        }
        let signature = (column.1.clone(), column.2.len(), {
            // This is only an equality bucket; aliases still require full column equality.
            // Hash the slice directly instead of allocating its encoded bytes.
            let mut hash = rustc_hash::FxHasher::default();
            column.2.hash(&mut hash);
            hash.finish()
        });
        let indices = identical.entry(signature).or_default();
        if let Some(index) = indices.iter().find(|i| unique_columns[**i].2 == column.2) {
            aliases.insert(column.0, json!(unique_columns[*index].0));
        } else {
            indices.push(unique_columns.len());
            unique_columns.push(column);
        }
    }
    let meta = json!({"version":3,"engineSummary":summary,"count":joined.groups.len(),"input":input,"aliases":aliases,"chunks":chunks,"generation":generation,"dependencies":dependencies,"packageNames":joined.packages.names,"packageStarts":joined.packages.starts,"pairs":marks["pairs"],"ambiguous":marks["ambiguous"],"oldCandidates":marks["oldCandidates"],"reducedSourceChecking":joined.pos.iter().zip(&joined.resources).map(|(f,r)|(f.loaded&&!f.has_source)||r.loaded).collect::<Vec<_>>(),"resources":resource_paths});
    let count = joined.groups.len() as u32;
    crate::scan_timings::count("join.lines", u64::from(count));
    crate::scan_timings::count(
        "join.occurrences",
        joined.packages.occurrence[O_SOURCE].len() as u64,
    );
    crate::scan_timings::count("join.cultures", cultures.len() as u64);
    crate::scan_timings::count("join.strings", joined.strings.len() as u64);
    drop(joined);
    let metadata = metadata_bytes(&meta)?;
    require(
        metadata.len() <= 16 * 1024 * 1024,
        "join metadata exceeds bound",
    )?;
    graph.commit(store, &key)?;
    crate::join_incremental::note_stage("encode", &mut stage);
    measure.mark("join.encode");
    let record = store.publish_global(
        "joined",
        &key,
        &unique_columns,
        &metadata,
        &BTreeMap::new(),
        &["joined-base".into()],
    )?;
    crate::join_incremental::note_stage("publish", &mut stage);
    measure.mark("join.publish");
    Ok(JoinOutcome {
        rebuilt: true,
        strategy: Some("full".into()),
        key,
        bytes: record["bytes"].as_u64().ok_or("joined bytes")?,
        count: Some(count),
        key_changes: Some(marks["pairs"].as_array().ok_or("pairs")?.len() as u32),
        affected_lines: None,
    })
}

/// The layer names of a target's localization inputs: its manifest, then each culture's archive
/// and PO, then the native culture's archive if no culture listed it. An output the target
/// lacks is a `<...>` placeholder, which names no file.
pub(crate) fn input_paths(
    target: &Value,
    file_errors: Option<&BTreeMap<String, String>>,
) -> Result<Vec<String>> {
    let cultures = target["cultures"]
        .as_array()
        .ok_or("target cultures absent")?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| "culture must be text".into())
        })
        .collect::<Result<Vec<_>>>()?;
    let mut paths = vec![
        target["outputPaths"]["manifest"]
            .as_str()
            .unwrap_or("<manifest>")
            .to_owned(),
    ];
    for culture in &cultures {
        paths.push(
            target["outputPaths"]["archives"][culture]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("<archive:{culture}>")),
        );
        paths.push(
            target["outputPaths"]["portableObjects"][culture]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("<po:{culture}>")),
        );
    }
    let native_culture = target["nativeCulture"].as_str();
    let native_path =
        native_culture.and_then(|culture| target["outputPaths"]["archives"][culture].as_str());
    if let Some(path) = native_path
        && !paths.iter().any(|value| value == path)
    {
        paths.push(path.to_owned());
    }
    for path in resource_inputs(target, file_errors)?.into_iter().flatten() {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    Ok(paths)
}

/// Per culture, the compiled resource the join reads instead of an archive: the culture's
/// `outputPaths.resources` entry when it has no archive path, or its archive is missing on disk.
/// A culture with an archive never reads its resource, so a recompile changes no join input.
pub(crate) fn resource_inputs(
    target: &Value,
    file_errors: Option<&BTreeMap<String, String>>,
) -> Result<Vec<Option<String>>> {
    let cultures = target["cultures"]
        .as_array()
        .ok_or("target cultures absent")?;
    cultures
        .iter()
        .map(|culture| {
            let culture = culture.as_str().ok_or("culture must be text")?;
            let resource = target["outputPaths"]["resources"][culture].as_str();
            let archive = target["outputPaths"]["archives"][culture].as_str();
            let archive_missing = archive.is_none_or(|path| {
                file_errors
                    .and_then(|errors| errors.get(path))
                    .is_some_and(|code| code == "file_missing")
            });
            Ok(resource.filter(|_| archive_missing).map(str::to_owned))
        })
        .collect()
}

fn build_summary(
    store: &Store,
    joined: &Joined,
    query_columns: &[(String, String, Vec<u32>)],
) -> Result<crate::summary_state::SummaryState> {
    let raw_columns = crate::summary_state::RAW_FIELDS
        .iter()
        .map(|field| {
            query_columns
                .iter()
                .find(|(name, _, _)| name == &format!("query.raw.{field}"))
                .map(|(_, _, values)| values.as_slice())
                .ok_or_else(|| crate::Error::from("summary raw column"))
        })
        .collect::<Result<Vec<_>>>()?;
    let raw_members = query_columns
        .iter()
        .find(|(name, _, _)| name == "query.raw.members")
        .map(|(_, _, values)| values.len())
        .ok_or("summary raw members")?;
    crate::summary_state::SummaryState::build(
        store,
        &joined.packages.names,
        raw_columns[0].len(),
        raw_members,
        |row| {
            let mut values = [0; 7];
            for (index, column) in raw_columns.iter().enumerate() {
                values[index] = *column.get(row).ok_or("summary raw row")?;
            }
            Ok(values)
        },
    )
}

#[cfg(test)]
mod collation_tests {
    use super::*;

    #[test]
    fn sort_keys_order_texts_exactly_as_the_collator_compares_them() {
        let mut texts = [
            "",
            " ",
            "a",
            "A",
            "á",
            "Á",
            "ab",
            "aB",
            "Ab",
            "a b",
            "a-b",
            "a_b",
            "a.b",
            "a1",
            "a10",
            "a2",
            "B",
            "b",
            "ß",
            "ss",
            "Straße",
            "strasse",
            "ﬁle",
            "file",
            "Æ",
            "ae",
            "日本",
            "日本語",
            "にほん",
            "ニホン",
            "한국",
            "Ω",
            "ω",
            "unresolved:/Game/A.A:Name",
            "unresolved:/Game/A.A:name",
            "Game:[\"\",\"KEY\"]",
            "Game:[\"ns\",\"key\"]",
            "\u{301}a",
            "e\u{301}",
            "é",
            "\u{fffd}",
            "😀",
            "a😀",
            "\t",
            "\n",
            "0",
            "00",
            "-1",
        ]
        .iter()
        .map(|text| (*text).to_owned())
        .collect::<Vec<_>>();
        for bytes in [&[0xed, 0xa0, 0x80][..], &[0x61, 0xed, 0xb0, 0x80][..]] {
            texts.push(
                crate::wtf8::Wtf8Buf::from_bytes(bytes.to_vec())
                    .unwrap()
                    .into_view(),
            );
        }
        let alphabet = [
            'a', 'A', 'b', 'z', 'Z', 'é', 'e', '\u{301}', ' ', '-', '_', '.', ':', '/', '0', '9',
            'ß', 'ø', 'Ø', 'ı', 'İ', 'ç', '日', 'ア', 'ㄱ', '😀', '\u{200b}', '"', '[',
        ];
        let mut seed = 0x5eed_u64;
        for _ in 0..400 {
            let mut text = String::new();
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            for _ in 0..(seed >> 60) {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                text.push(alphabet[(seed >> 33) as usize % alphabet.len()]);
            }
            texts.push(text);
        }
        for a in &texts {
            for b in &texts {
                assert_eq!(
                    locale_key(a).cmp(&locale_key(b)),
                    locale(a, b),
                    "{a:?} vs {b:?}"
                );
            }
        }
        let mut order = (0..texts.len() as u32).rev().collect::<Vec<_>>();
        let mut expected = order.clone();
        expected.sort_by(|a, b| locale(&texts[*a as usize], &texts[*b as usize]));
        sort_by_locale(&mut order, &texts);
        assert_eq!(order, expected);
    }
}

#[cfg(test)]
mod policy_tests {
    use super::*;
    #[test]
    fn review_metadata_preserves_utf16_without_changing_scalar_target_paths() {
        let input: JoinInput = serde_json::from_value(json!({
            "projectRoot":"/project", "target":{"name":"\u{f0001}"},
            "review":{"handle":"handle"}, "fileErrors":{"handle":"handle"},
            "stringCodeUnits":{"handle":[0xd800, 0x61, 0xdc00]}
        }))
        .unwrap();
        let expanded = expand_policy(&input).unwrap();
        let output =
            String::from_utf8(metadata_bytes(&json!({"input":expanded})).unwrap()).unwrap();
        assert!(output.contains(r#""\ud800a\udc00":"\ud800a\udc00""#));
        assert!(output.contains("\u{f0001}"));
        assert!(!output.contains("stringCodeUnits"));
        assert!(!output.contains("handle"));
        let mut invalid = input;
        invalid.string_code_units = Some(BTreeMap::from([(String::new(), vec![0xd800])]));
        assert!(expand_policy(&invalid).is_err());
    }
}
