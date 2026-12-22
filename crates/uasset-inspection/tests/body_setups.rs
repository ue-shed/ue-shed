//! Body setup collision summaries checked against Unreal's loaded body setups.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers fail loudly on broken fixtures"
)]
use serde_json::Value;
use std::{fs, path::PathBuf};
use uasset_inspection::body_setups::{
    BodySetupSummary, COLLISION_TRACE_FLAGS, CollisionShape, ShapeKind, inspect_body_setups_bytes,
};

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
    serde_json::from_slice(&fs::read(dir.join("body-setups.json")).unwrap()).unwrap()
}

/// `ECollisionEnabled::Type` and `ECollisionChannel` in declaration order (EngineTypes.h).
const COLLISION_ENABLED: [&str; 6] = [
    "NoCollision",
    "QueryOnly",
    "PhysicsOnly",
    "QueryAndPhysics",
    "ProbeOnly",
    "QueryAndProbe",
];
const CHANNELS: [&str; 8] = [
    "ECC_WorldStatic",
    "ECC_WorldDynamic",
    "ECC_Pawn",
    "ECC_Visibility",
    "ECC_Camera",
    "ECC_PhysicsBody",
    "ECC_Vehicle",
    "ECC_Destructible",
];

fn ordinal(names: &[&str], name: &str) -> i64 {
    names
        .iter()
        .position(|candidate| *candidate == name)
        .unwrap() as i64
}

fn numbers<const N: usize>(value: &Value) -> [f64; N] {
    let values: Vec<f64> = value
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_f64().unwrap())
        .collect();
    values.try_into().unwrap()
}

fn body(name: &str) -> BodySetupSummary {
    let path = fixture_root().join(format!("Content/Fixture/ParserNative/{name}.uasset"));
    let output = inspect_body_setups_bytes(name, &fs::read(path).unwrap(), None).unwrap();
    assert_eq!(output.status, "complete", "{:?}", output.diagnostics);
    let [body] = output.body_setups.as_slice() else {
        panic!("{name}: one body setup expected");
    };
    body.clone()
}

fn check_shape(shape: &CollisionShape, expected: &Value, context: &str) {
    assert_eq!(shape.name, expected["name"].as_str().unwrap(), "{context}");
    assert_eq!(
        shape.contribute_to_mass,
        expected["contribute_to_mass"].as_bool(),
        "{context}"
    );
    let enabled = shape.collision_enabled.as_deref().unwrap();
    assert_eq!(
        ordinal(&COLLISION_ENABLED, enabled),
        expected["collision_enabled"].as_i64().unwrap(),
        "{context}"
    );
    for (actual, key) in [
        (shape.center, "center"),
        (shape.rotation, "rotation"),
        (shape.size, "size"),
    ] {
        if !expected[key].is_null() {
            assert_eq!(actual, Some(numbers(&expected[key])), "{context} {key}");
        }
    }
    if !expected["radius"].is_null() {
        assert_eq!(shape.radius, expected["radius"].as_f64(), "{context}");
    }
    if !expected["radii"].is_null() {
        assert_eq!(shape.radii, Some(numbers(&expected["radii"])), "{context}");
    }
    if !expected["length"].is_null() {
        assert_eq!(shape.length, expected["length"].as_f64(), "{context}");
    }
    if !expected["vertices"].is_null() {
        assert_eq!(
            shape.convex_vertices,
            expected["vertices"].as_u64().map(|count| count as usize),
            "{context}"
        );
        assert_eq!(
            shape.convex_indices,
            expected["indices"].as_u64().map(|count| count as usize),
            "{context}"
        );
        assert_eq!(
            shape.bounds_min,
            Some(numbers(&expected["box_min"])),
            "{context}"
        );
        assert_eq!(
            shape.bounds_max,
            Some(numbers(&expected["box_max"])),
            "{context}"
        );
        assert_eq!(
            shape.translation,
            Some(numbers(&expected["translation"])),
            "{context}"
        );
    }
}

#[test]
fn body_setups_match_loaded_body_setup_apis() {
    for expected in evidence()["bodies"].as_array().unwrap() {
        let path = expected["path"].as_str().unwrap();
        let name = path.rsplit('.').next().unwrap();
        let body = body(name);
        assert_eq!(body.object_path, path);
        assert_eq!(
            ordinal(&COLLISION_TRACE_FLAGS, &body.collision_trace_flag),
            expected["trace_flag"].as_i64().unwrap(),
            "{name}"
        );
        assert_eq!(
            body.double_sided,
            expected["double_sided"].as_bool().unwrap(),
            "{name}"
        );
        assert_eq!(
            body.collision_profile,
            expected["profile"].as_str().unwrap(),
            "{name}"
        );
        assert_eq!(
            ordinal(&COLLISION_ENABLED, &body.collision_enabled),
            expected["collision_enabled"].as_i64().unwrap(),
            "{name}"
        );
        assert_eq!(
            ordinal(&CHANNELS, &body.object_type),
            expected["object_type"].as_i64().unwrap(),
            "{name}"
        );
        assert_eq!(
            body.counts.level_sets as u64,
            expected["level_sets"].as_u64().unwrap(),
            "{name}"
        );
        for (kind, key) in [
            (ShapeKind::Box, "boxes"),
            (ShapeKind::Sphere, "spheres"),
            (ShapeKind::Capsule, "sphyls"),
            (ShapeKind::Convex, "convex"),
            (ShapeKind::TaperedCapsule, "tapered_capsules"),
        ] {
            let shapes: Vec<_> = body
                .shapes
                .iter()
                .filter(|shape| shape.kind == kind)
                .collect();
            let expected = expected[key].as_array().unwrap();
            assert_eq!(shapes.len(), expected.len(), "{name} {key}");
            for (index, (shape, expected)) in shapes.iter().zip(expected).enumerate() {
                check_shape(shape, expected, &format!("{name} {key}[{index}]"));
            }
        }
    }
}

#[test]
fn project_default_complexity_is_host_supplied() {
    let path = fixture_root().join("Content/Fixture/ParserNative/BS_Defaults.uasset");
    let bytes = fs::read(path).unwrap();
    let unresolved = inspect_body_setups_bytes("BS_Defaults", &bytes, None).unwrap();
    assert_eq!(
        unresolved.body_setups[0].effective_collision_trace_flag,
        None
    );
    let resolved =
        inspect_body_setups_bytes("BS_Defaults", &bytes, Some("CTF_UseSimpleAsComplex")).unwrap();
    assert_eq!(
        resolved.body_setups[0]
            .effective_collision_trace_flag
            .as_deref(),
        Some("CTF_UseSimpleAsComplex")
    );
    let native = body("BS_Native");
    assert_eq!(
        native.effective_collision_trace_flag.as_deref(),
        Some("CTF_UseComplexAsSimple")
    );
    assert!(native.profile_from_project);
}
