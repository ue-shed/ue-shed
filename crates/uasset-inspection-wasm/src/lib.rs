//! WebAssembly adapter for the portable UAsset parser.

use std::cell::{Cell, OnceCell};
use std::collections::{BTreeSet, HashSet};
use std::io::{self, Write};

use serde::Serialize;
use uasset_inspection::blueprint::{
    BlueprintGraphProjection, is_control_rig_blueprint_package, project_blueprint_graphs,
    saved_blueprint_graph_node_paths,
};
use uasset_inspection::blueprint_text::reconcile_blueprint_text;
use uasset_inspection::decoded_exports::DecodedExports;
use uasset_inspection::gather_coverage::{DecodedTextKeys, gather_coverage};
use uasset_inspection::generic::{
    ErrorOutput, InspectionJsonError, PropertyValueOutput,
    write_inspection_json_from_package_with_schemas,
};
use uasset_inspection::level_sequence::{LevelSequenceProjection, project_level_sequence};
use uasset_inspection::projection::{
    TEXTURE2D_CLASS, TextCoverageGap, TextOccurrence, TextureRecord, project_text_export,
    project_texture_asset, text_feature_version_gap,
};
use uasset_parser::asset::{
    AssetDecodeContext, AssetErrorKind, DecodedAsset, decode_saved_blueprint_graph_node,
    supports_blueprint_graph_package_version,
};
use uasset_parser::schema::embedded_source_model;
use uasset_parser::{Package, PackageError, PackageErrorKind, PackageSummary};
use wasm_bindgen::prelude::*;

#[cfg(test)]
#[path = "../../uasset-inspection/tests/support/custom_graph.rs"]
mod custom_graph_support;

#[cfg(test)]
use uasset_parser::{archive, package, version};
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../uasset-parser/src/test_support.rs"]
mod test_support;

/// Default package size accepted by the public WASM boundary, until [`set_limits`] changes it.
///
/// JavaScript callers must enforce their limit before passing a typed array to wasm-bindgen. The
/// Rust check remains authoritative for callers that use the generated binding directly.
pub const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;

/// Default serialized result size returned by the public WASM boundary, until [`set_limits`]
/// changes it.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// Largest input or output limit [`set_limits`] accepts, leaving room in 32-bit WebAssembly memory
/// (4 GiB) for the package's decoded exports and the serialized result.
pub const LIMIT_CEILING_BYTES: usize = 512 * 1024 * 1024;

thread_local! {
    static LIMITS: Cell<(usize, usize)> = const { Cell::new((MAX_INPUT_BYTES, MAX_OUTPUT_BYTES)) };
}

fn max_input_bytes() -> usize {
    LIMITS.with(|limits| limits.get().0)
}

fn max_output_bytes() -> usize {
    LIMITS.with(|limits| limits.get().1)
}

/// Sets the input and serialized-output limits for the calls that follow, from 1 byte to
/// [`LIMIT_CEILING_BYTES`]. Returns false, and keeps the current limits, for values outside it.
#[wasm_bindgen]
pub fn set_limits(max_input_bytes: usize, max_output_bytes: usize) -> bool {
    let valid = |value: usize| (1..=LIMIT_CEILING_BYTES).contains(&value);
    if !valid(max_input_bytes) || !valid(max_output_bytes) {
        return false;
    }
    LIMITS.with(|limits| limits.set((max_input_bytes, max_output_bytes)));
    true
}

/// Maximum number of exports decoded by one WASM operation.
pub const MAX_EXPORTS: usize = 100_000;

/// Maximum number of records emitted by a compact projection.
pub const MAX_PROJECTION_ITEMS: usize = 1_000_000;

/// A package parsed once, its exports decoded on first use and kept for later operations.
///
/// Input size and the summary's export count are checked before the full parse, so a package over
/// the WASM limits is rejected without being parsed or decoded.
#[wasm_bindgen]
pub struct ParsedPackage {
    path: String,
    bytes: Vec<u8>,
    /// `None` for input over the WASM limits; every operation then reports the limit.
    package: Option<Result<Package, PackageError>>,
    decoded: OnceCell<DecodedExports>,
}

#[wasm_bindgen]
impl ParsedPackage {
    #[wasm_bindgen(constructor)]
    pub fn new(path: String, bytes: Vec<u8>) -> Self {
        let package = within_limits(&bytes).then(|| Package::parse(&bytes));
        Self {
            path,
            bytes,
            package,
            decoded: OnceCell::new(),
        }
    }

    #[wasm_bindgen(js_name = inspect)]
    pub fn inspect(&self) -> String {
        match self.admit(8) {
            Ok(package) => inspect_impl(&self.path, &self.bytes, package, self.cache(package)),
            Err(error) => error,
        }
    }

    #[wasm_bindgen(js_name = extractText)]
    pub fn extract_text(&self) -> String {
        match self.admit(1) {
            Ok(Ok(package)) => extract_text_from_package_decoded(
                &self.path,
                &self.bytes,
                package,
                Some(self.cache_for(package)),
            ),
            Ok(Err(error)) => serialize_projection_error(&self.path, error),
            Err(error) => error,
        }
    }

    #[wasm_bindgen(js_name = extractTextures)]
    pub fn extract_textures(&self) -> String {
        match self.admit(1) {
            Ok(package) => {
                extract_textures_impl(&self.path, &self.bytes, package, self.cache(package))
            }
            Err(error) => error,
        }
    }

    #[wasm_bindgen(js_name = extractLevelSequences)]
    pub fn extract_level_sequences(&self) -> String {
        match self.admit(1) {
            Ok(package) => {
                extract_level_sequences_impl(&self.path, &self.bytes, package, self.cache(package))
            }
            Err(error) => error,
        }
    }

    #[wasm_bindgen(js_name = extractBlueprints)]
    pub fn extract_blueprints(&self) -> String {
        match self.admit(1) {
            Ok(Ok(package)) => extract_blueprints_from_package_decoded(
                &self.path,
                &self.bytes,
                package,
                Some(self.cache_for(package)),
            ),
            Ok(Err(error)) => serialize_projection_error(&self.path, error),
            Err(error) => error,
        }
    }

    #[wasm_bindgen(js_name = extractAnimations)]
    pub fn extract_animations(&self) -> String {
        match self.admit(1) {
            Ok(package) => {
                extract_animations_impl(&self.path, &self.bytes, package, self.cache(package))
            }
            Err(error) => error,
        }
    }

    #[wasm_bindgen(js_name = extractAuthoringTable)]
    pub fn extract_authoring_table(&self) -> String {
        match self.admit(1) {
            Ok(package) => {
                extract_authoring_table_impl(&self.path, &self.bytes, package, self.cache(package))
            }
            Err(error) => error,
        }
    }
}

impl ParsedPackage {
    /// The parsed package, or the limit error an operation of `schema_version` reports.
    fn admit(&self, schema_version: u8) -> Result<&Result<Package, PackageError>, String> {
        if let Some(error) = input_limit_error(schema_version, &self.path, &self.bytes)
            .or_else(|| export_limit_error(schema_version, &self.path, &self.bytes))
        {
            return Err(error);
        }
        self.package.as_ref().ok_or_else(|| {
            let message = "package exceeds the WASM limits";
            if schema_version == 8 {
                serialize_generic_error(&self.path, "resource_limit", message)
            } else {
                serialize_projection_limit_error(&self.path, message)
            }
        })
    }

    fn cache(&self, package: &Result<Package, PackageError>) -> Option<&DecodedExports> {
        package.as_ref().ok().map(|package| self.cache_for(package))
    }

    fn cache_for(&self, package: &Package) -> &DecodedExports {
        self.decoded
            .get_or_init(|| DecodedExports::new(package.exports.len()))
    }
}

/// Emits the same saved-file DataTable snapshot as the native authoring operation.
#[wasm_bindgen]
pub fn extract_authoring_table(path: &str, bytes: &[u8]) -> String {
    if let Some(error) = input_limit_error(1, path, bytes) {
        return error;
    }
    if let Some(error) = export_limit_error(1, path, bytes) {
        return error;
    }
    let package = Package::parse(bytes);
    extract_authoring_table_impl(path, bytes, &package, None)
}

fn extract_authoring_table_impl(
    path: &str,
    bytes: &[u8],
    package: &Result<Package, PackageError>,
    decoded: Option<&DecodedExports>,
) -> String {
    let result = match package {
        Ok(package) => uasset_inspection::authoring::inspect_authoring_from_package(
            path, bytes, package, decoded,
        ),
        Err(error) => Err(uasset_inspection::saved_inspection::InspectionError {
            code: package_error_kind_name(error.kind()).to_owned(),
            message: error.detail().to_owned(),
            retry_safe: false,
        }),
    };
    match result {
        Ok((snapshot, partial)) => {
            let rows = match &snapshot {
                uasset_inspection::authoring::AuthoringTableSnapshot::V1(value) => {
                    &value.table.rows
                }
                uasset_inspection::authoring::AuthoringTableSnapshot::V2(value) => {
                    &value.table.rows
                }
            };
            let items = rows.iter().fold(1_usize, |count, row| {
                row.fields
                    .iter()
                    .fold(count.saturating_add(1), |count, field| {
                        count.saturating_add(authoring_value_item_count(&field.value))
                    })
            });
            if items > MAX_PROJECTION_ITEMS {
                return serialize_projection_limit_error(
                    path,
                    "authoring projection item count exceeds the WASM limit",
                );
            }
            serialize_bounded_projection(
                path,
                &AuthoringTableOutput {
                    schema_version: 1,
                    status: if partial { "partial" } else { "ok" },
                    path,
                    snapshot,
                },
            )
        }
        Err(error) => serialize_bounded_projection(
            path,
            &ProjectionErrorOutput {
                schema_version: 1,
                status: "error",
                path,
                kind: match error.code.as_str() {
                    "malformed_data" => "malformed_data",
                    "resource_limit" => "resource_limit",
                    "unsupported_version" => "unsupported_version",
                    "unsupported_capability" | "unsupported" => "unsupported_capability",
                    "unsupported_format" => "unsupported_format",
                    _ => "internal",
                },
                message: error.message,
            },
        ),
    }
}

#[derive(Serialize)]
struct AuthoringTableOutput<'a> {
    schema_version: u8,
    status: &'static str,
    path: &'a str,
    snapshot: uasset_inspection::authoring::AuthoringTableSnapshot,
}

fn authoring_value_item_count(value: &uasset_inspection::authoring::AuthoringValue) -> usize {
    use uasset_inspection::authoring::AuthoringValue;
    let children = match value {
        AuthoringValue::Array { values } | AuthoringValue::Set { values } => {
            values.iter().fold(0_usize, |count, value| {
                count.saturating_add(authoring_value_item_count(value))
            })
        }
        AuthoringValue::Map { entries } => entries.iter().fold(0_usize, |count, entry| {
            count
                .saturating_add(authoring_value_item_count(&entry.key))
                .saturating_add(authoring_value_item_count(&entry.value))
        }),
        AuthoringValue::Struct { fields } => fields.iter().fold(0_usize, |count, field| {
            count.saturating_add(authoring_value_item_count(&field.value))
        }),
        _ => 0,
    };
    1_usize.saturating_add(children)
}

/// Parses bounded package bytes and returns the native schema-versioned inspection JSON.
#[wasm_bindgen]
pub fn inspect(path: &str, bytes: &[u8]) -> String {
    if let Some(error) = input_limit_error(8, path, bytes) {
        return error;
    }
    if let Some(error) = export_limit_error(8, path, bytes) {
        return error;
    }
    let package = Package::parse(bytes);
    inspect_impl(path, bytes, &package, None)
}

fn inspect_impl(
    path: &str,
    bytes: &[u8],
    package: &Result<Package, PackageError>,
    decoded: Option<&DecodedExports>,
) -> String {
    let package = match package {
        Ok(package) => package,
        Err(error) => {
            return serialize_bounded_generic(path, &ErrorOutput::package(path.to_owned(), error));
        }
    };
    let mut writer = CappedWriter::new(max_output_bytes());
    match write_inspection_json_from_package_with_schemas(
        path,
        bytes,
        package,
        embedded_source_model(),
        decoded,
        &mut writer,
    ) {
        Ok(_) => writer.finish(),
        Err(_) if writer.exceeded() => serialize_generic_error(
            path,
            "resource_limit",
            "serialized inspection exceeds the WASM limit",
        ),
        Err(InspectionJsonError::Inspection(error)) => serialize_bounded_generic(path, &*error),
        Err(InspectionJsonError::Serialization(message)) => {
            serialize_generic_error(path, "internal", message)
        }
    }
}

/// Parses one package and emits the compact, portable Game Text projection.
#[wasm_bindgen]
pub fn extract_text(path: &str, bytes: &[u8]) -> String {
    if let Some(error) = input_limit_error(1, path, bytes) {
        return error;
    }
    match Package::parse(bytes) {
        Ok(package) => extract_text_from_package(path, bytes, &package),
        Err(error) => serialize_projection_error(path, &error),
    }
}

fn extract_text_from_package(path: &str, bytes: &[u8], package: &Package) -> String {
    extract_text_from_package_decoded(path, bytes, package, None)
}

fn extract_text_from_package_decoded(
    path: &str,
    bytes: &[u8],
    package: &Package,
    decoded: Option<&DecodedExports>,
) -> String {
    if let Some(error) = projection_export_limit(path, package.exports.len()) {
        return error;
    }
    let context = AssetDecodeContext {
        property_filter: None,
        source: bytes,
        package,
        schemas: uasset_parser::schema::embedded_source_model(),
    };
    let mut occurrences = Vec::new();
    let mut coverage_gaps = Vec::new();
    let mut diagnostics = Vec::new();
    let mut decoded_keys = DecodedTextKeys::default();
    for (index, export) in package.exports.iter().enumerate() {
        match &*DecodedExports::decode(decoded, index, export, &context) {
            Ok(Some(asset)) => {
                let projection = project_text_export(package, export, asset);
                decoded_keys.record(&projection.occurrences);
                let current_items = occurrences.len().saturating_add(coverage_gaps.len());
                let additional_items = projection
                    .occurrences
                    .len()
                    .saturating_add(projection.coverage_gaps.len());
                if exceeds_limit(current_items, additional_items, MAX_PROJECTION_ITEMS) {
                    return serialize_projection_limit_error(
                        path,
                        "text projection item count exceeds the WASM limit",
                    );
                }
                occurrences.extend(projection.occurrences);
                coverage_gaps.extend(projection.coverage_gaps);
            }
            Ok(None) => {}
            Err(error) => {
                if let Some(gap) = text_feature_version_gap(&context, export, error) {
                    if exceeds_limit(
                        occurrences.len().saturating_add(coverage_gaps.len()),
                        1,
                        MAX_PROJECTION_ITEMS,
                    ) {
                        return serialize_projection_limit_error(
                            path,
                            "text projection item count exceeds the WASM limit",
                        );
                    }
                    coverage_gaps.push(gap);
                }
                diagnostics.push(ProjectionDiagnostic {
                    object_path: export.object_path.to_string(),
                    class_path: export.class_path.as_ref().map(ToString::to_string),
                    code: asset_error_kind_name(error.kind()),
                    message: error.message().to_owned(),
                });
            }
        }
    }
    reconcile_blueprint_text(&mut occurrences);
    serialize_bounded_projection(
        path,
        &TextProjectionOutput {
            schema_version: 1,
            // Matches native uasset-io: the package's gather table decides when it can be read.
            status: match gather_coverage(bytes, package, path, &decoded_keys) {
                _ if coverage_gaps.iter().any(TextCoverageGap::is_graph_pin_gap) => "partial",
                Ok(Some(gather)) if gather.missing == 0 => "complete",
                Ok(Some(_)) => "partial",
                Ok(None) | Err(_) if !coverage_gaps.iter().any(|gap| gap.may_contain_text) => {
                    projection_status(&diagnostics)
                }
                Ok(None) | Err(_) => "partial",
            },
            path,
            occurrences,
            coverage_gaps,
            diagnostics,
        },
    )
}

/// Parses one package and emits the compact, portable Texture Audit projection.
#[wasm_bindgen]
pub fn extract_textures(path: &str, bytes: &[u8]) -> String {
    if let Some(error) = input_limit_error(1, path, bytes) {
        return error;
    }
    let package = Package::parse(bytes);
    extract_textures_impl(path, bytes, &package, None)
}

fn extract_textures_impl(
    path: &str,
    bytes: &[u8],
    package_result: &Result<Package, PackageError>,
    decoded: Option<&DecodedExports>,
) -> String {
    match package_result {
        Ok(package) => {
            if let Some(error) = projection_export_limit(path, package.exports.len()) {
                return error;
            }
            let context = AssetDecodeContext {
                property_filter: None,
                source: bytes,
                package,
                schemas: embedded_source_model(),
            };
            let mut records = Vec::new();
            let mut diagnostics = Vec::new();
            for (index, export) in package.exports.iter().enumerate() {
                if export
                    .class_path
                    .as_ref()
                    .is_none_or(|class_path| class_path.as_str() != TEXTURE2D_CLASS)
                {
                    continue;
                }
                match &*DecodedExports::decode(decoded, index, export, &context) {
                    Ok(Some(asset)) => {
                        if let Some(record) =
                            project_texture_asset(package, asset, bytes.len() as u64)
                        {
                            if records.len() >= MAX_PROJECTION_ITEMS {
                                return serialize_projection_limit_error(
                                    path,
                                    "texture projection item count exceeds the WASM limit",
                                );
                            }
                            records.push(record);
                        }
                    }
                    Ok(None) => {}
                    Err(error) => diagnostics.push(ProjectionDiagnostic {
                        object_path: export.object_path.to_string(),
                        class_path: export.class_path.as_ref().map(ToString::to_string),
                        code: asset_error_kind_name(error.kind()),
                        message: error.message().to_owned(),
                    }),
                }
            }
            serialize_bounded_projection(
                path,
                &TextureProjectionOutput {
                    schema_version: 1,
                    status: projection_status(&diagnostics),
                    path,
                    records,
                    diagnostics,
                },
            )
        }
        Err(error) => serialize_projection_error(path, error),
    }
}

/// Parses one package and emits its saved animation summaries.
#[wasm_bindgen]
pub fn extract_animations(path: &str, bytes: &[u8]) -> String {
    if let Some(error) = input_limit_error(1, path, bytes) {
        return error;
    }
    if let Some(error) = export_limit_error(1, path, bytes) {
        return error;
    }
    let package = Package::parse(bytes);
    extract_animations_impl(path, bytes, &package, None)
}

fn extract_animations_impl(
    path: &str,
    bytes: &[u8],
    package: &Result<Package, PackageError>,
    decoded: Option<&DecodedExports>,
) -> String {
    let output = match package {
        Ok(package) => uasset_inspection::animation::inspect_animation_from_package(
            path, package, bytes, decoded,
        ),
        Err(error) => return serialize_projection_error(path, error),
    };
    let items = output
        .animations
        .iter()
        .fold(output.diagnostics.len(), |count, a| {
            count
                .saturating_add(1)
                .saturating_add(a.bone_tracks.len())
                .saturating_add(a.curves.len())
                .saturating_add(a.notifies.len())
                .saturating_add(a.coverage_gaps.len())
        });
    if items > MAX_PROJECTION_ITEMS {
        return serialize_projection_limit_error(
            path,
            "animation projection item count exceeds the WASM limit",
        );
    }
    serialize_bounded_projection(path, &output)
}

/// Parses one package and emits the compact, portable Level Sequence projection.
#[wasm_bindgen]
pub fn extract_level_sequences(path: &str, bytes: &[u8]) -> String {
    if let Some(error) = input_limit_error(1, path, bytes) {
        return error;
    }
    let package = Package::parse(bytes);
    extract_level_sequences_impl(path, bytes, &package, None)
}

fn extract_level_sequences_impl(
    path: &str,
    bytes: &[u8],
    package_result: &Result<Package, PackageError>,
    decoded: Option<&DecodedExports>,
) -> String {
    match package_result {
        Ok(package) => {
            if let Some(error) = projection_export_limit(path, package.exports.len()) {
                return error;
            }
            let context = AssetDecodeContext {
                property_filter: None,
                source: bytes,
                package,
                schemas: embedded_source_model(),
            };
            let mut assets = Vec::new();
            let mut diagnostics = Vec::new();
            for (index, export) in package.exports.iter().enumerate() {
                let decoded = DecodedExports::decode(decoded, index, export, &context);
                if let Err(error) = &*decoded {
                    diagnostics.push(ProjectionDiagnostic {
                        object_path: export.object_path.to_string(),
                        class_path: export.class_path.as_ref().map(ToString::to_string),
                        code: asset_error_kind_name(error.kind()),
                        message: error.message().to_owned(),
                    });
                } else if let Some(asset) = decoded.into_asset() {
                    assets.push(asset);
                }
            }
            let sequences: Vec<_> = project_level_sequence(package, &assets)
                .into_iter()
                .collect();
            let item_count = sequences
                .iter()
                .map(level_sequence_item_count)
                .sum::<usize>();
            if item_count > MAX_PROJECTION_ITEMS {
                return serialize_projection_limit_error(
                    path,
                    "Level Sequence projection item count exceeds the WASM limit",
                );
            }
            serialize_bounded_projection(
                path,
                &LevelSequenceProjectionOutput {
                    schema_version: 1,
                    status: projection_status(&diagnostics),
                    path,
                    sequences,
                    diagnostics,
                },
            )
        }
        Err(error) => serialize_projection_error(path, error),
    }
}

/// Parses one package and emits the compact, portable Blueprint graph projection.
#[wasm_bindgen]
pub fn extract_blueprints(path: &str, bytes: &[u8]) -> String {
    if let Some(error) = input_limit_error(1, path, bytes) {
        return error;
    }
    match Package::parse(bytes) {
        Ok(package) => extract_blueprints_from_package(path, bytes, &package),
        Err(error) => serialize_projection_error(path, &error),
    }
}

fn extract_blueprints_from_package(path: &str, bytes: &[u8], package: &Package) -> String {
    extract_blueprints_from_package_decoded(path, bytes, package, None)
}

fn extract_blueprints_from_package_decoded(
    path: &str,
    bytes: &[u8],
    package: &Package,
    decoded: Option<&DecodedExports>,
) -> String {
    if let Some(error) = projection_export_limit(path, package.exports.len()) {
        return error;
    }
    if !supports_blueprint_graph_package_version(&package.summary.versions) {
        return serialize_projection_error_kind(
            path,
            "unsupported_version",
            format!(
                "Blueprint graph inspection supports UE 5.7-loadable saved package revisions; {path} uses UE4 {}, UE5 {}",
                package.summary.versions.ue4, package.summary.versions.ue5
            ),
        );
    }
    if is_control_rig_blueprint_package(package) {
        return serialize_projection_error_kind(
            path,
            "unsupported_capability",
            format!(
                "Control Rig Blueprint {path} uses the separate RigVM graph model, which is not supported by the saved Blueprint graph projection"
            ),
        );
    }
    let context = AssetDecodeContext {
        property_filter: None,
        source: bytes,
        package,
        schemas: uasset_parser::schema::embedded_source_model(),
    };
    let mut assets = Vec::new();
    let mut pending_errors = Vec::new();
    for (index, export) in package.exports.iter().enumerate() {
        let decoded = DecodedExports::decode(decoded, index, export, &context);
        if let Err(error) = &*decoded {
            pending_errors.push((
                export.object_path.to_string(),
                export.class_path.as_ref().map(ToString::to_string),
                error.kind(),
                error.message().to_owned(),
            ));
        } else if let Some(asset) = decoded.into_asset() {
            assets.push(asset);
        }
    }
    // Ordered, so that the same package always gives the same diagnostics.
    let node_paths: BTreeSet<_> = saved_blueprint_graph_node_paths(package, &assets)
        .into_iter()
        .collect();
    let mut decoded_node_paths: HashSet<_> = assets
        .iter()
        .filter_map(|asset| match asset {
            DecodedAsset::BlueprintGraphNode(node) => Some(node.object_path.to_string()),
            _ => None,
        })
        .collect();
    let mut diagnostics = Vec::new();
    for node_path in &node_paths {
        if decoded_node_paths.contains(node_path) {
            continue;
        }
        let Some(export) = package
            .exports
            .iter()
            .find(|export| export.object_path.as_str() == node_path)
        else {
            continue;
        };
        match decode_saved_blueprint_graph_node(export, &context) {
            Ok(node) => {
                decoded_node_paths.insert(node_path.clone());
                assets.push(DecodedAsset::BlueprintGraphNode(node));
            }
            Err(error) => diagnostics.push(ProjectionDiagnostic {
                object_path: node_path.clone(),
                class_path: export.class_path.as_ref().map(ToString::to_string),
                code: asset_error_kind_name(error.kind()),
                message: error.message().to_owned(),
            }),
        }
    }
    diagnostics.extend(pending_errors.into_iter().filter_map(
        |(object_path, class_path, kind, message)| {
            (!node_paths.contains(&object_path)
                && class_path.as_deref().is_some_and(is_graph_class_candidate))
            .then(|| ProjectionDiagnostic {
                object_path,
                class_path,
                code: asset_error_kind_name(kind),
                message,
            })
        },
    ));
    let blueprints: Vec<_> = project_blueprint_graphs(package, &assets)
        .into_iter()
        .collect();
    let item_count = blueprints
        .iter()
        .map(blueprint_graph_item_count)
        .sum::<usize>();
    if item_count > MAX_PROJECTION_ITEMS {
        return serialize_projection_limit_error(
            path,
            "Blueprint graph projection item count exceeds the WASM limit",
        );
    }
    let status = if diagnostics.is_empty()
        && blueprints
            .iter()
            .all(|blueprint| blueprint.coverage_gaps.is_empty())
    {
        "ok"
    } else {
        "partial"
    };
    serialize_bounded_projection(
        path,
        &BlueprintGraphProjectionOutput {
            schema_version: 1,
            status,
            path,
            blueprints,
            diagnostics,
        },
    )
}

fn is_graph_class_candidate(class_path: &str) -> bool {
    class_path.rsplit('.').next().is_some_and(|class_name| {
        class_name == "EdGraph" || (class_name.ends_with("Graph") && !class_name.contains("Node"))
    })
}

/// Returns the parser/binding package version.
#[wasm_bindgen]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Returns the limits enforced by this binding and its JavaScript assembly package.
#[wasm_bindgen]
pub fn limits() -> String {
    serde_json::json!({
        "max_input_bytes": max_input_bytes(),
        "max_output_bytes": max_output_bytes(),
        "limit_ceiling_bytes": LIMIT_CEILING_BYTES,
        "max_exports": MAX_EXPORTS,
        "max_projection_items": MAX_PROJECTION_ITEMS,
    })
    .to_string()
}

#[derive(Serialize)]
struct TextProjectionOutput<'a> {
    schema_version: u32,
    status: &'static str,
    path: &'a str,
    occurrences: Vec<TextOccurrence>,
    coverage_gaps: Vec<TextCoverageGap>,
    diagnostics: Vec<ProjectionDiagnostic>,
}

#[derive(Serialize)]
struct TextureProjectionOutput<'a> {
    schema_version: u32,
    status: &'static str,
    path: &'a str,
    records: Vec<TextureRecord>,
    diagnostics: Vec<ProjectionDiagnostic>,
}

#[derive(Serialize)]
struct LevelSequenceProjectionOutput<'a> {
    schema_version: u32,
    status: &'static str,
    path: &'a str,
    sequences: Vec<LevelSequenceProjection>,
    diagnostics: Vec<ProjectionDiagnostic>,
}

#[derive(Serialize)]
struct BlueprintGraphProjectionOutput<'a> {
    schema_version: u32,
    status: &'static str,
    path: &'a str,
    blueprints: Vec<BlueprintGraphProjection>,
    diagnostics: Vec<ProjectionDiagnostic>,
}

fn native_item_count(value: &PropertyValueOutput) -> usize {
    let children = match value {
        PropertyValueOutput::NativeStruct { fields } => {
            fields.iter().fold(0_usize, |count, field| {
                count.saturating_add(native_item_count(&field.value))
            })
        }
        PropertyValueOutput::Array { values } | PropertyValueOutput::Set { values } => {
            values.iter().fold(0_usize, |count, value| {
                count.saturating_add(native_item_count(value))
            })
        }
        PropertyValueOutput::Struct { properties } => {
            properties.iter().fold(0_usize, |count, property| {
                count.saturating_add(native_item_count(&property.value))
            })
        }
        PropertyValueOutput::Map { entries } => entries.iter().fold(0_usize, |count, entry| {
            count
                .saturating_add(native_item_count(&entry.key))
                .saturating_add(native_item_count(&entry.value))
        }),
        PropertyValueOutput::InstancedStruct { value, .. } => {
            value.as_deref().map_or(0, native_item_count)
        }
        _ => 0,
    };
    1_usize.saturating_add(children)
}

fn blueprint_graph_item_count(blueprint: &BlueprintGraphProjection) -> usize {
    1_usize
        .saturating_add(blueprint.definition.variables.as_ref().map_or(0, |v| {
            v.iter().fold(0_usize, |count, variable| {
                count
                    .saturating_add(1)
                    .saturating_add(variable.properties.len())
            })
        }))
        .saturating_add(blueprint.definition.default_object.as_ref().map_or(0, |v| {
            v.properties
                .len()
                .saturating_add(v.native_data.as_deref().map_or(0, native_item_count))
        }))
        .saturating_add(
            blueprint
                .definition
                .construction_script
                .as_ref()
                .map_or(0, |v| {
                    v.root_nodes.as_ref().map_or(0, Vec::len).saturating_add(
                        v.nodes
                            .iter()
                            .map(|n| {
                                1_usize
                                    .saturating_add(n.children.as_ref().map_or(0, Vec::len))
                                    .saturating_add(n.template.as_ref().map_or(0, |v| {
                                        v.properties.len().saturating_add(
                                            v.native_data.as_deref().map_or(0, native_item_count),
                                        )
                                    }))
                            })
                            .sum::<usize>(),
                    )
                }),
        )
        .saturating_add(blueprint.coverage_gaps.len())
        .saturating_add(
            blueprint
                .graphs
                .iter()
                .map(|graph| {
                    1_usize.saturating_add(graph.links.len()).saturating_add(
                        graph
                            .nodes
                            .iter()
                            .map(|node| 1_usize.saturating_add(node.pins.len()))
                            .sum::<usize>(),
                    )
                })
                .sum::<usize>(),
        )
}

fn level_sequence_item_count(sequence: &LevelSequenceProjection) -> usize {
    let binding_tracks = sequence.bindings.iter().flat_map(|binding| &binding.tracks);
    let tracks = binding_tracks.chain(&sequence.root_tracks);
    1_usize
        .saturating_add(sequence.bindings.len())
        .saturating_add(sequence.references.len())
        .saturating_add(sequence.reference_coverage_gaps.len())
        .saturating_add(sequence.coverage_gaps.len())
        .saturating_add(
            tracks
                .map(|track| {
                    1_usize.saturating_add(
                        track
                            .sections
                            .iter()
                            .map(|section| {
                                1_usize
                                    .saturating_add(section.text_keys.len())
                                    .saturating_add(section.numeric_channels.iter().fold(
                                        0_usize,
                                        |count, channel| {
                                            count
                                                .saturating_add(1)
                                                .saturating_add(channel.keys.len())
                                        },
                                    ))
                                    .saturating_add(section.discrete_channels.iter().fold(
                                        0_usize,
                                        |count, channel| {
                                            count
                                                .saturating_add(1)
                                                .saturating_add(channel.key_count())
                                        },
                                    ))
                                    .saturating_add(section.value_channels.iter().fold(
                                        0_usize,
                                        |count, channel| {
                                            count
                                                .saturating_add(1)
                                                .saturating_add(channel.key_count())
                                        },
                                    ))
                                    .saturating_add(usize::from(section.camera_cut.is_some()))
                                    .saturating_add(
                                        section.settings.blend_type.as_ref().map_or(0, Vec::len),
                                    )
                                    .saturating_add(
                                        section.settings.easing.as_ref().map_or(0, Vec::len),
                                    )
                                    .saturating_add(usize::from(section.sequence_path.is_some()))
                            })
                            .sum::<usize>(),
                    )
                })
                .sum::<usize>(),
        )
}

#[derive(Serialize)]
struct ProjectionDiagnostic {
    object_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    class_path: Option<String>,
    code: &'static str,
    message: String,
}

#[derive(Serialize)]
struct ProjectionErrorOutput<'a> {
    schema_version: u32,
    status: &'static str,
    path: &'a str,
    kind: &'static str,
    message: String,
}

#[derive(Serialize)]
struct GenericErrorOutput<'a> {
    schema_version: u8,
    status: &'static str,
    path: &'a str,
    kind: &'static str,
    message: String,
    field: Option<String>,
    offset: Option<u64>,
}

fn projection_status(diagnostics: &[ProjectionDiagnostic]) -> &'static str {
    if diagnostics.is_empty() {
        "complete"
    } else {
        "partial"
    }
}

fn asset_error_kind_name(kind: AssetErrorKind) -> &'static str {
    match kind {
        AssetErrorKind::MalformedData => "malformed_data",
        AssetErrorKind::ResourceLimit => "resource_limit",
        AssetErrorKind::UnsupportedFormat => "unsupported_format",
        AssetErrorKind::UnsupportedVersion => "unsupported_version",
        AssetErrorKind::UnsupportedCapability => "unsupported_capability",
    }
}

fn package_error_kind_name(kind: PackageErrorKind) -> &'static str {
    match kind {
        PackageErrorKind::MalformedData => "malformed_data",
        PackageErrorKind::ResourceLimit => "resource_limit",
        PackageErrorKind::UnsupportedFormat => "unsupported_format",
        PackageErrorKind::UnsupportedVersion => "unsupported_version",
        PackageErrorKind::UnsupportedCapability => "unsupported_capability",
    }
}

fn serialize_bounded_projection(path: &str, value: &impl Serialize) -> String {
    match serialize_with_limit(value, max_output_bytes()) {
        Ok(output) => output,
        Err(SerializationFailure::LimitExceeded) => {
            serialize_projection_limit_error(path, "serialized projection exceeds the WASM limit")
        }
        Err(SerializationFailure::Internal(message)) => {
            serialize_projection_error_kind(path, "internal", message)
        }
    }
}

fn serialize_projection_error(path: &str, error: &PackageError) -> String {
    serialize_projection_error_kind(path, package_error_kind_name(error.kind()), error.detail())
}

fn serialize_projection_error_kind(
    path: &str,
    kind: &'static str,
    message: impl Into<String>,
) -> String {
    let output = ProjectionErrorOutput {
        schema_version: 1,
        status: "error",
        path,
        kind,
        message: message.into(),
    };
    serialize_with_limit(&output, max_output_bytes()).unwrap_or_else(|failure| match failure {
        SerializationFailure::LimitExceeded => PROJECTION_OUTPUT_LIMIT_ERROR.to_owned(),
        SerializationFailure::Internal(_) => PROJECTION_INTERNAL_ERROR.to_owned(),
    })
}

fn serialize_projection_limit_error(path: &str, message: &str) -> String {
    serialize_projection_error_kind(path, "resource_limit", message)
}

fn serialize_generic_error(path: &str, kind: &'static str, message: impl Into<String>) -> String {
    let output = GenericErrorOutput {
        schema_version: 8,
        status: "error",
        path,
        kind,
        message: message.into(),
        field: None,
        offset: None,
    };
    serialize_with_limit(&output, max_output_bytes()).unwrap_or_else(|failure| match failure {
        SerializationFailure::LimitExceeded => GENERIC_OUTPUT_LIMIT_ERROR.to_owned(),
        SerializationFailure::Internal(_) => GENERIC_INTERNAL_ERROR.to_owned(),
    })
}

fn serialize_bounded_generic(path: &str, value: &impl Serialize) -> String {
    match serialize_with_limit(value, max_output_bytes()) {
        Ok(output) => output,
        Err(SerializationFailure::LimitExceeded) => serialize_generic_error(
            path,
            "resource_limit",
            "serialized inspection exceeds the WASM limit",
        ),
        Err(SerializationFailure::Internal(message)) => {
            serialize_generic_error(path, "internal", message)
        }
    }
}

const GENERIC_OUTPUT_LIMIT_ERROR: &str = concat!(
    r#"{"schema_version":8,"status":"error","path":"","kind":"resource_limit","message":""#,
    r#"serialized inspection exceeds the WASM limit","field":null,"offset":null}"#
);
const GENERIC_INTERNAL_ERROR: &str = concat!(
    r#"{"schema_version":8,"status":"error","path":"","kind":"internal","message":""#,
    r#"inspection serialization failed","field":null,"offset":null}"#
);
const PROJECTION_OUTPUT_LIMIT_ERROR: &str = concat!(
    r#"{"schema_version":1,"status":"error","path":"","kind":"resource_limit","message":""#,
    r#"serialized projection exceeds the WASM limit"}"#
);
const PROJECTION_INTERNAL_ERROR: &str = concat!(
    r#"{"schema_version":1,"status":"error","path":"","kind":"internal","message":""#,
    r#"projection serialization failed"}"#
);

#[derive(Debug, Eq, PartialEq)]
enum SerializationFailure {
    LimitExceeded,
    Internal(String),
}

struct CappedWriter {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl CappedWriter {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
            exceeded: false,
        }
    }

    #[expect(
        clippy::expect_used,
        reason = "only serde_json writes into this private buffer, producing valid UTF-8"
    )]
    fn finish(self) -> String {
        String::from_utf8(self.bytes).expect("serde_json writes valid UTF-8")
    }

    fn exceeded(&self) -> bool {
        self.exceeded
    }
}

impl Write for CappedWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.write_all(buffer).map(|()| buffer.len())
    }

    fn write_all(&mut self, buffer: &[u8]) -> io::Result<()> {
        if buffer.len() > self.limit.saturating_sub(self.bytes.len()) {
            self.exceeded = true;
            return Err(io::Error::other("serialized output exceeds the WASM limit"));
        }
        self.bytes.extend_from_slice(buffer);
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn serialize_with_limit(
    value: &impl Serialize,
    limit: usize,
) -> Result<String, SerializationFailure> {
    let mut writer = CappedWriter::new(limit);
    if let Err(error) = serde_json::to_writer(&mut writer, value) {
        return if writer.exceeded {
            Err(SerializationFailure::LimitExceeded)
        } else {
            Err(SerializationFailure::Internal(error.to_string()))
        };
    }
    Ok(writer.finish())
}

fn input_limit_error(schema_version: u8, path: &str, bytes: &[u8]) -> Option<String> {
    let limit = max_input_bytes();
    (bytes.len() > limit).then(|| {
        let message = format!(
            "input size {} exceeds the WASM limit of {} bytes",
            bytes.len(),
            limit
        );
        if schema_version == 8 {
            serialize_generic_error(path, "resource_limit", message)
        } else {
            serialize_projection_limit_error(path, &message)
        }
    })
}

fn summary_export_count(bytes: &[u8]) -> Option<u64> {
    PackageSummary::parse(bytes)
        .ok()
        .map(|summary| u64::from(summary.exports.count))
}

/// Whether input is within the size and export-count limits checked before a full parse.
fn within_limits(bytes: &[u8]) -> bool {
    bytes.len() <= max_input_bytes()
        && summary_export_count(bytes).is_none_or(|count| count <= MAX_EXPORTS as u64)
}

fn export_limit_error(schema_version: u8, path: &str, bytes: &[u8]) -> Option<String> {
    let count = summary_export_count(bytes)?;
    (count > MAX_EXPORTS as u64).then(|| {
        let message = format!("export count {count} exceeds the WASM limit of {MAX_EXPORTS}");
        if schema_version == 8 {
            serialize_generic_error(path, "resource_limit", message)
        } else {
            serialize_projection_limit_error(path, &message)
        }
    })
}

fn projection_export_limit(path: &str, export_count: usize) -> Option<String> {
    (export_count > MAX_EXPORTS).then(|| {
        serialize_projection_limit_error(
            path,
            &format!("export count {export_count} exceeds the WASM limit of {MAX_EXPORTS}"),
        )
    })
}

fn exceeds_limit(current: usize, additional: usize, limit: usize) -> bool {
    current > limit || additional > limit.saturating_sub(current)
}

#[cfg(test)]
mod tests {
    #[test]
    fn compiled_literals_join_pins_only_when_the_pin_is_readable() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unreal-project");
        for relative in [
            "Content/Fixture/GameTextActions/Slice2/BP_IdentityLiterals.uasset",
            "FixtureExpected/game-text-actions/ue5.8-saved/BP_IdentityLiterals.uasset",
        ] {
            let original = std::fs::read(root.join(relative)).unwrap();
            let package = uasset_parser::Package::parse(&original).unwrap();
            let context = uasset_parser::asset::AssetDecodeContext {
                property_filter: None,
                source: &original,
                package: &package,
                schemas: uasset_parser::schema::embedded_source_model(),
            };
            let (export, namespace) = package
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
                    let uasset_parser::property::TextHistory::Base { namespace, .. } =
                        &pin.default_text_value.history
                    else {
                        return None;
                    };
                    Some((export, namespace.clone()))
                })
                .unwrap();
            for damaged in [false, true] {
                let mut bytes = original.clone();
                if damaged {
                    let start = export.serial_offset.get() as usize;
                    bytes[start..start + export.serial_size as usize].fill(0xff);
                }
                let output: serde_json::Value = serde_json::from_str(&super::extract_text(
                    "Content/BP_IdentityLiterals.uasset",
                    &bytes,
                ))
                .unwrap();
                let texts = output["occurrences"].as_array().unwrap();
                let compiled = texts
                    .iter()
                    .find(|text| {
                        text["source"] == "Lamp lit"
                            && text["location"]["property_path"]
                                .as_str()
                                .is_some_and(|path| path.starts_with("ScriptBytecode["))
                    })
                    .unwrap();
                assert_eq!(
                    compiled["identity"]["namespace"],
                    if damaged {
                        uasset_parser::gatherable_text::strip_package_namespace(&namespace)
                    } else {
                        &namespace
                    }
                );
                if damaged {
                    assert_eq!(output["status"], "partial");
                    assert!(
                        output["coverage_gaps"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|gap| gap["property_path"] == "Pins")
                    );
                } else {
                    let pin = texts
                        .iter()
                        .find(|text| {
                            text["source"] == "Lamp lit"
                                && text["location"]["property_path"] == "Pins[4].DefaultTextValue"
                        })
                        .unwrap();
                    assert_eq!(compiled["identity"], pin["identity"]);
                }
            }
        }
    }

    #[test]
    fn graph_pin_text_and_rejected_streams_match_native_coverage() {
        for engine in ["4.27", "5.6", "5.7", "5.8"] {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/graph-pin-text")
                .join(engine);
            let original = std::fs::read(root.join("BP_Keys.uasset")).unwrap();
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
                let output: serde_json::Value =
                    serde_json::from_str(&super::extract_text("Content/BP_Keys.uasset", &bytes))
                        .unwrap();
                let pins = output["occurrences"]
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
                    .count();
                assert_eq!(pins, if damaged { 2 } else { 3 }, "UE {engine}");
                if damaged {
                    assert_eq!(output["status"], "partial", "UE {engine}");
                    assert!(
                        output["coverage_gaps"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|gap| gap["property_path"] == "Pins")
                    );
                } else if engine != "4.27" {
                    assert_eq!(output["status"], "complete", "UE {engine}");
                }
            }
        }
    }

    use super::custom_graph_support;

    #[test]
    fn custom_graph_membership_gaps_override_complete_runtime_gather() {
        for damage in ["decoded", "rejected", "unreadable"] {
            let (bytes, package) = custom_graph_support::custom_graph_fixture(damage);
            let output: serde_json::Value = serde_json::from_str(
                &super::extract_text_from_package("Content/BP_Keys.uasset", &bytes, &package),
            )
            .unwrap();
            assert_eq!(
                output["status"],
                if damage == "decoded" {
                    "complete"
                } else {
                    "partial"
                },
                "{damage}: {output}"
            );
            assert_eq!(
                output["coverage_gaps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|gap| gap["property_path"] == "Pins"),
                damage != "decoded",
                "{damage}: {output}"
            );
        }
    }

    #[test]
    fn unreadable_blueprint_nodes_are_reported_by_path() {
        let mut bytes =
            include_bytes!("../../../fixtures/graph-pin-text/5.7/BP_Keys.uasset").to_vec();
        let package = uasset_parser::Package::parse(&bytes).unwrap();
        for export in &package.exports {
            if export.object_path.as_str().contains(".EventGraph.") {
                let offset = export.serial_offset.get() as usize;
                bytes[offset..offset + export.serial_size as usize].fill(0xff);
            }
        }
        let first = super::extract_blueprints("Content/BP_Keys.uasset", &bytes);
        let output: serde_json::Value = serde_json::from_str(&first).unwrap();
        let paths: Vec<_> = output["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|diagnostic| diagnostic["object_path"].as_str().unwrap())
            .collect();
        assert!(paths.len() > 3, "{output}");
        assert!(paths.is_sorted(), "{paths:?}");
        assert_eq!(
            first,
            super::extract_blueprints("Content/BP_Keys.uasset", &bytes)
        );
    }

    #[test]
    fn synthetic_legacy_text_matches_the_native_projection_at_the_wasm_adapter() {
        for ue5 in [0, 1000, 1009, 1010, 1011] {
            let (bytes, package) = crate::test_support::legacy_text_package(ue5);
            let context = uasset_parser::asset::AssetDecodeContext {
                property_filter: None,
                source: &bytes,
                package: &package,
                schemas: uasset_parser::schema::embedded_source_model(),
            };
            let asset = uasset_parser::asset::decode_export(&package.exports[0], &context)
                .unwrap()
                .unwrap();
            let native = uasset_inspection::projection::project_text_asset(&package, &asset);
            assert_eq!(native.occurrences.len(), 1);
            assert_eq!(native.coverage_gaps.len(), 4);
            let wasm: serde_json::Value = serde_json::from_str(&super::extract_text_from_package(
                "legacy.uasset",
                &bytes,
                &package,
            ))
            .unwrap();
            // This synthetic package has a readable, empty gather table: its four non-pin
            // property gaps do not hide any runtime gathered text.
            assert_eq!(wasm["status"], "complete");
            assert_eq!(
                wasm["occurrences"],
                serde_json::to_value(&native.occurrences).unwrap()
            );
            assert_eq!(
                wasm["coverage_gaps"],
                serde_json::to_value(&native.coverage_gaps).unwrap()
            );
            assert_eq!(wasm["diagnostics"], serde_json::json!([]));
        }
    }

    use serde_json::Value;
    use uasset_parser::Package;
    use uasset_parser::package::ObjectPath;

    use super::{
        LIMIT_CEILING_BYTES, MAX_EXPORTS, MAX_INPUT_BYTES, MAX_OUTPUT_BYTES, MAX_PROJECTION_ITEMS,
        SerializationFailure, exceeds_limit, extract_blueprints, extract_blueprints_from_package,
        extract_text_from_package, inspect, limits, projection_export_limit, serialize_with_limit,
        set_limits,
    };

    const BLUEPRINT_FIXTURE: &[u8] = include_bytes!(
        "../../../fixtures/unreal-project/Content/Fixture/Blueprints/BP_GraphFixture.uasset"
    );

    #[test]
    fn authoring_envelope_preserves_the_portable_snapshot() {
        let bytes = include_bytes!(
            "../../../fixtures/unreal-project/Content/Fixture/Authoring/DT_Scalars.uasset"
        );
        let output: Value =
            serde_json::from_str(&super::extract_authoring_table("DT.uasset", bytes))
                .expect("authoring envelope");
        let (snapshot, partial) =
            uasset_inspection::authoring::inspect_authoring_bytes("DT.uasset", bytes)
                .expect("portable authoring projection");
        assert_eq!(output["schema_version"], 1);
        assert_eq!(output["status"], if partial { "partial" } else { "ok" });
        assert_eq!(
            output["snapshot"],
            serde_json::to_value(snapshot).expect("snapshot JSON")
        );
    }

    #[test]
    fn authoring_rejects_non_tables_malformed_bytes_and_oversized_input() {
        for (bytes, kind) in [
            (BLUEPRINT_FIXTURE, "unsupported_capability"),
            (&[0_u8, 1, 2, 3][..], "unsupported_format"),
        ] {
            let output: Value =
                serde_json::from_str(&super::extract_authoring_table("Other.uasset", bytes))
                    .expect("authoring error JSON");
            assert_eq!(output["schema_version"], 1);
            assert_eq!(output["status"], "error");
            assert_eq!(output["kind"], kind);
        }
        let output: Value = serde_json::from_str(&super::extract_authoring_table(
            "Large.uasset",
            &vec![0; MAX_INPUT_BYTES + 1],
        ))
        .expect("authoring limit JSON");
        assert_eq!(output["kind"], "resource_limit");
    }

    #[test]
    fn discrete_channels_and_keys_count_toward_the_projection_limit() {
        let bytes = include_bytes!(
            "../../../fixtures/unreal-project/Content/Fixture/ParserNative/LS_Discrete.uasset"
        );
        let output: Value =
            serde_json::from_str(&super::extract_level_sequences("LS_Discrete.uasset", bytes))
                .unwrap();
        let mut sequence: super::LevelSequenceProjection =
            serde_json::from_value(output["sequences"][0].clone()).unwrap();
        let count = super::level_sequence_item_count(&sequence);
        for track in &mut sequence.root_tracks {
            for section in &mut track.sections {
                section.discrete_channels.clear();
            }
        }
        assert_eq!(count - super::level_sequence_item_count(&sequence), 7 + 18);
    }

    #[test]
    fn saved_channels_defaults_and_component_properties_consume_projection_budget() {
        let bytes = include_bytes!(
            "../../../fixtures/unreal-project/Content/Fixture/ParserNative/LS_SavedDetails.uasset"
        );
        let output: Value =
            serde_json::from_str(&super::extract_level_sequences("saved.uasset", bytes)).unwrap();
        let mut sequence: super::LevelSequenceProjection =
            serde_json::from_value(output["sequences"][0].clone()).unwrap();
        let count = super::level_sequence_item_count(&sequence);
        for track in &mut sequence.root_tracks {
            for section in &mut track.sections {
                section.value_channels.clear();
                section.camera_cut = None;
            }
        }
        assert_eq!(
            count - super::level_sequence_item_count(&sequence),
            3 + 6 + 3
        );
        assert!(exceeds_limit(0, count, count - 1));
        let bytes = include_bytes!(
            "../../../fixtures/unreal-project/Content/Fixture/Blueprints/BP_ReviewFixture.uasset"
        );
        let output: Value =
            serde_json::from_str(&super::extract_blueprints("review.uasset", bytes)).unwrap();
        let mut blueprint: super::BlueprintGraphProjection =
            serde_json::from_value(output["blueprints"][0].clone()).unwrap();
        let count = super::blueprint_graph_item_count(&blueprint);
        blueprint.definition.variables = None;
        blueprint.definition.default_object = None;
        blueprint.definition.construction_script = None;
        assert!(count - super::blueprint_graph_item_count(&blueprint) > 6 + 3);
        assert!(exceeds_limit(0, count, count - 1));
    }

    #[test]
    fn native_member_arrays_count_toward_the_blueprint_budget() {
        let output: Value = serde_json::from_str(&super::extract_blueprints(
            "graph.uasset",
            BLUEPRINT_FIXTURE,
        ))
        .unwrap();
        let mut blueprint: super::BlueprintGraphProjection =
            serde_json::from_value(output["blueprints"][0].clone()).unwrap();
        let count = super::blueprint_graph_item_count(&blueprint);
        let template = blueprint
            .definition
            .construction_script
            .as_mut()
            .unwrap()
            .nodes[0]
            .template
            .as_mut()
            .unwrap();
        template.native_data = Some(Box::new(super::PropertyValueOutput::Array {
            values: vec![
                super::PropertyValueOutput::Bool { value: false };
                super::MAX_PROJECTION_ITEMS
            ],
        }));
        assert!(super::blueprint_graph_item_count(&blueprint) > super::MAX_PROJECTION_ITEMS);
        assert!(super::blueprint_graph_item_count(&blueprint) > count);
    }

    #[test]
    fn projects_the_real_blueprint_fixture_through_the_wasm_boundary() {
        let output = extract_blueprints("BP_GraphFixture.uasset", BLUEPRINT_FIXTURE);
        let value: Value = serde_json::from_str(&output).expect("Blueprint projection is JSON");

        assert_eq!(value["status"], "ok");
        let blueprint = &value["blueprints"][0];
        assert_eq!(blueprint["coverage_gaps"].as_array().map(Vec::len), Some(0));
        assert!(
            blueprint["graphs"]
                .as_array()
                .is_some_and(|graphs| !graphs.is_empty())
        );
        assert!(
            blueprint["graphs"][0]["nodes"]
                .as_array()
                .is_some_and(|nodes| !nodes.is_empty())
        );
    }

    #[test]
    fn supported_blueprint_revision_keeps_text_and_graphs_complete() {
        let mut package = Package::parse(BLUEPRINT_FIXTURE).expect("parse Blueprint fixture");
        package.summary.versions.ue5 = 1016;
        let text: Value = serde_json::from_str(&extract_text_from_package(
            "BP_SupportedRevision.uasset",
            BLUEPRINT_FIXTURE,
            &package,
        ))
        .expect("text projection is JSON");
        assert_eq!(text["status"], "complete");
        assert!(text["diagnostics"].as_array().unwrap().is_empty());
        let blueprint: Value = serde_json::from_str(&extract_blueprints_from_package(
            "BP_SupportedRevision.uasset",
            BLUEPRINT_FIXTURE,
            &package,
        ))
        .expect("Blueprint projection is JSON");
        assert_eq!(blueprint["status"], "ok");
    }

    #[test]
    fn unsupported_blueprint_revision_keeps_text_available_with_named_pin_gaps() {
        let mut package = Package::parse(BLUEPRINT_FIXTURE).expect("parse Blueprint fixture");
        package.summary.versions.ue5 = i32::MAX;

        let text =
            extract_text_from_package("BP_OlderRevision.uasset", BLUEPRINT_FIXTURE, &package);
        let text: Value = serde_json::from_str(&text).expect("text projection is JSON");
        assert_eq!(text["status"], "partial");
        assert!(!text["diagnostics"].as_array().unwrap().is_empty());
        assert!(text["coverage_gaps"].as_array().unwrap().iter().any(|gap| {
            gap["property_path"] == "Pins"
                && gap["reason"] == "feature_unavailable_for_engine_version"
        }));

        let blueprint =
            extract_blueprints_from_package("BP_OlderRevision.uasset", BLUEPRINT_FIXTURE, &package);
        let blueprint: Value =
            serde_json::from_str(&blueprint).expect("Blueprint rejection is JSON");
        assert_eq!(blueprint["status"], "error");
        assert_eq!(blueprint["kind"], "unsupported_version");
    }

    #[test]
    fn keeps_control_rig_gating_off_compact_text() {
        let mut package = Package::parse(BLUEPRINT_FIXTURE).expect("parse Blueprint fixture");
        let root = package
            .exports
            .iter_mut()
            .find(|export| {
                export.class_path.as_ref().map(ObjectPath::as_str)
                    == Some("/Script/Engine.Blueprint")
            })
            .expect("Blueprint root export");
        root.class_path = Some(ObjectPath::new(
            "/Script/ControlRigDeveloper.ControlRigBlueprint",
        ));

        let text = extract_text_from_package("CR_Test.uasset", BLUEPRINT_FIXTURE, &package);
        let text: Value = serde_json::from_str(&text).expect("text projection is JSON");
        assert_ne!(text["status"], "error");
        assert_eq!(text["diagnostics"].as_array().map(Vec::len), Some(0));

        let blueprint =
            extract_blueprints_from_package("CR_Test.uasset", BLUEPRINT_FIXTURE, &package);
        let blueprint: Value =
            serde_json::from_str(&blueprint).expect("Control Rig rejection is JSON");
        assert_eq!(blueprint["status"], "error");
        assert_eq!(blueprint["kind"], "unsupported_capability");
    }

    #[test]
    fn rejects_default_oversized_input_at_the_public_boundary() {
        let bytes = vec![0; MAX_INPUT_BYTES + 1];
        let output = inspect("large.uasset", &bytes);
        let value: Value = serde_json::from_str(&output).expect("limit result is JSON");
        assert_eq!(value["schema_version"], 8);
        assert_eq!(value["status"], "error");
        assert_eq!(value["kind"], "resource_limit");
        assert_eq!(value["path"], "large.uasset");
    }

    #[test]
    fn stops_serialization_at_the_configured_byte_limit() {
        let value = serde_json::json!({ "payload": "a value larger than the cap" });
        let failure = serialize_with_limit(&value, 8).expect_err("output should hit the cap");
        assert_eq!(failure, SerializationFailure::LimitExceeded);
    }

    #[test]
    fn rejects_adapter_counts_before_accumulating_projection_items() {
        let output = projection_export_limit("many.uasset", MAX_EXPORTS + 1)
            .expect("export count should hit the adapter cap");
        let value: Value = serde_json::from_str(&output).expect("limit result is JSON");
        assert_eq!(value["kind"], "resource_limit");
        assert!(exceeds_limit(
            MAX_PROJECTION_ITEMS - 1,
            2,
            MAX_PROJECTION_ITEMS
        ));
    }

    #[test]
    fn parsed_package_matches_free_functions_for_all_fixtures() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        let mut files = Vec::new();
        let mut stack = vec![root];
        while let Some(directory) = stack.pop() {
            for entry in std::fs::read_dir(&directory).expect("fixture directory") {
                let path = entry.expect("fixture entry").path();
                if path.is_dir() {
                    stack.push(path);
                } else if path
                    .extension()
                    .is_some_and(|extension| extension == "uasset" || extension == "umap")
                {
                    files.push(path);
                }
            }
        }
        files.sort();
        assert!(!files.is_empty(), "expected fixture packages");
        for file in &files {
            let bytes = std::fs::read(file).expect("fixture bytes");
            let path = file.to_string_lossy().into_owned();
            // Worker order on one handle.
            let handle = super::ParsedPackage::new(path.clone(), bytes.clone());
            assert_eq!(
                handle.inspect(),
                super::inspect(&path, &bytes),
                "{path} inspect"
            );
            assert_eq!(
                handle.extract_authoring_table(),
                super::extract_authoring_table(&path, &bytes),
                "{path} authoring"
            );
            assert_eq!(
                handle.extract_level_sequences(),
                super::extract_level_sequences(&path, &bytes),
                "{path} level sequences"
            );
            assert_eq!(
                handle.extract_blueprints(),
                super::extract_blueprints(&path, &bytes),
                "{path} blueprints"
            );
            // Every method on a fresh handle.
            assert_eq!(
                super::ParsedPackage::new(path.clone(), bytes.clone()).inspect(),
                super::inspect(&path, &bytes),
                "{path} fresh inspect"
            );
            assert_eq!(
                super::ParsedPackage::new(path.clone(), bytes.clone()).extract_text(),
                super::extract_text(&path, &bytes),
                "{path} fresh text"
            );
            assert_eq!(
                super::ParsedPackage::new(path.clone(), bytes.clone()).extract_textures(),
                super::extract_textures(&path, &bytes),
                "{path} fresh textures"
            );
            assert_eq!(
                super::ParsedPackage::new(path.clone(), bytes.clone()).extract_authoring_table(),
                super::extract_authoring_table(&path, &bytes),
                "{path} fresh authoring"
            );
            assert_eq!(
                super::ParsedPackage::new(path.clone(), bytes.clone()).extract_level_sequences(),
                super::extract_level_sequences(&path, &bytes),
                "{path} fresh level sequences"
            );
            assert_eq!(
                super::ParsedPackage::new(path.clone(), bytes.clone()).extract_blueprints(),
                super::extract_blueprints(&path, &bytes),
                "{path} fresh blueprints"
            );
            assert_eq!(
                super::ParsedPackage::new(path.clone(), bytes.clone()).extract_animations(),
                super::extract_animations(&path, &bytes),
                "{path} fresh animations"
            );
        }
    }

    #[test]
    fn parsed_package_matches_free_functions_for_malformed_input() {
        for bytes in [vec![0_u8, 1, 2, 3], vec![0_u8; 64], Vec::new()] {
            let path = "malformed.uasset";
            let handle = super::ParsedPackage::new(path.to_owned(), bytes.clone());
            assert_eq!(handle.inspect(), super::inspect(path, &bytes));
            assert_eq!(handle.extract_text(), super::extract_text(path, &bytes));
            assert_eq!(
                handle.extract_textures(),
                super::extract_textures(path, &bytes)
            );
            assert_eq!(
                handle.extract_authoring_table(),
                super::extract_authoring_table(path, &bytes)
            );
            assert_eq!(
                handle.extract_level_sequences(),
                super::extract_level_sequences(path, &bytes)
            );
            assert_eq!(
                handle.extract_blueprints(),
                super::extract_blueprints(path, &bytes)
            );
            assert_eq!(
                handle.extract_animations(),
                super::extract_animations(path, &bytes)
            );
        }
        // Truncated valid fixture.
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../fixtures/unreal-project/Content/Fixture/Blueprints/BP_GraphFixture.uasset",
        );
        let full = std::fs::read(fixture).expect("fixture");
        let bytes = full[..full.len() / 2].to_vec();
        let path = "truncated.uasset";
        let handle = super::ParsedPackage::new(path.to_owned(), bytes.clone());
        assert_eq!(handle.inspect(), super::inspect(path, &bytes));
        assert_eq!(handle.extract_text(), super::extract_text(path, &bytes));
        assert_eq!(
            handle.extract_textures(),
            super::extract_textures(path, &bytes)
        );
        assert_eq!(
            handle.extract_authoring_table(),
            super::extract_authoring_table(path, &bytes)
        );
        assert_eq!(
            handle.extract_level_sequences(),
            super::extract_level_sequences(path, &bytes)
        );
        assert_eq!(
            handle.extract_blueprints(),
            super::extract_blueprints(path, &bytes)
        );
        assert_eq!(
            handle.extract_animations(),
            super::extract_animations(path, &bytes)
        );
    }

    #[test]
    fn handles_reject_too_many_exports_before_parsing() {
        let summary =
            uasset_parser::PackageSummary::parse(BLUEPRINT_FIXTURE).expect("fixture summary");
        let mut location = summary.exports.count.to_le_bytes().to_vec();
        let offset = u32::try_from(summary.exports.offset.get()).expect("offset fits in u32");
        location.extend_from_slice(&offset.to_le_bytes());
        let at = BLUEPRINT_FIXTURE
            .windows(location.len())
            .position(|window| window == location)
            .expect("export table location in the summary");
        let too_many = u32::try_from(MAX_EXPORTS + 1).expect("limit fits in u32");
        let mut bytes = BLUEPRINT_FIXTURE.to_vec();
        bytes[at..at + 4].copy_from_slice(&too_many.to_le_bytes());
        let patched = uasset_parser::PackageSummary::parse(&bytes).expect("patched summary");
        assert_eq!(patched.exports.count, too_many);

        let handle = super::ParsedPackage::new("many.uasset".to_owned(), bytes);
        assert!(
            handle.package.is_none(),
            "an over-limit package is not parsed"
        );
        for output in [
            handle.inspect(),
            handle.extract_text(),
            handle.extract_textures(),
            handle.extract_level_sequences(),
            handle.extract_blueprints(),
            handle.extract_animations(),
            handle.extract_authoring_table(),
        ] {
            let value: Value = serde_json::from_str(&output).expect("limit result is JSON");
            assert_eq!(value["kind"], "resource_limit", "{output}");
        }
        assert!(
            handle.decoded.get().is_none(),
            "no export cache was created"
        );
    }

    #[test]
    fn handles_decode_only_the_exports_an_operation_reads() {
        let handle =
            super::ParsedPackage::new("graph.uasset".to_owned(), BLUEPRINT_FIXTURE.to_vec());
        let value: Value =
            serde_json::from_str(&handle.extract_textures()).expect("texture result is JSON");
        assert_eq!(value["records"], serde_json::json!([]));
        let cache = handle.decoded.get().expect("export cache");
        assert_eq!(cache.decoded_count(), 0, "no export is a texture");

        handle.extract_text();
        let package = handle
            .package
            .as_ref()
            .and_then(|package| package.as_ref().ok())
            .expect("fixture parses");
        assert_eq!(cache.decoded_count(), package.exports.len());

        let texture = include_bytes!(
            "../../../fixtures/unreal-project/Content/Fixture/Audits/Textures/T_Audit_Defaults_256.uasset"
        );
        let handle = super::ParsedPackage::new("texture.uasset".to_owned(), texture.to_vec());
        let value: Value =
            serde_json::from_str(&handle.extract_textures()).expect("texture result is JSON");
        assert_eq!(value["records"].as_array().map(Vec::len), Some(1));
        let package = handle
            .package
            .as_ref()
            .and_then(|package| package.as_ref().ok())
            .expect("fixture parses");
        let textures = package
            .exports
            .iter()
            .filter(|export| {
                export
                    .class_path
                    .as_ref()
                    .is_some_and(|class_path| class_path.as_str() == super::TEXTURE2D_CLASS)
            })
            .count();
        let cache = handle.decoded.get().expect("export cache");
        assert_eq!(cache.decoded_count(), textures);
        assert!(
            textures < package.exports.len(),
            "the fixture has other exports"
        );
    }

    #[test]
    fn a_caller_can_raise_the_input_limit_up_to_the_ceiling() {
        let bytes = vec![0; MAX_INPUT_BYTES + 1];
        assert!(set_limits(MAX_INPUT_BYTES * 2, MAX_OUTPUT_BYTES));
        let value: Value = serde_json::from_str(&inspect("large.uasset", &bytes)).expect("JSON");
        // Past the size check: zeros are not a package, so parsing fails instead.
        assert_eq!(value["status"], "error");
        assert_ne!(value["kind"], "resource_limit");
        let published: Value = serde_json::from_str(&limits()).expect("limits are JSON");
        assert_eq!(published["max_input_bytes"], MAX_INPUT_BYTES * 2);
        assert_eq!(published["limit_ceiling_bytes"], LIMIT_CEILING_BYTES);

        assert!(!set_limits(0, MAX_OUTPUT_BYTES));
        assert!(!set_limits(MAX_INPUT_BYTES, LIMIT_CEILING_BYTES + 1));
        assert!(set_limits(MAX_INPUT_BYTES, MAX_OUTPUT_BYTES));
        let value: Value = serde_json::from_str(&inspect("large.uasset", &bytes)).expect("JSON");
        assert_eq!(value["kind"], "resource_limit");
    }

    #[test]
    fn publishes_the_runtime_limits() {
        let value: Value = serde_json::from_str(&limits()).expect("limits are JSON");
        assert_eq!(value["max_input_bytes"], MAX_INPUT_BYTES);
        assert_eq!(value["max_output_bytes"], 64 * 1024 * 1024);
        assert_eq!(value["max_exports"], 100_000);
        assert_eq!(value["max_projection_items"], 1_000_000);
    }
}

#[cfg(test)]
mod capped_write_all_reference_tests {
    use super::*;
    struct Reference {
        bytes: Vec<u8>,
        limit: usize,
        exceeded: bool,
    }
    impl Write for Reference {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            if b.len() > self.limit.saturating_sub(self.bytes.len()) {
                self.exceeded = true;
                return Err(io::Error::other("serialized output exceeds the WASM limit"));
            }
            self.bytes.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    fn failure<T>(r: io::Result<T>) -> Result<T, (io::ErrorKind, String)> {
        r.map_err(|e| (e.kind(), e.to_string()))
    }
    #[test]
    fn complete_writes_match_original_default_loop_at_limits_and_after_failures() {
        for limit in [0, 1, 2, 3, 7, 8, 15, 16, 32, usize::MAX] {
            for first in 0..=12 {
                for second in 0..=12 {
                    for all in [false, true] {
                        let mut a = CappedWriter::new(limit);
                        let mut b = Reference {
                            bytes: Vec::new(),
                            limit,
                            exceeded: false,
                        };
                        for n in [first, second, 0, 1] {
                            let buf = vec![b'x'; n];
                            if all {
                                assert_eq!(failure(a.write_all(&buf)), failure(b.write_all(&buf)));
                            } else {
                                assert_eq!(failure(a.write(&buf)), failure(b.write(&buf)));
                            }
                            assert_eq!(a.bytes, b.bytes);
                            assert_eq!(a.exceeded, b.exceeded);
                        }
                        assert_eq!(failure(a.flush()), failure(b.flush()));
                    }
                }
            }
        }
    }
}
