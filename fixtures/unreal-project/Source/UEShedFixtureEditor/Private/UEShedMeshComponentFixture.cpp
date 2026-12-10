#include "UEShedMeshComponentFixture.h"
#include "AssetRegistry/AssetRegistryModule.h"
#include "Components/HierarchicalInstancedStaticMeshComponent.h"
#include "Components/InstancedStaticMeshComponent.h"
#include "Components/StaticMeshComponent.h"
#include "Dom/JsonObject.h"
#include "Engine/Blueprint.h"
#include "Engine/SCS_Node.h"
#include "Engine/SimpleConstructionScript.h"
#include "Engine/StaticMesh.h"
#include "FoliageInstancedStaticMeshComponent.h"
#include "GameFramework/Actor.h"
#include "HAL/FileManager.h"
#include "Kismet2/KismetEditorUtilities.h"
#include "Misc/EngineVersion.h"
#include "Misc/FileHelper.h"
#include "Misc/PackageName.h"
#include "Misc/Paths.h"
#include "Rendering/ColorVertexBuffer.h"
#include "Serialization/JsonSerializer.h"
#include "StaticMeshComponentLODInfo.h"
#include "StaticMeshResources.h"
#include "UObject/Package.h"
#include "UObject/SavePackage.h"

// Component templates in one Blueprint exercise the stock static-mesh component serializers:
// UStaticMeshComponent LODData, UInstancedStaticMeshComponent per-instance arrays and the
// HISM cluster tree. Painted components have no mesh, so neither PreSave nor PostLoad caches
// or remaps their colours and the loaded values are the saved ones.
namespace
{
constexpr const TCHAR* PackageName = TEXT("/Game/Fixture/ParserNative/BP_MeshComponents");
constexpr const TCHAR* AssetName = TEXT("BP_MeshComponents");
constexpr const TCHAR* CubePath = TEXT("/Engine/BasicShapes/Cube.Cube");

FString Guid(const FGuid& Value)
{
	return FString::Printf(TEXT("%08x-%08x-%08x-%08x"), Value.A, Value.B, Value.C, Value.D);
}

template <typename T> T* AddTemplate(USimpleConstructionScript* Script, const TCHAR* Name)
{
	USCS_Node* Node = Script->CreateNode(T::StaticClass(), Name);
	Script->AddNode(Node);
	return CastChecked<T>(Node->ComponentTemplate);
}

void AddInstances(UInstancedStaticMeshComponent* Component, int32 Count, double Spacing)
{
	for (int32 Index = 0; Index < Count; ++Index)
	{
		const FVector Location(Index * Spacing, -Index * 0.5 * Spacing, Index * 3.0);
		const FRotator Rotation(0.0, Index * 15.0, 0.0);
		Component->AddInstance(FTransform(Rotation, Location, FVector(1.0 + Index * 0.25)), false);
	}
}

void Paint(UStaticMeshComponent* Component, int32 LodIndex, int32 Colors, int32 PaintedVertices, uint8 Seed)
{
	if (Component->LODData.Num() <= LodIndex) Component->SetLODDataCount(LodIndex + 1, LodIndex + 1);
	FStaticMeshComponentLODInfo& Info = Component->LODData[LodIndex];
	Info.OriginalMapBuildDataId = FGuid(0x10000000 + LodIndex, Seed, 0x2000 + Colors, 0x3000 + PaintedVertices);
	if (Colors > 0)
	{
		TArray<FColor> Values;
		for (int32 Index = 0; Index < Colors; ++Index)
			Values.Add(FColor(uint8(Seed + Index * 31), uint8(255 - Index * 17), uint8(Index * 7), uint8(200 + Index)));
		Info.OverrideVertexColors = new FColorVertexBuffer;
		Info.OverrideVertexColors->InitFromColorArray(Values);
	}
	for (int32 Index = 0; Index < PaintedVertices; ++Index)
	{
		FPaintedVertex Vertex;
		Vertex.Position = FVector(Index * 10.0, -Index * 2.5, 0.125);
		Vertex.Normal = FVector4(0.0, 0.0, 1.0, 1.0);
		Vertex.Color = FColor(uint8(Index), uint8(Seed), 64, 255);
		Info.PaintedVertices.Add(Vertex);
	}
}

TArray<TSharedPtr<FJsonValue>> Lods(const UStaticMeshComponent* Component)
{
	TArray<TSharedPtr<FJsonValue>> Result;
	for (const FStaticMeshComponentLODInfo& Info : Component->LODData)
	{
		auto Lod = MakeShared<FJsonObject>();
		Lod->SetStringField(TEXT("map_build_data_id"), Guid(Info.OriginalMapBuildDataId));
		Lod->SetNumberField(TEXT("painted_vertices"), Info.PaintedVertices.Num());
		const FColorVertexBuffer* Colors = Info.OverrideVertexColors;
		if (Colors && Colors->GetNumVertices() > 0)
		{
			Lod->SetNumberField(TEXT("stride"), Colors->GetStride());
			TArray<TSharedPtr<FJsonValue>> Values;
			for (uint32 Index = 0; Index < Colors->GetNumVertices(); ++Index)
				Values.Add(MakeShared<FJsonValueNumber>(double(Colors->VertexColor(Index).DWColor())));
			Lod->SetArrayField(TEXT("colors"), Values);
		}
		else
		{
			Lod->SetField(TEXT("colors"), MakeShared<FJsonValueNull>());
		}
		Result.Add(MakeShared<FJsonValueObject>(Lod));
	}
	return Result;
}
}

bool GenerateMeshComponentFixture()
{
	UPackage* Package = CreatePackage(PackageName);
	Package->FullyLoad();
	if (UBlueprint* Existing = FindObject<UBlueprint>(Package, AssetName))
		Existing->Rename(nullptr, GetTransientPackage(), REN_DontCreateRedirectors | REN_NonTransactional);
	UStaticMesh* Cube = LoadObject<UStaticMesh>(nullptr, CubePath);
	UBlueprint* Blueprint = FKismetEditorUtilities::CreateBlueprint(
		AActor::StaticClass(), Package, AssetName, BPTYPE_Normal);
	if (!Cube || !Blueprint) return false;
	FAssetRegistryModule::AssetCreated(Blueprint);
	USimpleConstructionScript* Script = Blueprint->SimpleConstructionScript;

	auto* Instances = AddTemplate<UInstancedStaticMeshComponent>(Script, TEXT("Instances"));
	Instances->SetStaticMesh(Cube);
	Instances->SetNumCustomDataFloats(2);
	AddInstances(Instances, 3, 100.0);
	for (int32 Index = 0; Index < 3; ++Index)
	{
		Instances->SetCustomDataValue(Index, 0, Index + 0.5f, false);
		Instances->SetCustomDataValue(Index, 1, -Index * 2.0f, false);
	}
	auto* Hierarchy = AddTemplate<UHierarchicalInstancedStaticMeshComponent>(Script, TEXT("Hierarchy"));
	Hierarchy->SetStaticMesh(Cube);
	AddInstances(Hierarchy, 5, 250.0);
	auto* Foliage = AddTemplate<UFoliageInstancedStaticMeshComponent>(Script, TEXT("Foliage"));
	Foliage->SetStaticMesh(Cube);
	AddInstances(Foliage, 4, 40.0);
	AddTemplate<UInstancedStaticMeshComponent>(Script, TEXT("NoInstances"))->SetStaticMesh(Cube);
	AddTemplate<UStaticMeshComponent>(Script, TEXT("Plain"))->SetStaticMesh(Cube);
	auto* Painted = AddTemplate<UStaticMeshComponent>(Script, TEXT("Painted"));
	Paint(Painted, 0, 8, 8, 11);
	auto* Stale = AddTemplate<UStaticMeshComponent>(Script, TEXT("StalePaint"));
	Paint(Stale, 0, 6, 4, 23);
	Paint(Stale, 1, 3, 0, 37);
	Paint(Stale, 2, 0, 0, 41);
	auto* PaintedInstances = AddTemplate<UInstancedStaticMeshComponent>(Script, TEXT("PaintedInstances"));
	Paint(PaintedInstances, 0, 5, 0, 53);
	AddInstances(PaintedInstances, 2, 10.0);

	FKismetEditorUtilities::CompileBlueprint(Blueprint);
	if (Blueprint->Status == BS_Error) return false;
	Package->MarkPackageDirty();
	const FString Filename = FPackageName::LongPackageNameToFilename(PackageName, FPackageName::GetAssetPackageExtension());
	IFileManager::Get().MakeDirectory(*FPaths::GetPath(Filename), true);
	FSavePackageArgs Args;
	Args.TopLevelFlags = RF_Public | RF_Standalone;
	Args.SaveFlags = SAVE_NoError;
	return UPackage::SavePackage(Package, Blueprint, *Filename, Args);
}

bool WriteMeshComponentEvidence(const FString& OutputDirectory)
{
	const UBlueprint* Blueprint = LoadObject<UBlueprint>(nullptr, *(FString(PackageName) + TEXT(".") + AssetName));
	const UStaticMesh* Cube = LoadObject<UStaticMesh>(nullptr, CubePath);
	if (!Blueprint || !Cube || !Cube->GetRenderData() || Cube->GetRenderData()->LODResources.IsEmpty()) return false;
	auto Document = MakeShared<FJsonObject>();
	Document->SetStringField(TEXT("producer"), FString::Printf(TEXT("Unreal %s loaded component APIs"), *FEngineVersion::Current().ToString()));
	Document->SetNumberField(TEXT("cube_lod0_vertices"), Cube->GetRenderData()->LODResources[0].GetNumVertices());
	TArray<TSharedPtr<FJsonValue>> Components;
	for (const USCS_Node* Node : Blueprint->SimpleConstructionScript->GetAllNodes())
	{
		const auto* Mesh = Cast<UStaticMeshComponent>(Node->ComponentTemplate);
		if (!Mesh) continue;
		auto Value = MakeShared<FJsonObject>();
		Value->SetStringField(TEXT("path"), Mesh->GetPathName());
		Value->SetStringField(TEXT("class"), Mesh->GetClass()->GetPathName());
		Value->SetArrayField(TEXT("lods"), Lods(Mesh));
		if (const auto* Instanced = Cast<UInstancedStaticMeshComponent>(Mesh))
		{
			Value->SetNumberField(TEXT("instances"), Instanced->GetInstanceCount());
			Value->SetNumberField(TEXT("custom_data_floats"), Instanced->NumCustomDataFloats);
			TArray<TSharedPtr<FJsonValue>> Custom;
			for (float Data : Instanced->PerInstanceSMCustomData) Custom.Add(MakeShared<FJsonValueNumber>(Data));
			Value->SetArrayField(TEXT("custom_data"), Custom);
			TArray<TSharedPtr<FJsonValue>> Translations;
			for (const FInstancedStaticMeshInstanceData& Instance : Instanced->PerInstanceSMData)
			{
				const FVector Origin = Instance.Transform.GetOrigin();
				TArray<TSharedPtr<FJsonValue>> Xyz;
				Xyz.Add(MakeShared<FJsonValueNumber>(Origin.X));
				Xyz.Add(MakeShared<FJsonValueNumber>(Origin.Y));
				Xyz.Add(MakeShared<FJsonValueNumber>(Origin.Z));
				Translations.Add(MakeShared<FJsonValueArray>(Xyz));
			}
			Value->SetArrayField(TEXT("translations"), Translations);
		}
		if (const auto* Tree = Cast<UHierarchicalInstancedStaticMeshComponent>(Mesh))
			Value->SetNumberField(TEXT("cluster_nodes"), Tree->ClusterTreePtr.IsValid() ? Tree->ClusterTreePtr->Num() : 0);
		Components.Add(MakeShared<FJsonValueObject>(Value));
	}
	Document->SetArrayField(TEXT("components"), Components);
	FString Json;
	if (!FJsonSerializer::Serialize(Document, TJsonWriterFactory<>::Create(&Json))) return false;
	IFileManager::Get().MakeDirectory(*OutputDirectory, true);
	return FFileHelper::SaveStringToFile(Json, *FPaths::Combine(OutputDirectory, TEXT("mesh-components.json")), FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM);
}
