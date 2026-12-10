//! Source checks for the native records `UMorphTarget::Serialize` saves after its tagged
//! properties: strip flags, a cooked flag and the per-LOD morph models with their vertex deltas.
use super::mesh_component_layouts::enum_ordinal;
use super::object_tail_layouts::require;
use super::{GeneratorError, Token};
use std::collections::BTreeMap;
use uasset_parser::native::NativeLayout as L;

fn vector3f() -> L {
    L::record([("X", L::Float), ("Y", L::Float), ("Z", L::Float)])
}

fn insert_layouts(layouts: &mut BTreeMap<String, L>) {
    layouts.insert(
        "UMorphTarget.Prefix".into(),
        L::record([
            (
                "StripFlags",
                L::record([
                    ("GlobalStripFlags", L::UInt8),
                    ("ClassStripFlags", L::UInt8),
                ]),
            ),
            ("Cooked", L::Bool),
        ]),
    );
    layouts.insert(
        "UMorphTarget.MorphLODModels".into(),
        L::array(L::record([
            ("VerticesStrippedForCookedBuilds", L::Bool),
            (
                "Vertices",
                L::array(L::record([
                    ("PositionDelta", vector3f()),
                    ("TangentZDelta", vector3f()),
                    // uint32 in the engine; read as the same four bytes.
                    ("SourceIdx", L::Int32),
                ])),
            ),
            ("NumBaseMeshVerts", L::Int32),
            ("SectionIndices", L::array(L::Int32)),
            ("GeneratedByEngine", L::Bool),
            ("SourceFilename", L::String),
        ])),
    );
}

pub(super) fn derive(
    sources: &BTreeMap<String, Vec<Token>>,
    layouts: &mut BTreeMap<String, L>,
) -> Result<(), GeneratorError> {
    let find = |suffix: &str| {
        sources
            .iter()
            .find(|(path, _)| path.ends_with(suffix))
            .map(|(_, tokens)| tokens)
    };
    let Some(morph) = find("Engine/Private/MorphTarget.cpp") else {
        return Ok(());
    };
    let required = |suffix: &str| {
        find(suffix)
            .ok_or_else(|| GeneratorError::new(format!("morph target recipes require {suffix}")))
    };
    require(
        morph,
        &[
            "FArchive& operator<<(FArchive& Ar, FMorphTargetLODModel& M)",
            "if (Ar.IsLoading() && Ar.CustomVer(FEditorObjectVersion::GUID) < FEditorObjectVersion::AddedMorphTargetSectionIndices)",
            "else if (Ar.IsLoading() && Ar.CustomVer(FFortniteMainBranchObjectVersion::GUID) < FFortniteMainBranchObjectVersion::SaveGeneratedMorphTargetByEngine)",
            "bool bVerticesAreStrippedForCookedBuilds = false",
            "if (Ar.IsPersistent() && (Ar.CustomVer(FUE5SpecialProjectStreamObjectVersion::GUID) >= FUE5SpecialProjectStreamObjectVersion::StripMorphTargetSourceDataForCookedBuilds))",
            "Ar << bVerticesAreStrippedForCookedBuilds",
            "if (bVerticesAreStrippedForCookedBuilds)",
            "Ar << M.NumVertices",
            "Ar << M.Vertices",
            "Ar << M.NumBaseMeshVerts << M.SectionIndices << M.bGeneratedByEngine",
            "if (Ar.IsLoading() && Ar.CustomVer(FFortniteMainBranchObjectVersion::GUID) < FFortniteMainBranchObjectVersion::MorphTargetCustomImport)",
            "Ar << M.SourceFilename",
            "void UMorphTarget::Serialize( FArchive& Ar )",
            "Super::Serialize( Ar )",
            "FStripDataFlags StripFlags( Ar )",
            "if( StripFlags.IsAudioVisualDataStripped() )",
            "bool bCooked = Ar.IsCooking() && Ar.IsPersistent()",
            "if (Ar.IsLoading() && Ar.CustomVer(FFortniteMainBranchObjectVersion::GUID) < FFortniteMainBranchObjectVersion::MorphTargetCookedCPUDataCompressed)",
            "Ar << bCooked",
            "Ar << MorphLODModels",
            "if (bCooked)",
        ],
    )?;
    require(
        required("Animation/MorphTarget.h")?,
        &[
            "FVector3f PositionDelta",
            "FVector3f TangentZDelta",
            "uint32 SourceIdx",
            "friend FArchive& operator<<(FArchive& Ar, FMorphTargetDelta& V)",
            "Ar << V.PositionDelta << V.TangentZDelta << V.SourceIdx",
        ],
    )?;
    require(
        required("FortniteMainBranchObjectVersions.inl")?,
        &[
            "FORTNITE_MAIN_VERSION(SaveGeneratedMorphTargetByEngine, 6)",
            "FORTNITE_MAIN_VERSION(MorphTargetCustomImport, 158)",
            "FORTNITE_MAIN_VERSION(MorphTargetCookedCPUDataCompressed, 211)",
        ],
    )?;
    require(
        required("UE5SpecialProjectStreamObjectVersion.inl")?,
        &["UE5_SPECIAL_PROJECT_VERSION(StripMorphTargetSourceDataForCookedBuilds, 8)"],
    )?;
    let sections = enum_ordinal(
        required("EditorObjectVersion.h")?,
        "AddedMorphTargetSectionIndices",
    );
    if sections != Some(23) {
        return Err(GeneratorError::new(format!(
            "EditorObjectVersion.h: AddedMorphTargetSectionIndices is {sections:?}, the parser gates on 23"
        )));
    }
    require(
        required("UObject/DevObjectVersion.cpp")?,
        &[
            "FEditorObjectVersion::GUID(0xE4B068ED, 0xF49442E9, 0xA231DA0B, 0x2E46BB41)",
            "FFortniteMainBranchObjectVersion::GUID(0x601D1886, 0xAC644F84, 0xAA16D3DE, 0x0DEAC7D6)",
            "FUE5SpecialProjectStreamObjectVersion::GUID(0x59DA5D52, 0x12324948, 0xB8785978, 0x70B8E98B)",
        ],
    )?;
    insert_layouts(layouts);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opting_out_leaves_layouts_untouched_and_partial_sources_fail() {
        let mut layouts = BTreeMap::new();
        derive(&BTreeMap::new(), &mut layouts).unwrap();
        assert!(layouts.is_empty());
        let sources = [(
            "Runtime/Engine/Private/MorphTarget.cpp".to_owned(),
            super::super::lex(
                "void UMorphTarget::Serialize( FArchive& Ar ) { Super::Serialize( Ar ); }",
            )
            .unwrap(),
        )]
        .into_iter()
        .collect();
        assert!(derive(&sources, &mut layouts).is_err());
        assert!(layouts.is_empty());
    }

    #[test]
    fn layouts_are_valid() {
        let mut layouts = BTreeMap::new();
        insert_layouts(&mut layouts);
        assert_eq!(layouts.len(), 2);
        for layout in layouts.values() {
            let mut reader = uasset_parser::archive::Reader::new(&[]);
            assert!(matches!(
                uasset_parser::native::decode_native(&mut reader, layout, "layout"),
                Err(uasset_parser::native::NativeError::Archive(_))
            ));
        }
    }
}
