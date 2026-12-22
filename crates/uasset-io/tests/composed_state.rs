//! The oracle is the editor: it loaded the composed-state map in a fresh process and wrote what
//! every placed scene component resolved to.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "test helpers fail loudly on broken fixtures"
)]
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

fn fixture_root() -> PathBuf {
    std::env::var_os("UE_SHED_UASSET_FIXTURE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project")
        })
}

fn evidence() -> Value {
    let directory = std::env::var_os("UE_SHED_NATIVE_EVIDENCE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| fixture_root().join("FixtureExpected/parser-targets"));
    serde_json::from_slice(&std::fs::read(directory.join("composed-state.json")).unwrap()).unwrap()
}

fn uasset(args: &[&str]) -> Value {
    let map = fixture_root().join("Content/Fixture/Composed/L_ComposedState.umap");
    let output = Command::new(env!("CARGO_BIN_EXE_uasset"))
        .arg(args[0])
        .arg(&map)
        .args(&args[1..])
        .args(["--format", "json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "uasset {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn numbers(value: &Value, keys: &[&str]) -> Vec<f64> {
    keys.iter()
        .map(|key| value[*key].as_f64().unwrap())
        .collect()
}

fn array(value: &Value) -> Vec<f64> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|number| number.as_f64().unwrap())
        .collect()
}

#[track_caller]
fn assert_close(actual: &[f64], expected: &[f64], what: &str) {
    assert_eq!(actual.len(), expected.len(), "{what}");
    for (actual_value, expected_value) in actual.iter().zip(expected) {
        assert!(
            (actual_value - expected_value).abs() <= 1e-6 * expected_value.abs().max(1.0),
            "{what}: {actual:?} is not {expected:?}"
        );
    }
}

#[test]
fn volumes_match_what_the_editor_composed() {
    let result = uasset(&["volumes", "--quiet"]);
    let hit = &result["hits"][0];
    assert!(hit.get("unresolved").is_none(), "{hit:#}");
    let volumes = hit["volumes"].as_array().unwrap();
    let mut checked = 0;
    let mut sized_by_native_code = BTreeSet::new();
    for component in evidence()["components"].as_array().unwrap() {
        let Some(shape) = component.get("shape") else {
            continue;
        };
        let actor = component["actor"].as_str().unwrap();
        let name = component["name"].as_str().unwrap();
        let what = format!("{actor}.{name}");
        let volume = volumes
            .iter()
            .find(|volume| volume["actor"] == actor && volume["component"] == name)
            .unwrap_or_else(|| panic!("{what} is missing"));
        assert_eq!(volume["kind"], shape["kind"], "{what}");
        assert_close(
            &array(&volume["location"]),
            &numbers(&component["location"], &["x", "y", "z"]),
            &what,
        );
        assert_close(
            &array(&volume["scale"]),
            &numbers(&component["scale"], &["x", "y", "z"]),
            &what,
        );
        let quaternion = array(&volume["quaternion"]);
        let expected = numbers(&component["quaternion"], &["x", "y", "z", "w"]);
        // A rotation and its negated quaternion are the same rotation.
        let sign = if quaternion
            .iter()
            .zip(&expected)
            .map(|(a, b)| a * b)
            .sum::<f64>()
            < 0.0
        {
            -1.0
        } else {
            1.0
        };
        let quaternion: Vec<f64> = quaternion.iter().map(|value| value * sign).collect();
        assert_close(&quaternion, &expected, &what);
        assert_close(
            &array(&volume["rotation"]),
            &numbers(&component["rotation"], &["pitch", "yaw", "roll"]),
            &what,
        );

        // A size a native constructor set is in code, not in any saved package. It must be
        // reported as such instead of compared.
        if volume["extent"]["source"] == "native_constructor" {
            sized_by_native_code.insert(what);
            continue;
        }
        let scaled = match shape["kind"].as_str().unwrap() {
            "box" => numbers(&shape["scaled"], &["x", "y", "z"]),
            "sphere" => numbers(shape, &["scaled_radius"]),
            _ => numbers(shape, &["scaled_radius", "scaled_half_height"]),
        };
        assert_close(&array(&volume["extent"]["scaled"]), &scaled, &what);
        let origin = numbers(&shape["bounds_origin"], &["x", "y", "z"]);
        let extent = numbers(&shape["bounds_extent"], &["x", "y", "z"]);
        let minimum: Vec<f64> = origin.iter().zip(&extent).map(|(o, e)| o - e).collect();
        let maximum: Vec<f64> = origin.iter().zip(&extent).map(|(o, e)| o + e).collect();
        assert_close(&array(&volume["bounds_min"]), &minimum, &what);
        assert_close(&array(&volume["bounds_max"]), &maximum, &what);
        assert_close(
            &[volume["bounds_sphere_radius"].as_f64().unwrap()],
            &numbers(shape, &["bounds_radius"]),
            &what,
        );
        checked += 1;
    }
    assert_eq!(checked, 14);
    assert_eq!(
        sized_by_native_code.into_iter().collect::<Vec<_>>(),
        [
            "ComposedAttached.CollisionComp",
            "ComposedTrigger.CollisionComp"
        ]
    );
}

#[test]
fn archetype_chains_match_the_editor() {
    let result = uasset(&["effective", "--fields", "RelativeLocation"]);
    let exports = result["exports"].as_array().unwrap();
    let mut followed_into_blueprints = 0;
    for component in evidence()["components"].as_array().unwrap() {
        let path = component["path"].as_str().unwrap().replace(':', ".");
        let export = exports
            .iter()
            .find(|export| export["object_path"] == path.as_str())
            .unwrap_or_else(|| panic!("{path} is missing"));
        // Only archetypes in saved packages are a chain; native class defaults end it.
        let expected: Vec<String> = component["archetypes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|archetype| archetype.as_str().unwrap().replace(':', "."))
            .take_while(|archetype| !archetype.starts_with("/Script/"))
            .collect();
        let chain: Vec<&str> = export["chain"]
            .as_array()
            .unwrap()
            .iter()
            .map(|link| link["object_path"].as_str().unwrap())
            .collect();
        assert_eq!(chain, expected, "{path}");
        followed_into_blueprints += usize::from(!expected.is_empty());
    }
    assert_eq!(followed_into_blueprints, 16);
}

#[test]
fn inherited_override_wins_over_the_parent_template_member_by_member() {
    let result = uasset(&[
        "effective",
        "--outer",
        "^ComposedDerived$",
        "--name",
        "^Composed(Box|Sphere)$",
        "--fields",
        "BoxExtent,RelativeRotation,SphereRadius,BodyInstance.CollisionProfileName",
    ]);
    let field = |component: &str, path: &str| {
        let export = result["exports"]
            .as_array()
            .unwrap()
            .iter()
            .find(|export| export["name"] == component)
            .unwrap();
        export["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["path"] == path)
            .unwrap()
            .clone()
    };
    // The child Blueprint's override saves the extent; the rotation and the collision profile
    // are still the parent Blueprint's.
    assert_eq!(field("ComposedBox", "BoxExtent")["value"], "10,20,30");
    assert_eq!(field("ComposedBox", "BoxExtent")["depth"], 1);
    assert_eq!(field("ComposedBox", "RelativeRotation")["depth"], 2);
    let profile = field("ComposedBox", "BodyInstance.CollisionProfileName");
    assert_eq!(profile["value"], "Trigger");
    assert_eq!(profile["depth"], 2);
    // Saved on the placed instance, and never saved anywhere.
    assert_eq!(field("ComposedSphere", "SphereRadius")["value"], "99");
    assert_eq!(field("ComposedSphere", "SphereRadius")["depth"], 0);
    assert_eq!(
        field("ComposedSphere", "BoxExtent")["source"],
        "class_default"
    );
}

/// A copy of the composed-state packages in a project that holds two descriptors, with the
/// child Blueprint marked as saved by UE4 file version 521, whose tagged properties the parser
/// does not read.
fn project_with_child_before_4_27(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("ue-shed-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let composed = root.join("Content/Fixture/Composed");
    std::fs::create_dir_all(&composed).unwrap();
    for descriptor in ["UEShedFixture.uproject", "UEShedFixtureTools.uproject"] {
        std::fs::copy(
            fixture_root().join("UEShedFixture.uproject"),
            root.join(descriptor),
        )
        .unwrap();
    }
    for file in [
        "BP_ComposedChild.uasset",
        "BP_ComposedParent.uasset",
        "L_ComposedState.umap",
    ] {
        let mut bytes =
            std::fs::read(fixture_root().join("Content/Fixture/Composed").join(file)).unwrap();
        if file == "BP_ComposedChild.uasset" {
            let legacy = i32::from_le_bytes(bytes[4..8].try_into().unwrap());
            let offset = if legacy == -4 { 8 } else { 12 };
            bytes[offset..offset + 4].copy_from_slice(&521_i32.to_le_bytes());
        }
        std::fs::write(composed.join(file), bytes).unwrap();
    }
    root
}

fn uasset_in(root: &std::path::Path, args: &[&str]) -> Value {
    let map = root.join("Content/Fixture/Composed/L_ComposedState.umap");
    let output = Command::new(env!("CARGO_BIN_EXE_uasset"))
        .arg(args[0])
        .arg(&map)
        .args(&args[1..])
        .arg("--project")
        .arg(root.join("UEShedFixture.uproject"))
        .args(["--format", "json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "uasset {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn an_archetype_saved_before_4_27_is_reported_not_defaulted() {
    let root = project_with_child_before_4_27("composed-before-4-27");
    let volumes = uasset_in(&root, &["volumes", "--quiet"]);
    let hit = &volumes["hits"][0];
    let placed = hit["volumes"].as_array().unwrap();
    let unresolved = hit["unresolved"].as_array().unwrap();
    // Every shape of the actor whose class is the unreadable child Blueprint is unresolved,
    // never a volume at a default place or size.
    assert!(
        placed
            .iter()
            .all(|volume| volume["actor"] != "ComposedDerived"),
        "{placed:#?}"
    );
    let derived: Vec<&Value> = unresolved
        .iter()
        .filter(|volume| volume["actor"] == "ComposedDerived")
        .collect();
    assert!(!derived.is_empty(), "{hit:#}");
    for volume in &derived {
        assert_eq!(volume["issue"], "unsupported_version", "{volume:#}");
        assert!(
            volume["detail"]
                .as_str()
                .unwrap()
                .contains("BP_ComposedChild"),
            "{volume:#}"
        );
    }
    // Actors of the readable parent Blueprint still compose.
    assert!(
        placed
            .iter()
            .any(|volume| volume["actor"] == "ComposedPlain")
    );
    assert_eq!(
        volumes["total_unresolved"].as_u64().unwrap(),
        unresolved.len() as u64
    );

    let effective = uasset_in(
        &root,
        &[
            "effective",
            "--outer",
            "^ComposedDerived$",
            "--name",
            "^ComposedBox$",
            "--fields",
            "BoxExtent,BodyInstance",
        ],
    );
    let fields = effective["exports"][0]["fields"].as_array().unwrap();
    // Only what the placed box saved itself is known; nothing is a default.
    for field in fields {
        match field["source"].as_str().unwrap() {
            "saved" => assert_eq!(field["depth"], 0, "{field:#}"),
            "unresolved" => {
                assert_eq!(field["reason"], "unsupported_version", "{field:#}");
                assert!(
                    field["unresolved_path"]
                        .as_str()
                        .unwrap()
                        .starts_with("/Game/Fixture/Composed/BP_ComposedChild"),
                    "{field:#}"
                );
            }
            other => panic!("{other} is a default the chain cannot reach: {field:#}"),
        }
    }
    for path in ["BoxExtent", "BodyInstance"] {
        assert!(
            fields
                .iter()
                .any(|field| field["path"] == path && field["source"] == "unresolved"),
            "{path}: {fields:#?}"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_whole_struct_field_keeps_every_member_through_the_decode_filter() {
    let result = uasset(&[
        "effective",
        "--outer",
        "^ComposedDerived$",
        "--name",
        "^ComposedBox$",
        "--fields",
        "BodyInstance",
    ]);
    let fields = result["exports"][0]["fields"].as_array().unwrap();
    let profile = fields
        .iter()
        .find(|field| field["path"] == "BodyInstance.CollisionProfileName")
        .unwrap_or_else(|| panic!("{fields:#?}"));
    assert_eq!(profile["value"], "Trigger");
    assert_eq!(profile["depth"], 2);
    assert!(fields.len() > 1, "{fields:#?}");
}
