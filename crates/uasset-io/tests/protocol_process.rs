#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test and benchmark helpers fail loudly on broken fixtures"
)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::Value;
use uasset_io::protocol::{Event, decode_event, validate_event_sequence};

#[test]
fn decode_error_context_requires_minor_14_and_preserves_strict_legacy_clients() {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LegacyError {
        object_path: String,
        class_path: Option<String>,
        kind: String,
        message: String,
    }
    let root = std::env::temp_dir().join(format!("ue-shed-decode-context-{}", std::process::id()));
    std::fs::create_dir_all(root.join("Content")).unwrap();
    let fixture =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    std::fs::copy(
        fixture.join("UEShedFixture.uproject"),
        root.join("UEShedFixture.uproject"),
    )
    .unwrap();
    let mut bytes =
        std::fs::read(fixture.join("Content/Fixture/Text/DA_TextOccurrences.uasset")).unwrap();
    let package = uasset_parser::Package::parse(&bytes).unwrap();
    let export = package
        .exports
        .iter()
        .find(|export| {
            export
                .object_path
                .to_string()
                .ends_with(".DA_TextOccurrences")
        })
        .unwrap();
    let offset = usize::try_from(export.serial_offset.get()).unwrap();
    bytes[offset..offset + 8].fill(0xff);
    let file = root.join("Content/Bad.uasset");
    std::fs::write(&file, bytes).unwrap();
    for minor in [0, 13, 14] {
        for operation in [
            serde_json::json!({ "kind": "inspect", "assetPath": file.to_string_lossy() }),
            serde_json::json!({
                "kind": "scan", "depth": "full", "projectRoot": root.to_string_lossy(),
                "paths": ["Content/Bad.uasset"]
            }),
        ] {
            let mut request = base_request(operation);
            request["contract"]["version"]["minor"] = minor.into();
            let (success, events, stderr) = run_request(request);
            assert!(success, "{stderr}");
            assert_valid_events(&events);
            let inspection = events
                .iter()
                .find_map(|event| {
                    let result = &event["result"];
                    match result["kind"].as_str() {
                        Some("inspect") => Some(&result["inspection"]),
                        Some("scan_asset") => Some(&result["entry"]["inspection"]),
                        _ => None,
                    }
                })
                .expect("inspection result");
            let errors = inspection["decode_errors"].as_array().unwrap();
            assert!(!errors.is_empty());
            for error in errors {
                let modern: uasset_io::protocol_result::SavedAssetDecodeError =
                    serde_json::from_value(error.clone()).unwrap();
                if minor < 14 {
                    let old: LegacyError = serde_json::from_value(error.clone()).unwrap();
                    assert!(!old.object_path.is_empty());
                    assert!(old.class_path.is_some());
                    assert!(!old.kind.is_empty() && !old.message.is_empty());
                    assert!(modern.field.is_none() && modern.offset.is_none());
                } else {
                    assert!(modern.field.is_some() && modern.offset.is_some());
                    assert!(serde_json::from_value::<LegacyError>(error.clone()).is_err());
                }
            }
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn header_gather_evidence_is_negotiated_and_legacy_output_stays_unchanged() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    for minor in [0, 8, 9] {
        let mut request = base_request(serde_json::json!({
            "kind": "scan", "depth": "header", "paths": ["Content/Fixture/Text/ST_Game.uasset"],
            "projectRoot": project_root.to_string_lossy()
        }));
        request["contract"]["version"]["minor"] = minor.into();
        let (success, events, stderr) = run_request(request);
        assert!(success, "header scan failed: {stderr}");
        assert_valid_events(&events);
        let header = &events
            .iter()
            .find(|event| event["result"]["kind"] == "scan_asset")
            .unwrap()["result"]["entry"]["header"];
        let data = header["package"].get("header_data");
        if minor < 9 {
            assert!(data.is_none());
        } else {
            let data = data.unwrap();
            assert!(data["gatherableTextDataCount"].as_u64().unwrap() > 0);
            assert!(data["gatherableTextDataOffset"].as_u64().unwrap() > 0);
            assert_eq!(data["hasTextProperty"], false);
        }
    }
}

#[test]
fn package_text_gather_coverage_is_negotiated() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    for minor in [8, 9, 10, 11] {
        let mut request = base_request(serde_json::json!({
            "kind": "extract_text_packages",
            "paths": ["Content/Fixture/Text/DA_TextOccurrences.uasset"],
            "projectRoot": project_root.to_string_lossy()
        }));
        request["contract"]["version"]["minor"] = minor.into();
        let (success, events, stderr) = run_request(request);
        assert!(success, "package text failed: {stderr}");
        assert_valid_events(&events);
        let record = &events
            .iter()
            .find(|event| event["result"]["event"]["event"] == "text_package_record")
            .unwrap()["result"]["event"];
        assert_eq!(record["status"], "complete");
        let gather = record.get("gatherCoverage");
        if minor < 10 {
            assert!(gather.is_none());
        } else {
            let gather = gather.unwrap();
            assert_eq!(gather["runtimeSites"], 4);
            assert_eq!(gather["missing"], 0);
            assert_eq!(gather["missingSamples"], serde_json::json!([]));
        }
        // v1.11: each gathered line carries the table's editor-only bit; all four are runtime.
        let bits: Vec<_> = record["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|occurrence| occurrence.get("gather_editor_only"))
            .collect();
        if minor < 11 {
            assert!(bits.is_empty(), "minor {minor}: {bits:?}");
        } else {
            assert_eq!(bits.len(), 4, "{record}");
            assert!(bits.iter().all(|bit| *bit == false));
        }
    }
}

#[test]
fn package_text_blueprint_classes_are_negotiated() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    for minor in [11, 12] {
        let mut request = base_request(serde_json::json!({
            "kind": "extract_text_packages",
            "paths": [
                "Content/Fixture/Blueprints/BP_ReviewFixture.uasset",
                "Content/Fixture/Text/DA_TextOccurrences.uasset"
            ],
            "projectRoot": project_root.to_string_lossy()
        }));
        request["contract"]["version"]["minor"] = minor.into();
        let (success, events, stderr) = run_request(request);
        assert!(success, "package text failed: {stderr}");
        assert_valid_events(&events);
        let records: Vec<_> = events
            .iter()
            .filter(|event| event["result"]["event"]["event"] == "text_package_record")
            .map(|event| &event["result"]["event"])
            .collect();
        assert_eq!(records.len(), 2);
        for record in records {
            let classes = record.get("blueprintClasses");
            let blueprint = record["path"]
                .as_str()
                .unwrap()
                .ends_with("BP_ReviewFixture.uasset");
            if minor < 12 || !blueprint {
                // Strict older clients never see the key; packages without a Blueprint omit it.
                assert!(classes.is_none(), "minor {minor}: {record}");
            } else {
                // The Blueprint's saved GeneratedClass and its RF_ClassDefaultObject export.
                assert_eq!(
                    classes.unwrap(),
                    &serde_json::json!([{
                        "blueprint": "/Game/Fixture/Blueprints/BP_ReviewFixture.BP_ReviewFixture",
                        "generatedClass": "/Game/Fixture/Blueprints/BP_ReviewFixture.BP_ReviewFixture_C",
                        "classDefault": "/Game/Fixture/Blueprints/BP_ReviewFixture.Default__BP_ReviewFixture_C"
                    }])
                );
            }
        }
    }
}

#[test]
fn package_text_package_name_and_asset_class_are_negotiated() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    for minor in [16, 17] {
        let mut request = base_request(serde_json::json!({
            "kind": "extract_text_packages",
            "paths": ["Content/Fixture/Text/DA_TextOccurrences.uasset"],
            "projectRoot": project_root.to_string_lossy()
        }));
        request["contract"]["version"]["minor"] = minor.into();
        let (success, events, stderr) = run_request(request);
        assert!(success, "package text failed: {stderr}");
        assert_valid_events(&events);
        let record = &events
            .iter()
            .find(|event| event["result"]["event"]["event"] == "text_package_record")
            .unwrap()["result"]["event"];
        let name = record.get("packageName");
        let class = record.get("assetClass");
        if minor < 17 {
            assert!(name.is_none() && class.is_none(), "minor {minor}: {record}");
        } else {
            // The summary's own name, which object paths are built from.
            assert_eq!(name.unwrap(), "/Game/Fixture/Text/DA_TextOccurrences");
            assert!(
                class
                    .unwrap()
                    .as_str()
                    .is_some_and(|class| !class.is_empty())
            );
        }
    }
}

#[test]
fn text_capable_gap_counts_and_samples_require_minor_18() {
    // The retained generic fixture intentionally includes a native struct map without
    // inner type information. It must stay unknown/text-capable on every engine.
    let fixture_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    for minor in [8, 17, 18] {
        for kind in ["extract_text_packages", "extract_text"] {
            let mut request = base_request(serde_json::json!({
                "kind": kind,
                "paths": ["Content/Fixture/ParserNative/DA_Native.uasset"],
                "projectRoot": fixture_root.to_string_lossy()
            }));
            request["contract"]["version"]["minor"] = minor.into();
            let (success, events, stderr) = run_request(request);
            assert!(success, "{stderr}");
            assert_valid_events(&events);
            let records: Vec<_> = events
                .iter()
                .filter(|event| event["result"]["event"]["event"] == "text_package_record")
                .collect();
            if kind == "extract_text_packages" {
                assert_eq!(records.len(), 1, "{events:?}");
                let record = &records[0]["result"]["event"];
                assert_eq!(record.get("textGapCounts").is_some(), minor >= 18);
                for gap in record["gapSamples"].as_array().unwrap() {
                    assert_eq!(gap.get("may_contain_text").is_some(), minor >= 18);
                }
            }
            for event in events
                .iter()
                .filter(|event| event["result"]["event"]["event"] == "text_coverage_gap")
            {
                assert_eq!(
                    event["result"]["event"]["coverage_gap"]
                        .get("may_contain_text")
                        .is_some(),
                    minor >= 18
                );
            }
        }
    }
}

fn run_request(request: Value) -> (bool, Vec<Value>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_uasset"))
        .arg("protocol")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("uasset protocol process starts");
    let input = serde_json::to_vec(&request).expect("request serializes");
    child
        .stdin
        .take()
        .expect("protocol stdin")
        .write_all(&input)
        .expect("request writes");
    let output = child.wait_with_output().expect("protocol process exits");
    let events = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("protocol line is JSON"))
        .collect();
    (
        output.status.success(),
        events,
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn base_request(operation: Value) -> Value {
    serde_json::json!({
        "contract": { "name": "uasset-io", "version": { "major": 1, "minor": 0 } },
        "limits": { "concurrency": 1 },
        "operation": operation,
        "requestId": "process-test"
    })
}

#[test]
fn graph_pin_reads_and_rejected_streams_have_truthful_package_coverage() {
    let fixtures =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/graph-pin-text");
    let root = std::env::temp_dir().join(format!("ue-shed-pin-text-{}", std::process::id()));
    std::fs::create_dir_all(root.join("Content")).unwrap();
    std::fs::write(root.join("Pins.uproject"), r#"{"FileVersion":3}"#).unwrap();
    for engine in ["4.27", "5.6", "5.7", "5.8"] {
        let original = std::fs::read(fixtures.join(engine).join("BP_Keys.uasset")).unwrap();
        for damaged in [false, true] {
            let mut bytes = original.clone();
            if damaged {
                let package = uasset_parser::Package::parse(&bytes).unwrap();
                let node = package
                    .exports
                    .iter()
                    .find(|export| export.object_path.as_str().ends_with("EventGraph.split"))
                    .unwrap();
                let start = node.serial_offset.get() as usize;
                bytes[start..start + node.serial_size as usize].fill(0xff);
            }
            std::fs::write(root.join("Content/BP_Keys.uasset"), bytes).unwrap();
            let mut request = base_request(serde_json::json!({
                "kind": "extract_text_packages", "projectRoot": root,
                "paths": ["Content/BP_Keys.uasset"]
            }));
            request["contract"]["version"]["minor"] = serde_json::json!(14);
            let (success, events, stderr) = run_request(request);
            assert!(success, "UE {engine}: {stderr}");
            let record = events
                .iter()
                .map(|event| &event["result"]["event"])
                .find(|record| record["event"] == "text_package_record")
                .expect("package record");
            let pins: Vec<_> = record["occurrences"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|text| {
                    text["location"]["property_path"] == "Pins[4].DefaultTextValue"
                        && [
                            "Reviewed split source",
                            "Reviewed regenerate source",
                            "Reviewed adopt source",
                        ]
                        .contains(&text["source"].as_str().unwrap())
                })
                .collect();
            assert_eq!(
                pins.len(),
                if damaged { 2 } else { 3 },
                "UE {engine}: {record}"
            );
            if damaged {
                assert_eq!(record["status"], "partial", "UE {engine}: {record}");
                assert!(
                    record["gapSamples"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|gap| gap["property_path"] == "Pins"
                            && gap["object_path"]
                                .as_str()
                                .unwrap()
                                .ends_with("EventGraph.split")
                            && gap["reason"] == "property_decoder_rejected"),
                    "UE {engine}: {record}"
                );
            } else if engine != "4.27" {
                assert_eq!(record["status"], "complete", "UE {engine}: {record}");
            }
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn compiled_pin_identity_requires_a_readable_matching_pin() {
    let fixtures =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let root = std::env::temp_dir().join(format!("ue-shed-compiled-pin-{}", std::process::id()));
    std::fs::create_dir_all(root.join("Content")).unwrap();
    std::fs::write(root.join("Pins.uproject"), r#"{"FileVersion":3}"#).unwrap();
    for relative in [
        "Content/Fixture/GameTextActions/Slice2/BP_IdentityLiterals.uasset",
        "FixtureExpected/game-text-actions/ue5.8-saved/BP_IdentityLiterals.uasset",
    ] {
        let original = std::fs::read(fixtures.join(relative)).unwrap();
        let package = uasset_parser::Package::parse(&original).unwrap();
        let context = uasset_parser::asset::AssetDecodeContext {
            property_filter: None,
            source: &original,
            package: &package,
            schemas: uasset_parser::schema::embedded_source_model(),
        };
        let (export, identity) = package
            .exports
            .iter()
            .find_map(|export| {
                let uasset_parser::asset::DecodedAsset::BlueprintGraphNode(node) =
                    uasset_parser::asset::decode_export(export, &context).ok()??
                else {
                    return None;
                };
                let pin = node
                    .pins
                    .iter()
                    .flatten()
                    .find(|pin| pin.default_text_value.source == "Lamp lit")?;
                Some((export, pin.default_text_value.history.clone()))
            })
            .expect("saved typed pin");
        let uasset_parser::property::TextHistory::Base { namespace, key, .. } = identity else {
            panic!("localized pin");
        };
        for state in ["matching", "different_source", "unread_pin"] {
            let mut bytes = original.clone();
            if state == "unread_pin" {
                let start = export.serial_offset.get() as usize;
                bytes[start..start + export.serial_size as usize].fill(0xff);
            } else if state == "different_source" {
                let mut replaced = 0;
                for export in &package.exports {
                    if export
                        .class_path
                        .as_ref()
                        .is_none_or(|class| class.as_str() != "/Script/CoreUObject.Function")
                    {
                        continue;
                    }
                    let start = export.serial_offset.get() as usize;
                    let end = start + export.serial_size as usize;
                    while let Some(offset) = bytes[start..end]
                        .windows(8)
                        .position(|value| value == b"Lamp lit")
                    {
                        bytes[start + offset..start + offset + 8].copy_from_slice(b"Lamp dim");
                        replaced += 1;
                    }
                }
                assert!(
                    replaced > 0,
                    "compiled source was changed without changing the pin"
                );
            }
            std::fs::write(root.join("Content/BP_IdentityLiterals.uasset"), bytes).unwrap();
            for kind in ["extract_text_packages", "extract_text"] {
                let mut request = base_request(serde_json::json!({
                    "kind": kind, "projectRoot": root, "paths": ["Content/BP_IdentityLiterals.uasset"]
                }));
                request["contract"]["version"]["minor"] = serde_json::json!(14);
                let (success, events, stderr) = run_request(request);
                assert!(success, "{relative}: {stderr}");
                let records: Vec<_> = events
                    .iter()
                    .map(|event| &event["result"]["event"])
                    .collect();
                let texts: Vec<_> = records
                    .iter()
                    .flat_map(|record| {
                        if kind == "extract_text_packages" {
                            record["occurrences"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .collect::<Vec<_>>()
                        } else {
                            record.get("occurrence").into_iter().collect()
                        }
                    })
                    .collect();
                let compiled = texts
                    .iter()
                    .find(|text| {
                        text["source"]
                            == if state == "different_source" {
                                "Lamp dim"
                            } else {
                                "Lamp lit"
                            }
                            && text["location"]["property_path"]
                                .as_str()
                                .is_some_and(|path| path.starts_with("ScriptBytecode["))
                    })
                    .expect("compiled literal remains readable");
                assert_eq!(compiled["identity"]["key"], key);
                assert_eq!(
                    compiled["identity"]["namespace"],
                    if state == "unread_pin" {
                        uasset_parser::gatherable_text::strip_package_namespace(&namespace)
                    } else {
                        &namespace
                    }
                );
                if state == "different_source" {
                    let pin = texts
                        .iter()
                        .find(|text| {
                            text["source"] == "Lamp lit"
                                && text["location"]["property_path"] == "Pins[4].DefaultTextValue"
                        })
                        .unwrap();
                    assert_eq!(pin["identity"]["key"], compiled["identity"]["key"]);
                    assert_eq!(pin["identity"], compiled["identity"]);
                }
                if state == "unread_pin" {
                    assert!(records.iter().any(|record| record["status"] == "partial"));
                    assert!(records.iter().any(|record| {
                        record["gapSamples"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|gap| gap["property_path"] == "Pins")
                            || record["coverage_gap"]["property_path"] == "Pins"
                    }));
                }
            }
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn package_text_requires_minor_eight_and_preserves_empty_selection() {
    let root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let operation =
        serde_json::json!({ "kind": "extract_text_packages", "paths": [], "projectRoot": root });
    let request = base_request(operation);
    let (success, events, stderr) = run_request(request.clone());
    assert!(!success);
    assert!(events.is_empty());
    assert!(stderr.contains("v1.8"));
    let mut request = request;
    request["contract"]["version"]["minor"] = serde_json::json!(8);
    let (success, events, stderr) = run_request(request);
    assert!(success, "{stderr}");
    assert_valid_events(&events);
    assert_eq!(events[1]["result"]["kind"], "extract_text_packages");
    assert_eq!(events[1]["result"]["event"]["scannedAssets"], 0);
    assert_eq!(events.last().unwrap()["kind"], "completed");
}

fn write_session_request(writer: &mut impl Write, request: &Value) {
    serde_json::to_writer(&mut *writer, request).expect("session request serializes");
    writer.write_all(b"\n").expect("session request writes");
    writer.flush().expect("session request flushes");
}

fn read_session_events(reader: &mut impl BufRead) -> Vec<Value> {
    let mut events = Vec::new();
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).expect("session output reads") > 0);
        let event: Value = serde_json::from_str(&line).expect("session line is JSON");
        let terminal = matches!(
            event["kind"].as_str(),
            Some("completed" | "failed" | "rejected")
        );
        events.push(event);
        if terminal {
            return events;
        }
    }
}

#[test]
fn protocol_process_emits_a_typed_inspection_stream() {
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/unreal-project/Content/Fixture/Text/ST_Game.uasset");
    let request = base_request(serde_json::json!({
        "kind": "inspect",
        "assetPath": fixture.to_string_lossy()
    }));
    let (success, events, stderr) = run_request(request);
    assert!(success, "protocol failed: {stderr}");
    assert_eq!(events.len(), 3);
    for event in &events {
        let decoded = decode_event(serde_json::to_string(event).unwrap().as_bytes())
            .expect("Rust validates every emitted event");
        assert_eq!(event["requestId"], "process-test");
        assert_eq!(event["sequence"], decoded_sequence(&decoded));
    }
    assert_valid_events(&events);
    assert_eq!(events[0]["kind"], "accepted");
    assert_eq!(events[1]["kind"], "result");
    assert_eq!(events[1]["result"]["kind"], "inspect");
    assert_eq!(events[2]["kind"], "completed");
}

#[test]
fn protocol_session_reuses_one_process_for_inspection_requests() {
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/unreal-project/Content/Fixture/Text/ST_Game.uasset");
    let mut child = Command::new(env!("CARGO_BIN_EXE_uasset"))
        .arg("protocol-session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("uasset protocol session starts");
    let mut stdin = child.stdin.take().expect("session stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("session stdout"));

    for request_id in ["session-inspect-one", "session-inspect-two"] {
        let mut request = base_request(serde_json::json!({
            "kind": "inspect",
            "assetPath": fixture.to_string_lossy()
        }));
        request["requestId"] = Value::String(request_id.to_owned());
        write_session_request(&mut stdin, &request);
        let events = read_session_events(&mut stdout);

        assert_valid_events(&events);
        assert!(events.iter().all(|event| event["requestId"] == request_id));
        assert_eq!(events[1]["result"]["kind"], "inspect");
        assert_eq!(events.last().unwrap()["kind"], "completed");
    }

    drop(stdin);
    let output = child.wait_with_output().expect("protocol session exits");
    assert!(
        output.status.success(),
        "protocol session failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn protocol_session_answers_project_index_status_without_a_new_process() {
    let cache = std::env::temp_dir().join(format!("ue-shed-session-status-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let mut child = Command::new(env!("CARGO_BIN_EXE_uasset"))
        .arg("protocol-session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("uasset protocol session starts");
    let mut stdin = child.stdin.take().expect("session stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("session stdout"));
    let mut request = base_request(serde_json::json!({
        "kind": "project_index_status",
        "cacheRoot": cache.to_string_lossy(),
        "projectRoot": project_root.to_string_lossy()
    }));
    request["requestId"] = Value::String("session-status".to_owned());
    write_session_request(&mut stdin, &request);
    let events = read_session_events(&mut stdout);
    assert_valid_events(&events);
    assert_eq!(events[1]["result"]["kind"], "project_index_status");
    assert_eq!(events[1]["result"]["status"]["status"], "absent");
    assert_eq!(events.last().unwrap()["kind"], "completed");
    drop(stdin);
    let output = child.wait_with_output().expect("protocol session exits");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn explicit_empty_paths_do_not_scan_content() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let request = base_request(serde_json::json!({
        "kind": "scan",
        "depth": "full",
        "paths": [],
        "projectRoot": project_root.to_string_lossy()
    }));
    let (success, events, stderr) = run_request(request);
    assert!(success, "protocol failed: {stderr}");
    assert_eq!(events[0]["kind"], "accepted");
    assert_eq!(events[1]["result"]["kind"], "scan_summary");
    assert_eq!(events[1]["result"]["summary"]["scannedAssets"], 0);
    assert_eq!(events.last().unwrap()["kind"], "completed");
}

#[test]
fn protocol_process_emits_typed_results_for_authoring_and_projections() {
    let fixture_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let authoring = fixture_root.join("Content/Fixture/Authoring/DT_Scalars.uasset");
    let texture =
        fixture_root.join("Content/Fixture/Audits/Textures/T_Audit_NonPowerOfTwo_300x180.uasset");
    for (operation, expected_result) in [
        (
            serde_json::json!({
                "kind": "authoring",
                "assetPath": authoring.to_string_lossy()
            }),
            "authoring",
        ),
        (
            serde_json::json!({
                "kind": "extract_text",
                "projectRoot": fixture_root.to_string_lossy()
            }),
            "extract_text",
        ),
        (
            serde_json::json!({
                "kind": "extract_texture",
                "paths": [texture.to_string_lossy()],
                "projectRoot": fixture_root.to_string_lossy()
            }),
            "extract_texture",
        ),
    ] {
        let (success, events, stderr) = run_request(base_request(operation));
        assert!(success, "protocol failed: {stderr}");
        assert_eq!(
            events.first().and_then(|event| event.get("kind")),
            Some(&serde_json::json!("accepted"))
        );
        assert!(events.iter().any(|event| {
            event.get("kind") == Some(&serde_json::json!("result"))
                && event.get("result").and_then(|result| result.get("kind"))
                    == Some(&serde_json::json!(expected_result))
        }));
        assert_eq!(
            events.last().and_then(|event| event.get("kind")),
            Some(&serde_json::json!("completed"))
        );
        assert_valid_events(&events);
        for event in &events {
            decode_event(serde_json::to_string(&event).unwrap().as_bytes())
                .expect("Rust validates every emitted event");
        }
    }
}

#[test]
fn protocol_process_migrates_header_filters_cache_inventory_and_ordering() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let cache_path = std::env::temp_dir().join(format!(
        "ue-shed-uasset-direct-header-cache-{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&cache_path);
    let operation = serde_json::json!({
        "kind": "scan",
        "depth": "header",
        "projectRoot": project_root.to_string_lossy(),
        "classes": ["DataTable"],
        "inventory": true,
        "cachePath": cache_path.to_string_lossy()
    });
    let cold_request = base_request(operation.clone());
    let (success, cold_events, stderr) = run_request(cold_request);
    assert!(success, "cold header scan failed: {stderr}");
    assert_valid_events(&cold_events);
    assert!(
        cold_events
            .iter()
            .any(|event| { event["kind"] == "progress" && event["phase"] == "discovering" })
    );
    assert!(
        cold_events.iter().any(|event| {
            event["kind"] == "result" && event["result"]["kind"] == "scan_inventory"
        })
    );
    assert!(
        cold_events
            .iter()
            .any(|event| { event["kind"] == "result" && event["result"]["kind"] == "scan_asset" })
    );
    assert!(
        cold_events
            .iter()
            .filter(|event| event["kind"] == "result" && event["result"]["kind"] == "scan_asset")
            .all(|event| {
                event["result"]["entry"]["header"]["exports"]
                    .as_array()
                    .is_some_and(|exports| {
                        exports.iter().all(|export| {
                            export["class_path"]
                                .as_str()
                                .is_some_and(|class_path| class_path.ends_with(".DataTable"))
                        })
                    })
            })
    );
    let cold_summary = cold_events
        .iter()
        .find(|event| event["result"]["kind"] == "scan_summary")
        .expect("cold scan summary");
    assert_eq!(cold_summary["result"]["summary"]["cacheHits"], 0);
    assert_eq!(cold_summary["result"]["summary"]["depth"], "header");
    assert_eq!(cold_events.last().unwrap()["kind"], "completed");

    let mut warm_request = base_request(operation);
    warm_request["requestId"] = serde_json::json!("warm-cache");
    let (success, warm_events, stderr) = run_request(warm_request);
    assert!(success, "warm header scan failed: {stderr}");
    assert_valid_events(&warm_events);
    let warm_summary = warm_events
        .iter()
        .find(|event| event["result"]["kind"] == "scan_summary")
        .expect("warm scan summary");
    assert!(
        warm_summary["result"]["summary"]["cacheHits"]
            .as_u64()
            .is_some_and(|hits| hits > 0)
    );

    let filter_miss_request = base_request(serde_json::json!({
        "kind": "scan",
        "depth": "header",
        "projectRoot": project_root.to_string_lossy(),
        "classes": ["StringTable"],
        "cachePath": cache_path.to_string_lossy()
    }));
    let (success, filter_miss_events, stderr) = run_request(filter_miss_request);
    assert!(success, "filter-fingerprint scan failed: {stderr}");
    let filter_miss_summary = filter_miss_events
        .iter()
        .find(|event| event["result"]["kind"] == "scan_summary")
        .expect("filter-miss scan summary");
    assert_eq!(filter_miss_summary["result"]["summary"]["cacheHits"], 0);

    let mut one_request = base_request(serde_json::json!({
        "kind": "scan",
        "depth": "header",
        "projectRoot": project_root.to_string_lossy()
    }));
    one_request["limits"]["concurrency"] = serde_json::json!(1);
    let (_, one_events, stderr) = run_request(one_request);
    assert!(
        stderr.is_empty(),
        "single-worker header scan wrote stderr: {stderr}"
    );
    let mut many_request = base_request(serde_json::json!({
        "kind": "scan",
        "depth": "header",
        "projectRoot": project_root.to_string_lossy()
    }));
    many_request["limits"]["concurrency"] = serde_json::json!(4);
    let (_, many_events, stderr) = run_request(many_request);
    assert!(
        stderr.is_empty(),
        "multi-worker header scan wrote stderr: {stderr}"
    );
    assert_eq!(header_paths(&one_events), header_paths(&many_events));

    let _ = std::fs::remove_file(cache_path);
}

#[test]
fn protocol_process_enforces_path_and_asset_resource_limits() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let outside = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let request = base_request(serde_json::json!({
        "kind": "scan",
        "depth": "header",
        "paths": [outside.to_string_lossy()],
        "projectRoot": project_root.to_string_lossy()
    }));
    let (success, events, stderr) = run_request(request);
    assert!(
        success,
        "path validation should be a typed failure: {stderr}"
    );
    assert_eq!(events.last().unwrap()["kind"], "failed");
    assert_eq!(events.last().unwrap()["code"], "invalid_request");

    let mut request = base_request(serde_json::json!({
        "kind": "scan",
        "depth": "full",
        "projectRoot": project_root.to_string_lossy()
    }));
    request["limits"]["maximumAssets"] = serde_json::json!(1);
    let (success, events, stderr) = run_request(request);
    assert!(success, "asset limit should be a typed failure: {stderr}");
    assert_eq!(events.last().unwrap()["kind"], "failed");
    assert_eq!(events.last().unwrap()["code"], "resource_limit");
}

#[test]
fn protocol_process_emits_typed_empty_projection_summaries() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    for (kind, summary_event) in [
        ("extract_text", "text_summary"),
        ("extract_texture", "texture_summary"),
    ] {
        let request = base_request(serde_json::json!({
            "kind": kind,
            "paths": [],
            "projectRoot": project_root.to_string_lossy()
        }));
        let (success, events, stderr) = run_request(request);
        assert!(success, "empty projection failed: {stderr}");
        assert_valid_events(&events);
        assert_eq!(events.len(), 3);
        assert_eq!(events[1]["result"]["kind"], kind);
        assert_eq!(events[1]["result"]["event"]["event"], summary_event);
        assert_eq!(events[2]["kind"], "completed");
    }
}

#[test]
fn protocol_process_extracts_only_exports_of_requested_classes() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let extract = |classes: Value| {
        let mut request = base_request(serde_json::json!({
            "kind": "extract_assets",
            "projectRoot": project_root.to_string_lossy(),
            "classes": classes
        }));
        request["contract"]["version"]["minor"] = serde_json::json!(28);
        let (success, events, stderr) = run_request(request);
        assert!(success, "asset extraction failed: {stderr}");
        assert_valid_events(&events);
        events
            .into_iter()
            .filter(|event| event["kind"] == "result")
            .map(|event| event["result"]["event"].clone())
            .collect::<Vec<_>>()
    };

    let textures = extract(serde_json::json!(["/Script/Engine.Texture2D"]));
    let packages = textures
        .iter()
        .filter(|event| event["event"] == "asset_package")
        .collect::<Vec<_>>();
    assert!(!packages.is_empty(), "the fixture project has textures");
    for package in &packages {
        let assets = package["inspection"]["assets"].as_array().unwrap();
        assert!(!assets.is_empty());
        assert!(
            assets
                .iter()
                .all(|asset| asset["class_path"] == "/Script/Engine.Texture2D")
        );
        assert!(package["fileBytes"].as_u64().unwrap() > 0);
    }
    let summary = textures.last().unwrap();
    assert_eq!(summary["event"], "asset_summary");
    assert_eq!(summary["depth"], "assets");

    let none = extract(serde_json::json!(["/Script/Nowhere.NoSuchClass"]));
    assert_eq!(none.len(), 1, "only the summary: {none:?}");
    assert_eq!(none[0]["event"], "asset_summary");
}

#[test]
fn protocol_process_emits_saved_world_with_deterministic_actor_order() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let map_path = project_root.join("Content/Fixture/Cameras/L_CameraLoad.umap");
    let operation = serde_json::json!({
        "kind": "saved_world",
        "projectRoot": project_root.to_string_lossy(),
        "mapPath": map_path.to_string_lossy()
    });
    let mut one_request = base_request(operation.clone());
    one_request["limits"]["concurrency"] = serde_json::json!(1);
    let (success, one_events, stderr) = run_request(one_request);
    assert!(success, "single-worker saved world failed: {stderr}");
    assert_valid_events(&one_events);
    let one_world = one_events
        .iter()
        .find(|event| event["result"]["kind"] == "saved_world")
        .expect("single-worker saved-world result");
    assert!(
        one_world["result"]["world"]
            .get("externalActorRoot")
            .is_none(),
        "conventional saved worlds omit the absent external-actor root"
    );
    assert_eq!(
        one_world["result"]["world"]["summary"]["scannedPackages"],
        1
    );
    assert_eq!(
        one_world["result"]["world"]["contract"]["version"],
        serde_json::json!({ "major": 2, "minor": 1 })
    );
    // SoftClassPath in the world settings now uses the shared soft-path decoder.
    assert!(
        one_world["result"]["world"]["packageErrors"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(one_world["result"]["world"]["completeness"], "complete");
    let conventional_actors = one_world["result"]["world"]["actors"]
        .as_array()
        .expect("conventional actors");
    // World settings has no root component, so it is not a saved-world actor and no listed
    // actor turns partial.
    assert!(
        conventional_actors
            .iter()
            .all(|actor| actor["decode"] == "complete")
    );
    let conventional_camera = conventional_actors
        .iter()
        .find(|actor| actor["label"] == "Camera 01")
        .expect("conventional fixture has an attached camera actor");
    assert!(
        conventional_camera["attachment"]["parentComponentPath"]
            .as_str()
            .is_some_and(|path| path.ends_with("UEShedFixtureStationary_0.Mesh"))
    );
    let conventional_parent = conventional_actors
        .iter()
        .find(|actor| actor["label"] == "Stationary 0001")
        .expect("conventional fixture has the camera's parent actor");
    assert!(
        conventional_parent["attachment"]["parentComponentPath"]
            .as_str()
            .is_some_and(|path| path.ends_with("UEShedFixtureStationary_1.Mesh")),
        "the conventional fixture preserves a nested actor attachment chain"
    );
    assert_eq!(conventional_camera["transform"]["status"], "resolved");
    for field in ["location", "rotation", "scale"] {
        assert!(
            conventional_camera["transform"][field].is_object(),
            "resolved conventional transform has {field}"
        );
    }
    assert!(
        one_world["result"]["world"]["summary"]["resolvedActors"]
            .as_u64()
            .is_some_and(|actors| actors > 0)
    );
    assert!(one_events.iter().any(|event| event["kind"] == "progress"));
    assert!(one_events.iter().any(|event| {
        event["kind"] == "progress"
            && event["phase"] == "reading"
            && event["completedItems"] == 0
            && event["totalItems"] == 1
    }));
    assert!(one_events.iter().any(|event| {
        event["kind"] == "progress"
            && event["phase"] == "reading"
            && event["completedItems"] == 1
            && event["totalItems"] == 1
    }));
    assert_eq!(one_events.last().unwrap()["kind"], "completed");

    let mut many_request = base_request(operation);
    many_request["limits"]["concurrency"] = serde_json::json!(4);
    let (success, many_events, stderr) = run_request(many_request);
    assert!(success, "multi-worker saved world failed: {stderr}");
    assert_valid_events(&many_events);
    let many_world = many_events
        .iter()
        .find(|event| event["result"]["kind"] == "saved_world")
        .expect("multi-worker saved-world result");
    assert_eq!(
        one_world["result"]["world"]["actors"],
        many_world["result"]["world"]["actors"]
    );
}

#[test]
fn protocol_process_exposes_world_partition_transform_and_attachment_evidence() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let request = base_request(serde_json::json!({
        "kind": "saved_world",
        "projectRoot": project_root.to_string_lossy(),
        "mapPath": project_root.join("Content/Fixture/Offline/L_OfflineWorld.umap").to_string_lossy()
    }));
    let (success, events, stderr) = run_request(request);
    assert!(success, "World Partition saved world failed: {stderr}");
    assert_valid_events(&events);
    let world = events
        .iter()
        .find(|event| event["result"]["kind"] == "saved_world")
        .expect("World Partition saved-world result");
    let attachment = world["result"]["world"]["actors"]
        .as_array()
        .expect("World Partition actors")
        .iter()
        .find(|actor| actor["label"] == "Hub Attachment")
        .expect("attached World Partition actor");
    assert!(
        attachment["attachment"]["componentPath"]
            .as_str()
            .is_some_and(|path| path.ends_with(".StaticMeshComponent0"))
    );
    assert!(
        attachment["attachment"]["parentComponentPath"]
            .as_str()
            .is_some_and(|path| path.ends_with(".StaticMeshComponent0"))
    );
    assert_eq!(
        attachment["transform"]["location"],
        serde_json::json!({ "x": 1840.0, "y": 590.0, "z": 1080.0 })
    );
    assert_eq!(
        attachment["transform"]["scale"],
        serde_json::json!({ "x": 2.4, "y": 2.4, "z": 6.0 })
    );
    assert_eq!(
        attachment["transform"]["rotation"],
        serde_json::json!({ "w": 1.0, "x": 0.0, "y": 0.0, "z": 0.0 })
    );
    assert_eq!(attachment["decode"], "complete");
    assert!(
        attachment.get("heldBy").is_none(),
        "a plain attachment is not a child-actor hold"
    );
    assert_eq!(
        world["result"]["world"]["packageErrors"],
        serde_json::json!([])
    );
}

#[test]
fn protocol_process_rejects_saved_world_outside_content() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let outside = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let request = base_request(serde_json::json!({
        "kind": "saved_world",
        "projectRoot": project_root.to_string_lossy(),
        "mapPath": outside.to_string_lossy()
    }));
    let (success, events, stderr) = run_request(request);
    assert!(
        success,
        "saved-world path failure should be typed: {stderr}"
    );
    assert_eq!(events.last().unwrap()["kind"], "failed");
    assert_eq!(events.last().unwrap()["code"], "invalid_request");
}

#[test]
fn protocol_process_can_be_interrupted_during_scan() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let mut child = Command::new(env!("CARGO_BIN_EXE_uasset"))
        .arg("protocol")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("uasset protocol process starts");
    let request = base_request(serde_json::json!({
        "kind": "scan",
        "depth": "full",
        "projectRoot": project_root.to_string_lossy()
    }));
    child
        .stdin
        .take()
        .expect("protocol stdin")
        .write_all(&serde_json::to_vec(&request).unwrap())
        .expect("request writes");
    let mut first_line = String::new();
    BufReader::new(child.stdout.take().expect("protocol stdout"))
        .read_line(&mut first_line)
        .expect("accepted event is readable");
    assert!(first_line.contains("\"kind\":\"accepted\""));
    child.kill().expect("protocol process can be interrupted");
    let status = child.wait().expect("interrupted protocol process exits");
    assert!(!status.success());
}

#[test]
fn protocol_process_enforces_the_cumulative_output_limit() {
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/unreal-project/Content/Fixture/Text/ST_Game.uasset");
    let mut request = base_request(serde_json::json!({
        "kind": "inspect",
        "assetPath": fixture.to_string_lossy()
    }));
    request["limits"]["maximumOutputBytes"] = serde_json::json!(512);
    let (success, events, stderr) = run_request(request);
    assert!(
        success,
        "protocol framing failure should be typed: {stderr}"
    );
    assert_valid_events(&events);
    assert_eq!(events[0]["kind"], "accepted");
    assert_eq!(events.last().unwrap()["kind"], "failed");
    assert_eq!(events.last().unwrap()["code"], "output_limit");
}

#[test]
fn protocol_process_reports_partial_package_failures_as_typed_events() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let path = project_root.join(format!(
        ".ue-shed-uasset-protocol-invalid-{}.uasset",
        std::process::id()
    ));
    std::fs::write(&path, [0_u8, 1, 2]).expect("temporary invalid package writes");
    let request = base_request(serde_json::json!({
        "kind": "scan",
        "depth": "full",
        "paths": [path.to_string_lossy()],
        "projectRoot": project_root.to_string_lossy()
    }));
    let (success, events, stderr) = run_request(request);
    let _ = std::fs::remove_file(path);
    assert!(
        success,
        "partial scan should complete through the protocol: {stderr}"
    );
    assert!(events.iter().any(|event| event["kind"] == "diagnostic"));
    assert_eq!(events.last().unwrap()["kind"], "completed");
    assert_eq!(events.last().unwrap()["outcome"], "partial");
}

#[test]
fn invalid_request_fails_before_starting_work() {
    let request = serde_json::json!({
        "contract": { "name": "uasset-io", "version": { "major": 2, "minor": 0 } },
        "limits": {},
        "operation": { "kind": "inspect", "assetPath": "missing.uasset" },
        "requestId": "invalid-test"
    });
    let (success, events, stderr) = run_request(request);
    assert!(!success);
    assert!(events.is_empty());
    assert!(stderr.contains("unsupported contract major"));
}

fn project_index_request(operation: Value) -> Value {
    serde_json::json!({
        "contract": { "name": "uasset-io", "version": { "major": 1, "minor": 1 } },
        "limits": { "concurrency": 1, "maximumOutputBytes": 1_048_576, "timeoutMs": 120_000 },
        "operation": operation,
        "requestId": "project-index-process-test"
    })
}

#[test]
fn project_index_refresh_emits_bounded_summary_without_inventory() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let cache_root = std::env::temp_dir().join(format!(
        "ue-shed-project-index-protocol-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&cache_root);
    std::fs::create_dir_all(&cache_root).expect("cache root creates");

    let status_request = project_index_request(serde_json::json!({
        "kind": "project_index_status",
        "cacheRoot": cache_root.to_string_lossy(),
        "projectRoot": project_root.to_string_lossy()
    }));
    let (success, events, stderr) = run_request(status_request);
    assert!(success, "status failed: {stderr}");
    assert_valid_events(&events);
    assert_eq!(events[0]["kind"], "accepted");
    assert_eq!(events[1]["result"]["kind"], "project_index_status");
    assert_eq!(events[1]["result"]["status"]["status"], "absent");
    assert_eq!(events.last().unwrap()["kind"], "completed");

    let refresh_request = project_index_request(serde_json::json!({
        "kind": "project_index_refresh",
        "cacheRoot": cache_root.to_string_lossy(),
        "projectRoot": project_root.to_string_lossy()
    }));
    let (success, events, stderr) = run_request(refresh_request);
    assert!(success, "refresh failed: {stderr}");
    assert_valid_events(&events);
    assert!(
        events.iter().all(|event| {
            event.get("result").and_then(|result| result.get("kind"))
                != Some(&serde_json::json!("scan_inventory"))
        }),
        "Project Index refresh must not emit scan_inventory frames"
    );
    let summary = events
        .iter()
        .find(|event| {
            event.get("result").and_then(|result| result.get("kind"))
                == Some(&serde_json::json!("project_index_summary"))
        })
        .expect("refresh emits a summary");
    let generation = summary["result"]["summary"]["generation"]
        .as_u64()
        .expect("generation");
    let project_id = summary["result"]["summary"]["projectId"]
        .as_str()
        .expect("projectId")
        .to_owned();
    let package_count = summary["result"]["summary"]["packageCount"]
        .as_u64()
        .expect("packageCount");
    assert!(generation >= 1);
    assert!(package_count > 0);
    assert!(events.iter().any(|event| {
        event.get("kind") == Some(&serde_json::json!("diagnostic"))
            && event.get("code") == Some(&serde_json::json!("project_index_metrics"))
            && event["message"].as_str().is_some_and(|message| {
                message.split_whitespace().any(|field| {
                    field
                        .strip_prefix("staging_ms=")
                        .is_some_and(|ms| ms.parse::<u64>().is_ok())
                })
            })
    }));
    assert_eq!(events.last().unwrap()["kind"], "completed");

    let warm_request = project_index_request(serde_json::json!({
        "kind": "project_index_refresh",
        "cacheRoot": cache_root.to_string_lossy(),
        "projectRoot": project_root.to_string_lossy()
    }));
    let (success, warm_events, stderr) = run_request(warm_request);
    assert!(success, "warm refresh failed: {stderr}");
    assert_valid_events(&warm_events);
    let warm_summary = warm_events
        .iter()
        .find(|event| {
            event.get("result").and_then(|result| result.get("kind"))
                == Some(&serde_json::json!("project_index_summary"))
        })
        .expect("warm refresh emits a summary");
    assert_eq!(warm_summary["result"]["summary"]["changedPackages"], 0);
    assert_eq!(
        warm_summary["result"]["summary"]["packageCount"],
        package_count
    );

    let query_request = project_index_request(serde_json::json!({
        "kind": "project_index_query",
        "cacheRoot": cache_root.to_string_lossy(),
        "query": {
            "kind": "maps",
            "expectedGeneration": warm_summary["result"]["summary"]["generation"],
            "limit": 16,
            "projectId": project_id
        }
    }));
    let (success, query_events, stderr) = run_request(query_request.clone());
    assert!(success, "query failed: {stderr}");
    assert_valid_events(&query_events);
    assert_eq!(query_events[1]["result"]["kind"], "project_index_page");
    let count_request = project_index_request(serde_json::json!({
        "kind": "project_index_count", "cacheRoot": cache_root.to_string_lossy(),
        "request": { "projectId": project_id, "expectedGeneration": warm_summary["result"]["summary"]["generation"], "filters": [{"kind": "maps"}, {"kind": "maps"}] }
    }));
    let (success, count_events, stderr) = run_request(count_request.clone());
    assert!(success, "{stderr}");
    assert_eq!(
        count_events[1]["result"]["result"]["count"],
        warm_summary["result"]["summary"]["mapCount"]
    );
    let mut stale_count = count_request;
    stale_count["operation"]["request"]["expectedGeneration"] = serde_json::json!(99999);
    let (success, stale_events, _) = run_request(stale_count);
    assert!(success);
    assert_eq!(stale_events.last().unwrap()["code"], "stale_generation");
    assert!(
        query_events[1]["result"]["page"]["items"]
            .as_array()
            .expect("items")
            .len()
            <= 16
    );

    let mut dictionary_request = query_request.clone();
    dictionary_request["contract"]["version"]["minor"] = serde_json::json!(3);
    dictionary_request["operation"]["pageEncoding"] = serde_json::json!("dictionary");
    dictionary_request["operation"]["query"]["kind"] = serde_json::json!("serialized_names");
    dictionary_request["operation"]["query"]["values"] = serde_json::json!(["None"]);
    dictionary_request["operation"]["query"]["limit"] = serde_json::json!(1);
    let (success, dictionary_events, stderr) = run_request(dictionary_request.clone());
    assert!(success, "dictionary query failed: {stderr}");
    assert_valid_events(&dictionary_events);
    assert_eq!(
        dictionary_events[1]["result"]["kind"],
        "project_index_dictionary_page"
    );
    assert_eq!(
        dictionary_events[1]["result"]["page"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(dictionary_events[1]["result"]["page"]["nextCursor"].is_string());
    let mut limited = dictionary_request.clone();
    limited["limits"]["maximumOutputBytes"] = serde_json::json!(512);
    let (success, limited_events, stderr) = run_request(limited);
    assert!(success, "bounded dictionary query failed: {stderr}");
    assert_valid_events(&limited_events);
    assert_eq!(limited_events.last().unwrap()["kind"], "failed");
    assert_eq!(limited_events.last().unwrap()["code"], "output_limit");

    // v1.27: a union pages each package its filters match once, and `fields` leaves out what it
    // does not name.
    let header_paths = |request: &Value| {
        let (success, events, stderr) = run_request(request.clone());
        assert!(success, "header query failed: {stderr}");
        assert_valid_events(&events);
        assert_eq!(events.last().unwrap()["kind"], "completed", "{events:?}");
        events[1]["result"]["page"]["items"]
            .as_array()
            .unwrap()
            .clone()
    };
    let mut every = dictionary_request.clone();
    every["operation"]["query"]["limit"] = serde_json::json!(1024);
    let named = header_paths(&every);
    let mut classes = every.clone();
    classes["operation"]["query"]["kind"] = serde_json::json!("class_prefixes");
    classes["operation"]["query"]["values"] = serde_json::json!(["/Script/"]);
    let classed = header_paths(&classes);
    let mut union = every.clone();
    union["contract"]["version"]["minor"] = serde_json::json!(27);
    union["operation"]["query"] = serde_json::json!({
        "kind": "union",
        "expectedGeneration": every["operation"]["query"]["expectedGeneration"],
        "limit": 1024,
        "projectId": project_id,
        "filters": [
            { "kind": "serialized_names", "values": ["None"] },
            { "kind": "class_prefixes", "values": ["/Script/"] }
        ],
        "fields": ["classes", "matchedSerializedNames"]
    });
    let united = header_paths(&union);
    let mut expected = named
        .iter()
        .chain(&classed)
        .map(|item| item["packagePath"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    expected.sort();
    expected.dedup();
    assert!(!expected.is_empty());
    assert_eq!(
        united
            .iter()
            .map(|item| item["packagePath"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>(),
        expected
    );
    for item in &united {
        assert!(item["classes"].is_array());
        assert!(item.get("headerData").is_none());
        let names = item["serializedNames"].as_array().unwrap();
        assert!(names.len() <= 1, "only the asked-for name: {item}");
    }
    let mut old_union = union.clone();
    old_union["contract"]["version"]["minor"] = serde_json::json!(26);
    let (success, old_events, _) = run_request(old_union);
    assert!(!success || old_events.iter().any(|event| event["kind"] == "rejected"));
    assert!(!old_events.iter().any(|event| event["kind"] == "accepted"));
    let mut bare = every.clone();
    bare["contract"]["version"]["minor"] = serde_json::json!(27);
    bare["operation"]["query"]["fields"] = serde_json::json!([]);
    let bare_items = header_paths(&bare);
    assert_eq!(bare_items.len(), named.len());
    for item in &bare_items {
        let keys = item
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(keys, ["kind", "packageName", "packagePath"], "{item}");
    }

    let stale_request = project_index_request(serde_json::json!({
        "kind": "project_index_query",
        "cacheRoot": cache_root.to_string_lossy(),
        "query": {
            "kind": "maps",
            "expectedGeneration": 1,
            "limit": 8,
            "projectId": project_id
        }
    }));
    let (success, stale_events, stderr) = run_request(stale_request.clone());
    assert!(
        success,
        "stale query should frame a typed failure: {stderr}"
    );
    assert_valid_events(&stale_events);
    assert_eq!(stale_events.last().unwrap()["kind"], "failed");
    assert_eq!(stale_events.last().unwrap()["code"], "stale_generation");
    assert_eq!(stale_events.last().unwrap()["expectedGeneration"], 1);
    assert_eq!(
        stale_events.last().unwrap()["actualGeneration"],
        warm_summary["result"]["summary"]["generation"]
    );

    let mut child = Command::new(env!("CARGO_BIN_EXE_uasset"))
        .arg("protocol-session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("uasset protocol session starts");
    let mut stdin = child.stdin.take().expect("session stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("session stdout"));

    for (request_id, request, terminal) in [
        ("session-query-one", &query_request, "completed"),
        ("session-dictionary", &dictionary_request, "completed"),
        ("session-stale", &stale_request, "failed"),
        ("session-query-two", &query_request, "completed"),
    ] {
        let mut request = request.clone();
        request["requestId"] = Value::String(request_id.to_owned());
        write_session_request(&mut stdin, &request);
        let events = read_session_events(&mut stdout);
        assert_valid_events(&events);
        assert!(events.iter().all(|event| event["requestId"] == request_id));
        assert_eq!(events.last().unwrap()["kind"], terminal);
    }
    drop(stdin);
    let output = child.wait_with_output().expect("protocol session exits");
    assert!(
        output.status.success(),
        "protocol session failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let _ = std::fs::remove_dir_all(&cache_root);
}

fn decoded_sequence(event: &Event) -> u64 {
    match event {
        Event::Accepted { fields, .. }
        | Event::Progress { fields, .. }
        | Event::Diagnostic { fields, .. }
        | Event::Completed { fields, .. }
        | Event::Failed { fields, .. }
        | Event::Rejected { fields, .. }
        | Event::Result { fields, .. } => fields.sequence,
    }
}

fn assert_valid_events(events: &[Value]) {
    let decoded = events
        .iter()
        .map(|event| {
            decode_event(serde_json::to_string(event).unwrap().as_bytes())
                .expect("Rust validates every emitted event")
        })
        .collect::<Vec<_>>();
    validate_event_sequence(&decoded).expect("event stream preserves protocol invariants");
    for event in events {
        decode_event(serde_json::to_string(event).unwrap().as_bytes())
            .expect("Rust validates every emitted event");
    }
}

fn header_paths(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .filter(|event| event["kind"] == "result" && event["result"]["kind"] == "scan_asset")
        .map(|event| {
            event["result"]["entry"]["header"]["path"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn protocol_process_emits_native_values_with_the_public_discriminators() {
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/unreal-project/Content/Fixture/ParserNative/DA_Native.uasset");
    let request = base_request(
        serde_json::json!({ "kind": "inspect", "assetPath": fixture.to_string_lossy() }),
    );
    let (success, events, stderr) = run_request(request);
    assert!(success, "{stderr}");
    assert_valid_events(&events);
    let inspection = &events[1]["result"]["inspection"];
    assert_eq!(inspection["status"], "ok");
    let properties = inspection["assets"][0]["properties"].as_array().unwrap();
    let property = |name: &str| {
        properties
            .iter()
            .find(|value| value["name"] == name)
            .unwrap()
    };
    assert_eq!(property("FloatChannel")["value_kind"], "native_struct");
    assert_eq!(property("Value")["value_kind"], "instanced_struct");
    assert_eq!(property("OpaqueValue")["value"]["value_kind"], "raw");
    assert_eq!(property("OpaqueValue")["value"]["size"], 8);
    for name in ["Tags", "Rotation", "Position2D", "Bounds", "Grid"] {
        assert_eq!(property(name)["value_kind"], "native_struct", "{name}");
    }
    assert_eq!(property("Transform")["value_kind"], "struct");
    assert_eq!(
        property("MathInstances")["values"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
    assert_eq!(inspection["metadata"]["root"]["EmptyRoot"], "");
}

#[test]
fn native_join_failure_preserves_parse_details_over_the_process_boundary() {
    let root = std::env::temp_dir().join(format!("ue-shed-native-error-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let input = root.join("invalid-join.json");
    std::fs::write(&input, b"{\ninvalid").unwrap();
    let configuration = serde_json::json!({
        "cacheRoot": root.join("cache"),
        "projectKey": "protocol-error-fixture",
        "targetKey": "source",
        "sharedProject": false
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_uasset"))
        .arg("protocol-session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("native index session starts");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    for action in ["begin", "join"] {
        let mut build = serde_json::json!({"action": action, "configuration": configuration});
        if action == "join" {
            build["file"] = serde_json::json!(input);
        }
        let mut request = base_request(serde_json::json!({
            "kind": "game_text_index", "request": build
        }));
        request["contract"]["version"]["minor"] = 13.into();
        write_session_request(&mut stdin, &request);
        let events = read_session_events(&mut stdout);
        assert_valid_events(&events);
        let terminal = events.last().unwrap();
        if action == "begin" {
            assert_eq!(terminal["kind"], "completed");
        } else {
            assert_eq!(terminal["kind"], "failed");
            assert_eq!(terminal["code"], "invalid_input");
            assert_eq!(terminal["retrySafe"], false);
            let message = terminal["message"].as_str().unwrap();
            assert!(
                message.contains("join request file is invalid"),
                "{message}"
            );
            assert!(message.contains("line 2 column"), "{message}");
        }
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_dir_all(root).unwrap();
}

fn project_index_request_at(minor: u32, operation: Value) -> Value {
    let mut request = project_index_request(operation);
    request["contract"]["version"]["minor"] = serde_json::json!(minor);
    request
}

fn result_of<'a>(events: &'a [Value], kind: &str) -> &'a Value {
    &events
        .iter()
        .find(|event| {
            event.get("result").and_then(|result| result.get("kind"))
                == Some(&serde_json::json!(kind))
        })
        .unwrap_or_else(|| panic!("no {kind} result in {events:?}"))["result"]
}

#[test]
fn project_index_walks_package_dependencies_and_reports_changes() {
    let project_root =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
    let cache_root = std::env::temp_dir().join(format!(
        "ue-shed-project-index-dependencies-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&cache_root);
    std::fs::create_dir_all(&cache_root).expect("cache root creates");
    let target = |kind: &str| {
        serde_json::json!({
            "kind": kind,
            "cacheRoot": cache_root.to_string_lossy(),
            "projectRoot": project_root.to_string_lossy(),
            "changes": true
        })
    };

    let (success, events, stderr) = run_request(project_index_request_at(
        23,
        target("project_index_refresh"),
    ));
    assert!(success, "refresh failed: {stderr}");
    assert_valid_events(&events);
    let summary = &result_of(&events, "project_index_summary")["summary"];
    assert_eq!(
        summary["mounts"],
        serde_json::json!([{ "name": "/Game/", "path": "Content/" }])
    );
    let changes = &summary["changes"];
    assert!(changes.get("baseGeneration").is_none());
    assert_eq!(changes["complete"], true);
    assert!(
        changes["changed"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!(
                "Content/Fixture/Input/IMC_Fixture.uasset"
            ))
    );
    let first_generation = summary["generation"].as_u64().unwrap();

    let (success, events, stderr) = run_request(project_index_request_at(
        23,
        target("project_index_refresh"),
    ));
    assert!(success, "warm refresh failed: {stderr}");
    let summary = result_of(&events, "project_index_summary")["summary"].clone();
    assert_eq!(
        summary["changes"],
        serde_json::json!({
            "baseGeneration": first_generation,
            "changed": [],
            "removed": [],
            "complete": true
        })
    );
    let generation = summary["generation"].clone();
    let project_id = summary["projectId"].clone();

    // Older clients never see the v1.23 summary fields.
    let mut old = project_index_request(serde_json::json!({
        "kind": "project_index_status",
        "cacheRoot": cache_root.to_string_lossy(),
        "projectRoot": project_root.to_string_lossy()
    }));
    old["contract"]["version"]["minor"] = serde_json::json!(22);
    let (success, events, stderr) = run_request(old);
    assert!(success, "status failed: {stderr}");
    let status = &result_of(&events, "project_index_status")["status"]["summary"];
    assert!(status.get("mounts").is_none() && status.get("changes").is_none());

    let query = |query: Value, dictionary: bool| {
        let mut operation = serde_json::json!({
            "kind": "project_index_query",
            "cacheRoot": cache_root.to_string_lossy(),
            "query": query
        });
        if dictionary {
            operation["pageEncoding"] = serde_json::json!("dictionary");
        }
        let (success, events, stderr) = run_request(project_index_request_at(23, operation));
        assert!(success, "query failed: {stderr}");
        assert_valid_events(&events);
        events
    };
    let events = query(
        serde_json::json!({
            "kind": "dependencies",
            "expectedGeneration": generation,
            "limit": 64,
            "projectId": project_id,
            "paths": ["Content/Fixture/Input/IMC_Fixture.uasset"],
            "transitive": true
        }),
        false,
    );
    let items = result_of(&events, "project_index_page")["page"]["items"]
        .as_array()
        .unwrap()
        .clone();
    let paths = items
        .iter()
        .map(|item| item["packagePath"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        paths,
        [
            "Content/Fixture/Input/IA_Jump.uasset",
            "Content/Fixture/Input/IA_Move.uasset",
            "Content/Fixture/Input/IMC_Fixture.uasset",
        ]
    );
    let context = items
        .iter()
        .find(|item| item["packagePath"] == "Content/Fixture/Input/IMC_Fixture.uasset")
        .unwrap();
    assert_eq!(context["kind"], "package");
    assert_eq!(context["packageName"], "/Game/Fixture/Input/IMC_Fixture");
    assert_eq!(
        context["dependencies"],
        serde_json::json!([
            {
                "package": "/Game/Fixture/Input/IA_Jump",
                "packagePath": "Content/Fixture/Input/IA_Jump.uasset",
                "hard": true, "game": true, "build": false
            },
            {
                "package": "/Game/Fixture/Input/IA_Move",
                "packagePath": "Content/Fixture/Input/IA_Move.uasset",
                "hard": true, "game": true, "build": false
            },
            { "package": "/Script/EnhancedInput", "hard": true, "game": true, "build": false }
        ])
    );

    let events = query(
        serde_json::json!({
            "kind": "dependents",
            "expectedGeneration": generation,
            "limit": 64,
            "projectId": project_id,
            "paths": ["Content/Fixture/Input/IA_Jump.uasset"]
        }),
        true,
    );
    let page = &result_of(&events, "project_index_dictionary_page")["page"];
    let dependents = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["packagePath"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(dependents.contains(&"Content/Fixture/Input/IMC_Fixture.uasset"));
    assert!(!dependents.contains(&"Content/Fixture/Input/IA_Jump.uasset"));

    // The plugin-inclusive index is a separate Catalog: absent until refreshed.
    let mut plugins = serde_json::json!({
        "kind": "project_index_status",
        "cacheRoot": cache_root.to_string_lossy(),
        "projectRoot": project_root.to_string_lossy(),
        "plugins": true
    });
    let (success, events, stderr) = run_request(project_index_request_at(23, plugins.clone()));
    assert!(success, "plugin status failed: {stderr}");
    assert_eq!(
        result_of(&events, "project_index_status")["status"]["status"],
        "absent"
    );
    plugins["kind"] = serde_json::json!("project_index_refresh");
    let (success, events, stderr) = run_request(project_index_request_at(23, plugins.clone()));
    assert!(success, "plugin refresh failed: {stderr}");
    let summary = &result_of(&events, "project_index_summary")["summary"];
    assert!(summary["projectId"].as_str().unwrap().ends_with("#plugins"));
    assert!(summary.get("changes").is_none());
    let (success, events, _) = run_request(project_index_request_at(22, plugins));
    assert!(!success || events.iter().any(|event| event["kind"] == "rejected"));

    // v1.25: past `maximumChanges` the report lists no paths and counts them; a rebuild reports
    // every entry as changed.
    let mut limited = target("project_index_rebuild");
    limited["maximumChanges"] = serde_json::json!(1);
    let (success, events, stderr) = run_request(project_index_request_at(25, limited.clone()));
    assert!(success, "limited rebuild failed: {stderr}");
    assert_valid_events(&events);
    let changes = &result_of(&events, "project_index_summary")["summary"]["changes"];
    assert_eq!(changes["complete"], false);
    assert_eq!(changes["changed"], serde_json::json!([]));
    assert_eq!(changes["removed"], serde_json::json!([]));
    assert!(changes["total"].as_u64().unwrap() > 1, "{changes}");
    // A limit the changes fit in lists them all, without a total.
    limited["maximumChanges"] = serde_json::json!(1_048_576);
    let (success, events, stderr) = run_request(project_index_request_at(25, limited.clone()));
    assert!(success, "rebuild failed: {stderr}");
    let changes = &result_of(&events, "project_index_summary")["summary"]["changes"];
    assert_eq!(changes["complete"], true);
    assert!(changes.get("total").is_none());
    assert!(!changes["changed"].as_array().unwrap().is_empty());
    // Older clients cannot set the limit.
    let (success, events, _) = run_request(project_index_request_at(24, limited));
    assert!(!success || events.iter().any(|event| event["kind"] == "rejected"));

    let _ = std::fs::remove_dir_all(&cache_root);
}

/// v1.26: a protocol session refreshes with the paths a file watcher saw change, looking only at
/// their bundles, and every summary (counts, change report and inventory digest) and inventory
/// page matches a full walk of the same files through edits, sidecar-only edits, deletes, re-adds
/// and new packages. Paths it cannot trust alone make it walk.
#[test]
fn project_index_changed_paths_refresh_matches_a_full_walk() {
    type Change = Box<dyn Fn()>;
    let fixtures = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/unreal-project/Content/Fixture");
    let root = std::env::temp_dir().join(format!(
        "ue-shed-project-index-changed-paths-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("Project");
    let content = project.join("Content").join("Assets");
    std::fs::create_dir_all(&content).unwrap();
    let copy = |from: &str, to: &str| {
        std::fs::copy(fixtures.join(from), content.join(to)).unwrap();
    };
    copy("Animation/A_FixtureMotion.uasset", "A_Motion.uasset");
    copy("Animation/SK_Fixture.uasset", "SK_Mesh.uasset");
    copy("Offline/L_OfflineWorld.umap", "L_World.umap");
    std::fs::write(content.join("SK_Mesh.uexp"), [1, 2, 3]).unwrap();
    let (targeted_cache, walked_cache) = (root.join("targeted"), root.join("walked"));
    let refresh = |cache: &std::path::Path, changed: Option<&[&str]>| {
        let mut operation = serde_json::json!({
            "kind": "project_index_refresh",
            "cacheRoot": cache.to_string_lossy(),
            "projectRoot": project.to_string_lossy(),
            "changes": true
        });
        if let Some(changed) = changed {
            operation["changedPaths"] = serde_json::json!(changed);
        }
        project_index_request_at(26, operation)
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_uasset"))
        .arg("protocol-session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("uasset protocol session starts");
    let mut stdin = child.stdin.take().expect("session stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("session stdout"));
    let mut session = |request: &Value| {
        write_session_request(&mut stdin, request);
        let events = read_session_events(&mut stdout);
        assert_valid_events(&events);
        assert_eq!(events.last().unwrap()["kind"], "completed", "{events:?}");
        events
    };
    let metrics = |events: &[Value]| {
        events
            .iter()
            .find(|event| event["code"] == "project_index_metrics")
            .and_then(|event| event["message"].as_str())
            .unwrap()
            .to_owned()
    };
    let inventory = |events: &[Value], cache: &std::path::Path| {
        let summary = &result_of(events, "project_index_summary")["summary"];
        let (success, events, stderr) = run_request(project_index_request_at(
            26,
            serde_json::json!({
                "kind": "project_index_query",
                "cacheRoot": cache.to_string_lossy(),
                "query": {
                    "kind": "inventory",
                    "projectId": summary["projectId"],
                    "expectedGeneration": summary["generation"],
                    "limit": 1024
                }
            }),
        ));
        assert!(success, "query failed: {stderr}");
        result_of(&events, "project_index_page")["page"]["items"].clone()
    };
    // Both caches start from a full walk; a first refresh with paths walks for want of a base.
    let first = session(&refresh(
        &targeted_cache,
        Some(&["Content/Assets/A_Motion.uasset"]),
    ));
    assert!(metrics(&first).contains("targeted=0 walked_because=no_committed_generation"));
    let (success, walked, stderr) = run_request(refresh(&walked_cache, None));
    assert!(success, "walk failed: {stderr}");
    let digest = result_of(&first, "project_index_summary")["summary"]["inventoryDigest"].clone();
    assert_eq!(digest.as_str().map(str::len), Some(64));
    assert_eq!(
        result_of(&first, "project_index_summary"),
        result_of(&walked, "project_index_summary")
    );
    let set_modified = |path: std::path::PathBuf, seconds: u64| {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
            .unwrap();
    };
    let steps: Vec<(&str, Change, Vec<String>, bool)> = vec![
        (
            "a package edit",
            Box::new({
                let content = content.clone();
                move || set_modified(content.join("A_Motion.uasset"), 1_700_000_000)
            }),
            vec!["Content/Assets/A_Motion.uasset".to_owned()],
            true,
        ),
        (
            "a sidecar-only edit, named absolutely",
            Box::new({
                let content = content.clone();
                move || std::fs::write(content.join("SK_Mesh.uexp"), [1, 2, 3, 4]).unwrap()
            }),
            vec![content.join("SK_Mesh.uexp").to_string_lossy().into_owned()],
            true,
        ),
        (
            "a deleted bundle",
            Box::new({
                let content = content.clone();
                move || {
                    std::fs::remove_file(content.join("SK_Mesh.uasset")).unwrap();
                    std::fs::remove_file(content.join("SK_Mesh.uexp")).unwrap();
                }
            }),
            vec!["Content/Assets/SK_Mesh.uasset".to_owned()],
            true,
        ),
        (
            "a re-added package and a new map",
            Box::new({
                let content = content.clone();
                let fixtures = fixtures.clone();
                move || {
                    std::fs::copy(
                        fixtures.join("Animation/SK_Fixture.uasset"),
                        content.join("SK_Mesh.uasset"),
                    )
                    .unwrap();
                    std::fs::copy(
                        fixtures.join("GameTextActions/Slice2/L_IdentityLevel.umap"),
                        content.join("L_New.umap"),
                    )
                    .unwrap();
                }
            }),
            vec![
                "Content/Assets/SK_Mesh.uasset".to_owned(),
                "Content/Assets/L_New.umap".to_owned(),
                "Saved/Logs/Project.log".to_owned(),
            ],
            true,
        ),
        (
            "a new directory, which needs a walk",
            Box::new({
                let content = content.clone();
                let fixtures = fixtures.clone();
                move || {
                    std::fs::create_dir_all(content.join("Sub")).unwrap();
                    std::fs::copy(
                        fixtures.join("Animation/A_FixtureMotion.uasset"),
                        content.join("Sub").join("A_Copy.uasset"),
                    )
                    .unwrap();
                }
            }),
            vec!["Content/Assets/Sub".to_owned()],
            false,
        ),
    ];
    for (step, change, changed, targeted) in steps {
        change();
        let changed = changed.iter().map(String::as_str).collect::<Vec<_>>();
        let events = session(&refresh(&targeted_cache, Some(&changed)));
        let (success, walked, stderr) = run_request(refresh(&walked_cache, None));
        assert!(success, "walk failed: {stderr}");
        let metrics = metrics(&events);
        assert_eq!(
            metrics.contains("targeted=1"),
            targeted,
            "{step}: {metrics}"
        );
        assert_eq!(
            result_of(&events, "project_index_summary"),
            result_of(&walked, "project_index_summary"),
            "{step}"
        );
        assert_eq!(
            inventory(&events, &targeted_cache),
            inventory(&walked, &walked_cache),
            "{step}"
        );
        let summary = &result_of(&events, "project_index_summary")["summary"];
        assert_ne!(summary["inventoryDigest"], digest, "{step}");
        assert!(summary["inventoryDigest"].is_string(), "{step}");
    }
    // Older clients cannot name changed paths, and never see the digest.
    let (success, events, _) = run_request(project_index_request_at(
        25,
        serde_json::json!({
            "kind": "project_index_refresh",
            "cacheRoot": targeted_cache.to_string_lossy(),
            "projectRoot": project.to_string_lossy(),
            "changedPaths": ["Content/Assets/A_Motion.uasset"]
        }),
    ));
    assert!(!success || events.iter().any(|event| event["kind"] == "rejected"));
    let (success, events, stderr) = run_request(project_index_request_at(
        25,
        serde_json::json!({
            "kind": "project_index_refresh",
            "cacheRoot": walked_cache.to_string_lossy(),
            "projectRoot": project.to_string_lossy()
        }),
    ));
    assert!(success, "{stderr}");
    assert!(
        result_of(&events, "project_index_summary")["summary"]
            .get("inventoryDigest")
            .is_none()
    );
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A refresh told nothing reads the volume change journal (where one is kept) for the
/// directories that changed since the committed generation was listed, and gives exactly what a
/// full walk gives: the same summary, changes and inventory. A directory renamed below a content
/// root is a reason to walk.
#[test]
fn project_index_change_journal_refresh_matches_a_full_walk() {
    type Change = Box<dyn Fn()>;
    let fixtures = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/unreal-project/Content/Fixture");
    let root = std::env::temp_dir().join(format!(
        "ue-shed-project-index-change-journal-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("Project");
    let content = project.join("Content").join("Assets");
    let plugin = project.join("Plugins").join("Extra");
    std::fs::create_dir_all(&content).unwrap();
    std::fs::create_dir_all(plugin.join("Content").join("Maps")).unwrap();
    std::fs::write(
        plugin.join("Extra.uplugin"),
        r#"{"FileVersion": 3, "CanContainContent": true}"#,
    )
    .unwrap();
    std::fs::copy(
        fixtures.join("Animation/A_FixtureMotion.uasset"),
        content.join("A_Motion.uasset"),
    )
    .unwrap();
    std::fs::copy(
        fixtures.join("Animation/SK_Fixture.uasset"),
        content.join("SK_Mesh.uasset"),
    )
    .unwrap();
    std::fs::write(content.join("SK_Mesh.uexp"), [1, 2, 3]).unwrap();
    std::fs::copy(
        fixtures.join("Offline/L_OfflineWorld.umap"),
        plugin.join("Content/Maps/L_World.umap"),
    )
    .unwrap();
    let (journal_cache, walked_cache) = (root.join("journal"), root.join("walked"));
    let refresh = |cache: &std::path::Path, walk: bool| {
        let mut operation = serde_json::json!({
            "kind": "project_index_refresh",
            "cacheRoot": cache.to_string_lossy(),
            "projectRoot": project.to_string_lossy(),
            "plugins": true,
            "changes": true
        });
        if walk {
            // A changed descriptor makes the refresh walk, whatever the journal says.
            operation["changedPaths"] = serde_json::json!(["Project.uproject"]);
        }
        let (success, events, stderr) = run_request(project_index_request_at(26, operation));
        assert!(success, "refresh failed: {stderr}");
        events
    };
    let metrics = |events: &[Value]| {
        events
            .iter()
            .find(|event| event["code"] == "project_index_metrics")
            .and_then(|event| event["message"].as_str())
            .unwrap()
            .to_owned()
    };
    let inventory = |events: &[Value], cache: &std::path::Path| {
        let summary = &result_of(events, "project_index_summary")["summary"];
        let (success, events, stderr) = run_request(project_index_request_at(
            26,
            serde_json::json!({
                "kind": "project_index_query",
                "cacheRoot": cache.to_string_lossy(),
                "query": {
                    "kind": "inventory",
                    "projectId": summary["projectId"],
                    "expectedGeneration": summary["generation"],
                    "limit": 1024
                }
            }),
        ));
        assert!(success, "query failed: {stderr}");
        result_of(&events, "project_index_page")["page"]["items"].clone()
    };
    let first = refresh(&journal_cache, false);
    assert!(
        metrics(&first).contains("targeted=0 walked_because=no_committed_generation journal=0"),
        "{}",
        metrics(&first)
    );
    refresh(&walked_cache, true);
    let set_modified = |path: std::path::PathBuf, seconds: u64| {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
            .unwrap();
    };
    let journal = cfg!(windows);
    let steps: Vec<(&str, Change, bool)> = vec![
        ("nothing changed", Box::new(|| {}), journal),
        (
            "a package edit",
            Box::new({
                let content = content.clone();
                move || set_modified(content.join("A_Motion.uasset"), 1_700_000_000)
            }),
            journal,
        ),
        (
            "a sidecar-only edit",
            Box::new({
                let content = content.clone();
                move || std::fs::write(content.join("SK_Mesh.uexp"), [1, 2, 3, 4]).unwrap()
            }),
            journal,
        ),
        (
            "a new package in a plugin",
            Box::new({
                let plugin = plugin.clone();
                let fixtures = fixtures.clone();
                move || {
                    std::fs::copy(
                        fixtures.join("GameTextActions/Slice2/L_IdentityLevel.umap"),
                        plugin.join("Content/Maps/L_New.umap"),
                    )
                    .unwrap();
                }
            }),
            journal,
        ),
        (
            "a deleted bundle",
            Box::new({
                let content = content.clone();
                move || {
                    std::fs::remove_file(content.join("SK_Mesh.uasset")).unwrap();
                    std::fs::remove_file(content.join("SK_Mesh.uexp")).unwrap();
                }
            }),
            journal,
        ),
        (
            "a renamed package",
            Box::new({
                let content = content.clone();
                move || {
                    std::fs::rename(
                        content.join("A_Motion.uasset"),
                        content.join("A_Renamed.uasset"),
                    )
                    .unwrap();
                }
            }),
            journal,
        ),
        (
            "a new directory with a package",
            Box::new({
                let content = content.clone();
                let fixtures = fixtures.clone();
                move || {
                    std::fs::create_dir_all(content.join("Sub")).unwrap();
                    std::fs::copy(
                        fixtures.join("Animation/A_FixtureMotion.uasset"),
                        content.join("Sub").join("A_Copy.uasset"),
                    )
                    .unwrap();
                }
            }),
            journal,
        ),
        (
            "a renamed directory, which needs a walk",
            Box::new({
                let content = content.clone();
                move || std::fs::rename(content.join("Sub"), content.join("Moved")).unwrap()
            }),
            false,
        ),
        ("nothing changed after the walk", Box::new(|| {}), journal),
    ];
    for (step, change, by_journal) in steps {
        change();
        let events = refresh(&journal_cache, false);
        let walked = refresh(&walked_cache, true);
        let metrics = metrics(&events);
        assert_eq!(
            metrics.contains("journal=1"),
            by_journal,
            "{step}: {metrics}"
        );
        assert_eq!(
            metrics.contains("targeted=1"),
            by_journal,
            "{step}: {metrics}"
        );
        if !by_journal && journal {
            assert!(
                metrics.contains("walked_because=directory_moved_or_deleted"),
                "{step}: {metrics}"
            );
        }
        assert_eq!(
            result_of(&events, "project_index_summary"),
            result_of(&walked, "project_index_summary"),
            "{step}"
        );
        assert_eq!(
            inventory(&events, &journal_cache),
            inventory(&walked, &walked_cache),
            "{step}"
        );
    }
    let _ = std::fs::remove_dir_all(root);
}

/// The native `index import` CLI seeds from a compact export and refreshes, reading only the files
/// listed or not kept; a second import needs `--force`, and a missing `--changed` is a usage error.
#[test]
fn index_import_cli_carries_a_synced_workspace() {
    let fixtures = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/unreal-project/Content/Fixture");
    let root =
        std::env::temp_dir().join(format!("ue-shed-index-import-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("Project");
    let content = project.join("Content").join("Assets");
    std::fs::create_dir_all(&content).unwrap();
    for (from, to) in [
        ("Animation/A_FixtureMotion.uasset", "A_Motion.uasset"),
        ("Animation/SK_Fixture.uasset", "SK_Mesh.uasset"),
        ("Offline/L_OfflineWorld.umap", "L_World.umap"),
    ] {
        std::fs::copy(fixtures.join(from), content.join(to)).unwrap();
    }
    std::fs::write(content.join("SK_Mesh.uexp"), [1, 2, 3]).unwrap();
    let index = |args: &[&std::ffi::OsStr]| {
        let output = Command::new(env!("CARGO_BIN_EXE_uasset"))
            .arg("index")
            .args(args)
            .output()
            .expect("uasset index runs");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        (
            output.status.code(),
            stdout,
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let os = |text: &str| std::ffi::OsString::from(text);
    let path = |path: &std::path::Path| path.as_os_str().to_owned();
    let json = |stdout: &str| -> Value { serde_json::from_str(stdout.trim()).unwrap() };

    let exporter_cache = root.join("exporter");
    let (code, _, stderr) = index(&[
        &os("refresh"),
        &path(&project),
        &os("--cache"),
        &path(&exporter_cache),
        &os("--format"),
        &os("json"),
    ]);
    assert_eq!(code, Some(0), "{stderr}");
    let compact = root.join("export.ueshz");
    let (code, stdout, stderr) = index(&[
        &os("export"),
        &path(&project),
        &path(&compact),
        &os("--cache"),
        &path(&exporter_cache),
        &os("--compact"),
        &os("--format"),
        &os("json"),
    ]);
    assert_eq!(code, Some(0), "{stderr}");
    let exported = json(&stdout);
    assert_eq!(exported["compact_level"], 9);

    // This workspace synced later: every time differs. It edited the sidecar since.
    for name in [
        "A_Motion.uasset",
        "SK_Mesh.uasset",
        "L_World.umap",
        "SK_Mesh.uexp",
    ] {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(content.join(name))
            .unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000))
            .unwrap();
    }
    let changed = root.join("changed.txt");
    std::fs::write(&changed, "content\\assets\\sk_mesh.UEXP\r\n\r\n").unwrap();
    let importer_cache = root.join("importer");
    let import = |force: bool| {
        let mut args = vec![
            os("import"),
            path(&project),
            path(&compact),
            os("--cache"),
            path(&importer_cache),
            os("--changed"),
            path(&changed),
            os("--format"),
            os("json"),
        ];
        if force {
            args.push(os("--force"));
        }
        index(&args.iter().map(|arg| arg.as_os_str()).collect::<Vec<_>>())
    };
    let (code, stdout, stderr) = import(false);
    assert_eq!(code, Some(0), "{stderr}");
    let imported = json(&stdout);
    assert_eq!(imported["seed"]["fingerprint"], exported["fingerprint"]);
    assert_eq!(imported["summary"]["changedPackages"], 1, "{imported}");
    assert_eq!(imported["summary"]["packageCount"], 3, "{imported}");

    let local_cache = root.join("local");
    let (code, _, stderr) = index(&[
        &os("refresh"),
        &path(&project),
        &os("--cache"),
        &path(&local_cache),
        &os("--format"),
        &os("json"),
    ]);
    assert_eq!(code, Some(0), "{stderr}");
    let digest = |cache: &std::path::Path| {
        let (code, stdout, stderr) = index(&[
            &os("status"),
            &path(&project),
            &os("--cache"),
            &path(cache),
            &os("--format"),
            &os("json"),
        ]);
        assert_eq!(code, Some(0), "{stderr}");
        fn find(value: &Value) -> Option<String> {
            match value {
                Value::Object(map) => map
                    .get("inventoryDigest")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| map.values().find_map(find)),
                _ => None,
            }
        }
        find(&json(&stdout))
    };
    let local_digest = digest(&local_cache);
    assert!(
        local_digest
            .as_ref()
            .is_some_and(|digest| digest.len() == 64),
        "{local_digest:?}"
    );
    assert_eq!(digest(&importer_cache), local_digest);

    let (code, stdout, stderr) = import(false);
    assert_ne!(code, Some(0));
    assert!(
        format!("{stdout}{stderr}").contains("project_index_exists"),
        "{stdout}{stderr}"
    );
    let (code, _, stderr) = import(true);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(digest(&importer_cache), local_digest);

    let (code, _, stderr) = index(&[&os("import"), &path(&project), &path(&compact)]);
    assert_eq!(code, Some(64), "{stderr}");
    assert!(stderr.contains("--changed"), "{stderr}");
    std::fs::remove_dir_all(&root).unwrap();
}
