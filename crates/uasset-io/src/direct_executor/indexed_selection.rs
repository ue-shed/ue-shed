//! Packages a class-filtered extraction reads, named by a Project Index that already exists.
//!
//! An extraction without explicit paths whose filters are exact export classes reads the header
//! of every package under `Content` to find the ones that match. When a Project Index for the
//! project is already in its cache, a refresh (incremental through the change journal when it
//! can be) and a class lookup name those packages instead, plus every package whose classes the
//! index cannot rule out. Nothing is created when no index exists, and any index failure falls
//! back to the scan, so results never depend on whether an index was there.

use std::path::{Path, PathBuf};

use super::catalog::{IndexScope, project_id_for};
use super::catalog_binary::BinaryCatalog;
use super::index_diagnostics::default_project_index_cache_root;
use super::project_index_io::{RefreshOptions, open_catalog, refresh};
use super::{Failure, checkpoint};
use crate::cancellation::CancellationToken;
use crate::protocol::ScanFilters;

/// The cache root hosts give the Project Index; without it, the default `uasset index` uses.
pub(crate) const PROJECT_INDEX_CACHE_ROOT_ENV: &str = "UE_SHED_PROJECT_INDEX_CACHE_ROOT";

/// The packages under `<project_root>/Content` that `filters` may match, in the order a scan
/// lists them, or `None` when no usable Project Index exists and the caller must scan.
/// Cancellation is the only error.
pub(crate) fn indexed_candidates(
    project_root: &str,
    filters: &ScanFilters,
    cancellation: &CancellationToken,
) -> Result<Option<Vec<PathBuf>>, Failure> {
    let Some(classes) = exact_classes(filters) else {
        return Ok(None);
    };
    let _span = game_text_index::scan_timings::Span::new("extract.project_index");
    let cache_root = std::env::var_os(PROJECT_INDEX_CACHE_ROOT_ENV)
        .filter(|root| !root.is_empty())
        .map_or_else(default_project_index_cache_root, PathBuf::from);
    // An index of the project's plugins covers its `Content` too.
    for scope in [IndexScope::Content, IndexScope::ContentAndPlugins] {
        if !BinaryCatalog::has_committed(&cache_root, &project_id_for(project_root, scope)) {
            continue;
        }
        match candidates(&cache_root, project_root, scope, classes, cancellation) {
            Ok(paths) => return Ok(Some(paths)),
            Err(error) if error.code == "cancelled" => return Err(error),
            Err(_) => {}
        }
    }
    Ok(None)
}

/// The filter's classes when it filters by exact class paths alone, as the index records them.
fn exact_classes(filters: &ScanFilters) -> Option<&[String]> {
    let classes = filters
        .classes
        .as_deref()
        .filter(|classes| !classes.is_empty() && classes.iter().all(|class| class.contains('/')))?;
    let unset = |values: &Option<Vec<String>>| values.as_deref().is_none_or(<[_]>::is_empty);
    (unset(&filters.class_prefixes) && unset(&filters.class_name_suffixes) && unset(&filters.names))
        .then_some(classes)
}

fn candidates(
    cache_root: &Path,
    project_root: &str,
    scope: IndexScope,
    classes: &[String],
    cancellation: &CancellationToken,
) -> Result<Vec<PathBuf>, Failure> {
    let mut catalog = open_catalog(&cache_root.to_string_lossy(), project_root, scope)?;
    let options = RefreshOptions {
        scope,
        rebuild: false,
        changes: false,
        maximum_changes: 0,
        changed_paths: Vec::new(),
        import: None,
    };
    refresh(&mut catalog, project_root, &options, cancellation, |_| {})?;
    checkpoint(cancellation, "discovery")?;
    let relative = catalog
        .exact_class_candidates(classes)
        .map_err(|error| Failure::new("catalog", error.to_string(), true))?;
    drop(catalog);
    // Built as the scan builds them: `Content` joined to the project root, then each name.
    let content = Path::new(project_root).join("Content");
    let mut paths = relative
        .iter()
        .filter_map(|path| {
            let mut components = path.split(['/', '\\']);
            components
                .next()
                .is_some_and(|mount| mount.eq_ignore_ascii_case("Content"))
                .then(|| {
                    let mut path = content.clone();
                    path.extend(components);
                    path
                })
        })
        .collect::<Vec<_>>();
    paths.sort();
    paths.dedup();
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::exact_classes;
    use crate::protocol::ScanFilters;

    fn filters(classes: &[&str], names: Option<Vec<String>>) -> ScanFilters {
        ScanFilters {
            class_name_suffixes: None,
            class_prefixes: None,
            classes: Some(classes.iter().map(|class| (*class).to_owned()).collect()),
            names,
        }
    }

    #[test]
    fn only_exact_class_filters_use_the_index() {
        let texture = "/Script/Engine.Texture2D";
        assert!(exact_classes(&filters(&[texture], None)).is_some());
        assert!(exact_classes(&filters(&[texture], Some(Vec::new()))).is_some());
        assert!(exact_classes(&filters(&["Texture2D"], None)).is_none());
        assert!(exact_classes(&filters(&[], None)).is_none());
        assert!(exact_classes(&filters(&[texture], Some(vec!["TextProperty".into()]))).is_none());
    }
}
