//! What a host says about a seeded snapshot's files when it imports one: the files that differ from
//! the exporter's, and whether only read-only files may be carried.
//!
//! A host that synced its workspace to the revision a snapshot was exported at knows which files it
//! has changed since. An import carries every other file's committed entry with the local modified
//! time instead of reading its header again (see `project_index::import_listing_changes`). Paths
//! are compared as Windows compares names (each character's simple uppercase), so a host's list
//! need not match the listing's case or separators.

use std::hash::{Hash as _, Hasher as _};
use std::io::BufRead;

use super::project_index::CoordinatorError;
use super::signature_arena::SplitPath;

/// The most changed paths an import's list may hold.
pub(crate) const MAX_IMPORT_CHANGED_PATHS: usize = 8 * 1024 * 1024;
/// The longest changed path, in bytes, an import's list may hold: a Windows long path.
pub(crate) const MAX_IMPORT_CHANGED_PATH_BYTES: usize = 32_767;

/// What a host vouches for when it imports a snapshot: every file the exporter listed matches it
/// except `changed`, and, when `only_read_only`, only read-only files may be carried.
#[derive(Clone, Debug, Default)]
pub(crate) struct Vouching {
    pub(crate) changed: ChangedPathSet,
    pub(crate) only_read_only: bool,
}

/// Project-relative paths, folded and hashed. A hash two paths share only makes the other path
/// count as changed too, which reads its header again: never a wrong entry.
#[derive(Clone, Debug, Default)]
pub(crate) struct ChangedPathSet {
    hashes: Vec<u64>,
}

impl ChangedPathSet {
    /// The set of `paths` (project-relative, either separator, any case and order, duplicates
    /// allowed), or why one of them is malformed: absolute, naming a parent (`..`), empty, too
    /// long, or holding a NUL. Nothing else is checked: a path that names no file is ignored.
    #[cfg(test)]
    pub(crate) fn from_paths<'a>(
        paths: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, CoordinatorError> {
        let mut hashes = Vec::new();
        for (line, path) in paths.into_iter().enumerate() {
            push_path(&mut hashes, path, line + 1)?;
        }
        Ok(Self::sorted(hashes))
    }

    /// [`ChangedPathSet::from_paths`] for a UTF-8 list with one path per line (`\n` or `\r\n`;
    /// blank lines are skipped), read a line at a time.
    pub(crate) fn from_lines(mut reader: impl BufRead) -> Result<Self, CoordinatorError> {
        let mut hashes = Vec::new();
        let mut line = Vec::new();
        let mut number = 0_usize;
        loop {
            line.clear();
            // Room for a line ending and one byte more, which shows a line is too long; the first
            // line may also hold a byte order mark.
            let spare = if number == 0 { 6 } else { 3 };
            let limit = MAX_IMPORT_CHANGED_PATH_BYTES as u64 + spare;
            let read = std::io::Read::take(&mut reader, limit)
                .read_until(b'\n', &mut line)
                .map_err(|error| CoordinatorError::Unavailable {
                    message: format!("cannot read the changed-path list: {error}"),
                })?;
            if read == 0 {
                break;
            }
            number += 1;
            // Editors and shells on Windows may start a UTF-8 file with a byte order mark.
            if number == 1 && line.starts_with(b"\xef\xbb\xbf") {
                line.drain(..3);
            }
            if line.last() != Some(&b'\n') && line.len() > MAX_IMPORT_CHANGED_PATH_BYTES {
                return Err(invalid(number, "is longer than 32,767 bytes"));
            }
            while matches!(line.last(), Some(b'\n' | b'\r')) {
                line.pop();
            }
            if line.is_empty() {
                continue;
            }
            let path = std::str::from_utf8(&line).map_err(|_| invalid(number, "is not UTF-8"))?;
            push_path(&mut hashes, path, number)?;
        }
        Ok(Self::sorted(hashes))
    }

    fn sorted(mut hashes: Vec<u64>) -> Self {
        hashes.sort_unstable();
        hashes.dedup();
        hashes.shrink_to_fit();
        Self { hashes }
    }

    /// How many distinct paths (by hash) the set holds.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.hashes.len()
    }

    /// Whether the set holds `path` (a listed, `/`-separated project-relative path).
    pub(crate) fn contains(&self, path: SplitPath<'_>) -> bool {
        !self.hashes.is_empty()
            && self
                .hashes
                .binary_search(&folded_hash([path.head, path.tail]))
                .is_ok()
    }
}

fn invalid(line: usize, problem: &str) -> CoordinatorError {
    CoordinatorError::InvalidRequest {
        message: format!(
            "changed path {line} {problem}; list project-relative paths such as Content/Maps/Main.umap"
        ),
    }
}

/// Checks and normalizes one changed path, then adds its hash.
fn push_path(hashes: &mut Vec<u64>, path: &str, line: usize) -> Result<(), CoordinatorError> {
    if path.len() > MAX_IMPORT_CHANGED_PATH_BYTES {
        return Err(invalid(line, "is longer than 32,767 bytes"));
    }
    if path.contains('\0') {
        return Err(invalid(line, "holds a NUL character"));
    }
    if path.starts_with(['/', '\\']) || has_drive(path) {
        return Err(invalid(line, "is absolute"));
    }
    let mut normalized = String::with_capacity(path.len());
    for segment in path.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => return Err(invalid(line, "names a parent directory (..)")),
            segment => {
                if !normalized.is_empty() {
                    normalized.push('/');
                }
                normalized.push_str(segment);
            }
        }
    }
    if normalized.is_empty() {
        return Err(invalid(line, "is empty"));
    }
    if hashes.len() >= MAX_IMPORT_CHANGED_PATHS {
        return Err(CoordinatorError::InvalidRequest {
            message: format!(
                "the changed-path list holds more than {MAX_IMPORT_CHANGED_PATHS} paths"
            ),
        });
    }
    hashes.push(folded_hash([normalized.as_str(), ""]));
    Ok(())
}

/// Whether `path` starts with a drive (`C:`), as a Windows absolute or drive-relative path does.
fn has_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// A character as Windows compares file names: its simple uppercase mapping, when it has one.
fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_uppercase();
    }
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}

/// The hash of `parts` joined and folded. Deterministic: the same in every process.
pub(crate) fn folded_hash<'a>(parts: impl IntoIterator<Item = &'a str>) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    for part in parts {
        for c in part.chars() {
            fold(c).hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// The folded hash of an entry's bundle stem (its path without its last extension), so a package
/// and its sidecars, in whatever case, share one.
pub(crate) fn bundle_stem_hash(path: SplitPath<'_>) -> u64 {
    match path.tail.rsplit_once('.') {
        Some((stem, _)) => folded_hash([path.head, stem]),
        None => match path.head.rsplit_once('.') {
            Some((stem, _)) => folded_hash([stem]),
            None => folded_hash([path.head, path.tail]),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(path: &str) -> SplitPath<'_> {
        let at = path.rfind('/').map_or(0, |slash| slash + 1);
        SplitPath {
            head: &path[..at],
            tail: &path[at..],
        }
    }

    #[test]
    fn paths_match_in_any_case_separator_and_order() {
        let set = ChangedPathSet::from_paths([
            "content\\Maps\\MAIN.umap",
            "Content/Maps/Main.umap",
            "./Content//Ünïcode/Straße.uasset",
            "Content/Data/DT_Items.uexp",
        ])
        .unwrap();
        assert_eq!(set.len(), 3);
        assert!(set.contains(split("Content/Maps/Main.umap")));
        assert!(set.contains(split("CONTENT/maps/main.UMAP")));
        assert!(set.contains(split("Content/ÜNÏCODE/STRAßE.uasset")));
        assert!(set.contains(split("Content/Data/DT_Items.uexp")));
        assert!(!set.contains(split("Content/Data/DT_Items.uasset")));
        assert!(!ChangedPathSet::default().contains(split("Content/Maps/Main.umap")));
    }

    #[test]
    fn malformed_paths_are_rejected_with_their_line() {
        for (path, problem) in [
            ("/Content/A.uasset", "absolute"),
            ("\\\\server\\share\\A.uasset", "absolute"),
            ("C:/Project/Content/A.uasset", "absolute"),
            ("c:Content/A.uasset", "absolute"),
            ("Content/../A.uasset", "parent"),
            ("..\\A.uasset", "parent"),
            ("./", "empty"),
            ("Content/A\0.uasset", "NUL"),
        ] {
            let error = ChangedPathSet::from_paths(["Content/Fine.uasset", path]).unwrap_err();
            let CoordinatorError::InvalidRequest { message } = error else {
                panic!("{path:?} gave {error:?}");
            };
            assert!(message.contains("changed path 2"), "{message}");
            assert!(message.contains(problem), "{path:?}: {message}");
        }
        let long = "a".repeat(MAX_IMPORT_CHANGED_PATH_BYTES + 1);
        assert!(ChangedPathSet::from_paths([long.as_str()]).is_err());
    }

    #[test]
    fn lists_read_a_line_at_a_time_and_skip_blank_lines() {
        let list = "Content/A.uasset\r\n\nContent\\B.uexp\n\r\ncontent/a.UASSET";
        let set = ChangedPathSet::from_lines(list.as_bytes()).unwrap();
        assert_eq!(set.len(), 2);
        assert!(set.contains(split("Content/B.uexp")));
        let error = ChangedPathSet::from_lines("A.uasset\n../B.uasset\n".as_bytes()).unwrap_err();
        assert!(
            matches!(error, CoordinatorError::InvalidRequest { message } if message.contains("changed path 2"))
        );
        let long = format!("{}\n", "a".repeat(MAX_IMPORT_CHANGED_PATH_BYTES + 10));
        assert!(ChangedPathSet::from_lines(long.as_bytes()).is_err());
        assert!(ChangedPathSet::from_lines(&b"Content/\xff.uasset\n"[..]).is_err());
        assert_eq!(ChangedPathSet::from_lines(&b""[..]).unwrap().len(), 0);
        let marked =
            ChangedPathSet::from_lines("\u{feff}Content/A.uasset\nContent/B.uexp\n".as_bytes())
                .unwrap();
        assert_eq!(marked.len(), 2);
        assert!(marked.contains(split("Content/A.uasset")));
        assert!(ChangedPathSet::from_lines("\u{feff}C:/A.uasset\n".as_bytes()).is_err());
        // The length limit is the same with a mark and without.
        for mark in ["", "\u{feff}"] {
            for ending in ["", "\n", "\r\n"] {
                let list = |length: usize| format!("{mark}{}{ending}", "a".repeat(length));
                let longest = list(MAX_IMPORT_CHANGED_PATH_BYTES);
                let set = ChangedPathSet::from_lines(longest.as_bytes()).unwrap();
                assert_eq!(set.len(), 1);
                for over in 1..8 {
                    let long = list(MAX_IMPORT_CHANGED_PATH_BYTES + over);
                    assert!(ChangedPathSet::from_lines(long.as_bytes()).is_err());
                }
            }
        }
    }

    #[test]
    fn a_bundle_shares_one_stem_hash_in_any_case() {
        let package = bundle_stem_hash(split("Content/Data/DT_Items.uasset"));
        assert_eq!(
            package,
            bundle_stem_hash(split("Content/Data/DT_Items.uexp"))
        );
        assert_eq!(
            package,
            bundle_stem_hash(split("Content/data/dt_items.UBULK"))
        );
        assert_ne!(
            package,
            bundle_stem_hash(split("Content/Data/DT_Items2.uexp"))
        );
        let joined = SplitPath {
            head: "Content/Data/DT_Items.u",
            tail: "exp",
        };
        assert_eq!(package, bundle_stem_hash(joined));
    }
}
