//! Native IO for composed, cross-package state: effective property values through archetypes
//! (`uasset effective`) and world-space shape components of placed actors (`uasset volumes`).
//!
//! The rules live in `uasset_inspection`; this module finds a project's packages on disk, keeps
//! the ones a worker thread has already parsed, and schedules maps across the worker pool.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rayon::prelude::*;
use regex::Regex;
use serde::Serialize;
use uasset_inspection::archetype::{
    ArchetypeResolver, ArchetypeVia, ChainEnd, ClassCheck, LoadedPackage, ObjectHandle,
    PackageProvider, Resolved, Unresolved, UnresolvedReason,
};
use uasset_inspection::component_shapes::{
    SHAPE_PROPERTIES, ShapeExtent, ShapeKind, shape_of_class, shape_volume,
};
use uasset_inspection::component_transform::rotator_from_quaternion;
use uasset_inspection::composed_world::{
    Attachment, ComposeOptions, FieldSource, LevelComponents, TRANSFORM_PROPERTIES, TransformIssue,
};
use uasset_inspection::query::{QUERY_SCHEMA_VERSION, flatten_property_value, short_class_name};
use uasset_parser::Package;
use uasset_parser::package::PackageIndex;

use super::catalog::{IndexScope, MountPoint};
use super::project_index::ProjectScanner;
use super::query::{
    CompiledHeaderFilter, QueryFileError, collect_query_files, run_in_pool,
    select_with_compiled_header, slash_path,
};
use super::scanner::FilesystemProjectScanner;
use super::{Failure, checkpoint};
use crate::cancellation::CancellationToken;

/// Parsed packages one worker thread keeps are dropped together once they hold this many bytes.
const THREAD_CACHE_BYTES: usize = 512 * 1024 * 1024;

thread_local! {
    static PACKAGE_CACHE: RefCell<ThreadCache> = RefCell::new(ThreadCache::default());
}

#[derive(Default)]
struct ThreadCache {
    /// Keyed by the file stem a package name maps to, so two projects never share an entry.
    packages: HashMap<String, Option<Rc<LoadedPackage>>>,
    bytes: usize,
}

/// Where a project's package names live on disk.
#[derive(Debug)]
pub(crate) struct ProjectLayout {
    /// Mount name (`/Game/`) and the absolute directory it maps to, longest name first.
    roots: Vec<(String, PathBuf)>,
}

impl ProjectLayout {
    /// The layout of the project that holds `start`: its `Content`, its content plugins and,
    /// when an engine root is given, the engine's `Content` as `/Engine/`.
    pub(crate) fn discover(
        start: &Path,
        project: Option<&Path>,
        engine: Option<&Path>,
        cancellation: &CancellationToken,
    ) -> Result<Self, Failure> {
        let project_root = match project {
            Some(root) => root.to_path_buf(),
            None => find_project_root(start).ok_or_else(|| {
                Failure::new(
                    "invalid_request",
                    format!(
                        "no Unreal project found above {}; pass --project <directory>",
                        start.display()
                    ),
                    false,
                )
            })?,
        };
        checkpoint(cancellation, "discovery")?;
        let mounts: Vec<MountPoint> = FilesystemProjectScanner::new(
            &project_root.to_string_lossy(),
            IndexScope::ContentAndPlugins,
            cancellation,
        )?
        .mount_points();
        let mut roots: Vec<(String, PathBuf)> = mounts
            .into_iter()
            .map(|mount| (mount.name, project_root.join(mount.path)))
            .collect();
        if let Some(engine) = engine {
            roots.push(("/Engine/".to_owned(), engine.join("Engine").join("Content")));
        }
        roots.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        Ok(Self { roots })
    }

    /// The file stem (no extension) a package name maps to.
    fn stem_for_name(&self, package_name: &str) -> Option<PathBuf> {
        self.roots.iter().find_map(|(mount, directory)| {
            let head = package_name.get(..mount.len())?;
            let rest = &package_name[mount.len()..];
            (head.eq_ignore_ascii_case(mount) && !rest.is_empty()).then(|| directory.join(rest))
        })
    }

    /// The package name a file is mounted as, when it is below one of the layout's roots.
    fn name_for_file(&self, file: &Path) -> Option<String> {
        let stem = file.with_extension("");
        self.roots.iter().find_map(|(mount, directory)| {
            let rest = stem.strip_prefix(directory).ok()?;
            let rest = slash_path(rest);
            (!rest.is_empty()).then(|| format!("{mount}{rest}"))
        })
    }
}

fn find_project_root(start: &Path) -> Option<PathBuf> {
    let start = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    let mut current = Some(start.as_path());
    while let Some(directory) = current {
        if directory.is_dir() {
            let has_descriptor = fs::read_dir(directory).ok()?.flatten().any(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("uproject"))
            });
            if has_descriptor {
                return Some(directory.to_path_buf());
            }
        }
        current = directory.parent();
    }
    None
}

fn read_package(file: &Path, name: String) -> Option<LoadedPackage> {
    let bytes = fs::read(file).ok()?;
    let package = Package::parse(&bytes).ok()?;
    Some(LoadedPackage {
        name,
        package,
        bytes,
    })
}

impl PackageProvider for ProjectLayout {
    fn load(&self, package_name: &str) -> Option<Rc<LoadedPackage>> {
        let stem = self.stem_for_name(package_name)?;
        let key = stem.to_string_lossy().to_ascii_lowercase();
        PACKAGE_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if let Some(cached) = cache.packages.get(&key) {
                return cached.clone();
            }
            let loaded = ["uasset", "umap"]
                .iter()
                .map(|extension| stem.with_extension(extension))
                .find(|file| file.is_file())
                .and_then(|file| read_package(&file, package_name.to_owned()))
                .map(Rc::new);
            if cache.bytes > THREAD_CACHE_BYTES {
                cache.packages.clear();
                cache.bytes = 0;
            }
            cache.bytes += loaded.as_ref().map_or(0, |package| package.bytes.len());
            cache.packages.insert(key, loaded.clone());
            loaded
        })
    }
}

fn load_target(layout: &ProjectLayout, file: &Path) -> Result<Rc<LoadedPackage>, Failure> {
    let bytes = fs::read(file).map_err(|error| {
        Failure::new(
            "io",
            format!("could not read {}: {error}", file.display()),
            true,
        )
    })?;
    let package = Package::parse(&bytes)
        .map_err(|error| Failure::new("malformed_data", error.to_string(), false))?;
    let name = layout
        .name_for_file(&file.canonicalize().unwrap_or_else(|_| file.to_path_buf()))
        .or_else(|| layout.name_for_file(file))
        .unwrap_or_else(|| package.summary.package_name.clone());
    Ok(Rc::new(LoadedPackage {
        name,
        package,
        bytes,
    }))
}

fn via_name(via: ArchetypeVia) -> &'static str {
    match via {
        ArchetypeVia::OuterArchetypeSubobject => "outer_archetype_subobject",
        ArchetypeVia::ConstructionScriptTemplate => "construction_script_template",
        ArchetypeVia::InheritedComponentOverride => "inherited_component_override",
        ArchetypeVia::ClassSubobject => "class_subobject",
        ArchetypeVia::SuperClassTemplate => "super_class_template",
        ArchetypeVia::ClassDefault => "class_default",
        ArchetypeVia::SuperClassDefault => "super_class_default",
    }
}

fn unresolved_reason(reason: UnresolvedReason) -> &'static str {
    match reason {
        UnresolvedReason::MissingPackage => "missing_package",
        UnresolvedReason::MissingExport => "missing_export",
        UnresolvedReason::MissingClassDefault => "missing_class_default",
        UnresolvedReason::Malformed => "malformed",
        UnresolvedReason::DepthLimit => "depth_limit",
    }
}

fn source_name(source: FieldSource) -> &'static str {
    match source {
        FieldSource::Saved { .. } => "saved",
        FieldSource::ClassDefault => "class_default",
        FieldSource::NativeConstructor => "native_constructor",
    }
}

// ---------------------------------------------------------------------------------------------
// uasset effective

/// One archetype of an export, nearest first.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct EffectiveLink {
    pub(crate) object_path: String,
    pub(crate) package_name: String,
    pub(crate) via: &'static str,
    /// False when the archetype and the export are different native classes, which saved
    /// packages cannot compare.
    pub(crate) class_proven: bool,
}

/// Where an export's archetype chain stops.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct EffectiveEnd {
    /// `native_default`, or `unresolved`.
    pub(crate) kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) class_path: Option<String>,
    /// The last object is a default subobject a native constructor creates.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) native_constructor: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
}

impl EffectiveEnd {
    fn from_chain(end: &ChainEnd) -> Self {
        match end {
            ChainEnd::NativeDefault {
                class_path,
                constructed,
            } => Self {
                kind: "native_default",
                class_path: Some(class_path.clone()),
                native_constructor: *constructed,
                reason: None,
                path: None,
            },
            ChainEnd::Unresolved(Unresolved { path, reason }) => Self {
                kind: "unresolved",
                class_path: None,
                native_constructor: false,
                reason: Some(unresolved_reason(*reason)),
                path: Some(path.clone()),
            },
        }
    }
}

/// One effective property value.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct EffectiveField {
    pub(crate) path: String,
    /// `saved`, `class_default`, `native_constructor` or `unresolved`.
    pub(crate) source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) value: Option<String>,
    /// 0 for the export itself, otherwise the 1-based position in `chain`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) depth: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) owner: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct EffectiveExport {
    pub(crate) index: usize,
    pub(crate) name: String,
    pub(crate) object_path: String,
    pub(crate) class_path: String,
    pub(crate) class_name: String,
    pub(crate) chain: Vec<EffectiveLink>,
    pub(crate) chain_end: EffectiveEnd,
    pub(crate) fields: Vec<EffectiveField>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct EffectiveResult {
    pub(crate) schema_version: u8,
    pub(crate) path: String,
    pub(crate) package_name: String,
    pub(crate) exports: Vec<EffectiveExport>,
}

pub(crate) struct EffectiveQuery {
    pub(crate) header: CompiledHeaderFilter,
    /// Dotted property paths (`BodyInstance.CollisionProfileName`).
    pub(crate) fields: Vec<String>,
    pub(crate) project: Option<PathBuf>,
    pub(crate) engine: Option<PathBuf>,
}

/// Effective values of the requested fields for every matching export of one package.
pub(crate) fn effective_properties(
    file: &Path,
    query: &EffectiveQuery,
    cancellation: &CancellationToken,
) -> Result<EffectiveResult, Failure> {
    let layout = ProjectLayout::discover(
        file,
        query.project.as_deref(),
        query.engine.as_deref(),
        cancellation,
    )?;
    let target = load_target(&layout, file)?;
    let selected = select_with_compiled_header(&target.package, &query.header);
    // No decode filter: it is applied to struct members too, so asking for a whole struct
    // (`BodyInstance`) would lose every member the caller did not also name.
    let mut resolver = ArchetypeResolver::new(&layout);
    let mut exports = Vec::with_capacity(selected.len());
    for index in selected {
        checkpoint(cancellation, "inspection")?;
        let handle = ObjectHandle::new(Rc::clone(&target), index);
        let chain = resolver.chain(&handle);
        let mut fields = Vec::new();
        for field in &query.fields {
            let path: Vec<&str> = field.split('.').collect();
            for leaf in resolver.resolve_tree(&handle, &path) {
                push_effective_fields(&leaf.path, &leaf.resolved, &mut fields);
            }
        }
        let class_path = handle
            .export()
            .class_path
            .as_ref()
            .map_or_else(String::new, ToString::to_string);
        exports.push(EffectiveExport {
            index,
            name: handle.name(),
            object_path: handle.object_path().to_owned(),
            class_name: short_class_name(Some(&class_path)).to_owned(),
            class_path,
            chain: chain
                .links
                .iter()
                .map(|link| EffectiveLink {
                    object_path: link.object.object_path().to_owned(),
                    package_name: link.object.package.name.clone(),
                    via: via_name(link.via),
                    class_proven: link.class_check == ClassCheck::Proven,
                })
                .collect(),
            chain_end: EffectiveEnd::from_chain(&chain.end),
            fields,
        });
    }
    Ok(EffectiveResult {
        schema_version: QUERY_SCHEMA_VERSION,
        path: slash_path(file),
        package_name: target.name.clone(),
        exports,
    })
}

fn push_effective_fields(path: &str, resolved: &Resolved, fields: &mut Vec<EffectiveField>) {
    match resolved {
        Resolved::Saved(saved) => {
            let mut flat = Vec::new();
            flatten_property_value(&saved.owner.package.package, &saved.value, path, &mut flat);
            for (path, value) in flat {
                fields.push(EffectiveField {
                    path,
                    source: "saved",
                    value: Some(value),
                    depth: Some(saved.depth),
                    owner: Some(saved.owner.object_path().to_owned()),
                });
            }
        }
        Resolved::NativeDefault { constructed, .. } => fields.push(EffectiveField {
            path: path.to_owned(),
            source: if *constructed {
                "native_constructor"
            } else {
                "class_default"
            },
            value: None,
            depth: None,
            owner: None,
        }),
        Resolved::Unresolved(_) => fields.push(EffectiveField {
            path: path.to_owned(),
            source: "unresolved",
            value: None,
            depth: None,
            owner: None,
        }),
    }
}

// ---------------------------------------------------------------------------------------------
// uasset volumes

/// A point or an axis-aligned rectangle a volume must cover.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct VolumeSpatialFilter {
    /// `[min x, max x, min y, max y]`: keep volumes whose world bounds overlap it.
    pub(crate) overlap_xy: Option<[f64; 4]>,
    /// Keep volumes that contain this point; without z, by XY footprint.
    pub(crate) at: Option<(f64, f64, Option<f64>)>,
}

pub(crate) struct VolumesQuery {
    pub(crate) actor_class: Option<Regex>,
    pub(crate) name: Option<Regex>,
    pub(crate) shape: Option<Regex>,
    pub(crate) spatial: VolumeSpatialFilter,
    /// Native class paths the host says are a shape.
    pub(crate) native_shapes: Vec<(String, ShapeKind)>,
    pub(crate) compose: ComposeOptions,
    pub(crate) project: Option<PathBuf>,
    pub(crate) engine: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct VolumeExtent {
    /// Box: half extents. Sphere: `[radius]`. Capsule: `[radius, half height]`.
    pub(crate) unscaled: Vec<f64>,
    pub(crate) scaled: Vec<f64>,
    /// `saved`, `class_default` or `native_constructor`.
    pub(crate) source: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct VolumeRow {
    pub(crate) actor: String,
    pub(crate) actor_class: String,
    pub(crate) component: String,
    pub(crate) component_path: String,
    pub(crate) component_class: String,
    #[serde(rename = "kind")]
    pub(crate) shape: &'static str,
    pub(crate) location: [f64; 3],
    /// Pitch, yaw, roll in degrees.
    pub(crate) rotation: [f64; 3],
    /// X, Y, Z, W.
    pub(crate) quaternion: [f64; 4],
    pub(crate) scale: [f64; 3],
    pub(crate) extent: VolumeExtent,
    pub(crate) bounds_min: [f64; 3],
    pub(crate) bounds_max: [f64; 3],
    pub(crate) bounds_sphere_radius: f64,
    /// `none`, `parent` or `assumed_root`.
    pub(crate) attachment: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) attach_parent: Option<String>,
    /// The transform, or a parent's, used a value a native constructor may have changed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) depends_on_native_constructor: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct UnresolvedVolume {
    pub(crate) actor: String,
    pub(crate) actor_class: String,
    pub(crate) component: String,
    pub(crate) component_path: String,
    pub(crate) component_class: String,
    #[serde(rename = "kind")]
    pub(crate) shape: &'static str,
    pub(crate) issue: &'static str,
    pub(crate) detail: String,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct VolumeFileHit {
    pub(crate) path: String,
    pub(crate) package_name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) volumes: Vec<VolumeRow>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) unresolved: Vec<UnresolvedVolume>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct VolumesResult {
    pub(crate) schema_version: u8,
    pub(crate) files_scanned: usize,
    pub(crate) files_matched: usize,
    pub(crate) total_volumes: usize,
    pub(crate) total_unresolved: usize,
    pub(crate) hits: Vec<VolumeFileHit>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) errors: Vec<QueryFileError>,
}

/// World-space box, sphere and capsule components of the actors placed in each map.
pub(crate) fn volumes(
    roots: &[PathBuf],
    extensions: &[String],
    query: &VolumesQuery,
    concurrency: Option<usize>,
    cancellation: &CancellationToken,
) -> Result<VolumesResult, Failure> {
    let files = collect_query_files(roots, extensions, concurrency)?;
    let Some(first) = roots.first() else {
        return Err(Failure::new(
            "invalid_request",
            "volumes requires a path",
            false,
        ));
    };
    let layout = ProjectLayout::discover(
        first,
        query.project.as_deref(),
        query.engine.as_deref(),
        cancellation,
    )?;
    let outcomes: Vec<Result<Option<VolumeFileHit>, QueryFileError>> =
        run_in_pool(concurrency, || {
            files
                .par_iter()
                .map(|file| {
                    volumes_in_file(&layout, file, query, cancellation).map_err(|error| {
                        QueryFileError {
                            path: slash_path(file),
                            code: error.code,
                            message: error.message,
                        }
                    })
                })
                .collect()
        })?;
    let mut hits = Vec::new();
    let mut errors = Vec::new();
    for outcome in outcomes {
        match outcome {
            Ok(Some(hit)) => hits.push(hit),
            Ok(None) => {}
            Err(error) => errors.push(error),
        }
    }
    Ok(VolumesResult {
        schema_version: QUERY_SCHEMA_VERSION,
        files_scanned: files.len(),
        files_matched: hits.len(),
        total_volumes: hits.iter().map(|hit| hit.volumes.len()).sum(),
        total_unresolved: hits.iter().map(|hit| hit.unresolved.len()).sum(),
        hits,
        errors,
    })
}

fn volumes_in_file(
    layout: &ProjectLayout,
    file: &Path,
    query: &VolumesQuery,
    cancellation: &CancellationToken,
) -> Result<Option<VolumeFileHit>, Failure> {
    checkpoint(cancellation, "read")?;
    let target = load_target(layout, file)?;
    let package = &target.package;
    let properties: Vec<&str> = TRANSFORM_PROPERTIES
        .iter()
        .chain(SHAPE_PROPERTIES.iter())
        .copied()
        .collect();
    let mut resolver = ArchetypeResolver::with_properties(layout, &properties);
    let mut level = LevelComponents::new(&mut resolver, Rc::clone(&target), query.compose);
    let placed = level.placed_components();
    if placed.is_empty() {
        return Ok(None);
    }
    let name_of = |index: usize| {
        package
            .resolve_name_cow(package.exports[index].object_name)
            .map_or_else(String::new, |name| name.into_owned())
    };
    let class_of = |index: usize| {
        package.exports[index]
            .class_path
            .as_ref()
            .map_or_else(String::new, ToString::to_string)
    };
    let matches = |regex: &Option<Regex>, short: &str, full: &str| {
        regex
            .as_ref()
            .is_none_or(|regex| regex.is_match(short) || regex.is_match(full))
    };
    let mut shapes: HashMap<PackageIndex, Option<ShapeKind>> = HashMap::new();
    let mut volumes = Vec::new();
    let mut unresolved = Vec::new();
    for placement in placed {
        checkpoint(cancellation, "inspection")?;
        let actor_class = class_of(placement.actor);
        if !matches(
            &query.actor_class,
            short_class_name(Some(&actor_class)),
            &actor_class,
        ) {
            continue;
        }
        let actor = name_of(placement.actor);
        let component = name_of(placement.component);
        if let Some(regex) = &query.name
            && !regex.is_match(&actor)
            && !regex.is_match(&component)
        {
            continue;
        }
        let handle = level.handle(placement.component);
        let class_index = handle.export().class_index;
        let shape = *shapes.entry(class_index).or_insert_with(|| {
            let class = level.resolver().class_of(&handle);
            shape_of_class(level.resolver(), &class, &query.native_shapes)
        });
        let Some(shape) = shape else {
            continue;
        };
        if !matches(&query.shape, shape.as_str(), shape.as_str()) {
            continue;
        }
        let component_class = class_of(placement.component);
        let composed = level
            .world_transform(placement.component)
            .and_then(|composed| {
                shape_volume(level.resolver(), &handle, shape, composed.world)
                    .map(|volume| (composed, volume))
            });
        let (composed, volume) = match composed {
            Ok(found) => found,
            Err(issue) => {
                let (issue, detail) = issue_text(&issue);
                unresolved.push(UnresolvedVolume {
                    actor,
                    actor_class: short_class_name(Some(&actor_class)).to_owned(),
                    component,
                    component_path: handle.object_path().to_owned(),
                    component_class: short_class_name(Some(&component_class)).to_owned(),
                    shape: shape.as_str(),
                    issue,
                    detail,
                });
                continue;
            }
        };
        let bounds = volume.bounds;
        let bounds_min = [
            bounds.origin.x - bounds.box_extent.x,
            bounds.origin.y - bounds.box_extent.y,
            bounds.origin.z - bounds.box_extent.z,
        ];
        let bounds_max = [
            bounds.origin.x + bounds.box_extent.x,
            bounds.origin.y + bounds.box_extent.y,
            bounds.origin.z + bounds.box_extent.z,
        ];
        if let Some([min_x, max_x, min_y, max_y]) = query.spatial.overlap_xy
            && (bounds_max[0] < min_x
                || bounds_min[0] > max_x
                || bounds_max[1] < min_y
                || bounds_min[1] > max_y)
        {
            continue;
        }
        if let Some((x, y, z)) = query.spatial.at
            && !volume.contains(composed.world, x, y, z)
        {
            continue;
        }
        let world = composed.world;
        let rotation = rotator_from_quaternion(world.rotation);
        let (unscaled, scaled) = match volume.extent {
            ShapeExtent::Box { unscaled, scaled } => (
                vec![unscaled.x, unscaled.y, unscaled.z],
                vec![scaled.x, scaled.y, scaled.z],
            ),
            ShapeExtent::Sphere {
                unscaled_radius,
                scaled_radius,
            } => (vec![unscaled_radius], vec![scaled_radius]),
            ShapeExtent::Capsule {
                unscaled_radius,
                unscaled_half_height,
                scaled_radius,
                scaled_half_height,
            } => (
                vec![unscaled_radius, unscaled_half_height],
                vec![scaled_radius, scaled_half_height],
            ),
        };
        let (attachment, attach_parent) = match composed.attachment {
            Attachment::None => ("none", None),
            Attachment::Parent { export, .. } => (
                "parent",
                Some(package.exports[export].object_path.to_string()),
            ),
            Attachment::AssumedRoot { export } => (
                "assumed_root",
                Some(package.exports[export].object_path.to_string()),
            ),
        };
        volumes.push(VolumeRow {
            actor,
            actor_class: short_class_name(Some(&actor_class)).to_owned(),
            component,
            component_path: handle.object_path().to_owned(),
            component_class: short_class_name(Some(&component_class)).to_owned(),
            shape: shape.as_str(),
            location: [world.location.x, world.location.y, world.location.z],
            rotation: [rotation.pitch, rotation.yaw, rotation.roll],
            quaternion: [
                world.rotation.x,
                world.rotation.y,
                world.rotation.z,
                world.rotation.w,
            ],
            scale: [world.scale.x, world.scale.y, world.scale.z],
            extent: VolumeExtent {
                unscaled,
                scaled,
                source: source_name(volume.extent_source),
            },
            bounds_min,
            bounds_max,
            bounds_sphere_radius: bounds.sphere_radius,
            attachment,
            attach_parent,
            depends_on_native_constructor: composed.depends_on_native_constructor,
        });
    }
    if volumes.is_empty() && unresolved.is_empty() {
        return Ok(None);
    }
    Ok(Some(VolumeFileHit {
        path: slash_path(file),
        package_name: target.name.clone(),
        volumes,
        unresolved,
    }))
}

fn issue_text(issue: &TransformIssue) -> (&'static str, String) {
    match issue {
        TransformIssue::NativeAttachment { component } => (
            "native_attachment",
            format!(
                "{component} is a native default subobject with no saved AttachParent; its \
                 constructor may attach it (--native-attach-root assumes the actor's root)"
            ),
        ),
        TransformIssue::SocketAttachment { component, socket } => (
            "socket_attachment",
            format!("{component} is attached to socket {socket}, whose transform is not saved"),
        ),
        TransformIssue::ParentOutsidePackage { component } => (
            "parent_outside_package",
            format!("{component} is attached to an object in another package"),
        ),
        TransformIssue::ParentNotFound { component, parent } => (
            "parent_not_found",
            format!("{component} inherits an attachment to {parent}, which this actor lacks"),
        ),
        TransformIssue::AttachmentCycle { component } => (
            "attachment_cycle",
            format!("{component} is attached to itself through its parents"),
        ),
        TransformIssue::NonFinite { component } => (
            "non_finite_transform",
            format!("{component} has a transform that is not finite"),
        ),
        TransformIssue::Unresolved(Unresolved { path, reason }) => (
            "unresolved_archetype",
            format!("{path}: {}", unresolved_reason(*reason)),
        ),
    }
}
