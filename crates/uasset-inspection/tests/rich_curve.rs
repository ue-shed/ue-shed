//! `FRichCurve::Eval` ported from UE 5.7/5.8, checked against the engine evaluating the same
//! saved curves at the same times.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers fail loudly on broken fixtures"
)]
use serde_json::Value;
use std::{fs, path::PathBuf};
use uasset_inspection::rich_curve::saved_rich_curves;
use uasset_parser::asset::{AssetDecodeContext, decode_export};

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
    serde_json::from_slice(&fs::read(dir.join("curve-samples.json")).unwrap()).unwrap()
}

/// How far the port may land from the shipped engine, in float steps of the curve's own scale.
/// The engine ships built with /fp:fast, which lets the compiler reassociate the inlined
/// unweighted Bézier arithmetic; those samples differ in the last bits, the rest match exactly.
const MAX_STEPS: f32 = 4.0;

#[test]
fn ported_eval_matches_the_engine() {
    let evidence = evidence();
    let mut checked = 0;
    let mut inexact = 0;
    for expected in evidence["curves"].as_array().unwrap() {
        let asset = expected["asset"].as_str().unwrap();
        let index = expected["curve"].as_u64().unwrap() as usize;
        let bytes =
            fs::read(fixture_root().join(format!("Content/Fixture/ParserNative/{asset}.uasset")))
                .unwrap();
        let package = uasset_parser::Package::parse(&bytes).unwrap();
        let context = AssetDecodeContext {
            property_filter: None,
            source: &bytes,
            package: &package,
            schemas: uasset_parser::schema::embedded_source_model(),
        };
        let assets: Vec<_> = package
            .exports
            .iter()
            .filter_map(|export| decode_export(export, &context).unwrap())
            .collect();
        let curves = saved_rich_curves(&package, &assets).unwrap();
        // A fixed array names its elements; a lone curve is element 0. Unsaved elements are
        // default curves, as in the engine.
        let curve = curves
            .iter()
            .find(|curve| {
                curve.property_path.ends_with(&format!("[{index}]"))
                    || (index == 0 && !curve.property_path.ends_with(']'))
            })
            .map(|curve| curve.curve.clone())
            .unwrap_or_default();
        for sample in expected["samples"].as_array().unwrap() {
            let time = sample[0].as_f64().unwrap() as f32;
            let engine = sample[1].as_f64().unwrap() as f32;
            let ported = curve.eval(time, 0.0);
            checked += 1;
            if ported.to_bits() == engine.to_bits() {
                continue;
            }
            // Cancellation near a zero crossing leaves an error sized by the key values, not by
            // the result, so the step is taken from the larger of the two.
            let scale = curve
                .keys
                .iter()
                .map(|key| key.value.abs())
                .fold(engine.abs(), f32::max);
            let steps = (engine - ported).abs() / (scale * f32::EPSILON);
            assert!(
                steps <= MAX_STEPS,
                "{asset}[{index}] t={time}: engine {engine}, port {ported} ({steps} steps)"
            );
            inexact += 1;
        }
    }
    assert!(checked > 1000, "{checked} samples");
    // Only the unweighted cubic segments may differ at all.
    assert!(
        inexact * 20 < checked,
        "{inexact} of {checked} samples are inexact"
    );
}
