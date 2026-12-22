#include "UEShedMorphTargetFixture.h"
#include "Animation/MorphTarget.h"
#include "AssetRegistry/AssetRegistryModule.h"
#include "Dom/JsonObject.h"
#include "Engine/SkinnedAssetCommon.h"
#include "HAL/FileManager.h"
#include "Misc/EngineVersion.h"
#include "Misc/FileHelper.h"
#include "Misc/PackageName.h"
#include "Misc/Paths.h"
#include "Rendering/MorphTargetVertexCodec.h"
#include "Serialization/JsonSerializer.h"
#include "UObject/Package.h"
#include "UObject/SavePackage.h"

// A standalone morph target exercises UMorphTarget::Serialize. Evidence runs the engine's own
// delta codec (the one FMorphTargetVertexInfoBuffers uses when a skeletal mesh LOD initializes)
// so the offline clamp rule is checked against Encode/Decode, not against a copy of it.
namespace
{
constexpr const TCHAR* PackageName = TEXT("/Game/Fixture/ParserNative/MT_Native");
constexpr const TCHAR* AssetName = TEXT("MT_Native");

FMorphTargetDelta Delta(FVector3f Position, FVector3f Tangent, uint32 Index)
{
	FMorphTargetDelta Result;
	Result.PositionDelta = Position;
	Result.TangentZDelta = Tangent;
	Result.SourceIdx = Index;
	return Result;
}

TArray<TSharedPtr<FJsonValue>> Vector(const FVector3f& Value)
{
	return {MakeShared<FJsonValueNumber>(Value.X), MakeShared<FJsonValueNumber>(Value.Y), MakeShared<FJsonValueNumber>(Value.Z)};
}

bool Clamped(const FVector3f& Original, const FVector3f& Decoded, float Precision)
{
	return FMath::Abs(Original.X - Decoded.X) > Precision || FMath::Abs(Original.Y - Decoded.Y) > Precision
		|| FMath::Abs(Original.Z - Decoded.Z) > Precision;
}
}

bool GenerateMorphTargetFixture()
{
	UPackage* Package = CreatePackage(PackageName);
	Package->FullyLoad();
	if (UMorphTarget* Existing = FindObject<UMorphTarget>(Package, AssetName))
		Existing->Rename(nullptr, GetTransientPackage(), REN_DontCreateRedirectors | REN_NonTransactional);
	UMorphTarget* Morph = NewObject<UMorphTarget>(Package, AssetName, RF_Public | RF_Standalone);
	FAssetRegistryModule::AssetCreated(Morph);
	TArray<FMorphTargetLODModel>& Lods = Morph->GetMorphLODModels();
	Lods.SetNum(2);
	Lods[0].Vertices = {
		Delta(FVector3f(1.0f, 2.0f, 3.0f), FVector3f(0.125f, -0.25f, 0.5f), 0),
		Delta(FVector3f(600000.0f, 0.0f, -1.0f), FVector3f::ZeroVector, 3),
		Delta(FVector3f(0.001f, 0.0f, 0.0f), FVector3f(20.0f, -0.5f, 0.0f), 5),
		Delta(FVector3f(-536870.0f, 0.25f, 0.0f), FVector3f::ZeroVector, 7),
		Delta(FVector3f(0.0f, 0.0f, 4.0f), FVector3f(-16.5f, 0.0f, 15.5f), 9)};
	Lods[0].NumBaseMeshVerts = 10;
	Lods[0].SectionIndices = {0, 2};
	Lods[0].bGeneratedByEngine = false;
	Lods[0].SourceFilename = TEXT("fixture-morph.fbx");
	Lods[1].Vertices = {Delta(FVector3f(70000.0f, -65504.0f, 0.5f), FVector3f(1.0f, 0.0f, 0.0f), 1)};
	Lods[1].NumBaseMeshVerts = 4;
	Lods[1].SectionIndices = {0};
	Lods[1].bGeneratedByEngine = true;
	for (FMorphTargetLODModel& Lod : Lods) Lod.NumVertices = Lod.Vertices.Num();
	Package->MarkPackageDirty();
	const FString Filename = FPackageName::LongPackageNameToFilename(PackageName, FPackageName::GetAssetPackageExtension());
	FSavePackageArgs Args;
	Args.TopLevelFlags = RF_Public | RF_Standalone;
	Args.SaveFlags = SAVE_NoError;
	return UPackage::SavePackage(Package, Morph, *Filename, Args);
}

bool WriteMorphTargetEvidence(const FString& OutputDirectory)
{
	UMorphTarget* Morph = LoadObject<UMorphTarget>(nullptr, *(FString(PackageName) + TEXT(".") + AssetName));
	if (!Morph) return false;
	const float Tolerance = FSkeletalMeshLODInfo().MorphTargetPositionErrorTolerance;
	const float PositionPrecision = UE::MorphTargetVertexCodec::ComputePositionPrecision(Tolerance);
	const float TangentPrecision = UE::MorphTargetVertexCodec::ComputeTangentPrecision();
	auto Document = MakeShared<FJsonObject>();
	Document->SetStringField(TEXT("producer"), FString::Printf(TEXT("Unreal %s loaded morph target and delta codec"), *FEngineVersion::Current().ToString()));
	Document->SetNumberField(TEXT("default_position_tolerance"), Tolerance);
	Document->SetNumberField(TEXT("position_precision"), PositionPrecision);
	Document->SetNumberField(TEXT("tangent_precision"), TangentPrecision);
	TArray<TSharedPtr<FJsonValue>> Lods;
	for (const FMorphTargetLODModel& Lod : Morph->GetMorphLODModels())
	{
		auto Value = MakeShared<FJsonObject>();
		Value->SetNumberField(TEXT("num_base_mesh_verts"), Lod.NumBaseMeshVerts);
		TArray<TSharedPtr<FJsonValue>> Sections;
		for (int32 Section : Lod.SectionIndices) Sections.Add(MakeShared<FJsonValueNumber>(Section));
		Value->SetArrayField(TEXT("section_indices"), Sections);
		Value->SetBoolField(TEXT("generated_by_engine"), Lod.bGeneratedByEngine);
		Value->SetStringField(TEXT("source_filename"), Lod.SourceFilename);
		TArray<UE::MorphTargetVertexCodec::FDeltaBatchHeader> Headers;
		TArray<uint32> Packed;
		TArray<FMorphTargetDelta> Decoded;
		UE::MorphTargetVertexCodec::Encode(Lod.Vertices, nullptr, PositionPrecision, TangentPrecision, Headers, Packed);
		UE::MorphTargetVertexCodec::Decode(Headers, Packed, PositionPrecision, TangentPrecision, Decoded);
		TArray<TSharedPtr<FJsonValue>> Deltas;
		for (const FMorphTargetDelta& Delta : Lod.Vertices)
		{
			auto Entry = MakeShared<FJsonObject>();
			Entry->SetNumberField(TEXT("index"), Delta.SourceIdx);
			Entry->SetArrayField(TEXT("position"), Vector(Delta.PositionDelta));
			Entry->SetArrayField(TEXT("tangent"), Vector(Delta.TangentZDelta));
			const FMorphTargetDelta* Match = Decoded.FindByPredicate([&](const FMorphTargetDelta& Other) { return Other.SourceIdx == Delta.SourceIdx; });
			Entry->SetBoolField(TEXT("encoded"), Match != nullptr);
			Entry->SetBoolField(TEXT("position_clamped"), Match && Clamped(Delta.PositionDelta, Match->PositionDelta, PositionPrecision));
			Entry->SetBoolField(TEXT("tangent_clamped"), Match && Clamped(Delta.TangentZDelta, Match->TangentZDelta, TangentPrecision));
			Deltas.Add(MakeShared<FJsonValueObject>(Entry));
		}
		Value->SetArrayField(TEXT("deltas"), Deltas);
		Lods.Add(MakeShared<FJsonValueObject>(Value));
	}
	Document->SetArrayField(TEXT("lods"), Lods);
	FString Json;
	if (!FJsonSerializer::Serialize(Document, TJsonWriterFactory<>::Create(&Json))) return false;
	IFileManager::Get().MakeDirectory(*OutputDirectory, true);
	return FFileHelper::SaveStringToFile(Json, *FPaths::Combine(OutputDirectory, TEXT("morph-targets.json")), FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM);
}
