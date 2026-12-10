//! Saved static mesh component inventory: per-instance counts and painted vertex colours.
//!
//! Counts come from the native records `UStaticMeshComponent::Serialize`,
//! `UInstancedStaticMeshComponent::Serialize` and
//! `UHierarchicalInstancedStaticMeshComponent::Serialize` save after the tagged properties. The
//! vertex count of the referenced mesh isn't saved in the component's package, so the host
//! supplies it when it wants override colours checked against the mesh.
use serde::Serialize;
use std::collections::BTreeMap;
use uasset_parser::asset::{
    AssetDecodeContext, AssetDecodeSession, DecodedAsset, DecodedUObject, saved_native_class,
};
use uasset_parser::property::{NativeProperty, PropertyValue};
use uasset_parser::schema::SchemaProvider;
use uasset_parser::{Package, PackageError};

use crate::decoded_exports::DecodedExports;

const STATIC_MESH_COMPONENT_CLASS: &str = "/Script/Engine.StaticMeshComponent";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MeshComponentsOutput {
    pub schema_version: u8,
    pub status: &'static str,
    pub path: String,
    pub components: Vec<MeshComponentSummary>,
    pub diagnostics: Vec<MeshComponentDiagnostic>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MeshComponentDiagnostic {
    pub object_path: String,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshComponentKind {
    StaticMesh,
    Instanced,
    HierarchicalInstanced,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MeshComponentSummary {
    pub object_path: String,
    pub class_path: String,
    pub kind: MeshComponentKind,
    /// The `StaticMesh` property when this object saved it; an inherited mesh is not known here.
    pub static_mesh: Option<String>,
    /// Saved per-instance transforms. `None` when the component saved no per-instance data and
    /// keeps its archetype's instances, which live in another object.
    pub instance_count: Option<usize>,
    /// The saved `NumCustomDataFloats` property, when this object saved it.
    pub custom_data_floats: Option<i64>,
    /// Saved per-instance custom data values (instances times custom data floats).
    pub custom_data_values: Option<usize>,
    /// Saved cluster tree nodes of a hierarchical instanced component.
    pub cluster_nodes: Option<usize>,
    pub lods: Vec<MeshComponentLod>,
    pub findings: Vec<VertexColorFinding>,
    pub coverage_gaps: Vec<MeshComponentGap>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MeshComponentLod {
    pub index: usize,
    /// Override vertex colours saved for this LOD; `None` when the LOD saved no colour buffer.
    pub override_colors: Option<usize>,
    /// Vertex positions the editor cached when the colours were painted.
    pub painted_vertices: usize,
    /// The host-supplied vertex count of the mesh's matching LOD, when known.
    pub mesh_vertices: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VertexColorFindingKind {
    /// Override colours don't match the mesh LOD's vertex count. The editor's map check reports
    /// it, and the renderer ignores the colours when a section indexes past them.
    ColorCountDiffersFromMesh,
    /// Override colours for a LOD the mesh doesn't have; nothing renders them.
    ColorsBeyondMeshLods,
    /// The editor caches painted vertices only when their count equals the colour count, so a
    /// different count means the colours changed after the cache was taken.
    PaintedVerticesDifferFromColors,
    /// The editor discards one painted vertex as copy-paste garbage on the next save.
    SinglePaintedVertex,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VertexColorFinding {
    pub kind: VertexColorFindingKind,
    pub lod: usize,
    pub override_colors: Option<usize>,
    pub painted_vertices: usize,
    pub mesh_vertices: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshComponentGapReason {
    /// The component's native records weren't decoded (an older or unsupported layout).
    UndecodedNativeData,
    /// The component keeps its archetype's per-instance data, saved in another object.
    InheritedInstances,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MeshComponentGap {
    pub reason: MeshComponentGapReason,
}

/// Vertex counts per LOD of the static meshes the host knows, keyed by mesh object path.
pub type MeshLodVertices = BTreeMap<String, Vec<u32>>;

pub fn inspect_mesh_components_bytes(
    path: &str,
    bytes: &[u8],
    mesh_vertices: &MeshLodVertices,
) -> Result<MeshComponentsOutput, PackageError> {
    let package = Package::parse(bytes)?;
    Ok(inspect_mesh_components_from_package(
        path,
        &package,
        bytes,
        None,
        mesh_vertices,
    ))
}

/// Projects mesh components from an already parsed package, optionally sharing a cache of exports
/// decoded with the embedded source model.
pub fn inspect_mesh_components_from_package(
    path: &str,
    package: &Package,
    bytes: &[u8],
    cache: Option<&DecodedExports>,
    mesh_vertices: &MeshLodVertices,
) -> MeshComponentsOutput {
    let mut assets = Vec::new();
    let mut diagnostics = Vec::new();
    let context = AssetDecodeContext {
        property_filter: None,
        source: bytes,
        package,
        schemas: uasset_parser::schema::embedded_source_model(),
    };
    let mut decoder = AssetDecodeSession::new(&context);
    for index in mesh_component_exports(package) {
        let export = &package.exports[index];
        let decoded = DecodedExports::decode_with_session(cache, index, export, &mut decoder);
        if let Err(error) = &*decoded {
            diagnostics.push(MeshComponentDiagnostic {
                object_path: export.object_path.to_string(),
                message: error.to_string(),
            });
        } else if let Some(asset) = decoded.into_asset() {
            assets.push(asset);
        }
    }
    let components = project_mesh_components(package, &assets, mesh_vertices);
    let partial = !diagnostics.is_empty() || components.iter().any(|c| !c.coverage_gaps.is_empty());
    MeshComponentsOutput {
        schema_version: 1,
        status: if partial { "partial" } else { "complete" },
        path: path.into(),
        components,
        diagnostics,
    }
}

/// The exports [`inspect_mesh_components_from_package`] decodes, in export order, chosen from the
/// header alone: every export whose class is a `UStaticMeshComponent`, directly or through
/// Blueprint-generated classes saved in the package (the classes the native decoder reads
/// static-mesh component records for, and the only ones the projection keeps). Actors, lights,
/// landscapes and every other export are never decoded.
#[must_use]
pub fn mesh_component_exports(package: &Package) -> Vec<usize> {
    let schemas = uasset_parser::schema::embedded_source_model();
    let is_component = |class: &str| schemas.class_is_a_str(class, STATIC_MESH_COMPONENT_CLASS);
    package
        .exports
        .iter()
        .enumerate()
        .filter(|(_, export)| {
            export
                .class_path
                .as_ref()
                .is_some_and(|class| is_component(class.as_str()))
                || saved_native_class(package, export).is_some_and(is_component)
        })
        .map(|(index, _)| index)
        .collect()
}

pub fn project_mesh_components(
    package: &Package,
    assets: &[DecodedAsset],
    mesh_vertices: &MeshLodVertices,
) -> Vec<MeshComponentSummary> {
    let schemas = uasset_parser::schema::embedded_source_model();
    assets
        .iter()
        .filter_map(|asset| match asset {
            DecodedAsset::UObject(object) => Some(object),
            _ => None,
        })
        .filter_map(|object| {
            let native = native_fields(object);
            let decoded = native.is_some_and(|fields| find(fields, "LODData").is_some());
            if !decoded
                && !schemas.class_is_a_str(object.class_path.as_str(), STATIC_MESH_COMPONENT_CLASS)
            {
                return None;
            }
            Some(project(
                package,
                object,
                native.filter(|_| decoded),
                mesh_vertices,
            ))
        })
        .collect()
}

fn project(
    package: &Package,
    object: &DecodedUObject,
    native: Option<&[NativeProperty]>,
    mesh_vertices: &MeshLodVertices,
) -> MeshComponentSummary {
    let static_mesh = saved_property(package, object, "StaticMesh").and_then(|value| match value {
        PropertyValue::ObjectRef(index) => package.resolve_index_str(*index).map(str::to_owned),
        _ => None,
    });
    let custom_data_floats =
        saved_property(package, object, "NumCustomDataFloats").and_then(|value| match value {
            PropertyValue::Int(value) => Some(*value),
            _ => None,
        });
    let mut summary = MeshComponentSummary {
        object_path: object.object_path.to_string(),
        class_path: object.class_path.to_string(),
        kind: MeshComponentKind::StaticMesh,
        static_mesh,
        instance_count: None,
        custom_data_floats,
        custom_data_values: None,
        cluster_nodes: None,
        lods: Vec::new(),
        findings: Vec::new(),
        coverage_gaps: Vec::new(),
    };
    let Some(fields) = native else {
        summary.coverage_gaps.push(MeshComponentGap {
            reason: MeshComponentGapReason::UndecodedNativeData,
        });
        return summary;
    };
    if let Some(PropertyValue::Bool(saved)) = find(fields, "HasSkipSerializationPropertiesData") {
        summary.kind = if find(fields, "ClusterTree").is_some() {
            MeshComponentKind::HierarchicalInstanced
        } else {
            MeshComponentKind::Instanced
        };
        if *saved {
            summary.instance_count = array_len(find(fields, "PerInstanceSMData"));
            summary.custom_data_values = array_len(find(fields, "PerInstanceSMCustomData"));
        } else {
            summary.coverage_gaps.push(MeshComponentGap {
                reason: MeshComponentGapReason::InheritedInstances,
            });
        }
        summary.cluster_nodes = array_len(find(fields, "ClusterTree"));
    }
    let mesh_lods = summary
        .static_mesh
        .as_deref()
        .and_then(|mesh| mesh_vertices.get(mesh));
    if let Some(PropertyValue::Array(lods)) = find(fields, "LODData") {
        for (index, lod) in lods.iter().enumerate() {
            let PropertyValue::NativeStruct { fields: lod } = lod else {
                continue;
            };
            let override_colors = match find(lod, "OverrideVertexColors") {
                Some(PropertyValue::NativeStruct { fields }) => {
                    array_len(find(fields, "VertexData"))
                }
                _ => None,
            };
            let painted_vertices = array_len(find(lod, "PaintedVertices")).unwrap_or(0);
            let mesh = mesh_lods.and_then(|lods| lods.get(index).copied());
            let record = MeshComponentLod {
                index,
                override_colors,
                painted_vertices,
                mesh_vertices: mesh,
            };
            findings(&record, mesh_lods.map(Vec::len), &mut summary.findings);
            summary.lods.push(record);
        }
    }
    summary
}

/// Applies the engine's vertex colour rules to one saved LOD.
fn findings(lod: &MeshComponentLod, mesh_lods: Option<usize>, out: &mut Vec<VertexColorFinding>) {
    let mut push = |kind| {
        out.push(VertexColorFinding {
            kind,
            lod: lod.index,
            override_colors: lod.override_colors,
            painted_vertices: lod.painted_vertices,
            mesh_vertices: lod.mesh_vertices,
        })
    };
    if let Some(colors) = lod.override_colors {
        match (lod.mesh_vertices, mesh_lods) {
            (Some(vertices), _) if usize::try_from(vertices).ok() != Some(colors) => {
                push(VertexColorFindingKind::ColorCountDiffersFromMesh)
            }
            (None, Some(count)) if lod.index >= count => {
                push(VertexColorFindingKind::ColorsBeyondMeshLods)
            }
            _ => {}
        }
        if lod.painted_vertices > 1 && lod.painted_vertices != colors {
            push(VertexColorFindingKind::PaintedVerticesDifferFromColors);
        }
    }
    if lod.painted_vertices == 1 {
        push(VertexColorFindingKind::SinglePaintedVertex);
    }
}

fn native_fields(object: &DecodedUObject) -> Option<&[NativeProperty]> {
    match object.native_data.as_deref() {
        Some(PropertyValue::NativeStruct { fields }) => Some(fields),
        _ => None,
    }
}

fn find<'a>(fields: &'a [NativeProperty], name: &str) -> Option<&'a PropertyValue> {
    fields
        .iter()
        .find(|field| field.name == name)
        .map(|field| &field.value)
}

fn array_len(value: Option<&PropertyValue>) -> Option<usize> {
    match value {
        Some(PropertyValue::Array(values)) => Some(values.len()),
        _ => None,
    }
}

fn saved_property<'a>(
    package: &Package,
    object: &'a DecodedUObject,
    name: &str,
) -> Option<&'a PropertyValue> {
    object
        .properties
        .records
        .iter()
        .find(|record| {
            record.array_index == 0 && package.resolve_name_str(record.name) == Some(name)
        })
        .map(|record| &record.value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lod(override_colors: Option<usize>, painted: usize, mesh: Option<u32>) -> MeshComponentLod {
        MeshComponentLod {
            index: 0,
            override_colors,
            painted_vertices: painted,
            mesh_vertices: mesh,
        }
    }

    fn kinds(lod: &MeshComponentLod, mesh_lods: Option<usize>) -> Vec<VertexColorFindingKind> {
        let mut out = Vec::new();
        findings(lod, mesh_lods, &mut out);
        out.into_iter().map(|finding| finding.kind).collect()
    }

    #[test]
    fn colour_rules_follow_the_engine() {
        use VertexColorFindingKind::*;
        assert!(kinds(&lod(Some(54), 54, Some(54)), Some(1)).is_empty());
        assert_eq!(
            kinds(&lod(Some(8), 8, Some(54)), Some(1)),
            [ColorCountDiffersFromMesh]
        );
        assert_eq!(
            kinds(&lod(Some(6), 4, None), None),
            [PaintedVerticesDifferFromColors]
        );
        assert_eq!(
            kinds(&lod(Some(3), 0, None), Some(0)),
            [ColorsBeyondMeshLods]
        );
        assert_eq!(kinds(&lod(None, 1, None), None), [SinglePaintedVertex]);
        assert!(kinds(&lod(Some(3), 0, None), None).is_empty());
    }
}
