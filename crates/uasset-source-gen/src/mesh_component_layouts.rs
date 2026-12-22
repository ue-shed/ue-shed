//! Source checks for the native records saved by the stock static-mesh component family:
//! `UStaticMeshComponent` LOD data, `UInstancedStaticMeshComponent` per-instance arrays and the
//! `UHierarchicalInstancedStaticMeshComponent` cluster tree.
use super::object_tail_layouts::require;
use super::{GeneratorError, Token};
use std::collections::BTreeMap;
use uasset_parser::native::NativeLayout as L;

/// Version constants the parser gates these records on; each is checked against the source.
const ENUM_VERSIONS: [(&str, &str, i32); 6] = [
    ("RenderingObjectVersion.h", "MapBuildDataSeparatePackage", 9),
    ("RenderingObjectVersion.h", "IncreaseNormalPrecision", 26),
    ("RenderingObjectVersion.h", "PerInstanceCustomData", 40),
    (
        "EditorObjectVersion.h",
        "SerializeInstancedStaticMeshRenderData",
        24,
    ),
    (
        "MobileObjectVersion.h",
        "InstancedStaticMeshLightmapSerialization",
        1,
    ),
    ("ReleaseObjectVersion.h", "HISMCClusterTreeMigration", 14),
];

/// The ordinal of `member` in the first `enum Type { ... }` of a custom-version header.
pub(super) fn enum_ordinal(tokens: &[Token], member: &str) -> Option<i32> {
    let start = tokens.windows(3).position(|window| {
        window[0].text == "enum" && window[1].text == "Type" && window[2].text == "{"
    })? + 3;
    let mut value = -1_i32;
    let mut index = start;
    while index < tokens.len() && tokens[index].text != "}" {
        let name = &tokens[index].text;
        index += 1;
        if tokens.get(index).is_some_and(|token| token.text == "=") {
            value = tokens.get(index + 1)?.text.parse().ok()?;
            index += 2;
        } else {
            value += 1;
        }
        if name == member {
            return Some(value);
        }
        if tokens.get(index).is_some_and(|token| token.text == ",") {
            index += 1;
        }
    }
    None
}

fn guid() -> L {
    L::record([
        ("A", L::Int32),
        ("B", L::Int32),
        ("C", L::Int32),
        ("D", L::Int32),
    ])
}

fn strip_flags() -> L {
    L::record([
        ("GlobalStripFlags", L::UInt8),
        ("ClassStripFlags", L::UInt8),
    ])
}

fn vector(component: &L) -> L {
    L::record([
        ("X", component.clone()),
        ("Y", component.clone()),
        ("Z", component.clone()),
    ])
}

fn color() -> L {
    // FColor serializes DWColor(): little-endian B, G, R, A.
    L::record([
        ("B", L::UInt8),
        ("G", L::UInt8),
        ("R", L::UInt8),
        ("A", L::UInt8),
    ])
}

fn insert_layouts(layouts: &mut BTreeMap<String, L>) {
    layouts.insert(
        "FStaticMeshComponentLODInfo.Prefix".into(),
        L::record([
            ("StripFlags", strip_flags()),
            ("OriginalMapBuildDataId", guid()),
        ]),
    );
    layouts.insert(
        "FColorVertexBuffer".into(),
        L::record([
            ("StripFlags", strip_flags()),
            ("Stride", L::Int32),
            ("NumVertices", L::Int32),
            (
                "VertexData",
                L::SizedArray {
                    stride: 4,
                    element: Box::new(color()),
                },
            ),
        ]),
    );
    layouts.insert(
        "FStaticMeshComponentLODInfo.PaintedVertices".into(),
        L::array(L::record([
            ("Position", vector(&L::Double)),
            (
                "Normal",
                L::record([
                    ("X", L::Double),
                    ("Y", L::Double),
                    ("Z", L::Double),
                    ("W", L::Double),
                ]),
            ),
            ("Color", color()),
        ])),
    );
    layouts.insert(
        "UStaticMeshComponent.MeshPaintTextureCooked".into(),
        L::Bool,
    );
    layouts.insert("UInstancedStaticMeshComponent.Cooked".into(), L::Bool);
    layouts.insert(
        "UInstancedStaticMeshComponent.HasSkipSerializationPropertiesData".into(),
        L::Bool,
    );
    let matrix = (0..4)
        .flat_map(|row| (0..4).map(move |column| (format!("M{row}{column}"), L::Double)))
        .collect::<Vec<_>>();
    layouts.insert(
        "UInstancedStaticMeshComponent.PerInstanceSMData".into(),
        L::SizedArray {
            stride: 128,
            element: Box::new(L::record([("Transform", L::record(matrix))])),
        },
    );
    layouts.insert(
        "UInstancedStaticMeshComponent.PerInstanceSMCustomData".into(),
        L::SizedArray {
            stride: 4,
            element: Box::new(L::Float),
        },
    );
    layouts.insert(
        "UHierarchicalInstancedStaticMeshComponent.ClusterTree".into(),
        L::SizedArray {
            stride: 64,
            element: Box::new(L::record([
                ("BoundMin", vector(&L::Float)),
                ("FirstChild", L::Int32),
                ("BoundMax", vector(&L::Float)),
                ("LastChild", L::Int32),
                ("FirstInstance", L::Int32),
                ("LastInstance", L::Int32),
                ("MinInstanceScale", vector(&L::Float)),
                ("MaxInstanceScale", vector(&L::Float)),
            ])),
        },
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
    let Some(component) = find("Components/StaticMeshComponent.cpp") else {
        return Ok(());
    };
    let required = |suffix: &str| {
        find(suffix).ok_or_else(|| {
            GeneratorError::new(format!("static mesh component recipes require {suffix}"))
        })
    };
    require(
        component,
        &[
            "void UStaticMeshComponent::Serialize(FArchive& Ar)",
            "Super::Serialize(Ar)",
            "Ar << LODData",
            "const bool bMeshPaintTextureUsesEditorOnly = Ar.CustomVer(FFortniteMainBranchObjectVersion::GUID) >= FFortniteMainBranchObjectVersion::MeshPaintTextureUsesEditorOnly",
            "bool bSerializeAsCookedData = Ar.IsCooking()",
            "Ar << bSerializeAsCookedData",
            "if (bSerializeAsCookedData)",
        ],
    )?;
    require(
        component,
        &[
            "FArchive& operator<<(FArchive& Ar,FStaticMeshComponentLODInfo& I)",
            "FStripDataFlags StripFlags( Ar, bStrippedOverrideColors ? OverrideColorsStripFlag : 0 )",
            "if( !StripFlags.IsAudioVisualDataStripped() )",
            "if (Ar.IsLoading() && Ar.CustomVer(FRenderingObjectVersion::GUID) < FRenderingObjectVersion::MapBuildDataSeparatePackage)",
            "if (Ar.IsCooking() || Ar.IsLoadingFromCookedPackage())",
            "Ar << I.MapBuildDataId",
            "Ar << I.OriginalMapBuildDataId",
            "if( !StripFlags.IsClassDataStripped( OverrideColorsStripFlag ) )",
            "uint8 bLoadVertexColorData = (I.OverrideVertexColors != nullptr && I.OverrideVertexColors->GetNumVertices() > 0 && I.OverrideVertexColors->GetStride() > 0)",
            "Ar << bLoadVertexColorData",
            "if(bLoadVertexColorData)",
            "I.OverrideVertexColors->Serialize(Ar, bNeedsCPUAccess)",
            "if (!StripFlags.IsEditorDataStripped() && !(Ar.IsFilterEditorOnly() && Ar.IsCountingMemory()) && !Ar.IsObjectReferenceCollector())",
            "Ar << I.PaintedVertices",
        ],
    )?;
    require(
        required("Rendering/ColorVertexBuffer.cpp")?,
        &[
            "void FColorVertexBuffer::Serialize( FArchive& Ar, bool bNeedsCPUAccess )",
            "FStripDataFlags StripFlags(Ar, 0, FPackageFileVersion::CreateUE4Version(VER_UE4_STATIC_SKELETAL_MESH_SERIALIZATION_FIX))",
            "SerializeMetaData(Ar)",
            "if (!StripFlags.IsAudioVisualDataStripped() || Ar.IsCountingMemory())",
            "VertexData->Serialize(Ar)",
            "void FColorVertexBuffer::SerializeMetaData(FArchive& Ar)",
            "Ar << Stride << NumVertices",
        ],
    )?;
    require(
        required("StaticMeshVertexData.h")?,
        &["Data.FVertexResourceArray::BulkSerialize(Ar, bForcePerElementSerialization)"],
    )?;
    require(
        required("Components/StaticMeshComponent.h")?,
        &[
            "inline friend FArchive& operator<<(FArchive& Ar, FPaintedVertex& PaintedVertex)",
            "Ar << PaintedVertex.Position",
            "if (Ar.CustomVer(FRenderingObjectVersion::GUID) < FRenderingObjectVersion::IncreaseNormalPrecision)",
            "Ar << PaintedVertex.Normal",
            "Ar << PaintedVertex.Color",
        ],
    )?;
    require(
        required("Private/InstancedStaticMesh.cpp")?,
        &[
            "void UInstancedStaticMeshComponent::Serialize(FArchive& Ar)",
            "Super::Serialize(Ar)",
            "bool bCooked = Ar.IsCooking()",
            "if (Ar.CustomVer(FFortniteMainBranchObjectVersion::GUID) >= FFortniteMainBranchObjectVersion::SerializeInstancedStaticMeshRenderData || Ar.CustomVer(FEditorObjectVersion::GUID) >= FEditorObjectVersion::SerializeInstancedStaticMeshRenderData)",
            "Ar << bCooked",
            "if (Ar.CustomVer(FFortniteMainBranchObjectVersion::GUID) < FFortniteMainBranchObjectVersion::ISMComponentEditableWhenInheritedSkipSerialization)",
            "bHasSkipSerializationPropertiesData = true",
            "Ar << bHasSkipSerializationPropertiesData",
            "if (Ar.IsLoading() && Ar.CustomVer(FMobileObjectVersion::GUID) < FMobileObjectVersion::InstancedStaticMeshLightmapSerialization)",
            "if (bHasSkipSerializationPropertiesData)",
            "TempPerInstanceSMData.BulkSerialize(Ar, Ar.UEVer() < EUnrealEngineObjectUE5Version::LARGE_WORLD_COORDINATES)",
            "if(Ar.CustomVer(FRenderingObjectVersion::GUID) >= FRenderingObjectVersion::PerInstanceCustomData)",
            "TempPerInstanceSMCustomData.BulkSerialize(Ar)",
            "else if(bHasSkipSerializationPropertiesData)",
            "PerInstanceSMData.BulkSerialize(Ar, Ar.UEVer() < EUnrealEngineObjectUE5Version::LARGE_WORLD_COORDINATES)",
            "PerInstanceSMCustomData.BulkSerialize(Ar)",
            "if (bCooked && (Ar.CustomVer(FFortniteMainBranchObjectVersion::GUID) >= FFortniteMainBranchObjectVersion::SerializeInstancedStaticMeshRenderData || Ar.CustomVer(FEditorObjectVersion::GUID) >= FEditorObjectVersion::SerializeInstancedStaticMeshRenderData))",
            "SerializeRenderData(Ar)",
        ],
    )?;
    require(
        required("Components/InstancedStaticMeshComponent.h")?,
        &[
            "FMatrix Transform",
            "friend FArchive& operator<<(FArchive& Ar, FInstancedStaticMeshInstanceData& InstanceData)",
            "Ar << InstanceData.Transform",
        ],
    )?;
    require(
        required("Private/HierarchicalInstancedStaticMesh.cpp")?,
        &[
            "void UHierarchicalInstancedStaticMeshComponent::Serialize(FArchive& Ar)",
            "Super::Serialize(Ar)",
            "if (Ar.IsLoading() && Ar.CustomVer(FReleaseObjectVersion::GUID) < FReleaseObjectVersion::HISMCClusterTreeMigration)",
            "ClusterTree_DEPRECATED.BulkSerialize(Ar)",
            "else",
            "ClusterTreePtr->BulkSerialize(Ar)",
        ],
    )?;
    require(
        required("Components/HierarchicalInstancedStaticMeshComponent.h")?,
        &[
            "friend FArchive& operator<<(FArchive& Ar, FClusterNode& NodeData)",
            "Ar << NodeData.BoundMin",
            "Ar << NodeData.FirstChild",
            "Ar << NodeData.BoundMax",
            "Ar << NodeData.LastChild",
            "Ar << NodeData.FirstInstance",
            "Ar << NodeData.LastInstance",
            "Ar << NodeData.MinInstanceScale",
            "Ar << NodeData.MaxInstanceScale",
        ],
    )?;
    require(
        required("Containers/Array.h")?,
        &[
            "void BulkSerialize(FArchive& Ar, bool bForcePerElementSerialization = false)",
            "int32 SerializedElementSize = ElementSize",
            "Ar << SerializedElementSize",
            "Ar << *this",
        ],
    )?;
    require(
        required("Private/EngineUtils.cpp")?,
        &[
            "FStripDataFlags::FStripDataFlags( class FArchive& Ar, uint8 InClassFlags /*= 0*/, const FPackageFileVersion& InVersion /*= GOldestLoadablePackageFileUEVersion */ )",
            "Ar << GlobalStripFlags",
            "Ar << ClassStripFlags",
        ],
    )?;
    require(
        required("FortniteMainBranchObjectVersions.inl")?,
        &[
            "FORTNITE_MAIN_VERSION(SerializeInstancedStaticMeshRenderData, 11)",
            "FORTNITE_MAIN_VERSION(ISMComponentEditableWhenInheritedSkipSerialization, 115)",
            "FORTNITE_MAIN_VERSION(MeshPaintTextureUsesEditorOnly, 166)",
        ],
    )?;
    for (header, member, expected) in ENUM_VERSIONS {
        let actual = enum_ordinal(required(header)?, member);
        if actual != Some(expected) {
            return Err(GeneratorError::new(format!(
                "{header}: {member} is {actual:?}, the parser gates on {expected}"
            )));
        }
    }
    require(
        required("UObject/DevObjectVersion.cpp")?,
        &[
            "FEditorObjectVersion::GUID(0xE4B068ED, 0xF49442E9, 0xA231DA0B, 0x2E46BB41)",
            "FRenderingObjectVersion::GUID(0x12F88B9F, 0x88754AFC, 0xA67CD90C, 0x383ABD29)",
            "FFortniteMainBranchObjectVersion::GUID(0x601D1886, 0xAC644F84, 0xAA16D3DE, 0x0DEAC7D6)",
        ],
    )?;
    require(
        required("UObject/DevObjectVersion.cpp")?,
        &["FMobileObjectVersion::GUID(0xB02B49B5, 0xBB2044E9, 0xA30432B7, 0x52E40360)"],
    )?;
    require(
        required("Misc/EngineVersion.cpp")?,
        &["FReleaseObjectVersion::GUID(0x9C54D522, 0xA8264FBE, 0x94210746, 0x61B482D0)"],
    )?;
    insert_layouts(layouts);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lex(source: &str) -> Vec<Token> {
        super::super::lex(source).unwrap()
    }

    #[test]
    fn enum_ordinals_follow_implicit_and_explicit_values() {
        let tokens = lex(
            "struct V { enum Type { Before = 0, A, B, C = 10, D, VersionPlusOne, LatestVersion = VersionPlusOne - 1 }; };",
        );
        assert_eq!(enum_ordinal(&tokens, "A"), Some(1));
        assert_eq!(enum_ordinal(&tokens, "B"), Some(2));
        assert_eq!(enum_ordinal(&tokens, "D"), Some(11));
        assert_eq!(enum_ordinal(&tokens, "Missing"), None);
    }

    #[test]
    fn opting_out_leaves_layouts_untouched_and_partial_sources_fail() {
        let mut layouts = BTreeMap::new();
        derive(&BTreeMap::new(), &mut layouts).unwrap();
        assert!(layouts.is_empty());
        let sources = [(
            "Runtime/Engine/Private/Components/StaticMeshComponent.cpp".to_owned(),
            lex("void UStaticMeshComponent::Serialize(FArchive& Ar) { Super::Serialize(Ar); Ar << LODData; }"),
        )]
        .into_iter()
        .collect();
        assert!(derive(&sources, &mut layouts).is_err());
        assert!(layouts.is_empty());
    }

    #[test]
    fn layouts_are_valid_with_their_declared_strides() {
        let mut layouts = BTreeMap::new();
        insert_layouts(&mut layouts);
        assert_eq!(layouts.len(), 9);
        for layout in layouts.values() {
            // Validation runs before any byte is read: an empty input fails only on the archive.
            let mut reader = uasset_parser::archive::Reader::new(&[]);
            assert!(matches!(
                uasset_parser::native::decode_native(&mut reader, layout, "layout"),
                Err(uasset_parser::native::NativeError::Archive(_))
            ));
        }
    }
}
