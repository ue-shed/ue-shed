//! Numeric joined input views, with no per-row authored objects.
const LOCALIZATION_FIELDS: [&str; 12] = [
    "namespace",
    "key",
    "source",
    "translation",
    "path",
    "notes",
    "metadata",
    "source-extra",
    "translation-extra",
    "po-extra",
    "options",
    "ordinal",
];
use crate::join_policy::{ABSENT, GatherPolicy, relative_package, uri_component};
use crate::snapshot::{Reader, integers};
use crate::store::{Store, decode_ids, section};
use crate::{Result, require};
use serde_json::Value;

pub(crate) const NS: usize = 0;
pub(crate) const KEY: usize = 1;
pub(crate) const SOURCE: usize = 2;
pub(crate) const TRANSLATION: usize = 3;
pub(crate) const PATH: usize = 4;
pub(crate) const NOTES: usize = 5;
pub(crate) const METADATA: usize = 6;
pub(crate) const SOURCE_EXTRA: usize = 7;
pub(crate) const TRANSLATION_EXTRA: usize = 8;
pub(crate) const OPTIONS: usize = 10;
pub(crate) const ORDINAL: usize = 11;
pub(crate) fn layer(store: &Store, name: &str) -> Result<Option<(Reader, Value)>> {
    let Some(key) = store.root["active"][name]
        .as_str()
        .or_else(|| store.root["layers"].get(name).map(|_| name))
    else {
        return Ok(None);
    };
    let record = &store.root["layers"][key];
    Ok(Some((
        Reader::open(
            &store
                .directory
                .join(record["file"].as_str().ok_or("layer file absent")?),
        )?,
        record.clone(),
    )))
}
pub(crate) fn column(reader: &mut Reader, record: &Value, name: &str) -> Result<Vec<u32>> {
    let data = section(reader, name)?;
    if record["stringColumns"].get(name).is_some() {
        decode_ids(&data, record["idEncoding"] == "delta32")
    } else {
        integers(&data)
    }
}
pub(crate) struct FileColumns {
    pub name: String,
    pub columns: [Vec<u32>; 12],
    pub order: Vec<u32>,
    pub loaded: bool,
    pub missing: bool,
    pub has_source: bool,
    pub prefix: String,
    /// A compiled resource's `SourceStringHash` per row; empty for other formats.
    pub hashes: Vec<u32>,
    /// Whether the resource's hash formula was proven for its version.
    pub verified: bool,
}
impl FileColumns {
    pub fn load(store: &Store, name: String, failure: Option<&str>) -> Result<Self> {
        let mut result = Self {
            name,
            columns: std::array::from_fn(|_| Vec::new()),
            order: Vec::new(),
            loaded: false,
            missing: failure.is_none_or(|f| f == "file_missing"),
            has_source: false,
            prefix: String::new(),
            hashes: Vec::new(),
            verified: false,
        };
        // An active layer can belong to an earlier successful import. A current failure
        // must hide that evidence without deleting snapshots pinned by older readers.
        if failure.is_some() {
            return Ok(result);
        }
        if let Some((mut reader, record)) = layer(store, &result.name)? {
            let meta: Value = serde_json::from_slice(&section(&reader, "file.meta")?)?;
            let count = meta["count"].as_u64().ok_or("file count absent")? as usize;
            result.loaded = true;
            result.missing = false;
            result.has_source = meta["hasSourceText"]
                .as_bool()
                .ok_or("source availability absent")?;
            result.prefix = meta["pathPrefix"].as_str().unwrap_or("").into();
            if meta["format"] == "locres" {
                result.verified = meta["sourceHashVerified"] == true;
                result.hashes = column(&mut reader, &record, "entry.source-hash")?;
                require(result.hashes.len() == count, "join resource hash length")?;
            }
            for (field, name) in LOCALIZATION_FIELDS.iter().enumerate() {
                // Native translations may be the foreign source, including their metadata.
                // PO extras are only needed for hydration.
                if field == 9 {
                    continue;
                }
                result.columns[field] = column(&mut reader, &record, &format!("entry.{name}"))?;
                require(
                    result.columns[field].len() == count,
                    "join file column lengths differ",
                )?;
            }
            result.order = (0..count as u32).collect();
            let c = &result.columns;
            result.order.sort_by_key(|row| {
                let row = *row as usize;
                (c[NS][row], c[KEY][row], c[ORDINAL][row])
            });
        }
        Ok(result)
    }
    pub fn path(&self, row: usize, strings: &[String]) -> Result<String> {
        let path = strings
            .get(self.columns[PATH][row] as usize)
            .ok_or("manifest path ID")?;
        Ok(if self.columns[OPTIONS][row] & 1024 != 0 {
            format!("{}{path}", self.prefix)
        } else {
            path.clone()
        })
    }
    pub fn lookup(&self, namespace: u32, key: u32, cursor: &mut usize) -> (u32, usize) {
        let c = &self.columns;
        while let Some(row) = self.order.get(*cursor) {
            let row = *row as usize;
            if c[OPTIONS][row] & 16 != 0 || (c[NS][row], c[KEY][row]) < (namespace, key) {
                *cursor += 1;
            } else {
                break;
            }
        }
        let start = *cursor;
        while self
            .order
            .get(*cursor)
            .is_some_and(|row| (c[NS][*row as usize], c[KEY][*row as usize]) == (namespace, key))
        {
            *cursor += 1;
        }
        (
            if *cursor == start {
                ABSENT
            } else {
                self.order[start]
            },
            *cursor - start,
        )
    }
}
pub(crate) const OCCURRENCE_FIELDS: [&str; 14] = [
    "source",
    "notes",
    "namespace",
    "key",
    "object",
    "property",
    "class",
    "row",
    "identity",
    "location",
    "editable",
    "gather",
    "audience",
    "copies",
];
pub(crate) const O_SOURCE: usize = 0;
pub(crate) const O_NOTES: usize = 1;
pub(crate) const O_NS: usize = 2;
pub(crate) const O_KEY: usize = 3;
pub(crate) const O_OBJECT: usize = 4;
pub(crate) const O_PROPERTY: usize = 5;
pub(crate) const O_CLASS: usize = 6;
pub(crate) const O_ROW: usize = 7;
pub(crate) const O_IDENTITY: usize = 8;
pub(crate) const O_LOCATION: usize = 9;
pub(crate) const O_EDITABLE: usize = 10;
pub(crate) const O_GATHER: usize = 11;
pub(crate) const O_AUDIENCE: usize = 12;
pub(crate) const O_COPIES: usize = 13;
/// `occurrence.location` of a code place, beside asset property (0), Data Table cell (1) and
/// String Table entry (2).
pub(crate) const CODE_PLACE: u32 = 3;
/// `occurrence.gather` of code text the target's gather leaves out.
pub(crate) const CODE_LEFT_OUT: u32 = 3;
pub(crate) use crate::package_text_contract::code_layer;
pub(crate) struct PackageColumns {
    pub names: Vec<String>,
    pub starts: Vec<u32>,
    pub occurrence: [Vec<u32>; 14],
    pub package_row: Vec<u32>,
    pub paths: Vec<u32>,
    pub status: Vec<u32>,
    pub coverage: Vec<u32>,
    pub relative_paths: Vec<String>,
    pub statuses: rustc_hash::FxHashMap<String, u32>,
}
struct LoadedShard {
    paths: Vec<u32>,
    status: Vec<u32>,
    starts: Vec<u32>,
    occurrence: [Vec<u32>; 14],
    relative_paths: Vec<String>,
    status_keys: Vec<(String, u32)>,
}
impl PackageColumns {
    pub fn load(store: &Store, strings: &[String], project: &str, target: &Value) -> Result<Self> {
        use rayon::prelude::*;
        let code = target["name"].as_str().map(code_layer);
        let mut names: Vec<_> = store.root["active"]
            .as_object()
            .ok_or("active layers absent")?
            .keys()
            .filter(|s| s.starts_with("package-text.") || code.as_ref() == Some(*s))
            .cloned()
            .collect();
        names.sort_unstable();
        let shards = names
            .par_iter()
            .map(|name| -> Result<LoadedShard> {
                let (mut reader, record) = layer(store, name)?.ok_or("package shard absent")?;
                let paths = column(&mut reader, &record, "package.path")?;
                let status = column(&mut reader, &record, "package.status")?;
                let starts = column(&mut reader, &record, "package.occurrence_start")?;
                require(
                    starts.len() == paths.len() + 1 && status.len() == paths.len(),
                    "package range length",
                )?;
                let mut occurrence: [Vec<u32>; 14] = std::array::from_fn(|_| Vec::new());
                for (field, field_name) in OCCURRENCE_FIELDS.iter().enumerate() {
                    occurrence[field] =
                        column(&mut reader, &record, &format!("occurrence.{field_name}"))?;
                }
                let occ_len = occurrence[O_SOURCE].len();
                require(
                    occurrence.iter().all(|v| v.len() == occ_len),
                    "occurrence column lengths differ",
                )?;
                let mut relative_paths = Vec::with_capacity(paths.len());
                let mut status_keys = Vec::with_capacity(paths.len());
                for row in 0..paths.len() {
                    require(
                        starts[row] <= starts[row + 1] && starts[row + 1] as usize <= occ_len,
                        "package occurrence range",
                    )?;
                    let next = if status[row] == 2 { 1 } else { status[row] };
                    let path = relative_package(
                        project,
                        strings.get(paths[row] as usize).ok_or("package path ID")?,
                    );
                    let key = crate::join_policy::normalized(&path).to_lowercase();
                    status_keys.push((key, next));
                    relative_paths.push(path);
                }
                Ok(LoadedShard {
                    paths,
                    status,
                    starts,
                    occurrence,
                    relative_paths,
                    status_keys,
                })
            })
            .collect::<Result<Vec<_>>>()?;

        let total_packages: usize = shards.iter().map(|s| s.paths.len()).sum();
        let total_occurrences: usize = shards.iter().map(|s| s.occurrence[O_SOURCE].len()).sum();
        let mut result = Self {
            names,
            starts: Vec::with_capacity(shards.len() + 1),
            occurrence: std::array::from_fn(|_| Vec::with_capacity(total_occurrences)),
            package_row: vec![0; total_occurrences],
            paths: Vec::with_capacity(total_packages),
            status: Vec::with_capacity(total_packages),
            coverage: Vec::with_capacity(total_occurrences),
            relative_paths: Vec::with_capacity(total_packages),
            statuses: rustc_hash::FxHashMap::with_capacity_and_hasher(
                total_packages,
                Default::default(),
            ),
        };
        let mut offset = 0usize;
        for shard in shards {
            result.starts.push(offset as u32);
            let occ_len = shard.occurrence[O_SOURCE].len();
            for (dst, src) in result.occurrence.iter_mut().zip(shard.occurrence) {
                dst.extend(src);
            }
            let base_package = result.paths.len() as u32;
            for row in 0..shard.paths.len() {
                let package = base_package + row as u32;
                let next = if shard.status[row] == 2 {
                    1
                } else {
                    shard.status[row]
                };
                result.package_row
                    [offset + shard.starts[row] as usize..offset + shard.starts[row + 1] as usize]
                    .fill(package);
                result.status.push(next);
            }
            result.paths.extend(shard.paths);
            result.relative_paths.extend(shard.relative_paths);
            for (key, next) in shard.status_keys {
                let previous = result.statuses.get(&key).copied();
                if previous != Some(3) && !(previous == Some(1) && next == 0) {
                    result.statuses.insert(key, next);
                }
            }
            offset += occ_len;
        }
        result.starts.push(offset as u32);
        let count = result.occurrence[O_SOURCE].len();
        let policy = GatherPolicy::from_target(target)?;
        let mut ratings = rustc_hash::FxHashMap::<(u32, u32, u32), u32>::default();
        for row in 0..count {
            let package = result.package_row[row];
            let class = result.occurrence[O_CLASS][row];
            let kind = result.occurrence[O_LOCATION][row];
            // The scan read the code with the target's own steps; it marks what they leave out.
            let rating = if kind == CODE_PLACE {
                u32::from(result.occurrence[O_GATHER][row] != CODE_LEFT_OUT)
            } else if let Some(value) = ratings.get(&(package, class, kind)) {
                *value
            } else {
                let value = policy.coverage(
                    &result.relative_paths[package as usize],
                    strings.get(class as usize).ok_or("class ID")?,
                    kind,
                );
                ratings.insert((package, class, kind), value);
                value
            };
            result.coverage.push(rating);
        }
        Ok(result)
    }
    pub fn status(&self, path: &str) -> Option<u32> {
        let key = crate::join_policy::normalized(path).to_lowercase();
        self.statuses.get(&key).copied().or_else(|| {
            self.statuses
                .get(
                    &key.strip_suffix(".uasset")
                        .map_or_else(|| key.clone(), |base| format!("{base}.umap")),
                )
                .copied()
        })
    }
    /// Package layers are published from a complete inventory. No layers means preparation has
    /// not run; an empty published layer means the prepared project really has no packages.
    pub fn absence_is_known(&self, path: &str) -> bool {
        match self.status(path) {
            Some(0) => true,
            None => !self.names.is_empty(),
            _ => false,
        }
    }
    /// The String Table entry a place defines, as `(table, key)`: an asset String Table's object
    /// and entry, or for a `LOCTABLE_*` code place, the table ID it carries in its wrapper's
    /// column, and its key. References name the same pair.
    pub fn table_entry(&self, row: usize, strings: &[String], empty: u32) -> Option<(u32, u32)> {
        let c = &self.occurrence;
        if c[O_IDENTITY][row] != 0 || c[O_KEY][row] == empty {
            return None;
        }
        match c[O_LOCATION][row] {
            2 => Some((c[O_OBJECT][row], c[O_ROW][row])),
            CODE_PLACE
                if c[O_CLASS][row] != empty
                    && code_table_macro(&strings[c[O_PROPERTY][row] as usize]) =>
            {
                Some((c[O_CLASS][row], c[O_KEY][row]))
            }
            _ => None,
        }
    }
    pub fn unit_id(&self, row: usize, strings: &[String], empty: u32) -> Result<String> {
        let c = &self.occurrence;
        let text = |field: usize| -> Result<&str> {
            strings
                .get(c[field][row] as usize)
                .map(String::as_str)
                .ok_or_else(|| "unit string ID".into())
        };
        if c[O_IDENTITY][row] < 2 && c[O_KEY][row] != empty {
            // One unit per key Unreal translates: without the package marker, as gathered text
            // has it. String Table entries and references keep their namespace or table.
            let namespace = text(O_NS)?;
            return Ok(format!(
                "{}:{}:{}",
                if c[O_IDENTITY][row] == 0 {
                    "unreal"
                } else {
                    "string-table"
                },
                uri_component(
                    if c[O_IDENTITY][row] == 0 && !keeps_namespace(c[O_LOCATION][row]) {
                        crate::join_policy::strip_namespace(namespace)
                    } else {
                        namespace
                    }
                ),
                uri_component(text(O_KEY)?)
            ));
        }
        let suffix = match c[O_LOCATION][row] {
            2 => format!("entry:{}", text(O_ROW)?),
            1 => format!("row:{}:property:{}", text(O_ROW)?, text(O_PROPERTY)?),
            CODE_PLACE => format!("line:{}:macro:{}", text(O_ROW)?, text(O_PROPERTY)?),
            _ => format!("property:{}", text(O_PROPERTY)?),
        };
        Ok(format!(
            "occurrence:{}:{suffix}:{}",
            text(O_OBJECT)?,
            self.relative_paths[self.package_row[row] as usize]
        ))
    }
}

/// Whether a code place's macro defines a String Table entry. Such a place has no wrapper; its
/// class column holds the table ID instead.
pub(crate) fn code_table_macro(name: &str) -> bool {
    name.starts_with("LOCTABLE_")
}

/// Whether a place's namespace is kept as saved. Unreal strips the package marker from `FText`
/// in packages; String Table entries keep theirs, and code text never had one.
pub(crate) fn keeps_namespace(location: u32) -> bool {
    location == 2 || location == CODE_PLACE
}

/// A place's origin bit in `ORIGINS`: String Table, Data Table, asset, or for code text, `cpp` or
/// `other_source` by its file, as a manifest path is judged.
pub(crate) fn place_origin<'a>(location: u32, file: impl FnOnce() -> &'a str) -> u32 {
    match location {
        2 => 0,
        1 => 1,
        CODE_PLACE => crate::join_policy::origin(file()),
        _ => 2,
    }
}
