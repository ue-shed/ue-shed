//! The mesh audits decode only the exports their header-level selection names. Across every
//! fixture package, each audit's results equal the projection of every decoded export, and the
//! rich-curve name-map gate never drops a package that holds a curve.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers fail loudly on broken fixtures"
)]
use std::{fs, path::Path, path::PathBuf};

use uasset_inspection::body_setups::{inspect_body_setups_from_package, project_body_setups};
use uasset_inspection::mesh_components::{
    MeshLodVertices, inspect_mesh_components_from_package, project_mesh_components,
};
use uasset_inspection::morph_targets::{
    DEFAULT_POSITION_TOLERANCE, inspect_morph_targets_from_package, project_morph_targets,
};
use uasset_inspection::rich_curve::{
    inspect_curves_from_package, package_may_have_rich_curves, saved_rich_curves,
};
use uasset_parser::Package;
use uasset_parser::asset::{AssetDecodeContext, AssetDecodeSession, DecodedAsset};

fn fixture_content() -> PathBuf {
    std::env::var_os("UE_SHED_UASSET_FIXTURE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project")
        })
        .join("Content")
}

fn packages(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            packages(&path, out);
        } else if path
            .extension()
            .is_some_and(|ext| ext == "uasset" || ext == "umap")
        {
            out.push(path);
        }
    }
}

/// Every export's decode, as the audits did before they selected exports.
fn decode_all(package: &Package, bytes: &[u8]) -> Vec<DecodedAsset> {
    let context = AssetDecodeContext {
        property_filter: None,
        source: bytes,
        package,
        schemas: uasset_parser::schema::embedded_source_model(),
    };
    let mut session = AssetDecodeSession::new(&context);
    package
        .exports
        .iter()
        .filter_map(|export| session.decode(export).ok().flatten())
        .collect()
}

#[test]
fn selected_exports_give_the_same_results_as_decoding_every_export() {
    let mut paths = Vec::new();
    packages(&fixture_content(), &mut paths);
    paths.sort();
    assert!(paths.len() > 50, "fixture packages: {}", paths.len());
    let (mut body_setups, mut components, mut morphs, mut curves) = (0, 0, 0, 0);
    for path in &paths {
        let bytes = fs::read(path).unwrap();
        let Ok(package) = Package::parse(&bytes) else {
            continue;
        };
        let name = path.display().to_string();
        let all = decode_all(&package, &bytes);

        let expected = project_body_setups(&package, &all, None);
        let actual = inspect_body_setups_from_package(&name, &package, &bytes, None, None);
        assert_eq!(actual.body_setups, expected, "{name}: body setups");
        body_setups += expected.len();

        let vertices = MeshLodVertices::new();
        let expected = project_mesh_components(&package, &all, &vertices);
        let actual = inspect_mesh_components_from_package(&name, &package, &bytes, None, &vertices);
        assert_eq!(actual.components, expected, "{name}: mesh components");
        components += expected.len();

        let expected = project_morph_targets(&package, &all, DEFAULT_POSITION_TOLERANCE);
        let actual = inspect_morph_targets_from_package(
            &name,
            &package,
            &bytes,
            None,
            DEFAULT_POSITION_TOLERANCE,
        );
        assert_eq!(actual.morph_targets, expected, "{name}: morph targets");
        morphs += expected.len();

        let saved = all
            .iter()
            .filter_map(|asset| saved_rich_curves(&package, std::slice::from_ref(asset)).ok())
            .map(|found| found.len())
            .sum::<usize>();
        if saved > 0 {
            assert!(package_may_have_rich_curves(&package), "{name}: curve gate");
        }
        let actual = inspect_curves_from_package(&name, &package, &bytes, None);
        assert_eq!(actual.curves.len(), saved, "{name}: curves");
        curves += saved;
    }
    // The audits' own fixtures are among the packages, so each comparison saw real results.
    assert!(body_setups > 0 && components > 0 && morphs > 0 && curves > 0);
}
