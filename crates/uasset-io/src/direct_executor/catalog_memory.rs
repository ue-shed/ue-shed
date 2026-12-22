//! In-memory Catalog adapter for coordinator conformance tests, and the reference the binary
//! Catalog is diffed against on every page.
//!
//! This adapter exercises the same refresh coordinator as production without naming SQL, journals,
//! or migrations.

use std::collections::{BTreeMap, BTreeSet};

use super::catalog::{
    Catalog, CatalogError, CatalogSnapshotEntry, CatalogStatus, EntryKind, Generation,
    HeaderEvidence, MountPoint, PackageSignature, PlainEvidence, ProjectId, QueryItem, QueryKind,
    QueryPage, QueryRequest, RefreshSummary, StagedPackage, StagingToken, item_path,
    parse_page_cursor, validate_page_limit,
};
use super::catalog_dependencies::{DependencyGraph, dependency_page};
use super::project_index::CatalogSnapshot;

#[derive(Clone, Debug)]
struct CommittedRow {
    signature: PackageSignature,
    header: Option<HeaderEvidence>,
}

#[derive(Clone, Debug)]
struct CommittedState {
    generation: Generation,
    summary: RefreshSummary,
    rows: BTreeMap<String, CommittedRow>,
}

#[derive(Debug)]
struct StagingState {
    token: Generation,
    observed: BTreeSet<String>,
    rows: BTreeMap<String, CommittedRow>,
}

/// Disposable in-memory Catalog keyed by project identity.
#[derive(Debug, Default)]
pub struct MemoryCatalog {
    project_id: Option<ProjectId>,
    committed: Option<CommittedState>,
    staging: Option<StagingState>,
    /// Whether the committed generation is a seed no refresh has committed over yet.
    seeded: bool,
}

impl MemoryCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// A catalog holding `exporter`'s committed generation as a seed another workspace imported,
    /// as a binary Catalog holds an exported snapshot it staged for an import.
    pub fn seeded_from(exporter: &Self) -> Self {
        Self {
            project_id: exporter.project_id.clone(),
            committed: exporter.committed.clone(),
            staging: None,
            seeded: exporter.committed.is_some(),
        }
    }

    fn require_project(&self, project_id: &ProjectId) -> Result<(), CatalogError> {
        match &self.project_id {
            Some(current) if current == project_id => Ok(()),
            Some(_) => Err(CatalogError::InvalidRequest {
                message: "query project identity does not match the open Catalog".to_owned(),
            }),
            None => Err(CatalogError::InvalidRequest {
                message: "Catalog has no committed project identity".to_owned(),
            }),
        }
    }

    fn ensure_project(&mut self, project_id: ProjectId) {
        self.project_id = Some(project_id);
    }
}

impl Catalog for MemoryCatalog {
    type Preparer = PlainEvidence;

    fn status(&self) -> CatalogStatus {
        match &self.committed {
            Some(state) => CatalogStatus::Ready {
                summary: state.summary.clone(),
            },
            None => CatalogStatus::Absent,
        }
    }

    fn committed_generation(&self) -> Option<Generation> {
        self.committed.as_ref().map(|state| state.generation)
    }

    fn lookup_committed(
        &self,
        relative_path: &str,
    ) -> Option<(PackageSignature, Option<HeaderEvidence>)> {
        self.committed.as_ref().and_then(|state| {
            state
                .rows
                .get(relative_path)
                .map(|row| (row.signature.clone(), row.header.clone()))
        })
    }

    fn begin_refresh(&mut self) -> Result<StagingToken, CatalogError> {
        if self.staging.is_some() {
            return Err(CatalogError::Unavailable {
                message: "a Project Index refresh is already in progress".to_owned(),
            });
        }
        let generation = self
            .committed
            .as_ref()
            .map(|state| state.generation.next())
            .unwrap_or(Generation::new(1));
        self.staging = Some(StagingState {
            token: generation,
            observed: BTreeSet::new(),
            rows: BTreeMap::new(),
        });
        Ok(StagingToken { generation })
    }

    fn observe_unchanged(
        &mut self,
        token: &StagingToken,
        relative_path: &str,
    ) -> Result<(), CatalogError> {
        let staging = self
            .staging
            .as_mut()
            .ok_or_else(|| CatalogError::Unavailable {
                message: "no Project Index refresh is in progress".to_owned(),
            })?;
        if staging.token != token.generation {
            return Err(CatalogError::InvalidRequest {
                message: "staging token does not match the active refresh".to_owned(),
            });
        }
        staging.observed.insert(relative_path.to_owned());
        Ok(())
    }

    fn accepts_vouched_entries(&self) -> bool {
        self.seeded
    }

    fn observe_vouched_committed(
        &mut self,
        token: &StagingToken,
        relative_path: super::signature_arena::SplitPath<'_>,
        _committed_index: usize,
        modified_nanos: u64,
    ) -> Result<(), CatalogError> {
        if !self.seeded {
            return Err(CatalogError::InvalidRequest {
                message: "only a seed accepts vouched entries".to_owned(),
            });
        }
        let path = relative_path.to_string();
        let row = self
            .committed
            .as_ref()
            .and_then(|state| state.rows.get(&path))
            .cloned()
            .ok_or_else(|| CatalogError::InvalidRequest {
                message: format!("vouched entry {path} is not committed"),
            })?;
        let mut signature = row.signature;
        signature.modified_nanos = modified_nanos;
        self.stage_observed(
            token,
            StagedPackage {
                signature,
                header: row.header,
            },
        )
    }

    fn stage_observed(
        &mut self,
        token: &StagingToken,
        entry: StagedPackage,
    ) -> Result<(), CatalogError> {
        let staging = self
            .staging
            .as_mut()
            .ok_or_else(|| CatalogError::Unavailable {
                message: "no Project Index refresh is in progress".to_owned(),
            })?;
        if staging.token != token.generation {
            return Err(CatalogError::InvalidRequest {
                message: "staging token does not match the active refresh".to_owned(),
            });
        }
        staging
            .observed
            .insert(entry.signature.relative_path.clone());
        staging.rows.insert(
            entry.signature.relative_path.clone(),
            CommittedRow {
                signature: entry.signature,
                header: entry.header,
            },
        );
        Ok(())
    }

    fn evidence_preparer(&mut self, _token: &StagingToken) -> Result<PlainEvidence, CatalogError> {
        Ok(PlainEvidence)
    }

    fn stage_prepared(
        &mut self,
        token: &StagingToken,
        signature: &PackageSignature,
        header: Option<HeaderEvidence>,
    ) -> Result<(), CatalogError> {
        self.stage_observed(
            token,
            StagedPackage {
                signature: signature.clone(),
                header,
            },
        )
    }

    fn release_prepared(
        &mut self,
        _token: &StagingToken,
        _prepared: HeaderEvidence,
    ) -> Result<(), CatalogError> {
        Ok(())
    }

    fn commit_refresh(
        &mut self,
        token: StagingToken,
        summary: RefreshSummary,
    ) -> Result<Generation, CatalogError> {
        let staging = self
            .staging
            .take()
            .ok_or_else(|| CatalogError::Unavailable {
                message: "no Project Index refresh is in progress".to_owned(),
            })?;
        if staging.token != token.generation {
            self.staging = Some(staging);
            return Err(CatalogError::InvalidRequest {
                message: "staging token does not match the active refresh".to_owned(),
            });
        }
        if summary.generation != token.generation {
            self.staging = Some(staging);
            return Err(CatalogError::InvalidRequest {
                message: "refresh summary generation does not match the staging token".to_owned(),
            });
        }
        let mut rows = self
            .committed
            .as_ref()
            .map(|state| state.rows.clone())
            .unwrap_or_default();
        rows.retain(|path, _| staging.observed.contains(path));
        rows.extend(staging.rows);
        let mut summary = summary;
        summary.inventory_digest = (summary.completeness == super::catalog::Completeness::Complete)
            .then(|| inventory_sum(&rows).digest(summary.package_count));
        self.ensure_project(summary.project_id.clone());
        self.seeded = false;
        self.committed = Some(CommittedState {
            generation: token.generation,
            summary,
            rows,
        });
        Ok(token.generation)
    }

    fn discard_refresh(&mut self, token: StagingToken) -> Result<(), CatalogError> {
        match self.staging.take() {
            Some(staging) if staging.token == token.generation => Ok(()),
            Some(staging) => {
                self.staging = Some(staging);
                Err(CatalogError::InvalidRequest {
                    message: "staging token does not match the active refresh".to_owned(),
                })
            }
            None => Ok(()),
        }
    }

    fn clear_for_rebuild(&mut self) -> Result<(), CatalogError> {
        self.staging = None;
        self.committed = None;
        self.seeded = false;
        Ok(())
    }

    fn query(&self, request: &QueryRequest) -> Result<QueryPage, CatalogError> {
        self.require_project(&request.project_id)?;
        validate_page_limit(request.limit)?;
        let Some(state) = &self.committed else {
            return Err(CatalogError::InvalidRequest {
                message: "No committed Project Index generation matches that project identity."
                    .to_owned(),
            });
        };
        if state.generation != request.expected_generation {
            return Err(CatalogError::StaleGeneration {
                expected: request.expected_generation,
                actual: state.generation,
            });
        }
        let after = parse_page_cursor(request.cursor.as_deref())?;
        if matches!(
            request.kind,
            QueryKind::Dependencies { .. } | QueryKind::Dependents { .. }
        ) {
            let (items, next_cursor) =
                dependency_page(&MemoryGraph(state), &request.kind, &after, request.limit)?;
            return Ok(QueryPage {
                project_id: request.project_id.clone(),
                generation: state.generation,
                items,
                next_cursor,
            });
        }
        super::catalog::validate_union_filters(&request.kind)?;
        let items = collect_items(&state.rows, request);
        let mut page_items: Vec<QueryItem> = items
            .into_iter()
            .filter(|item| item_path(item) > after.as_str())
            .collect();
        let has_more = page_items.len() > request.limit;
        page_items.truncate(request.limit);
        let next_cursor = has_more
            .then(|| page_items.last().map(|item| item_path(item).to_owned()))
            .flatten();
        Ok(QueryPage {
            project_id: request.project_id.clone(),
            generation: state.generation,
            items: page_items,
            next_cursor,
        })
    }
}

impl CatalogSnapshot for MemoryCatalog {
    fn committed_inventory_is_local(&self) -> bool {
        !self.seeded
    }

    fn committed_entries(&self) -> Result<Vec<CatalogSnapshotEntry>, CatalogError> {
        Ok(self
            .committed
            .as_ref()
            .map(|state| {
                state
                    .rows
                    .values()
                    .map(|row| CatalogSnapshotEntry {
                        signature: row.signature.clone(),
                        header_profile_version: row
                            .header
                            .as_ref()
                            .map(|header| header.profile_version),
                        header_failure: row
                            .header
                            .as_ref()
                            .is_some_and(|header| header.failure_code.is_some()),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}

/// Straightforward scans over committed rows: the reference the binary adapter must match.
struct MemoryGraph<'a>(&'a CommittedState);

impl DependencyGraph for MemoryGraph<'_> {
    type Node = String;

    fn mount_points(&self) -> &[MountPoint] {
        &self.0.summary.mounts
    }

    fn package_at(
        &self,
        relative_path: &str,
        ignore_case: bool,
    ) -> Result<Option<String>, CatalogError> {
        let packages = || {
            self.0
                .rows
                .values()
                .filter(|row| row.signature.kind == EntryKind::Package)
        };
        Ok(packages()
            .find(|row| row.signature.relative_path == relative_path)
            .or_else(|| {
                packages().find(|row| {
                    ignore_case
                        && row
                            .signature
                            .relative_path
                            .eq_ignore_ascii_case(relative_path)
                })
            })
            .map(|row| row.signature.relative_path.clone()))
    }

    fn package_path(&self, node: &String) -> String {
        node.clone()
    }

    fn evidence(&self, nodes: &[String]) -> Result<Vec<Option<HeaderEvidence>>, CatalogError> {
        Ok(nodes
            .iter()
            .map(|node| self.0.rows.get(node).and_then(|row| row.header.clone()))
            .collect())
    }

    fn class_members(
        &self,
        classes: &[String],
    ) -> Result<std::collections::HashSet<String>, CatalogError> {
        Ok(self
            .0
            .rows
            .values()
            .filter(|row| {
                row.header.as_ref().is_some_and(|header| {
                    header.classes.iter().any(|class| classes.contains(class))
                })
            })
            .map(|row| row.signature.relative_path.clone())
            .collect())
    }

    fn referrers(&self, package_names: &[String]) -> Result<Vec<String>, CatalogError> {
        let names = package_names
            .iter()
            .map(|name| name.to_ascii_lowercase())
            .collect::<std::collections::HashSet<_>>();
        Ok(self
            .0
            .rows
            .values()
            .filter(|row| {
                row.signature.kind == EntryKind::Package
                    && row.header.as_ref().is_some_and(|header| {
                        header.dependencies.iter().any(|dependency| {
                            names.contains(&dependency.package.to_ascii_lowercase())
                        })
                    })
            })
            .map(|row| row.signature.relative_path.clone())
            .collect())
    }
}

/// Each package's bundle parts, found by exact path as an inventory page finds them.
fn bundle_parts(
    rows: &BTreeMap<String, CommittedRow>,
    row: &CommittedRow,
) -> super::inventory_digest::BundleParts {
    let path = &row.signature.relative_path;
    let stem = path
        .rsplit_once('.')
        .map_or(path.as_str(), |(stem, _)| stem);
    let paths = [
        path.clone(),
        format!("{stem}.uexp"),
        format!("{stem}.ubulk"),
        format!("{stem}.uptnl"),
    ];
    paths.map(|path| {
        rows.get(&path)
            .map(|row| (row.signature.size, row.signature.modified_nanos))
    })
}

/// The inventory sum of every package, computed afresh: the reference the binary Catalog's
/// incremental sums must match.
fn inventory_sum(rows: &BTreeMap<String, CommittedRow>) -> super::inventory_digest::InventorySum {
    let mut sum = super::inventory_digest::InventorySum::default();
    for row in rows
        .values()
        .filter(|row| row.signature.kind == EntryKind::Package)
    {
        sum.add(&super::inventory_digest::inventory_leaf(
            &row.signature.relative_path,
            &bundle_parts(rows, row),
            row.header
                .as_ref()
                .and_then(|header| header.header_data.as_ref()),
        ));
    }
    sum
}

fn collect_items(rows: &BTreeMap<String, CommittedRow>, request: &QueryRequest) -> Vec<QueryItem> {
    match &request.kind {
        QueryKind::Inventory => rows
            .values()
            .filter(|row| row.signature.kind == EntryKind::Package)
            .map(|row| {
                let path = &row.signature.relative_path;
                QueryItem::Inventory {
                    package_path: path.clone(),
                    signature: super::catalog::bundle_signature(bundle_parts(rows, row)),
                    header_data: row
                        .header
                        .as_ref()
                        .and_then(|header| header.header_data.clone()),
                }
            })
            .collect(),
        QueryKind::Maps => rows
            .values()
            .filter(|row| {
                row.signature.kind == EntryKind::Package
                    && row
                        .signature
                        .relative_path
                        .to_ascii_lowercase()
                        .ends_with(".umap")
            })
            .map(|row| QueryItem::Map {
                map_path: row.signature.relative_path.clone(),
                package_name: row
                    .header
                    .as_ref()
                    .map(|header| header.package_name.clone())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| row.signature.relative_path.clone()),
            })
            .collect(),
        kind @ (QueryKind::ExactClasses { .. }
        | QueryKind::ClassPrefixes { .. }
        | QueryKind::ClassNameSuffixes { .. }
        | QueryKind::SerializedNames { .. }
        | QueryKind::Union { .. }) => header_items(rows, kind, request),
        QueryKind::Dependencies { .. } | QueryKind::Dependents { .. } => Vec::new(),
    }
}

fn header_items(
    rows: &BTreeMap<String, CommittedRow>,
    kind: &QueryKind,
    request: &QueryRequest,
) -> Vec<QueryItem> {
    let matched = kind.serialized_name_values();
    rows.values()
        .filter(|row| row.signature.kind == EntryKind::Package)
        .filter_map(|row| {
            let header = row.header.as_ref()?;
            if !kind.matches_header(&header.classes, &header.serialized_names) {
                return None;
            }
            let (header_data, classes, serialized_names) = request.fields.project(
                &matched,
                header.header_data.as_ref(),
                &header.classes,
                &header.serialized_names,
            );
            Some(QueryItem::Header {
                header_data,
                package_path: row.signature.relative_path.clone(),
                package_name: header.package_name.clone(),
                classes,
                serialized_names,
            })
        })
        .collect()
}
