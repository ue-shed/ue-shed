//! An object whose saved properties cannot be read is not an object that saved nothing: what it
//! saved is unknown, so values that pass through it are unresolved, never a class default.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "test helpers fail loudly on broken fixtures"
)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use uasset_inspection::archetype::{
    ArchetypeResolver, LoadedPackage, ObjectHandle, PackageProvider, Resolved, Unresolved,
    UnresolvedReason,
};
use uasset_inspection::component_shapes::{ShapeKind, shape_volume};
use uasset_inspection::composed_world::{
    ComposeOptions, LevelComponents, TRANSFORM_PROPERTIES, TransformIssue,
};
use uasset_parser::Package;

const MAP: &str = "/Game/Fixture/Composed/L_ComposedState";
const CHILD: &str = "/Game/Fixture/Composed/BP_ComposedChild";
const PARENT: &str = "/Game/Fixture/Composed/BP_ComposedParent";

fn content_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project/Content")
}

/// The fixture's composed-state packages, with the ones named in `before_4_27` marked as saved
/// by UE4 file version 521, whose tagged properties the parser does not read.
struct Fixture {
    before_4_27: BTreeSet<&'static str>,
}

impl Fixture {
    fn new(before_4_27: &[&'static str]) -> Self {
        Self {
            before_4_27: before_4_27.iter().copied().collect(),
        }
    }

    fn package(&self, name: &str) -> Option<Arc<LoadedPackage>> {
        let relative = name.strip_prefix("/Game/")?;
        let stem = content_root().join(relative);
        let file = ["uasset", "umap"]
            .iter()
            .map(|extension| stem.with_extension(extension))
            .find(|file| file.is_file())?;
        let mut bytes = std::fs::read(file).unwrap();
        if self.before_4_27.contains(name) {
            set_ue4_version(&mut bytes, 521);
        }
        let package = Package::parse(&bytes).expect("a 4.26-versioned header still parses");
        Some(Arc::new(LoadedPackage {
            name: name.to_owned(),
            package,
            bytes,
        }))
    }

    fn map(&self) -> Arc<LoadedPackage> {
        self.package(MAP).unwrap()
    }
}

impl PackageProvider for Fixture {
    fn load(&self, package_name: &str) -> Option<Arc<LoadedPackage>> {
        self.package(package_name)
    }
}

/// Rewrites `FPackageFileSummary::FileVersionUE4`.
fn set_ue4_version(bytes: &mut [u8], version: i32) {
    let legacy = i32::from_le_bytes(bytes[4..8].try_into().unwrap());
    // Tag, LegacyFileVersion, then LegacyUE3Version unless the legacy version is -4.
    let offset = if legacy == -4 { 8 } else { 12 };
    let saved = i32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
    assert!(saved >= 522, "the fixture is saved by 4.27 or later");
    bytes[offset..offset + 4].copy_from_slice(&version.to_le_bytes());
}

fn export(package: &Arc<LoadedPackage>, object_path_suffix: &str) -> ObjectHandle {
    let index = package
        .package
        .exports
        .iter()
        .position(|export| export.object_path.as_str().ends_with(object_path_suffix))
        .unwrap_or_else(|| panic!("{object_path_suffix} is not exported"));
    ObjectHandle::new(Arc::clone(package), index)
}

/// The object a result stopped at, when it stopped at an object saved before UE 4.27.
#[track_caller]
fn unsupported_at(resolved: &Resolved) -> &str {
    match resolved {
        Resolved::Unresolved(Unresolved { path, reason }) => {
            assert_eq!(*reason, UnresolvedReason::UnsupportedVersion, "{path}");
            path
        }
        other => panic!("expected an unsupported-version result, got {other:?}"),
    }
}

#[track_caller]
fn assert_unsupported(resolved: &Resolved, path_suffix: &str) {
    let path = unsupported_at(resolved);
    assert!(path.ends_with(path_suffix), "{path} is not {path_suffix}");
}

#[test]
fn readable_packages_resolve_through_the_child_override() {
    let fixture = Fixture::new(&[]);
    let mut resolver = ArchetypeResolver::new(&fixture);
    let box_component = export(&fixture.map(), "ComposedDerived.ComposedBox");
    let extent = resolver.resolve(&box_component, "BoxExtent");
    assert_eq!(extent.saved().unwrap().depth, 1);
    let sphere = export(&fixture.map(), "ComposedDerived.ComposedSphere");
    assert!(matches!(
        resolver.resolve(&sphere, "BoxExtent"),
        Resolved::NativeDefault { .. }
    ));
}

#[test]
fn an_unreadable_object_is_unresolved_not_a_default() {
    let fixture = Fixture::new(&[MAP]);
    let mut resolver = ArchetypeResolver::new(&fixture);
    let sphere = export(&fixture.map(), "ComposedDerived.ComposedSphere");
    // Its radius is saved on the placed instance, and its box extent nowhere; neither can be
    // told apart from a default when the instance cannot be read.
    for property in ["SphereRadius", "BoxExtent", "RelativeLocation"] {
        assert_unsupported(
            &resolver.resolve(&sphere, property),
            "ComposedDerived.ComposedSphere",
        );
    }
    let leaves = resolver.resolve_tree(&sphere, &["BodyInstance"]);
    assert_eq!(leaves.len(), 1);
    assert_unsupported(&leaves[0].resolved, "ComposedDerived.ComposedSphere");
}

#[test]
fn an_unreadable_archetype_stops_the_search_where_it_may_have_saved_the_value() {
    let fixture = Fixture::new(&[CHILD]);
    let mut resolver = ArchetypeResolver::new(&fixture);
    let map = fixture.map();
    let box_component = export(&map, "ComposedDerived.ComposedBox");
    // The child Blueprint's override saved the extent; with it unreadable, the parent's value
    // or a class default would be a guess. The search stops in the child Blueprint, whose
    // construction script is where the box's archetype is looked up.
    for resolved in [
        resolver.resolve(&box_component, "BoxExtent"),
        resolver.resolve_path(&box_component, &["BodyInstance", "CollisionProfileName"]),
    ] {
        let path = unsupported_at(&resolved);
        assert!(path.starts_with(CHILD), "{path} is not in {CHILD}");
    }
    // A value the placed instance saved itself is still known.
    let sphere = export(&map, "ComposedDerived.ComposedSphere");
    let radius = resolver.resolve(&sphere, "SphereRadius");
    assert_eq!(radius.saved().unwrap().depth, 0);
}

#[test]
fn an_unreadable_blueprint_class_leaves_the_chain_unresolved() {
    // Without the parent class's construction script, the components it adds have no known
    // archetype, so their chain cannot end at a native default.
    let fixture = Fixture::new(&[PARENT]);
    let mut resolver = ArchetypeResolver::new(&fixture);
    let capsule = export(&fixture.map(), "ComposedPlain.ComposedCapsule");
    let resolved = resolver.resolve(&capsule, "CapsuleRadius");
    let Resolved::Unresolved(unresolved) = &resolved else {
        panic!("expected an unresolved radius, got {resolved:?}");
    };
    assert_eq!(unresolved.reason, UnresolvedReason::UnsupportedVersion);
    assert!(unresolved.path.starts_with(PARENT), "{}", unresolved.path);
}

#[test]
fn a_volume_with_an_unreadable_archetype_is_an_issue_not_a_default_volume() {
    let fixture = Fixture::new(&[CHILD]);
    let properties: Vec<&str> = TRANSFORM_PROPERTIES
        .iter()
        .chain(uasset_inspection::component_shapes::SHAPE_PROPERTIES.iter())
        .copied()
        .collect();
    let mut resolver = ArchetypeResolver::with_properties(&fixture, &properties);
    let map = fixture.map();
    let box_component = export(&map, "ComposedDerived.ComposedBox");
    let mut level =
        LevelComponents::new(&mut resolver, Arc::clone(&map), ComposeOptions::default());
    let outcome = level
        .world_transform(box_component.export)
        .and_then(|composed| {
            shape_volume(
                level.resolver(),
                &box_component,
                ShapeKind::Box,
                composed.world,
            )
        });
    match outcome {
        Err(TransformIssue::Unresolved(Unresolved { reason, .. })) => {
            assert_eq!(reason, UnresolvedReason::UnsupportedVersion);
        }
        other => panic!("expected an unresolved archetype, got {other:?}"),
    }
}
