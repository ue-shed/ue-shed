//! Portable projections over decoded Unreal Engine packages.
//!
//! The public surface is intentionally independent of filesystem access, process execution,
//! caches, and scheduling. These projections are the portable ownership boundary used by native
//! IO and the WebAssembly adapter.

extern crate alloc;

pub mod animation;
pub mod archetype;
pub mod authoring;
pub mod blueprint;
pub mod blueprint_classes;
pub mod blueprint_diff;
pub mod blueprint_text;
pub mod body_setups;
pub mod component_shapes;
pub mod component_transform;
pub mod composed_world;
pub mod decoded_exports;
pub mod gather_coverage;
pub mod generic;
pub mod level_sequence;
pub mod mesh_components;
pub mod morph_targets;
pub mod package_diff;
pub mod package_header;
pub mod projection;
pub mod query;
pub mod rich_curve;
pub mod saved_inspection;
pub mod saved_world;
pub mod saved_world_wire;
pub mod text_wire;
pub mod texture_wire;

pub use blueprint::{
    BLUEPRINT_GRAPH_SCHEMA_VERSION, BlueprintGraph, BlueprintGraphCoverageGap,
    BlueprintGraphCoverageGapReason, BlueprintGraphProjection, BlueprintLink,
    BlueprintMemberReference, BlueprintNode, BlueprintNodeKind, BlueprintNodePosition,
    BlueprintPin, BlueprintPinContainerType, BlueprintPinDirection, BlueprintPinReference,
    BlueprintPinType, BlueprintTerminalType, BlueprintText, is_control_rig_blueprint_package,
    project_blueprint_graphs, saved_blueprint_graph_node_paths,
};
pub use level_sequence::{
    LEVEL_SEQUENCE_CLASS, LevelSequenceProjection, SequenceBinding, SequenceCoverageGap,
    SequenceCoverageGapReason, SequenceFrameBound, SequenceFrameBoundKind, SequenceFrameRange,
    SequenceFrameRate, SequenceReference, SequenceReferenceCoverageGap,
    SequenceReferenceCoverageGapReason, SequenceReferenceKind, SequenceReferenceScope,
    SequenceSection, SequenceTextIdentity, SequenceTextKey, SequenceTrack, SequenceTrackContent,
    project_level_sequence,
};
pub use projection::{
    Evidence, EvidenceSource, EvidenceUnavailableReason, TEXTURE2D_CLASS, TextAssetProjection,
    TextCoverageGap, TextCoverageGapReason, TextEditCapability, TextIdentity, TextIdentityReason,
    TextLocation, TextOccurrence, TextureDimensions, TextureRecord, project_text_asset,
    project_texture_asset,
};
pub use saved_world::{
    SavedWorldActorEvidence, SavedWorldAttachment, SavedWorldDecode, SavedWorldIncompleteExport,
    SavedWorldPackageFragment, SavedWorldQuaternion, SavedWorldTransform,
    SavedWorldUndecodedProperty, project_saved_world_package, resolve_saved_world_actors,
    undecoded_properties,
};
