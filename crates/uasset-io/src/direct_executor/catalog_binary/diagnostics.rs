//! Direct in-memory diagnostic queries over a committed [`BinaryCatalog`]:
//! - `namegrep_regex`: regex search over the full indexed `NAME_POSTINGS` table
//! - `direct_dependencies`: direct hard/soft dependencies of a package
//! - `referencers_walk`: direct or transitive referencers with edge/class filters
//! - `dependency_closure`: transitive closure with `--minus`, `--within`, and `--sizes`
//! - `shortest_dependency_paths`: BFS shortest (or `--all --slack N`) paths for `why`
//! - `packages_under_prefixes`: offline cook-root package selection
//! - `class_suffix_packages`: Blueprint / class-suffix package enumeration for `subclasses`
//! - `exact_class_candidates`: packages a class-filtered extraction reads, instead of a scan

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use regex::Regex;
use serde::Serialize;

use super::super::catalog_dependencies::{
    DependencyGraph, package_name_for_path, package_stem_for_name,
};
use super::*;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct NameGrepHit {
    pub(crate) package_path: String,
    pub(crate) package_name: String,
    pub(crate) matched_names: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct DirectDepEntry {
    pub(crate) package_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) resolved_path: Option<String>,
    pub(crate) hard: bool,
    pub(crate) soft: bool,
    pub(crate) game: bool,
    pub(crate) build: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct DirectDepsReport {
    pub(crate) target_path: String,
    pub(crate) target_name: String,
    pub(crate) dependencies: Vec<DirectDepEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct PackageRefEntry {
    pub(crate) package_path: String,
    pub(crate) package_name: String,
    pub(crate) classes: Vec<String>,
    pub(crate) hard: bool,
    pub(crate) soft: bool,
    pub(crate) hops: usize,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ClosureClassSize {
    pub(crate) class_name: String,
    pub(crate) package_count: usize,
    pub(crate) total_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ClosurePackageEntry {
    pub(crate) package_path: String,
    pub(crate) package_name: String,
    pub(crate) primary_class: String,
    pub(crate) total_bytes: u64,
    pub(crate) hops: usize,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ClosureReport {
    pub(crate) roots: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) minus_roots: Vec<String>,
    pub(crate) total_packages: usize,
    pub(crate) total_bytes: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) by_class: Vec<ClosureClassSize>,
    pub(crate) packages: Vec<ClosurePackageEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct WhyHop {
    pub(crate) from_path: String,
    pub(crate) from_name: String,
    pub(crate) to_path: Option<String>,
    pub(crate) to_name: String,
    pub(crate) hard: bool,
    pub(crate) soft: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) via: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct WhyPath {
    pub(crate) hops: Vec<WhyHop>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct WhyPathsReport {
    pub(crate) from_path: String,
    pub(crate) from_name: String,
    pub(crate) to_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) to_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) shortest_hops: Option<usize>,
    pub(crate) paths: Vec<WhyPath>,
}

fn short_class_label_from_iter<'a>(classes: impl Iterator<Item = &'a str>) -> String {
    const PRIMARY_PRIORITY: &[&str] = &[
        "World",
        "WidgetBlueprint",
        "AnimBlueprint",
        "ControlRigBlueprint",
        "Blueprint",
        "LevelSequence",
        "DataTable",
        "CompositeDataTable",
        "CurveTable",
        "StringTable",
        "SkeletalMesh",
        "StaticMesh",
        "Texture2D",
        "TextureCube",
        "TextureRenderTarget2D",
        "MaterialInstanceConstant",
        "MaterialFunction",
        "Material",
        "AnimMontage",
        "AnimSequence",
        "BlendSpace",
        "Skeleton",
        "PhysicsAsset",
        "SoundWave",
        "SoundCue",
        "NiagaraSystem",
        "ParticleSystem",
        "UserDefinedStruct",
        "UserDefinedEnum",
        "DataAsset",
    ];
    let shorts: Vec<&str> = classes
        .map(|c| c.rsplit('.').next().filter(|s| !s.is_empty()).unwrap_or(c))
        .collect();
    for &preferred in PRIMARY_PRIORITY {
        if shorts.contains(&preferred) {
            return preferred.to_owned();
        }
    }
    for &s in &shorts {
        if s != "MetaData"
            && !s.starts_with("K2Node_")
            && !s.starts_with("EdGraph")
            && !s.starts_with("MaterialExpression")
            && !matches!(
                s,
                "BodySetup"
                    | "NavCollision"
                    | "SimpleConstructionScript"
                    | "SCS_Node"
                    | "AssetImportData"
                    | "FbxStaticMeshImportData"
                    | "FbxSkeletalMeshImportData"
                    | "FbxTextureImportData"
                    | "FbxAnimSequenceImportData"
            )
        {
            return s.to_owned();
        }
    }
    shorts.first().copied().unwrap_or("Unknown").to_owned()
}

fn resolve_input_to_node(
    graph: &MergedGraph<'_>,
    raw: &str,
) -> Result<Option<MergedNode>, CatalogError> {
    let normalized = raw.trim().replace('\\', "/");
    if normalized.is_empty() {
        return Ok(None);
    }
    // Strip optional `.ObjectName` suffix on Unreal object paths like `/Game/Foo/Bar.Bar`.
    let candidate = if normalized.starts_with('/') {
        normalized.split('.').next().unwrap_or(&normalized)
    } else {
        normalized.as_str()
    };

    // Try virtual package name (`/Game/...` or plugin mount).
    if let Some(stem) = package_stem_for_name(graph.mount_points(), candidate) {
        for ignore_case in [false, true] {
            for ext in [".uasset", ".umap"] {
                if let Some(node) = graph.package_at(&format!("{stem}{ext}"), ignore_case)? {
                    return Ok(Some(node));
                }
            }
        }
    }

    // Try project-relative path directly (exact case first so we avoid building `folded_paths`).
    let has_ext = candidate.ends_with(".uasset") || candidate.ends_with(".umap");
    for ignore_case in [false, true] {
        if let Some(node) = graph.package_at(candidate, ignore_case)? {
            return Ok(Some(node));
        }
        if !has_ext {
            for ext in [".uasset", ".umap"] {
                if let Some(node) = graph.package_at(&format!("{candidate}{ext}"), ignore_case)? {
                    return Ok(Some(node));
                }
            }
        }
    }

    // Try stripping a leading project root path down to a mount prefix (e.g. `.../Content/...`).
    let lower = candidate.to_ascii_lowercase();
    for ignore_case in [false, true] {
        for mount in graph.mount_points() {
            let mount_lower = mount.path.to_ascii_lowercase();
            let needle = format!("/{mount_lower}");
            if let Some(pos) = lower.find(&needle) {
                let rel = &candidate[pos + 1..];
                if let Some(node) = graph.package_at(rel, ignore_case)? {
                    return Ok(Some(node));
                }
                for ext in [".uasset", ".umap"] {
                    if let Some(node) = graph.package_at(&format!("{rel}{ext}"), ignore_case)? {
                        return Ok(Some(node));
                    }
                }
            }
        }
    }

    Ok(None)
}

fn resolve_package_name_cached(
    graph: &MergedGraph<'_>,
    cache: &mut HashMap<String, Option<MergedNode>>,
    package_name: &str,
) -> Result<Option<MergedNode>, CatalogError> {
    let key = package_name.to_ascii_lowercase();
    if let Some(existing) = cache.get(&key) {
        return Ok(*existing);
    }
    let mut found = None;
    if let Some(stem) = package_stem_for_name(graph.mount_points(), package_name) {
        'outer: for ignore_case in [false, true] {
            for ext in [".uasset", ".umap"] {
                if let Some(node) = graph.package_at(&format!("{stem}{ext}"), ignore_case)? {
                    found = Some(node);
                    break 'outer;
                }
            }
        }
    }
    cache.insert(key, found);
    Ok(found)
}

/// Extracts an ASCII literal when `pattern` is an exact anchored literal (`^ExactName$`) with
/// no regex metacharacters, enabling an O(log N) range lookup in `Strings.lexicon`.
fn anchored_literal_pattern(pattern: &str) -> Option<&str> {
    let inner = pattern.strip_prefix('^')?.strip_suffix('$')?;
    if inner.is_empty() || !inner.is_ascii() {
        return None;
    }
    let is_plain = inner
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/' | b':'));
    is_plain.then_some(inner)
}

impl BinaryCatalog {
    /// Regex search over all indexed `NAME_POSTINGS` across Base and Delta segments.
    pub(crate) fn namegrep_regex(&self, regex: &Regex) -> Result<Vec<NameGrepHit>, CatalogError> {
        let manifest = self
            .manifest
            .as_ref()
            .ok_or_else(|| CatalogError::Unavailable {
                message: "Project Index has no committed generation; run refresh first.".into(),
            })?;
        let mounts = manifest.summary.mount_points();
        self.load()?;
        let cached = self.committed.borrow();
        let committed = cached
            .as_ref()
            .ok_or_else(|| corrupt("binary Catalog snapshot is not loaded"))?;
        let hidden = committed.hidden();
        let has_delta = committed.delta.is_some();
        let exact_literal = anchored_literal_pattern(regex.as_str());

        let mut fast_base_hits: Vec<NameGrepHit> = Vec::new();
        let mut merged_by_path: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for segment in [Segment::Base, Segment::Delta] {
            if segment == Segment::Delta && !has_delta {
                continue;
            }
            let snapshot = committed.rows(segment)?;
            let strings = snapshot.strings()?;
            let postings = snapshot.postings()?;

            let name_start = postings.partition_point(|p| p.kind < NAME_POSTINGS);
            let name_end = postings.partition_point(|p| p.kind <= NAME_POSTINGS);
            let name_slice = &postings[name_start..name_end];

            let mut matched_postings: Vec<(usize, String)> = if let Some(literal) = exact_literal {
                // O(log N) case-folded range lookup in lexicon + postings for anchored literal
                // patterns like `^StaticMesh$` (verifying `regex.is_match` on each spelling).
                let table = &strings.table;
                let start_lex = strings
                    .lexicon
                    .partition_point(|&id| folded_order(table.get(id as usize), literal).is_lt());
                let mut found = Vec::new();
                for &str_id in &strings.lexicon[start_lex..] {
                    let text = table.get(str_id as usize);
                    if !folded_order(text, literal).is_eq() {
                        break;
                    }
                    if regex.is_match(text)
                        && let Ok(rel) = name_slice.binary_search_by_key(&str_id, |p| p.value)
                    {
                        found.push((name_start + rel, text.to_owned()));
                    }
                }
                found
            } else {
                use rayon::prelude::*;
                let table = &strings.table;
                name_slice
                    .par_iter()
                    .enumerate()
                    .filter_map(|(rel, posting)| {
                        let text = table.get(posting.value as usize);
                        regex
                            .is_match(text)
                            .then(|| (name_start + rel, text.to_owned()))
                    })
                    .collect()
            };

            if matched_postings.is_empty() {
                continue;
            }
            // Sort by stored posting offset so each compressed posting block is decoded once.
            matched_postings.sort_unstable_by_key(|(idx, _)| (postings[*idx].offset, *idx));

            let matched_names: Vec<String> =
                matched_postings.iter().map(|(_, n)| n.clone()).collect();
            let mut last = LastBlock::default();
            let mut pairs: Vec<(usize, u32)> = Vec::new();
            for (slot, (posting_idx, _)) in matched_postings.into_iter().enumerate() {
                let slot_u32 = slot as u32;
                let ids = snapshot.posting_ids_reusing(&mut last, posting_idx)?;
                pairs.reserve(ids.len());
                for row_id in ids {
                    if segment == Segment::Base && hidden.hides(row_id) {
                        continue;
                    }
                    pairs.push((row_id, slot_u32));
                }
            }
            if pairs.is_empty() {
                continue;
            }
            // Single-posting results are already sorted by row_id; sort only for multi-posting hits.
            if matched_names.len() > 1 {
                pairs.sort_unstable();
                pairs.dedup();
            }

            // Batch-load needed inventory chunks in ascending order once.
            snapshot.load_chunks(pairs.iter().map(|(row_id, _)| *row_id))?;

            if !has_delta {
                // Fast path: Base-only snapshot rows are already in ascending path order!
                let mut i = 0;
                fast_base_hits.reserve(pairs.len());
                while i < pairs.len() {
                    let row_id = pairs[i].0;
                    let mut j = i + 1;
                    while j < pairs.len() && pairs[j].0 == row_id {
                        j += 1;
                    }
                    let package_path = snapshot.path(row_id)?.to_owned();
                    let package_name = package_name_for_path(&mounts, &package_path)
                        .unwrap_or_else(|| package_path.clone());
                    let mut names: Vec<String> = pairs[i..j]
                        .iter()
                        .map(|(_, slot)| matched_names[*slot as usize].clone())
                        .collect();
                    if names.len() > 1 {
                        names.sort_unstable();
                        names.dedup();
                    }
                    fast_base_hits.push(NameGrepHit {
                        package_path,
                        package_name,
                        matched_names: names,
                    });
                    i = j;
                }
            } else {
                let mut i = 0;
                while i < pairs.len() {
                    let row_id = pairs[i].0;
                    let mut j = i + 1;
                    while j < pairs.len() && pairs[j].0 == row_id {
                        j += 1;
                    }
                    let path = snapshot.path(row_id)?.to_owned();
                    let set = merged_by_path.entry(path).or_default();
                    for (_, slot) in &pairs[i..j] {
                        set.insert(matched_names[*slot as usize].clone());
                    }
                    i = j;
                }
            }
        }

        let hits = if !has_delta {
            fast_base_hits
        } else {
            merged_by_path
                .into_iter()
                .map(|(package_path, names)| {
                    let package_name = package_name_for_path(&mounts, &package_path)
                        .unwrap_or_else(|| package_path.clone());
                    NameGrepHit {
                        package_path,
                        package_name,
                        matched_names: names.into_iter().collect(),
                    }
                })
                .collect()
        };
        self.release_rows();
        Ok(hits)
    }

    /// Lists every direct dependency of `target` matching `edges`.
    pub(crate) fn direct_dependencies(
        &self,
        target: &str,
        edges: &EdgeFilter,
    ) -> Result<DirectDepsReport, CatalogError> {
        let manifest = self
            .manifest
            .as_ref()
            .ok_or_else(|| CatalogError::Unavailable {
                message: "Project Index has no committed generation; run refresh first.".into(),
            })?;
        let mounts = manifest.summary.mount_points();
        self.load()?;
        let cached = self.committed.borrow();
        let committed = cached
            .as_ref()
            .ok_or_else(|| corrupt("binary Catalog snapshot is not loaded"))?;
        let graph = MergedGraph { committed, mounts };

        let Some(node) = resolve_input_to_node(&graph, target)? else {
            return Err(CatalogError::InvalidRequest {
                message: format!("package not found in Project Index: {target}"),
            });
        };
        let target_path = graph.package_path(&node);
        let target_name = package_name_for_path(graph.mount_points(), &target_path)
            .unwrap_or_else(|| target_path.clone());

        let mut raw_deps: Option<Vec<PackageDependency>> = None;
        committed.records(
            &[node.segment_and_id()],
            |_pos, _seg, _id, header, snapshot| {
                if let Some(header) = header {
                    let strings = &snapshot.strings()?.table;
                    raw_deps = Some(
                        header
                            .dependency_ids()
                            .map(|(dep_id, properties)| {
                                PackageDependency::from_properties(
                                    strings.get(dep_id as usize).to_owned(),
                                    properties,
                                )
                            })
                            .collect(),
                    );
                }
                Ok(())
            },
        )?;
        let raw_deps = raw_deps.ok_or_else(|| CatalogError::Unavailable {
            message: format!("no header evidence recorded for {target_path}"),
        })?;

        let mut cache = HashMap::new();
        let mut dependencies = Vec::new();
        for dep in raw_deps {
            if !edges.accepts(&dep) {
                continue;
            }
            let resolved_path = resolve_package_name_cached(&graph, &mut cache, &dep.package)?
                .map(|n| graph.package_path(&n));
            dependencies.push(DirectDepEntry {
                package_name: dep.package,
                resolved_path,
                hard: dep.hard,
                soft: !dep.hard && dep.game,
                game: dep.game,
                build: dep.build,
            });
        }
        self.release_rows();
        Ok(DirectDepsReport {
            target_path,
            target_name,
            dependencies,
        })
    }

    /// Single-pass direct or transitive referencers walk over the Project Index.
    pub(crate) fn referencers_walk(
        &self,
        targets: &[String],
        transitive: bool,
        edges: &EdgeFilter,
        classes: &[String],
    ) -> Result<Vec<PackageRefEntry>, CatalogError> {
        let manifest = self
            .manifest
            .as_ref()
            .ok_or_else(|| CatalogError::Unavailable {
                message: "Project Index has no committed generation; run refresh first.".into(),
            })?;
        let mounts = manifest.summary.mount_points();
        self.load()?;
        let cached = self.committed.borrow();
        let committed = cached
            .as_ref()
            .ok_or_else(|| corrupt("binary Catalog snapshot is not loaded"))?;
        let graph = MergedGraph { committed, mounts };

        let mut walked = HashSet::new();
        let mut frontier: Vec<String> = Vec::new();
        for raw in targets {
            let pkg_name = if let Some(node) = resolve_input_to_node(&graph, raw)? {
                let path = graph.package_path(&node);
                package_name_for_path(graph.mount_points(), &path).unwrap_or(path)
            } else {
                raw.trim().replace('\\', "/")
            };
            if walked.insert(pkg_name.to_ascii_lowercase()) {
                frontier.push(pkg_name);
            }
        }

        let members = if classes.is_empty() {
            None
        } else {
            Some(graph.class_members(classes)?)
        };

        let mut visited: HashSet<MergedNode> = HashSet::new();
        let mut found: Vec<(MergedNode, usize, bool, bool, Vec<String>)> = Vec::new();
        let mut hop = 0usize;
        let filter_edges = *edges != EdgeFilter::default();

        while !frontier.is_empty() {
            hop += 1;
            let mut base_target_ids: HashSet<u32> = HashSet::new();
            for name in &frontier {
                base_target_ids.extend(committed.base.string_ids_ignoring_case(name)?);
            }
            let mut delta_target_ids: HashSet<u32> = HashSet::new();
            if let Some(delta) = &committed.delta {
                for name in &frontier {
                    delta_target_ids.extend(delta.string_ids_ignoring_case(name)?);
                }
            }

            let candidates: Vec<MergedNode> = graph
                .referrers(&frontier)?
                .into_iter()
                .filter(|node| !visited.contains(node))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            if candidates.is_empty() {
                break;
            }
            let rows: Vec<(Segment, usize)> = candidates
                .iter()
                .copied()
                .map(MergedNode::segment_and_id)
                .collect();
            let mut next_frontier = Vec::new();
            committed.records(&rows, |position, segment, _id, header, snapshot| {
                let Some(header) = header else {
                    return Ok(());
                };
                let target_ids = match segment {
                    Segment::Base => &base_target_ids,
                    Segment::Delta => &delta_target_ids,
                };
                let (mut any_match, mut has_hard, mut has_soft) = (false, false, false);
                for (dep_id, properties) in header.dependency_ids() {
                    if !target_ids.contains(&dep_id) {
                        continue;
                    }
                    let dep = PackageDependency::from_properties(String::new(), properties);
                    if !filter_edges || edges.accepts(&dep) {
                        any_match = true;
                        if dep.hard {
                            has_hard = true;
                        } else {
                            has_soft = true;
                        }
                    }
                }
                if !any_match {
                    return Ok(());
                }
                let node = candidates[position];
                if !visited.insert(node) {
                    return Ok(());
                }
                if members.as_ref().is_none_or(|m| m.contains(&node)) {
                    let strings = &snapshot.strings()?.table;
                    let classes = header
                        .class_ids()
                        .map(|cid| strings.get(cid as usize).to_owned())
                        .collect();
                    found.push((node, hop, has_hard, has_soft, classes));
                }
                if transitive {
                    let path = graph.package_path(&node);
                    if let Some(name) = package_name_for_path(graph.mount_points(), &path)
                        && walked.insert(name.to_ascii_lowercase())
                    {
                        next_frontier.push(name);
                    }
                }
                Ok(())
            })?;
            if !transitive {
                break;
            }
            frontier = next_frontier;
        }

        found.sort_unstable_by_key(|(node, _, _, _, _)| *node);

        let mut results = Vec::with_capacity(found.len());
        for (node, hops, hard, soft, classes) in found {
            let package_path = graph.package_path(&node);
            let package_name = package_name_for_path(graph.mount_points(), &package_path)
                .unwrap_or_else(|| package_path.clone());
            results.push(PackageRefEntry {
                package_path,
                package_name,
                classes,
                hard,
                soft,
                hops,
            });
        }

        self.release_rows();
        Ok(results)
    }

    /// Transitive dependency closure with optional `--minus`, `--within`, and `--sizes` breakdown.
    pub(crate) fn dependency_closure(
        &self,
        roots: &[String],
        minus: &[String],
        within: Option<&HashSet<String>>,
        edges: &EdgeFilter,
        include_sizes: bool,
    ) -> Result<ClosureReport, CatalogError> {
        let manifest = self
            .manifest
            .as_ref()
            .ok_or_else(|| CatalogError::Unavailable {
                message: "Project Index has no committed generation; run refresh first.".into(),
            })?;
        let mounts = manifest.summary.mount_points();
        self.load()?;
        let cached = self.committed.borrow();
        let committed = cached
            .as_ref()
            .ok_or_else(|| corrupt("binary Catalog snapshot is not loaded"))?;
        let graph = MergedGraph { committed, mounts };

        let mut resolve_cache = HashMap::new();

        // Compute optional `--minus` exclusion closure first.
        let mut excluded: HashSet<MergedNode> = HashSet::new();
        let mut minus_names = Vec::new();
        if !minus.is_empty() {
            let mut m_frontier = Vec::new();
            for raw in minus {
                if let Some(node) = resolve_input_to_node(&graph, raw)? {
                    let path = graph.package_path(&node);
                    let name = package_name_for_path(graph.mount_points(), &path)
                        .unwrap_or_else(|| path.clone());
                    minus_names.push(name);
                    if excluded.insert(node) {
                        m_frontier.push(node);
                    }
                }
            }
            while !m_frontier.is_empty() {
                m_frontier.sort_unstable();
                let rows: Vec<(Segment, usize)> = m_frontier
                    .iter()
                    .copied()
                    .map(MergedNode::segment_and_id)
                    .collect();
                let mut next = Vec::new();
                committed.records(&rows, |_pos, _seg, _id, header, snapshot| {
                    let Some(header) = header else {
                        return Ok(());
                    };
                    let strings = &snapshot.strings()?.table;
                    for (dep_id, properties) in header.dependency_ids() {
                        let dep = PackageDependency::from_properties(String::new(), properties);
                        if edges.accepts(&dep)
                            && let Some(target) = resolve_package_name_cached(
                                &graph,
                                &mut resolve_cache,
                                strings.get(dep_id as usize),
                            )?
                            && excluded.insert(target)
                        {
                            next.push(target);
                        }
                    }
                    Ok(())
                })?;
                m_frontier = next;
            }
        }

        // BFS from target roots, respecting `within` and `excluded`.
        let mut seen_hops: HashMap<MergedNode, usize> = HashMap::new();
        let mut primary_classes: HashMap<MergedNode, String> = HashMap::new();
        let mut frontier: Vec<MergedNode> = Vec::new();
        let mut root_names = Vec::new();
        for raw in roots {
            let Some(node) = resolve_input_to_node(&graph, raw)? else {
                return Err(CatalogError::InvalidRequest {
                    message: format!("root package not found in Project Index: {raw}"),
                });
            };
            let path = graph.package_path(&node);
            let name =
                package_name_for_path(graph.mount_points(), &path).unwrap_or_else(|| path.clone());
            root_names.push(name);
            if let Some(allow) = within
                && !within_allows(allow, &path, graph.mount_points())
            {
                continue;
            }
            if seen_hops.entry(node).or_insert(0) == &0 && !frontier.contains(&node) {
                frontier.push(node);
            }
        }

        let mut depth = 0usize;
        while !frontier.is_empty() {
            depth += 1;
            frontier.sort_unstable();
            let rows: Vec<(Segment, usize)> = frontier
                .iter()
                .copied()
                .map(MergedNode::segment_and_id)
                .collect();
            let mut next = Vec::new();
            committed.records(&rows, |position, _seg, _id, header, snapshot| {
                let Some(header) = header else {
                    return Ok(());
                };
                let strings = &snapshot.strings()?.table;
                let node = frontier[position];
                primary_classes.insert(
                    node,
                    short_class_label_from_iter(
                        header.class_ids().map(|cid| strings.get(cid as usize)),
                    ),
                );
                for (dep_id, properties) in header.dependency_ids() {
                    let dep = PackageDependency::from_properties(String::new(), properties);
                    if !edges.accepts(&dep) {
                        continue;
                    }
                    let Some(target) = resolve_package_name_cached(
                        &graph,
                        &mut resolve_cache,
                        strings.get(dep_id as usize),
                    )?
                    else {
                        continue;
                    };
                    if let Some(allow) = within {
                        let tpath = graph.package_path(&target);
                        if !within_allows(allow, &tpath, graph.mount_points()) {
                            continue;
                        }
                    }
                    if let std::collections::hash_map::Entry::Vacant(entry) =
                        seen_hops.entry(target)
                    {
                        entry.insert(depth);
                        next.push(target);
                    }
                }
                Ok(())
            })?;
            frontier = next;
        }

        let mut kept: Vec<(MergedNode, usize)> = seen_hops
            .into_iter()
            .filter(|(node, _)| !excluded.contains(node))
            .collect();
        kept.sort_unstable_by_key(|(node, _)| *node);

        let nodes: Vec<MergedNode> = kept.iter().map(|(node, _)| *node).collect();
        let bundle_sizes: Vec<u64> = if include_sizes {
            let mut sizes = Vec::with_capacity(nodes.len());
            for node in &nodes {
                let (seg, id) = node.segment_and_id();
                let snapshot = committed.rows(seg)?;
                let mut bytes = snapshot.entry(id)?.size;
                let path = snapshot.path(id)?;
                if let Some(stem) = bundle_stem(path) {
                    // Sidecars (`.uexp`, `.ubulk`, `.uptnl`) sort immediately around the package stem.
                    let mut scan = id.saturating_sub(4);
                    let end = (id + 5).min(snapshot.row_count);
                    while scan < end {
                        if scan != id {
                            let (other_path, other_entry) = snapshot.row(scan)?;
                            if other_entry.kind == EntryKind::Sidecar
                                && bundle_stem(other_path) == Some(stem)
                            {
                                bytes = bytes.saturating_add(other_entry.size);
                            }
                        }
                        scan += 1;
                    }
                }
                sizes.push(bytes);
            }
            sizes
        } else {
            vec![0; nodes.len()]
        };

        let mut total_bytes = 0u64;
        let mut class_totals: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        let mut packages = Vec::with_capacity(kept.len());

        for ((node, hops), bytes) in kept.into_iter().zip(bundle_sizes) {
            let package_path = graph.package_path(&node);
            let package_name = package_name_for_path(graph.mount_points(), &package_path)
                .unwrap_or_else(|| package_path.clone());
            let primary_class = primary_classes
                .remove(&node)
                .unwrap_or_else(|| "Unknown".to_owned());
            total_bytes = total_bytes.saturating_add(bytes);
            if include_sizes {
                let entry = class_totals.entry(primary_class.clone()).or_insert((0, 0));
                entry.0 += 1;
                entry.1 = entry.1.saturating_add(bytes);
            }
            packages.push(ClosurePackageEntry {
                package_path,
                package_name,
                primary_class,
                total_bytes: bytes,
                hops,
            });
        }

        let mut by_class: Vec<ClosureClassSize> = class_totals
            .into_iter()
            .map(
                |(class_name, (package_count, total_bytes))| ClosureClassSize {
                    class_name,
                    package_count,
                    total_bytes,
                },
            )
            .collect();
        by_class.sort_unstable_by(|a, b| {
            b.total_bytes
                .cmp(&a.total_bytes)
                .then_with(|| a.class_name.cmp(&b.class_name))
        });

        self.release_rows();
        Ok(ClosureReport {
            roots: root_names,
            minus_roots: minus_names,
            total_packages: packages.len(),
            total_bytes,
            by_class,
            packages,
        })
    }

    /// Finds the shortest (or `--all` up to `shortest + slack`) dependency path(s) from `from` to
    /// `to` in the Project Index graph.
    pub(crate) fn shortest_dependency_paths(
        &self,
        from: &str,
        to: &str,
        edges: &EdgeFilter,
        all: bool,
        slack: usize,
        max_paths: usize,
    ) -> Result<WhyPathsReport, CatalogError> {
        let manifest = self
            .manifest
            .as_ref()
            .ok_or_else(|| CatalogError::Unavailable {
                message: "Project Index has no committed generation; run refresh first.".into(),
            })?;
        let mounts = manifest.summary.mount_points();
        self.load()?;
        let cached = self.committed.borrow();
        let committed = cached
            .as_ref()
            .ok_or_else(|| corrupt("binary Catalog snapshot is not loaded"))?;
        let graph = MergedGraph { committed, mounts };

        let Some(start_node) = resolve_input_to_node(&graph, from)? else {
            return Err(CatalogError::InvalidRequest {
                message: format!("source package not found in Project Index: {from}"),
            });
        };
        let from_path = graph.package_path(&start_node);
        let from_name = package_name_for_path(graph.mount_points(), &from_path)
            .unwrap_or_else(|| from_path.clone());

        let target_node = resolve_input_to_node(&graph, to)?;
        let (to_path, to_name) = match target_node {
            Some(node) => {
                let p = graph.package_path(&node);
                let n =
                    package_name_for_path(graph.mount_points(), &p).unwrap_or_else(|| p.clone());
                (Some(p), n)
            }
            None => (None, to.trim().replace('\\', "/")),
        };
        let to_name_lower = to_name.to_ascii_lowercase();

        let mut resolve_cache = HashMap::new();
        let mut dist: HashMap<MergedNode, usize> = HashMap::new();
        let mut parent: HashMap<MergedNode, (MergedNode, bool, bool)> = HashMap::new();
        // Keep adjacency for all-paths DFS when `all` is requested.
        type OutgoingEdge = (Option<MergedNode>, String, bool, bool);
        type OutgoingAdj = HashMap<MergedNode, Vec<OutgoingEdge>>;

        let mut adj: OutgoingAdj = HashMap::new();

        dist.insert(start_node, 0);
        let mut queue: VecDeque<MergedNode> = VecDeque::new();
        queue.push_back(start_node);

        let mut shortest_hops: Option<usize> = None;
        let mut direct_hit: Option<(MergedNode, bool, bool)> = None;

        while !queue.is_empty() {
            let level_len = queue.len();
            let mut batch = Vec::with_capacity(level_len);
            for _ in 0..level_len {
                if let Some(node) = queue.pop_front() {
                    batch.push(node);
                }
            }
            let cur_depth = dist.get(&batch[0]).copied().unwrap_or(0);
            if let Some(best) = shortest_hops
                && cur_depth >= best + if all { slack } else { 0 }
            {
                break;
            }

            let headers = graph.dependency_headers(&batch)?;
            for (node, header) in batch.into_iter().zip(headers) {
                let Some(h) = header else { continue };
                let mut outgoing = Vec::new();
                for dep in &h.dependencies {
                    if !edges.accepts(dep) {
                        continue;
                    }
                    let is_hard = dep.hard;
                    let is_soft = !is_hard && dep.game;
                    let resolved =
                        resolve_package_name_cached(&graph, &mut resolve_cache, &dep.package)?;
                    let is_target = target_node.is_some_and(|t| resolved == Some(t))
                        || dep.package.eq_ignore_ascii_case(&to_name_lower);
                    if all {
                        outgoing.push((resolved, dep.package.clone(), is_hard, is_soft));
                    }
                    if is_target {
                        let candidate_hops = cur_depth + 1;
                        if shortest_hops.is_none() {
                            shortest_hops = Some(candidate_hops);
                            direct_hit = Some((node, is_hard, is_soft));
                        }
                        if !all {
                            break;
                        }
                        continue;
                    }
                    if let Some(next_node) = resolved
                        && let std::collections::hash_map::Entry::Vacant(entry) =
                            dist.entry(next_node)
                    {
                        entry.insert(cur_depth + 1);
                        parent.insert(next_node, (node, is_hard, is_soft));
                        queue.push_back(next_node);
                    }
                }
                if all {
                    adj.insert(node, outgoing);
                }
                if !all && shortest_hops.is_some() {
                    break;
                }
            }
            if !all && shortest_hops.is_some() {
                break;
            }
        }

        let mut paths = Vec::new();
        if let Some(best) = shortest_hops {
            if !all {
                if let Some((last_parent, last_hard, last_soft)) = direct_hit {
                    let mut hops = Vec::with_capacity(best);
                    let lp_path = graph.package_path(&last_parent);
                    let lp_name = package_name_for_path(graph.mount_points(), &lp_path)
                        .unwrap_or_else(|| lp_path.clone());
                    hops.push(WhyHop {
                        from_path: lp_path,
                        from_name: lp_name,
                        to_path: to_path.clone(),
                        to_name: to_name.clone(),
                        hard: last_hard,
                        soft: last_soft,
                        via: Vec::new(),
                    });
                    let mut cur = last_parent;
                    while let Some(&(prev, is_hard, is_soft)) = parent.get(&cur) {
                        let p_path = graph.package_path(&prev);
                        let p_name = package_name_for_path(graph.mount_points(), &p_path)
                            .unwrap_or_else(|| p_path.clone());
                        let c_path = graph.package_path(&cur);
                        let c_name = package_name_for_path(graph.mount_points(), &c_path)
                            .unwrap_or_else(|| c_path.clone());
                        hops.push(WhyHop {
                            from_path: p_path,
                            from_name: p_name,
                            to_path: Some(c_path),
                            to_name: c_name,
                            hard: is_hard,
                            soft: is_soft,
                            via: Vec::new(),
                        });
                        cur = prev;
                    }
                    hops.reverse();
                    paths.push(WhyPath { hops });
                }
            } else {
                let max_depth = best.saturating_add(slack);
                let mut stack_nodes = vec![start_node];
                let mut stack_hops: Vec<WhyHop> = Vec::new();
                #[allow(clippy::too_many_arguments)]
                fn dfs(
                    graph: &MergedGraph<'_>,
                    adj: &OutgoingAdj,
                    target_node: Option<MergedNode>,
                    to_path: &Option<String>,
                    to_name: &str,
                    to_name_lower: &str,
                    cur: MergedNode,
                    max_depth: usize,
                    max_paths: usize,
                    stack_nodes: &mut Vec<MergedNode>,
                    stack_hops: &mut Vec<WhyHop>,
                    out: &mut Vec<WhyPath>,
                ) {
                    if out.len() >= max_paths || stack_hops.len() >= max_depth {
                        return;
                    }
                    let Some(edges) = adj.get(&cur) else {
                        return;
                    };
                    let cur_path = graph.package_path(&cur);
                    let cur_name = package_name_for_path(graph.mount_points(), &cur_path)
                        .unwrap_or_else(|| cur_path.clone());
                    for (resolved, dep_name, is_hard, is_soft) in edges {
                        if out.len() >= max_paths {
                            break;
                        }
                        let is_target = target_node.is_some_and(|t| *resolved == Some(t))
                            || dep_name.eq_ignore_ascii_case(to_name_lower);
                        if is_target {
                            let mut hops = stack_hops.clone();
                            hops.push(WhyHop {
                                from_path: cur_path.clone(),
                                from_name: cur_name.clone(),
                                to_path: to_path.clone(),
                                to_name: to_name.to_owned(),
                                hard: *is_hard,
                                soft: *is_soft,
                                via: Vec::new(),
                            });
                            out.push(WhyPath { hops });
                            continue;
                        }
                        if let Some(next_node) = *resolved
                            && !stack_nodes.contains(&next_node)
                        {
                            let n_path = graph.package_path(&next_node);
                            let n_name = package_name_for_path(graph.mount_points(), &n_path)
                                .unwrap_or_else(|| n_path.clone());
                            stack_nodes.push(next_node);
                            stack_hops.push(WhyHop {
                                from_path: cur_path.clone(),
                                from_name: cur_name.clone(),
                                to_path: Some(n_path),
                                to_name: n_name,
                                hard: *is_hard,
                                soft: *is_soft,
                                via: Vec::new(),
                            });
                            dfs(
                                graph,
                                adj,
                                target_node,
                                to_path,
                                to_name,
                                to_name_lower,
                                next_node,
                                max_depth,
                                max_paths,
                                stack_nodes,
                                stack_hops,
                                out,
                            );
                            stack_hops.pop();
                            stack_nodes.pop();
                        }
                    }
                }
                dfs(
                    &graph,
                    &adj,
                    target_node,
                    &to_path,
                    &to_name,
                    &to_name_lower,
                    start_node,
                    max_depth,
                    max_paths.max(1),
                    &mut stack_nodes,
                    &mut stack_hops,
                    &mut paths,
                );
                paths.sort_by_key(|p| p.hops.len());
            }
        }

        self.release_rows();
        Ok(WhyPathsReport {
            from_path,
            from_name,
            to_name,
            to_path,
            shortest_hops,
            paths,
        })
    }

    /// Returns all committed package paths matching any `include_prefixes` (virtual `/Game/...` or
    /// relative `Content/...`) and not matching any `exclude_prefixes`.
    pub(crate) fn packages_under_prefixes(
        &self,
        include_prefixes: &[String],
        exclude_prefixes: &[String],
    ) -> Result<Vec<String>, CatalogError> {
        let manifest = self
            .manifest
            .as_ref()
            .ok_or_else(|| CatalogError::Unavailable {
                message: "Project Index has no committed generation; run refresh first.".into(),
            })?;
        let mounts = manifest.summary.mount_points();
        let normalize_prefix = |raw: &str| -> String {
            let trimmed = raw.trim().replace('\\', "/");
            if let Some(stem) = package_stem_for_name(&mounts, &trimmed) {
                stem.to_ascii_lowercase()
            } else {
                trimmed.trim_start_matches('/').to_ascii_lowercase()
            }
        };
        let includes: Vec<String> = include_prefixes
            .iter()
            .map(|p| normalize_prefix(p))
            .filter(|p| !p.is_empty())
            .collect();
        let excludes: Vec<String> = exclude_prefixes
            .iter()
            .map(|p| normalize_prefix(p))
            .filter(|p| !p.is_empty())
            .collect();

        let mut matched = Vec::new();
        self.visit_committed_entries(&mut |entry| {
            if entry.kind != EntryKind::Package {
                return Ok(());
            }
            let lower = entry.relative_path.to_ascii_lowercase();
            let included = includes
                .iter()
                .any(|prefix| lower.starts_with(prefix) || lower == *prefix);
            if included && !excludes.iter().any(|prefix| lower.starts_with(prefix)) {
                matched.push(entry.relative_path.to_owned());
            }
            Ok(())
        })
        .map_err(|err| CatalogError::Unavailable {
            message: err.to_string(),
        })?;
        Ok(matched)
    }

    /// Returns all committed package paths whose export classes end with any of `suffixes`.
    pub(crate) fn class_suffix_packages(
        &self,
        suffixes: &[String],
    ) -> Result<Vec<String>, CatalogError> {
        self.load()?;
        let cached = self.committed.borrow();
        let committed = cached
            .as_ref()
            .ok_or_else(|| corrupt("binary Catalog snapshot is not loaded"))?;
        let hidden = committed.hidden();

        let mut paths = BTreeSet::new();
        for segment in [Segment::Base, Segment::Delta] {
            if segment == Segment::Delta && committed.delta.is_none() {
                continue;
            }
            let snapshot = committed.rows(segment)?;
            let strings = &snapshot.strings()?.table;
            let postings = snapshot.postings()?;
            let mut matched_postings = Vec::new();
            for (idx, posting) in postings.iter().enumerate() {
                if posting.kind != CLASS_POSTINGS {
                    continue;
                }
                let cls = class_name(strings.get(posting.value as usize));
                if suffixes.iter().any(|s| cls.ends_with(s.as_str())) {
                    matched_postings.push(idx);
                }
            }
            matched_postings.sort_unstable_by_key(|idx| (postings[*idx].offset, *idx));
            let mut last = LastBlock::default();
            let mut row_ids = Vec::new();
            for posting_idx in matched_postings {
                for row_id in snapshot.posting_ids_reusing(&mut last, posting_idx)? {
                    if segment == Segment::Base && hidden.hides(row_id) {
                        continue;
                    }
                    row_ids.push(row_id);
                }
            }
            row_ids.sort_unstable();
            row_ids.dedup();
            snapshot.load_chunks(row_ids.iter().copied())?;
            for row_id in row_ids {
                paths.insert(snapshot.path(row_id)?.to_owned());
            }
        }
        self.release_rows();
        Ok(paths.into_iter().collect())
    }

    /// The committed packages a header scan filtered to exactly `classes` would read, in path
    /// order: those with an export of one of them, and those whose classes the index cannot rule
    /// out, because their header failed or was not read, or their class list reached
    /// [`PROJECT_INDEX_MAX_CLASSES`] and may have been cut short.
    pub(crate) fn exact_class_candidates(
        &self,
        classes: &[String],
    ) -> Result<Vec<String>, CatalogError> {
        self.load()?;
        let cached = self.committed.borrow();
        let committed = cached
            .as_ref()
            .ok_or_else(|| corrupt("binary Catalog snapshot is not loaded"))?;
        let hidden = committed.hidden();
        let mut paths = BTreeSet::new();
        for segment in [Segment::Base, Segment::Delta] {
            if segment == Segment::Delta && committed.delta.is_none() {
                continue;
            }
            let snapshot = committed.rows(segment)?;
            let strings = &snapshot.strings()?.table;
            let postings = snapshot.postings()?;
            let mut class_postings = postings
                .iter()
                .enumerate()
                .filter(|(_, posting)| posting.kind == CLASS_POSTINGS)
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            class_postings.sort_unstable_by_key(|index| (postings[*index].offset, *index));
            let mut class_counts = vec![0_u32; snapshot.row_count];
            let mut row_ids = Vec::new();
            let mut last = LastBlock::default();
            for index in class_postings {
                let class = strings.get(postings[index].value as usize);
                let wanted = classes.iter().any(|value| value == class);
                for row_id in snapshot.posting_ids_reusing(&mut last, index)? {
                    class_counts[row_id] += 1;
                    if wanted {
                        row_ids.push(row_id);
                    }
                }
            }
            snapshot.load_all_chunks()?;
            for (row_id, count) in class_counts.into_iter().enumerate() {
                let entry = snapshot.entry(row_id)?;
                if entry.kind == EntryKind::Package
                    && (entry.failure
                        || entry.profile.is_none()
                        || count as usize >= PROJECT_INDEX_MAX_CLASSES)
                {
                    row_ids.push(row_id);
                }
            }
            row_ids.sort_unstable();
            row_ids.dedup();
            for row_id in row_ids {
                if segment == Segment::Base && hidden.hides(row_id) {
                    continue;
                }
                if snapshot.entry(row_id)?.kind == EntryKind::Package {
                    paths.insert(snapshot.path(row_id)?.to_owned());
                }
            }
        }
        self.release_rows();
        Ok(paths.into_iter().collect())
    }
}

fn within_allows(allow: &HashSet<String>, rel_path: &str, mounts: &[MountPoint]) -> bool {
    if allow.contains(&rel_path.to_ascii_lowercase()) {
        return true;
    }
    if let Some(pkg_name) = package_name_for_path(mounts, rel_path)
        && allow.contains(&pkg_name.to_ascii_lowercase())
    {
        return true;
    }
    false
}
