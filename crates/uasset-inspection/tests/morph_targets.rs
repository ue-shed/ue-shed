//! Morph target deltas and codec clamping checked against Unreal's loaded morph target and its
//! own `UE::MorphTargetVertexCodec::Encode`/`Decode` round trip.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers fail loudly on broken fixtures"
)]
use serde_json::Value;
use std::{fs, path::PathBuf};
use uasset_inspection::morph_targets::{ToleranceSource, inspect_morph_targets_bytes};
use uasset_parser::property::{NativeProperty, PropertyValue};

fn fixture_root() -> PathBuf {
    std::env::var_os("UE_SHED_UASSET_FIXTURE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project")
        })
}

fn evidence() -> Value {
    let dir = std::env::var_os("UE_SHED_NATIVE_EVIDENCE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| fixture_root().join("FixtureExpected/parser-targets"));
    serde_json::from_slice(&fs::read(dir.join("morph-targets.json")).unwrap()).unwrap()
}

fn package() -> Vec<u8> {
    fs::read(fixture_root().join("Content/Fixture/ParserNative/MT_Native.uasset")).unwrap()
}

fn indices(deltas: &[Value], flag: &str, expected: bool) -> Vec<u64> {
    deltas
        .iter()
        .filter(|delta| delta[flag].as_bool() == Some(expected))
        .map(|delta| delta["index"].as_u64().unwrap())
        .collect()
}

#[test]
fn morph_lods_and_codec_clamps_match_the_engine_codec() {
    let evidence = evidence();
    let tolerance = evidence["default_position_tolerance"].as_f64().unwrap() as f32;
    let output = inspect_morph_targets_bytes("MT_Native.uasset", &package(), tolerance).unwrap();
    assert_eq!(output.status, "complete", "{:?}", output.diagnostics);
    let [morph] = output.morph_targets.as_slice() else {
        panic!("one morph target expected: {:?}", output.morph_targets);
    };
    let expected = evidence["lods"].as_array().unwrap();
    assert_eq!(morph.lods.len(), expected.len());
    for (lod, expected) in morph.lods.iter().zip(expected) {
        let context = format!("LOD{}", lod.index);
        assert_eq!(lod.tolerance_source, ToleranceSource::Host, "{context}");
        assert_eq!(
            f64::from(lod.position_precision),
            evidence["position_precision"].as_f64().unwrap(),
            "{context}"
        );
        assert_eq!(
            f64::from(lod.tangent_precision),
            evidence["tangent_precision"].as_f64().unwrap(),
            "{context}"
        );
        assert_eq!(
            lod.base_mesh_vertices,
            expected["num_base_mesh_verts"].as_i64().unwrap(),
            "{context}"
        );
        let sections: Vec<i64> = expected["section_indices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_i64().unwrap())
            .collect();
        assert_eq!(lod.section_indices, sections, "{context}");
        assert_eq!(
            lod.generated_by_engine,
            expected["generated_by_engine"].as_bool().unwrap(),
            "{context}"
        );
        assert_eq!(
            lod.source_filename,
            expected["source_filename"].as_str().unwrap(),
            "{context}"
        );
        let deltas = expected["deltas"].as_array().unwrap();
        assert_eq!(lod.deltas, deltas.len(), "{context}");
        assert_eq!(
            lod.position_clamped,
            indices(deltas, "position_clamped", true),
            "{context}"
        );
        assert_eq!(
            lod.tangent_clamped,
            indices(deltas, "tangent_clamped", true),
            "{context}"
        );
        assert_eq!(lod.dropped, indices(deltas, "encoded", false), "{context}");
    }
    // The fixture exercises both clamps and an unclamped near-limit position.
    assert!(!morph.lods[0].position_clamped.is_empty());
    assert!(!morph.lods[0].tangent_clamped.is_empty());
}

#[test]
fn saved_deltas_match_the_loaded_morph_target() {
    use uasset_parser::asset::{AssetDecodeContext, DecodedAsset, decode_export};
    fn find<'a>(fields: &'a [NativeProperty], name: &str) -> &'a PropertyValue {
        &fields
            .iter()
            .find(|field| field.name == name)
            .unwrap()
            .value
    }
    let bytes = package();
    let package = uasset_parser::Package::parse(&bytes).unwrap();
    let context = AssetDecodeContext {
        property_filter: None,
        source: &bytes,
        package: &package,
        schemas: uasset_parser::schema::embedded_source_model(),
    };
    let morph = package
        .exports
        .iter()
        .filter_map(|export| decode_export(export, &context).unwrap())
        .find_map(|asset| match asset {
            DecodedAsset::UObject(object)
                if object.class_path.as_str() == "/Script/Engine.MorphTarget" =>
            {
                Some(object)
            }
            _ => None,
        })
        .unwrap();
    assert!(
        morph.tail.is_empty(),
        "the native records are fully decoded"
    );
    let Some(PropertyValue::NativeStruct { fields }) = morph.native_data.as_deref() else {
        panic!("no native data");
    };
    let PropertyValue::Array(models) = find(fields, "MorphLODModels") else {
        panic!("no morph models");
    };
    for (model, expected) in models.iter().zip(evidence()["lods"].as_array().unwrap()) {
        let PropertyValue::NativeStruct { fields } = model else {
            panic!("model is not a record");
        };
        let PropertyValue::Array(vertices) = find(fields, "Vertices") else {
            panic!("no vertices");
        };
        for (vertex, expected) in vertices.iter().zip(expected["deltas"].as_array().unwrap()) {
            let PropertyValue::NativeStruct { fields } = vertex else {
                panic!("vertex is not a record");
            };
            assert_eq!(
                find(fields, "SourceIdx"),
                &PropertyValue::UInt(expected["index"].as_u64().unwrap())
            );
            for (name, key) in [("PositionDelta", "position"), ("TangentZDelta", "tangent")] {
                let PropertyValue::Vector(vector) = find(fields, name) else {
                    panic!("{name} is not a vector");
                };
                let expected: Vec<f64> = expected[key]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|value| value.as_f64().unwrap())
                    .collect();
                assert_eq!(vec![vector.x, vector.y, vector.z], expected, "{name}");
            }
        }
    }
}
