//! Mesh component counts and painted colours checked against Unreal's loaded component APIs.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers fail loudly on broken fixtures"
)]
use serde_json::Value;
use std::{fs, path::PathBuf};
use uasset_inspection::mesh_components::{
    MeshComponentKind, MeshLodVertices, VertexColorFindingKind, inspect_mesh_components_bytes,
};

fn fixture_root() -> PathBuf {
    std::env::var_os("UE_SHED_UASSET_FIXTURE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project")
        })
}

fn evidence(name: &str) -> Value {
    let dir = std::env::var_os("UE_SHED_NATIVE_EVIDENCE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| fixture_root().join("FixtureExpected/parser-targets"));
    serde_json::from_slice(&fs::read(dir.join(name)).unwrap()).unwrap()
}

fn package(name: &str) -> Vec<u8> {
    fs::read(fixture_root().join(format!("Content/Fixture/ParserNative/{name}.uasset"))).unwrap()
}

/// Unreal names a subobject with `:` after its outer; the parser's object paths use `.`.
fn object_path(path: &str) -> String {
    path.replace(':', ".")
}

#[test]
fn mesh_components_match_loaded_component_apis() {
    let evidence = evidence("mesh-components.json");
    let output = inspect_mesh_components_bytes(
        "BP_MeshComponents.uasset",
        &package("BP_MeshComponents"),
        &MeshLodVertices::new(),
    )
    .unwrap();
    assert_eq!(output.status, "complete", "{:?}", output.diagnostics);
    let expected = evidence["components"].as_array().unwrap();
    assert_eq!(output.components.len(), expected.len());
    for component in expected {
        let path = object_path(component["path"].as_str().unwrap());
        let actual = output
            .components
            .iter()
            .find(|summary| summary.object_path == path)
            .unwrap_or_else(|| panic!("{path} missing"));
        assert_eq!(
            actual.class_path,
            component["class"].as_str().unwrap(),
            "{path}"
        );
        let instances = component["instances"].as_u64().map(|count| count as usize);
        assert_eq!(actual.instance_count, instances, "{path}");
        assert_eq!(
            actual.kind == MeshComponentKind::StaticMesh,
            instances.is_none(),
            "{path}"
        );
        if let Some(instances) = instances {
            let floats = component["custom_data_floats"].as_u64().unwrap() as usize;
            assert_eq!(
                actual.custom_data_values,
                Some(instances * floats),
                "{path}"
            );
            assert_eq!(
                component["custom_data"].as_array().unwrap().len(),
                instances * floats,
                "{path}"
            );
        }
        assert_eq!(
            actual.cluster_nodes,
            component["cluster_nodes"]
                .as_u64()
                .map(|count| count as usize),
            "{path}"
        );
        let lods = component["lods"].as_array().unwrap();
        assert_eq!(actual.lods.len(), lods.len(), "{path}");
        for (lod, expected) in actual.lods.iter().zip(lods) {
            let colors = expected["colors"].as_array().map(Vec::len);
            assert_eq!(lod.override_colors, colors, "{path} LOD{}", lod.index);
            assert_eq!(
                lod.painted_vertices,
                expected["painted_vertices"].as_u64().unwrap() as usize,
                "{path} LOD{}",
                lod.index
            );
        }
    }
}

#[test]
fn override_colours_are_checked_against_host_mesh_vertices() {
    let evidence = evidence("mesh-components.json");
    let cube = u32::try_from(evidence["cube_lod0_vertices"].as_u64().unwrap()).unwrap();
    let bytes = package("BP_MeshComponents");
    let plain =
        inspect_mesh_components_bytes("BP_MeshComponents.uasset", &bytes, &MeshLodVertices::new())
            .unwrap();
    // The painted fixtures reference no mesh, so the loaded colours are exactly what was saved.
    let stale = plain
        .components
        .iter()
        .find(|summary| summary.object_path.ends_with("StalePaint_GEN_VARIABLE"))
        .unwrap();
    let kinds: Vec<_> = stale
        .findings
        .iter()
        .map(|finding| (finding.kind, finding.lod))
        .collect();
    assert_eq!(
        kinds,
        [(VertexColorFindingKind::PaintedVerticesDifferFromColors, 0)]
    );
    let painted = plain
        .components
        .iter()
        .find(|summary| summary.object_path.ends_with(".Painted_GEN_VARIABLE"))
        .unwrap();
    assert!(painted.findings.is_empty());
    assert_eq!(painted.static_mesh, None);

    // Instanced components with a saved mesh carry it, so a host count reaches their LODs.
    let instances = plain
        .components
        .iter()
        .find(|summary| summary.object_path.ends_with(".Instances_GEN_VARIABLE"))
        .unwrap();
    let mesh = instances.static_mesh.clone().unwrap();
    assert_eq!(mesh, "/Engine/BasicShapes/Cube.Cube");
    let hosted = inspect_mesh_components_bytes(
        "BP_MeshComponents.uasset",
        &bytes,
        &MeshLodVertices::from([(mesh, vec![cube])]),
    )
    .unwrap();
    assert_eq!(
        hosted.components, plain.components,
        "no colours on the Cube components"
    );
}

#[test]
fn saved_mesh_records_match_loaded_values() {
    use uasset_parser::asset::{AssetDecodeContext, DecodedAsset, decode_export};
    use uasset_parser::property::{NativeProperty, PropertyValue};
    fn find<'a>(fields: &'a [NativeProperty], name: &str) -> &'a PropertyValue {
        &fields
            .iter()
            .find(|field| field.name == name)
            .unwrap()
            .value
    }
    fn fields(value: &PropertyValue) -> &[NativeProperty] {
        match value {
            PropertyValue::NativeStruct { fields } => fields,
            other => panic!("not a native record: {other:?}"),
        }
    }
    fn items(value: &PropertyValue) -> &[PropertyValue] {
        match value {
            PropertyValue::Array(values) => values,
            other => panic!("not an array: {other:?}"),
        }
    }
    fn number(value: &PropertyValue) -> f64 {
        match value {
            PropertyValue::Double(value) => *value,
            PropertyValue::Float(value) => f64::from(*value),
            other => panic!("not a number: {other:?}"),
        }
    }
    let evidence = evidence("mesh-components.json");
    let bytes = package("BP_MeshComponents");
    let package = uasset_parser::Package::parse(&bytes).unwrap();
    let context = AssetDecodeContext {
        property_filter: None,
        source: &bytes,
        package: &package,
        schemas: uasset_parser::schema::embedded_source_model(),
    };
    let objects: Vec<_> = package
        .exports
        .iter()
        .filter_map(|export| decode_export(export, &context).unwrap())
        .filter_map(|asset| match asset {
            DecodedAsset::UObject(object) => Some(object),
            _ => None,
        })
        .collect();
    for component in evidence["components"].as_array().unwrap() {
        let path = object_path(component["path"].as_str().unwrap());
        let object = objects
            .iter()
            .find(|object| object.object_path.as_str() == path)
            .unwrap();
        assert!(object.tail.is_empty(), "{path} keeps undecoded bytes");
        let native = fields(object.native_data.as_deref().unwrap());
        for (lod, expected) in items(find(native, "LODData"))
            .iter()
            .zip(component["lods"].as_array().unwrap())
        {
            let lod = fields(lod);
            let PropertyValue::Guid(id) = find(lod, "OriginalMapBuildDataId") else {
                panic!("{path}: no map build data id");
            };
            let id = format!("{:08x}-{:08x}-{:08x}-{:08x}", id.a, id.b, id.c, id.d);
            assert_eq!(
                id,
                expected["map_build_data_id"].as_str().unwrap(),
                "{path}"
            );
            let colors = lod
                .iter()
                .find(|field| field.name == "OverrideVertexColors");
            let Some(colors) = colors else {
                assert!(expected["colors"].is_null(), "{path}");
                continue;
            };
            let colors = fields(&colors.value);
            assert_eq!(
                find(colors, "Stride"),
                &PropertyValue::Int(expected["stride"].as_i64().unwrap())
            );
            let words: Vec<u64> = items(find(colors, "VertexData"))
                .iter()
                .map(|color| match color {
                    PropertyValue::Color(color) => {
                        u64::from(u32::from_le_bytes([color.b, color.g, color.r, color.a]))
                    }
                    other => panic!("not a colour: {other:?}"),
                })
                .collect();
            let expected: Vec<u64> = expected["colors"]
                .as_array()
                .unwrap()
                .iter()
                .map(|word| word.as_u64().unwrap())
                .collect();
            assert_eq!(words, expected, "{path}");
        }
        let Some(translations) = component["translations"].as_array() else {
            continue;
        };
        let instances = items(find(native, "PerInstanceSMData"));
        assert_eq!(instances.len(), translations.len(), "{path}");
        for (instance, expected) in instances.iter().zip(translations) {
            let matrix = fields(find(fields(instance), "Transform"));
            for (axis, name) in ["M30", "M31", "M32"].into_iter().enumerate() {
                let actual = number(find(matrix, name));
                let expected = expected[axis].as_f64().unwrap();
                assert!(
                    (actual - expected).abs() < 1e-9,
                    "{path} {name}: {actual} vs {expected}"
                );
            }
        }
        let custom: Vec<f64> = items(find(native, "PerInstanceSMCustomData"))
            .iter()
            .map(number)
            .collect();
        let expected: Vec<f64> = component["custom_data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_f64().unwrap())
            .collect();
        assert_eq!(custom, expected, "{path}");
    }
}
