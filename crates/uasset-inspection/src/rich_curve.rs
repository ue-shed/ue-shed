//! `FRichCurve::Eval` as UE 5.7 and 5.8 implement it, in the engine's single-precision order.
//!
//! Ported from `FRichCurve::Eval` and `RemapTimeValue` (RichCurve.cpp), `FRealCurve::CycleTime`
//! (RealCurve.cpp), `UE::Curves::EvalForTwoKeys`, `WeightedEvalForTwoKeys`, `SolveCubic` and
//! `BezierToPower` (CurveEvaluation.cpp), `BezierInterp` (CurveEvaluation.h) and the float
//! `FMath::SinCos` approximation (UnrealMathUtility.h). Both engines' sources are identical here.
//! The engine quirks are kept: linear extrapolation uses the slope between the two end keys, not
//! their tangents, and the weighted path uses `SinCos`'s polynomial rather than `sin`/`cos`.
use serde::Serialize;
use uasset_parser::asset::{AssetDecodeContext, AssetDecodeSession, DecodedAsset, RichCurveKey};
use uasset_parser::property::{NativeProperty, PropertyStream, PropertyValue};
use uasset_parser::{Package, PackageError};

use crate::decoded_exports::DecodedExports;

/// `ERichCurveInterpMode`, `ERichCurveTangentWeightMode` and `ERichCurveExtrapolation` ordinals.
const RCIM_LINEAR: u8 = 0;
const RCIM_CONSTANT: u8 = 1;
const RCTWM_WEIGHTED_NONE: u8 = 0;
const RCTWM_WEIGHTED_ARRIVE: u8 = 1;
const RCTWM_WEIGHTED_LEAVE: u8 = 2;
pub const EXTRAPOLATIONS: [&str; 6] = [
    "RCCE_Cycle",
    "RCCE_CycleWithOffset",
    "RCCE_Oscillate",
    "RCCE_Linear",
    "RCCE_Constant",
    "RCCE_None",
];
const RCCE_CYCLE_WITH_OFFSET: u8 = 1;
const RCCE_OSCILLATE: u8 = 2;
const RCCE_LINEAR: u8 = 3;
const RCCE_CONSTANT: u8 = 4;

// The engine's float literals verbatim (UnrealMathUtility.h), so they round as they do there.
#[allow(
    clippy::excessive_precision,
    clippy::approx_constant,
    reason = "engine literals kept verbatim"
)]
const UE_PI: f32 = 3.141_592_653_589_793_2;
#[allow(
    clippy::excessive_precision,
    clippy::approx_constant,
    reason = "engine literals kept verbatim"
)]
const UE_INV_PI: f32 = 0.318_309_886_18;
#[allow(
    clippy::excessive_precision,
    clippy::approx_constant,
    reason = "engine literals kept verbatim"
)]
const UE_HALF_PI: f32 = 1.570_796_326_79;
#[allow(
    clippy::excessive_precision,
    clippy::approx_constant,
    reason = "engine literals kept verbatim"
)]
const UE_TWO_PI: f32 = 6.283_185_307_17;
const UE_SMALL_NUMBER: f32 = 1.0e-8;
const UE_DOUBLE_SMALL_NUMBER: f64 = 1.0e-8;

/// A rich curve as saved: keys, the default value (`f32::MAX` when unset) and extrapolation.
#[derive(Clone, Debug, PartialEq)]
pub struct RichCurve {
    pub keys: Vec<RichCurveKey>,
    pub default_value: f32,
    pub pre_infinity_extrap: u8,
    pub post_infinity_extrap: u8,
}

impl Default for RichCurve {
    /// `FRealCurve`'s constructor: no default value and constant extrapolation.
    fn default() -> Self {
        Self {
            keys: Vec::new(),
            default_value: f32::MAX,
            pre_infinity_extrap: RCCE_CONSTANT,
            post_infinity_extrap: RCCE_CONSTANT,
        }
    }
}

/// `FMath::Lerp` for floats: `A + Alpha * (B - A)`.
fn lerp(a: f32, b: f32, alpha: f32) -> f32 {
    a + alpha * (b - a)
}

fn bezier_interp(p0: f32, p1: f32, p2: f32, p3: f32, alpha: f32) -> f32 {
    let p01 = lerp(p0, p1, alpha);
    let p12 = lerp(p1, p2, alpha);
    let p23 = lerp(p2, p3, alpha);
    let p012 = lerp(p01, p12, alpha);
    let p123 = lerp(p12, p23, alpha);
    lerp(p012, p123, alpha)
}

/// The float `FMath::SinCos`: range reduction and minimax polynomials.
fn sin_cos(value: f32) -> (f32, f32) {
    let mut quotient = (UE_INV_PI * 0.5) * value;
    quotient = if value >= 0.0 {
        (quotient + 0.5) as i64 as f32
    } else {
        (quotient - 0.5) as i64 as f32
    };
    let mut y = value - UE_TWO_PI * quotient;
    let sign;
    if y > UE_HALF_PI {
        y = UE_PI - y;
        sign = -1.0;
    } else if y < -UE_HALF_PI {
        y = -UE_PI - y;
        sign = -1.0;
    } else {
        sign = 1.0;
    }
    let y2 = y * y;
    let sin = (((((-2.388_985_9e-8 * y2 + 2.752_556_2e-6) * y2 - 0.000_198_408_74) * y2
        + 0.008_333_331)
        * y2
        - 0.166_666_67)
        * y2
        + 1.0)
        * y;
    let p = ((((-2.605_161_5e-7 * y2 + 2.476_049_5e-5) * y2 - 0.001_388_837_8) * y2
        + 0.041_666_638)
        * y2
        - 0.5)
        * y2
        + 1.0;
    (sin, sign * p)
}

fn is_nearly_zero_f64(value: f64) -> bool {
    value.abs() <= UE_DOUBLE_SMALL_NUMBER
}

fn solve_cubic(coeff: [f64; 4]) -> Vec<f64> {
    let cbrt = |x: f64| {
        if x > 0.0 {
            x.powf(1.0 / 3.0)
        } else if x < 0.0 {
            -(-x).powf(1.0 / 3.0)
        } else {
            0.0
        }
    };
    let denominator = if coeff[3] != 0.0 {
        coeff[3]
    } else {
        UE_DOUBLE_SMALL_NUMBER * UE_DOUBLE_SMALL_NUMBER
    };
    let a = coeff[2] / denominator;
    let b = coeff[1] / denominator;
    let c = coeff[0] / denominator;
    let sq_of_a = a * a;
    let p = 1.0 / 3.0 * (-1.0 / 3.0 * sq_of_a + b);
    let q = 1.0 / 2.0 * (2.0 / 27.0 * a * sq_of_a - 1.0 / 3.0 * a * b + c);
    let cube_of_p = p * p * p;
    let d = q * q + cube_of_p;
    let mut solutions = if is_nearly_zero_f64(d) {
        if is_nearly_zero_f64(q) {
            vec![0.0]
        } else {
            let u = cbrt(-q);
            vec![2.0 * u, -u]
        }
    } else if d < 0.0 {
        let phi = 1.0 / 3.0 * (-q / (-cube_of_p).sqrt()).acos();
        let t = 2.0 * (-p).sqrt();
        vec![
            t * phi.cos(),
            -t * (phi + std::f64::consts::PI / 3.0).cos(),
            -t * (phi - std::f64::consts::PI / 3.0).cos(),
        ]
    } else {
        let sqrt_d = d.sqrt();
        vec![cbrt(sqrt_d - q) - cbrt(sqrt_d + q)]
    };
    let sub = 1.0 / 3.0 * a;
    for solution in &mut solutions {
        *solution -= sub;
    }
    solutions
}

/// `BezierToPower`, returning the power-basis coefficients highest degree first.
fn bezier_to_power(a1: f64, b1: f64, c1: f64, d1: f64) -> [f64; 4] {
    let a = b1 - a1;
    let b = c1 - b1;
    let c = d1 - c1;
    let d = b - a;
    [c - b - d, 3.0 * d, 3.0 * a, a1]
}

fn weighted_eval_for_two_keys(key1: &RichCurveKey, key2: &RichCurveKey, time: f32) -> f32 {
    let diff = key2.time - key1.time;
    // The shipped /fp:fast build multiplies by the reciprocal here; the fixture samples prove it.
    let alpha = (time - key1.time) * (1.0 / diff);
    let one_third = 1.0_f32 / 3.0;
    let time1 = f64::from(key1.time);
    let time2 = f64::from(key2.time);
    let x = (time2 - time1) as f32;
    let (sin, cos) = sin_cos(key1.leave_tangent.atan());
    let leave_weight = if matches!(
        key1.tangent_weight_mode,
        RCTWM_WEIGHTED_NONE | RCTWM_WEIGHTED_ARRIVE
    ) {
        let y = key1.leave_tangent * x;
        (x * x + y * y).sqrt() * one_third
    } else {
        key1.leave_tangent_weight
    };
    let key1_tan_x = (f64::from(cos * leave_weight) + time1) as f32;
    let key1_tan_y = sin * leave_weight + key1.value;
    let (sin, cos) = sin_cos(key2.arrive_tangent.atan());
    let arrive_weight = if matches!(
        key2.tangent_weight_mode,
        RCTWM_WEIGHTED_NONE | RCTWM_WEIGHTED_LEAVE
    ) {
        let y = key2.arrive_tangent * x;
        (x * x + y * y).sqrt() * one_third
    } else {
        key2.arrive_tangent_weight
    };
    let key2_tan_x = (f64::from(-cos * arrive_weight) + time2) as f32;
    let key2_tan_y = -sin * arrive_weight + key2.value;
    let range_x = (time2 - time1) as f32;
    let dx1 = (f64::from(key1_tan_x) - time1) as f32;
    let dx2 = (f64::from(key2_tan_x) - time1) as f32;
    let normalized_x1 = dx1 / range_x;
    let normalized_x2 = dx2 / range_x;
    let [c3, c2, c1, c0] =
        bezier_to_power(0.0, f64::from(normalized_x1), f64::from(normalized_x2), 1.0);
    let results = solve_cubic([c0 - f64::from(alpha), c1, c2, c3]);
    let interp = if results.len() == 1 {
        results[0]
    } else {
        let mut interp = f64::MIN;
        // The engine scans all three slots; unset ones keep the caller's uninitialized values,
        // which this port can't reproduce, so only the solutions found are considered.
        for result in results {
            let at_least_zero = result > 0.0 || (result - 0.0).abs() <= UE_DOUBLE_SMALL_NUMBER;
            let at_most_one = result < 1.0 || (result - 1.0).abs() <= UE_DOUBLE_SMALL_NUMBER;
            if at_least_zero && at_most_one && (interp < 0.0 || result > interp) {
                interp = result;
            }
        }
        if interp == f64::MIN { 0.0 } else { interp }
    };
    bezier_interp(
        key1.value,
        key1_tan_y,
        key2_tan_y,
        key2.value,
        interp as f32,
    )
}

/// `UE::Curves::EvalForTwoKeys`.
pub fn eval_for_two_keys(key1: &RichCurveKey, key2: &RichCurveKey, time: f32) -> f32 {
    let diff = key2.time - key1.time;
    if diff <= 0.0 {
        return key1.value;
    }
    if key1.interp_mode == RCIM_CONSTANT {
        return if time < key2.time {
            key1.value
        } else {
            key2.value
        };
    }
    let alpha = (time - key1.time) / diff;
    let p0 = key1.value;
    let p3 = key2.value;
    if key1.interp_mode == RCIM_LINEAR {
        return lerp(p0, p3, alpha);
    }
    let not_weighted = matches!(
        key1.tangent_weight_mode,
        RCTWM_WEIGHTED_NONE | RCTWM_WEIGHTED_ARRIVE
    ) && matches!(
        key2.tangent_weight_mode,
        RCTWM_WEIGHTED_NONE | RCTWM_WEIGHTED_LEAVE
    );
    if not_weighted {
        let one_third = 1.0_f32 / 3.0;
        let third_of_diff = diff * one_third;
        let p1 = p0 + key1.leave_tangent * third_of_diff;
        let p2 = p3 - key2.arrive_tangent * third_of_diff;
        bezier_interp(p0, p1, p2, p3, alpha)
    } else {
        weighted_eval_for_two_keys(key1, key2, time)
    }
}

/// `FRealCurve::CycleTime`: returns the remapped time and the absolute cycle count.
fn cycle_time(min_time: f32, max_time: f32, time: f32) -> (f32, i32) {
    let init_time = time;
    let duration = max_time - min_time;
    let mut time = time;
    let mut cycle_count = 0_i32;
    if time > max_time {
        cycle_count = ((max_time - time) / duration).floor() as i32;
        time += duration * cycle_count as f32;
    } else if time < min_time {
        cycle_count = ((time - min_time) / duration).floor() as i32;
        time -= duration * cycle_count as f32;
    }
    if time == max_time && init_time < min_time {
        time = min_time;
    }
    if time == min_time && init_time > max_time {
        time = max_time;
    }
    (time, cycle_count.abs())
}

impl RichCurve {
    fn remap_time_value(&self, time: &mut f32, cycle_value_offset: &mut f32) {
        let keys = &self.keys;
        let count = keys.len();
        if count < 2 {
            return;
        }
        let (first, last) = (keys[0], keys[count - 1]);
        let (extrap, offset) = if *time <= first.time {
            (self.pre_infinity_extrap, first.value - last.value)
        } else if *time >= last.time {
            (self.post_infinity_extrap, last.value - first.value)
        } else {
            return;
        };
        if extrap == RCCE_LINEAR || extrap == RCCE_CONSTANT {
            return;
        }
        let (remapped, cycle_count) = cycle_time(first.time, last.time, *time);
        *time = remapped;
        if extrap == RCCE_CYCLE_WITH_OFFSET {
            *cycle_value_offset = offset * cycle_count as f32;
        } else if extrap == RCCE_OSCILLATE && cycle_count % 2 == 1 {
            *time = first.time + (last.time - *time);
        }
    }

    /// `FRichCurve::Eval(InTime, InDefaultValue)`.
    pub fn eval(&self, time: f32, default_value: f32) -> f32 {
        let mut time = time;
        let mut cycle_value_offset = 0.0_f32;
        self.remap_time_value(&mut time, &mut cycle_value_offset);
        let keys = &self.keys;
        let count = keys.len();
        let mut value = if self.default_value == f32::MAX {
            default_value
        } else {
            self.default_value
        };
        if count == 0 {
        } else if count < 2 || time < keys[0].time {
            if self.pre_infinity_extrap == RCCE_LINEAR && count > 1 {
                let dt = keys[1].time - keys[0].time;
                if dt.abs() <= UE_SMALL_NUMBER {
                    value = keys[0].value;
                } else {
                    let slope = (keys[1].value - keys[0].value) / dt;
                    value = slope * (time - keys[0].time) + keys[0].value;
                }
            } else {
                value = keys[0].value;
            }
        } else if time <= keys[count - 1].time {
            // Lower bound for the second of the two interpolation keys.
            let mut first = 1_usize;
            let mut remaining = count - 2;
            while remaining > 0 {
                let step = remaining / 2;
                let middle = first + step;
                if time >= keys[middle].time {
                    first = middle + 1;
                    remaining -= step + 1;
                } else {
                    remaining = step;
                }
            }
            value = eval_for_two_keys(&keys[first - 1], &keys[first], time);
        } else if self.post_infinity_extrap == RCCE_LINEAR {
            let dt = keys[count - 2].time - keys[count - 1].time;
            if dt.abs() <= UE_SMALL_NUMBER {
                value = keys[count - 1].value;
            } else {
                let slope = (keys[count - 2].value - keys[count - 1].value) / dt;
                value = slope * (time - keys[count - 1].time) + keys[count - 1].value;
            }
        } else {
            value = keys[count - 1].value;
        }
        value + cycle_value_offset
    }
}

/// A rich curve found in a saved object, named by its property path.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedRichCurve {
    pub object_path: String,
    /// `FloatCurve`, or `FloatCurves[1]` for an element of a fixed array.
    pub property_path: String,
    pub curve: RichCurve,
}

/// Rich curves saved as top-level `FRichCurve` struct properties of decoded objects (for
/// example `UCurveFloat::FloatCurve` and the `FloatCurves` of vector and colour curves).
pub fn saved_rich_curves(
    package: &Package,
    assets: &[DecodedAsset],
) -> Result<Vec<SavedRichCurve>, String> {
    let mut curves = Vec::new();
    for asset in assets {
        let (object_path, properties) = match asset {
            DecodedAsset::UObject(object) => (object.object_path.as_str(), &object.properties),
            DecodedAsset::DataAsset(object) => (object.object_path.as_str(), &object.properties),
            _ => continue,
        };
        for record in &properties.records {
            let struct_name = record
                .type_name
                .parameters
                .first()
                .and_then(|parameter| package.resolve_name_str(parameter.name));
            if struct_name != Some("RichCurve") {
                continue;
            }
            let PropertyValue::Struct(stream) = &record.value else {
                return Err(format!(
                    "{object_path}: a rich curve that isn't a tagged struct"
                ));
            };
            let name = package.resolve_name_str(record.name).unwrap_or("?");
            let property_path =
                if record.array_index == 0 && !has_later_elements(package, properties, name) {
                    name.to_owned()
                } else {
                    format!("{name}[{}]", record.array_index)
                };
            curves.push(SavedRichCurve {
                object_path: object_path.to_owned(),
                curve: rich_curve(package, stream)
                    .map_err(|error| format!("{object_path}.{property_path}: {error}"))?,
                property_path,
            });
        }
    }
    Ok(curves)
}

fn has_later_elements(package: &Package, properties: &PropertyStream, name: &str) -> bool {
    properties
        .records
        .iter()
        .any(|record| record.array_index > 0 && package.resolve_name_str(record.name) == Some(name))
}

/// Reads one saved `FRichCurve`. Unsaved fields keep `FRealCurve`'s constructor values.
pub fn rich_curve(package: &Package, stream: &PropertyStream) -> Result<RichCurve, String> {
    let mut curve = RichCurve::default();
    for record in &stream.records {
        let name = package.resolve_name_str(record.name).unwrap_or("");
        match (name, &record.value) {
            ("DefaultValue", PropertyValue::Float(value)) => curve.default_value = *value,
            (
                "PreInfinityExtrap" | "PostInfinityExtrap",
                PropertyValue::Enum(value) | PropertyValue::Name(value),
            ) => {
                let text = package.resolve_name_str(*value).unwrap_or("");
                let member = text.rsplit("::").next().unwrap_or(text);
                let ordinal = EXTRAPOLATIONS
                    .iter()
                    .position(|candidate| *candidate == member)
                    .ok_or_else(|| format!("unknown extrapolation {text}"))?;
                if name == "PreInfinityExtrap" {
                    curve.pre_infinity_extrap = ordinal as u8;
                } else {
                    curve.post_infinity_extrap = ordinal as u8;
                }
            }
            ("PreInfinityExtrap" | "PostInfinityExtrap", PropertyValue::UInt(value)) => {
                let ordinal = u8::try_from(*value).map_err(|_| format!("extrapolation {value}"))?;
                if name == "PreInfinityExtrap" {
                    curve.pre_infinity_extrap = ordinal;
                } else {
                    curve.post_infinity_extrap = ordinal;
                }
            }
            ("Keys", PropertyValue::Array(keys)) => {
                curve.keys = keys.iter().map(key).collect::<Result<_, _>>()?;
            }
            _ => {}
        }
    }
    Ok(curve)
}

fn key(value: &PropertyValue) -> Result<RichCurveKey, String> {
    let PropertyValue::NativeStruct { fields } = value else {
        return Err("a key that isn't a native FRichCurveKey".to_owned());
    };
    let byte = |name: &str| match find(fields, name) {
        Some(PropertyValue::UInt(value)) => {
            u8::try_from(*value).map_err(|_| format!("{name} {value}"))
        }
        Some(PropertyValue::Int(value)) => {
            u8::try_from(*value).map_err(|_| format!("{name} {value}"))
        }
        _ => Err(format!("key without {name}")),
    };
    let float = |name: &str| match find(fields, name) {
        Some(PropertyValue::Float(value)) => Ok(*value),
        _ => Err(format!("key without {name}")),
    };
    Ok(RichCurveKey {
        interp_mode: byte("InterpMode")?,
        tangent_mode: byte("TangentMode")?,
        tangent_weight_mode: byte("TangentWeightMode")?,
        time: float("Time")?,
        value: float("Value")?,
        arrive_tangent: float("ArriveTangent")?,
        arrive_tangent_weight: float("ArriveTangentWeight")?,
        leave_tangent: float("LeaveTangent")?,
        leave_tangent_weight: float("LeaveTangentWeight")?,
    })
}

fn find<'a>(fields: &'a [NativeProperty], name: &str) -> Option<&'a PropertyValue> {
    fields
        .iter()
        .find(|field| field.name == name)
        .map(|field| &field.value)
}

/// One curve's samples for output.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CurveSamples {
    pub object_path: String,
    pub property_path: String,
    pub keys: usize,
    pub default_value: Option<f32>,
    pub pre_infinity_extrap: &'static str,
    pub post_infinity_extrap: &'static str,
    /// `[time, value]` pairs from `FRichCurve::Eval(time, 0)`.
    pub samples: Vec<[f32; 2]>,
}

pub fn sample(curve: &SavedRichCurve, times: &[f32]) -> CurveSamples {
    CurveSamples {
        object_path: curve.object_path.clone(),
        property_path: curve.property_path.clone(),
        keys: curve.curve.keys.len(),
        default_value: (curve.curve.default_value != f32::MAX).then_some(curve.curve.default_value),
        pre_infinity_extrap: EXTRAPOLATIONS
            .get(usize::from(curve.curve.pre_infinity_extrap))
            .copied()
            .unwrap_or("?"),
        post_infinity_extrap: EXTRAPOLATIONS
            .get(usize::from(curve.curve.post_infinity_extrap))
            .copied()
            .unwrap_or("?"),
        samples: times
            .iter()
            .map(|time| [*time, curve.curve.eval(*time, 0.0)])
            .collect(),
    }
}

/// `uasset curves`: every saved rich curve in one package, evaluated at the given times, or at
/// its own key times when none are given.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CurvesOutput {
    pub schema_version: u8,
    pub status: &'static str,
    pub path: String,
    pub curves: Vec<CurveSamples>,
    pub diagnostics: Vec<CurveDiagnostic>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CurveDiagnostic {
    pub object_path: String,
    pub message: String,
}

pub fn inspect_curves_bytes(
    path: &str,
    bytes: &[u8],
    times: Option<&[f32]>,
) -> Result<CurvesOutput, PackageError> {
    let package = Package::parse(bytes)?;
    Ok(inspect_curves_from_package(path, &package, bytes, times))
}

/// Whether a package can hold a saved rich curve, from its name map alone. A saved
/// `FRichCurve` property's tag names its struct `RichCurve`: the UE4 tag's `StructName` and the
/// UE 5.4+ complete type name's parameter are both `FName`s saved through the name map, and
/// [`saved_rich_curves`] matches nothing else (a numbered or unmapped name resolves to no
/// text). A package without that entry has no curve to find, whatever its exports decode to.
#[must_use]
pub fn package_may_have_rich_curves(package: &Package) -> bool {
    package.names.iter().any(|name| name == "RichCurve")
}

/// The exports [`inspect_curves_from_package`] decodes: every export of a package that can hold
/// a rich curve, and none of one that can't.
#[must_use]
pub fn curve_exports(package: &Package) -> Vec<usize> {
    if package_may_have_rich_curves(package) {
        (0..package.exports.len()).collect()
    } else {
        Vec::new()
    }
}

/// [`inspect_curves_bytes`] for an already parsed package. `bytes` needs to hold the header and
/// every export through the end of the last one [`curve_exports`] names.
pub fn inspect_curves_from_package(
    path: &str,
    package: &Package,
    bytes: &[u8],
    times: Option<&[f32]>,
) -> CurvesOutput {
    let context = AssetDecodeContext {
        property_filter: None,
        source: bytes,
        package,
        schemas: uasset_parser::schema::embedded_source_model(),
    };
    let mut decoder = AssetDecodeSession::new(&context);
    let mut curves = Vec::new();
    let mut diagnostics = Vec::new();
    for index in curve_exports(package) {
        let export = &package.exports[index];
        let object_path = export.object_path.to_string();
        let decoded = DecodedExports::decode_with_session(None, index, export, &mut decoder);
        if let Err(error) = &*decoded {
            diagnostics.push(CurveDiagnostic {
                object_path,
                message: error.to_string(),
            });
            continue;
        }
        let Some(asset) = decoded.into_asset() else {
            continue;
        };
        match saved_rich_curves(package, std::slice::from_ref(&asset)) {
            Ok(saved) => curves.extend(saved.iter().map(|curve| match times {
                Some(times) => sample(curve, times),
                None => {
                    let key_times: Vec<f32> = curve.curve.keys.iter().map(|key| key.time).collect();
                    sample(curve, &key_times)
                }
            })),
            Err(message) => diagnostics.push(CurveDiagnostic {
                object_path,
                message,
            }),
        }
    }
    CurvesOutput {
        schema_version: 1,
        status: if diagnostics.is_empty() {
            "complete"
        } else {
            "partial"
        },
        path: path.into(),
        curves,
        diagnostics,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sin_cos_matches_the_engine_polynomial_at_known_points() {
        let (sin, cos) = sin_cos(0.0);
        assert_eq!((sin, cos), (0.0, 1.0));
        let (sin, cos) = sin_cos(UE_HALF_PI);
        assert!((sin - 1.0).abs() < 1e-6 && cos.abs() < 1e-6);
    }

    #[test]
    fn cycle_time_counts_whole_periods() {
        assert_eq!(cycle_time(0.0, 2.0, 5.0), (1.0, 2));
        assert_eq!(cycle_time(0.0, 2.0, -1.0), (1.0, 1));
        assert_eq!(cycle_time(0.0, 2.0, -2.0), (0.0, 1));
    }
}
