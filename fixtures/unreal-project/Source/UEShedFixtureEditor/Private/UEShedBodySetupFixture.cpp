#include "UEShedBodySetupFixture.h"
#include "AssetRegistry/AssetRegistryModule.h"
#include "Dom/JsonObject.h"
#include "HAL/FileManager.h"
#include "Misc/EngineVersion.h"
#include "Misc/FileHelper.h"
#include "Misc/PackageName.h"
#include "Misc/Paths.h"
#include "PhysicsEngine/BodySetup.h"
#include "Serialization/JsonSerializer.h"
#include "UObject/Package.h"
#include "UObject/SavePackage.h"

// BS_Native sets every summarized field away from its default; BS_Defaults sets none, so its
// saved package omits them and the loaded values are the class defaults.
namespace
{
constexpr const TCHAR* FixtureRoot = TEXT("/Game/Fixture/ParserNative/");

UBodySetup* Create(const TCHAR* Name)
{
	UPackage* Package = CreatePackage(*(FString(FixtureRoot) + Name));
	Package->FullyLoad();
	if (UBodySetup* Existing = FindObject<UBodySetup>(Package, Name))
		Existing->Rename(nullptr, GetTransientPackage(), REN_DontCreateRedirectors | REN_NonTransactional);
	UBodySetup* Result = NewObject<UBodySetup>(Package, Name, RF_Public | RF_Standalone);
	FAssetRegistryModule::AssetCreated(Result);
	return Result;
}

bool Save(UBodySetup* Body)
{
	Body->MarkPackageDirty();
	const FString Filename = FPackageName::LongPackageNameToFilename(
		Body->GetOutermost()->GetName(), FPackageName::GetAssetPackageExtension());
	FSavePackageArgs Args;
	Args.TopLevelFlags = RF_Public | RF_Standalone;
	Args.SaveFlags = SAVE_NoError;
	return UPackage::SavePackage(Body->GetOutermost(), Body, *Filename, Args);
}

TArray<TSharedPtr<FJsonValue>> Numbers(std::initializer_list<double> Values)
{
	TArray<TSharedPtr<FJsonValue>> Result;
	for (double Value : Values) Result.Add(MakeShared<FJsonValueNumber>(Value));
	return Result;
}

TArray<TSharedPtr<FJsonValue>> Vector(const FVector& Value) { return Numbers({Value.X, Value.Y, Value.Z}); }
TArray<TSharedPtr<FJsonValue>> Rotator(const FRotator& Value) { return Numbers({Value.Pitch, Value.Yaw, Value.Roll}); }

TSharedRef<FJsonObject> Shape(const FKShapeElem& Element)
{
	auto Result = MakeShared<FJsonObject>();
	Result->SetStringField(TEXT("name"), Element.GetName().ToString());
	Result->SetBoolField(TEXT("contribute_to_mass"), Element.GetContributeToMass());
	Result->SetNumberField(TEXT("collision_enabled"), int32(Element.GetCollisionEnabled()));
	return Result;
}

TSharedRef<FJsonObject> Evidence(const UBodySetup* Body)
{
	auto Result = MakeShared<FJsonObject>();
	Result->SetStringField(TEXT("path"), Body->GetPathName());
	Result->SetNumberField(TEXT("trace_flag"), int32(Body->CollisionTraceFlag.GetValue()));
	Result->SetBoolField(TEXT("double_sided"), Body->bDoubleSidedGeometry != 0);
	Result->SetStringField(TEXT("profile"), Body->DefaultInstance.GetCollisionProfileName().ToString());
	Result->SetNumberField(TEXT("collision_enabled"), int32(Body->DefaultInstance.GetCollisionEnabled(false)));
	Result->SetNumberField(TEXT("object_type"), int32(Body->DefaultInstance.GetObjectType()));
	TArray<TSharedPtr<FJsonValue>> Boxes, Spheres, Sphyls, Convex, Tapered;
	for (const FKBoxElem& Box : Body->AggGeom.BoxElems)
	{
		auto Value = Shape(Box);
		Value->SetArrayField(TEXT("center"), Vector(Box.Center));
		Value->SetArrayField(TEXT("rotation"), Rotator(Box.Rotation));
		Value->SetArrayField(TEXT("size"), Numbers({Box.X, Box.Y, Box.Z}));
		Boxes.Add(MakeShared<FJsonValueObject>(Value));
	}
	for (const FKSphereElem& Sphere : Body->AggGeom.SphereElems)
	{
		auto Value = Shape(Sphere);
		Value->SetArrayField(TEXT("center"), Vector(Sphere.Center));
		Value->SetNumberField(TEXT("radius"), Sphere.Radius);
		Spheres.Add(MakeShared<FJsonValueObject>(Value));
	}
	for (const FKSphylElem& Sphyl : Body->AggGeom.SphylElems)
	{
		auto Value = Shape(Sphyl);
		Value->SetArrayField(TEXT("center"), Vector(Sphyl.Center));
		Value->SetArrayField(TEXT("rotation"), Rotator(Sphyl.Rotation));
		Value->SetNumberField(TEXT("radius"), Sphyl.Radius);
		Value->SetNumberField(TEXT("length"), Sphyl.Length);
		Sphyls.Add(MakeShared<FJsonValueObject>(Value));
	}
	for (const FKConvexElem& Hull : Body->AggGeom.ConvexElems)
	{
		auto Value = Shape(Hull);
		Value->SetNumberField(TEXT("vertices"), Hull.VertexData.Num());
		Value->SetNumberField(TEXT("indices"), Hull.IndexData.Num());
		Value->SetArrayField(TEXT("box_min"), Vector(Hull.ElemBox.Min));
		Value->SetArrayField(TEXT("box_max"), Vector(Hull.ElemBox.Max));
		Value->SetArrayField(TEXT("translation"), Vector(Hull.GetTransform().GetTranslation()));
		Convex.Add(MakeShared<FJsonValueObject>(Value));
	}
	for (const FKTaperedCapsuleElem& Capsule : Body->AggGeom.TaperedCapsuleElems)
	{
		auto Value = Shape(Capsule);
		Value->SetArrayField(TEXT("center"), Vector(Capsule.Center));
		Value->SetArrayField(TEXT("rotation"), Rotator(Capsule.Rotation));
		Value->SetArrayField(TEXT("radii"), Numbers({Capsule.Radius0, Capsule.Radius1}));
		Value->SetNumberField(TEXT("length"), Capsule.Length);
		Tapered.Add(MakeShared<FJsonValueObject>(Value));
	}
	Result->SetArrayField(TEXT("boxes"), Boxes);
	Result->SetArrayField(TEXT("spheres"), Spheres);
	Result->SetArrayField(TEXT("sphyls"), Sphyls);
	Result->SetArrayField(TEXT("convex"), Convex);
	Result->SetArrayField(TEXT("tapered_capsules"), Tapered);
	Result->SetNumberField(TEXT("level_sets"), Body->AggGeom.LevelSetElems.Num());
	return Result;
}
}

bool GenerateBodySetupFixtures()
{
	UBodySetup* Body = Create(TEXT("BS_Native"));
	Body->CollisionTraceFlag = CTF_UseComplexAsSimple;
	Body->bDoubleSidedGeometry = true;
	Body->DefaultInstance.SetCollisionProfileName(TEXT("BlockAllDynamic"));
	FKBoxElem Box(4.0f, 5.0f, 6.0f);
	Box.Center = FVector(1.0, 2.0, 3.0);
	Box.Rotation = FRotator(10.0, 20.0, 30.0);
	Box.SetName(TEXT("BoxA"));
	Body->AggGeom.BoxElems.Add(Box);
	FKBoxElem Thin(100.0f, 100.0f, 0.5f);
	Thin.SetContributeToMass(false);
	Thin.SetCollisionEnabled(ECollisionEnabled::QueryOnly);
	Body->AggGeom.BoxElems.Add(Thin);
	FKSphereElem Sphere(7.5f);
	Sphere.Center = FVector(0.0, 0.0, 5.0);
	Body->AggGeom.SphereElems.Add(Sphere);
	FKSphylElem Sphyl(2.0f, 9.0f);
	Sphyl.Center = FVector(0.0, 0.0, -5.0);
	Sphyl.Rotation = FRotator(0.0, 90.0, 0.0);
	Body->AggGeom.SphylElems.Add(Sphyl);
	FKConvexElem Hull;
	for (int32 Corner = 0; Corner < 8; ++Corner)
		Hull.VertexData.Add(FVector(Corner & 1 ? 3.0 : -1.0, Corner & 2 ? 2.5 : -2.0, Corner & 4 ? 8.0 : 0.0));
	Hull.UpdateElemBox();
	Hull.SetTransform(FTransform(FVector(0.5, 0.0, -0.25)));
	Body->AggGeom.ConvexElems.Add(Hull);
	FKTaperedCapsuleElem Capsule(2.0f, 1.0f, 4.0f);
	Capsule.Center = FVector(-3.0, 0.0, 0.0);
	Body->AggGeom.TaperedCapsuleElems.Add(Capsule);
	return Save(Body) && Save(Create(TEXT("BS_Defaults")));
}

bool WriteBodySetupEvidence(const FString& OutputDirectory)
{
	auto RootValue = MakeShared<FJsonObject>();
	RootValue->SetStringField(TEXT("producer"), FString::Printf(TEXT("Unreal %s loaded body setup APIs"), *FEngineVersion::Current().ToString()));
	TArray<TSharedPtr<FJsonValue>> Bodies;
	for (const TCHAR* Name : {TEXT("BS_Native"), TEXT("BS_Defaults")})
	{
		const UBodySetup* Body = LoadObject<UBodySetup>(nullptr, *(FString(FixtureRoot) + Name + TEXT(".") + Name));
		if (!Body) return false;
		Bodies.Add(MakeShared<FJsonValueObject>(Evidence(Body)));
	}
	RootValue->SetArrayField(TEXT("bodies"), Bodies);
	FString Json;
	if (!FJsonSerializer::Serialize(RootValue, TJsonWriterFactory<>::Create(&Json))) return false;
	IFileManager::Get().MakeDirectory(*OutputDirectory, true);
	return FFileHelper::SaveStringToFile(Json, *FPaths::Combine(OutputDirectory, TEXT("body-setups.json")), FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM);
}
