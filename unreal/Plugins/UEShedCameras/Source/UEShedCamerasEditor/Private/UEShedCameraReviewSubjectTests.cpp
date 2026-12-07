#if WITH_DEV_AUTOMATION_TESTS
#include "Components/StaticMeshComponent.h"
#include "Editor.h"
#include "Engine/StaticMesh.h"
#include "Engine/StaticMeshActor.h"
#include "FileHelpers.h"
#include "Misc/AutomationTest.h"
#include "Misc/ScopeExit.h"
#include "UEShedCameraRenderSession.h"
#include "UEShedCameraReviewLibrary.h"
#include "WorldPartition/WorldPartition.h"
#include "WorldPartition/WorldPartitionHandle.h"

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedCameraReviewUnloadedSubjectTest, "UEShed.Cameras.Review.UnloadedSubject",
								 EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

bool FUEShedCameraReviewUnloadedSubjectTest::RunTest(const FString &Parameters)
{
	if (!GEditor || !GEditor->GetEditorWorldContext().World() || GEditor->PlayWorld)
	{
		AddError(TEXT("Open an editor world without Play or Simulate."));
		return false;
	}
	const FString Previous = GEditor->GetEditorWorldContext().World()->GetOutermost()->GetName();
	if (GEditor->GetEditorWorldContext().World()->GetOutermost()->IsDirty())
	{
		AddError(TEXT("Run in a clean disposable automation project."));
		return false;
	}
	ON_SCOPE_EXIT
	{
		UEditorLoadingAndSavingUtils::LoadMap(Previous);
	};
	// A saved partitioned map whose one actor lives in its own external package.
	UWorld *World = GEditor->NewMap(true);
	if (!World || !World->GetWorldPartition())
	{
		AddError(TEXT("Could not create a World Partition map."));
		return false;
	}
	const FString Map = TEXT("/Game/ReviewSubjectFixture/L_") + FGuid::NewGuid().ToString(EGuidFormats::Digits);
	if (!UEditorLoadingAndSavingUtils::SaveMap(World, Map))
		return false;
	FActorSpawnParameters Spawn;
	Spawn.bCreateActorPackage = true;
	auto *Actor = World->SpawnActor<AStaticMeshActor>(FVector(200, -300, 100), FRotator::ZeroRotator, Spawn);
	if (!Actor)
		return false;
	Actor->SetActorLabel(TEXT("ReviewSubject"));
	Actor->GetStaticMeshComponent()->SetStaticMesh(
		LoadObject<UStaticMesh>(nullptr, TEXT("/Engine/BasicShapes/Cube.Cube")));
	const FGuid SubjectGuid = Actor->GetActorGuid();
	const FString ActorGuid = SubjectGuid.ToString(EGuidFormats::UniqueObjectGuid).ToLower();
	if (!UEditorLoadingAndSavingUtils::SavePackages({Actor->GetExternalPackage(), World->GetOutermost()}, false))
		return false;
	GEditor->NewMap();
	// Reopening loads no region, so the actor is known only by its descriptor.
	World = UEditorLoadingAndSavingUtils::LoadMap(Map);
	if (!World || !World->GetWorldPartition())
		return false;
	const FString MapPath = World->GetOutermost()->GetName();

	FString Output;
	UUEShedCameraReviewLibrary::InspectReviewSubjectByGuid(ActorGuid, Output);
	auto Unloaded = UEShedCameraJson(Output);
	if (!TestTrue(TEXT("Unloaded inspection is JSON"), Unloaded.IsValid()))
		return false;
	TestEqual(TEXT("Unloaded subject fails"), Unloaded->GetStringField(TEXT("status")), FString(TEXT("failed")));
	TestEqual(TEXT("Unloaded subject is not reported missing"), Unloaded->GetStringField(TEXT("code")),
			  FString(TEXT("subject_unloaded")));
	TestTrue(TEXT("Unloaded subject is retry-safe"), Unloaded->GetBoolField(TEXT("retrySafe")));
	TestEqual(TEXT("Unloaded subject uses selection minor 2"),
			  Unloaded->GetObjectField(TEXT("contract"))->GetObjectField(TEXT("version"))->GetIntegerField(TEXT("minor")),
			  2);
	const TSharedPtr<FJsonObject> *Descriptor = nullptr;
	if (!TestTrue(TEXT("Unloaded subject carries its descriptor"),
				  Unloaded->TryGetObjectField(TEXT("unloadedSubject"), Descriptor)))
		return false;
	TestEqual(TEXT("Descriptor actor GUID"), (*Descriptor)->GetStringField(TEXT("actorGuid")), ActorGuid);
	TestTrue(TEXT("Descriptor container names the map package"),
			 (*Descriptor)->GetStringField(TEXT("containerId")).StartsWith(MapPath + TEXT(":")));
	TestEqual(TEXT("Descriptor label"), (*Descriptor)->GetStringField(TEXT("label")), FString(TEXT("ReviewSubject")));
	const TSharedPtr<FJsonObject> *Bounds = nullptr;
	if (TestTrue(TEXT("Descriptor has editor bounds"), (*Descriptor)->TryGetObjectField(TEXT("editorBounds"), Bounds)))
		TestEqual(TEXT("Editor bounds centre"),
				  (*Bounds)->GetObjectField(TEXT("center"))->GetNumberField(TEXT("x")), 200.0, 1.0);
	TestEqual(TEXT("Descriptor data layers"), (*Descriptor)->GetArrayField(TEXT("dataLayers")).Num(), 0);
	TestTrue(TEXT("Descriptor is spatially loaded"), (*Descriptor)->GetBoolField(TEXT("spatiallyLoaded")));
	TestFalse(TEXT("Descriptor explains why it is unloaded"),
			  (*Descriptor)->GetStringField(TEXT("unloadedReason")).IsEmpty());

	const FString Absent = FGuid::NewGuid().ToString(EGuidFormats::UniqueObjectGuid).ToLower();
	UUEShedCameraReviewLibrary::InspectReviewSubjectByGuid(Absent, Output);
	auto Missing = UEShedCameraJson(Output);
	TestEqual(TEXT("A GUID with no descriptor is missing"), Missing->GetStringField(TEXT("code")),
			  FString(TEXT("subject_not_found")));
	TestFalse(TEXT("A missing subject has no descriptor"), Missing->HasField(TEXT("unloadedSubject")));
	TestEqual(TEXT("A missing subject keeps selection minor 1"),
			  Missing->GetObjectField(TEXT("contract"))->GetObjectField(TEXT("version"))->GetIntegerField(TEXT("minor")),
			  1);

	// Actor-relative cameras tell the two apart too.
	const auto Realize = [&](const FString &Guid) {
		const FString Pose = TEXT("{\"aspectRatio\":\"16:9\",\"fieldOfViewDegrees\":60,\"projection\":\"perspective\","
								  "\"location\":{\"x\":-500,\"y\":0,\"z\":200},\"rotation\":{\"pitch\":0,\"roll\":0,"
								  "\"yaw\":0}}");
		const FString Request = FString::Printf(
			TEXT("{\"contract\":{\"name\":\"ue-shed-review-render-stages\",\"version\":{\"major\":1,\"minor\":0}},"
				 "\"viewpoint\":{\"kind\":\"target_relative\",\"relativePose\":%s,\"targetSnapshot\":{\"location\":"
				 "{\"x\":0,\"y\":0,\"z\":0},\"rotation\":{\"pitch\":0,\"roll\":0,\"yaw\":0}}},\"subject\":{\"kind\":"
				 "\"actor_guid\",\"actorGuid\":\"%s\"},\"expectedMapPath\":\"%s\"}"),
			*Pose, *Guid, *MapPath);
		FString Result;
		UUEShedCameraReviewLibrary::ResolveReviewViewpoint(Request, Result);
		const auto Json = UEShedCameraJson(Result);
		return Json.IsValid() && Json->HasField(TEXT("code")) ? Json->GetStringField(TEXT("code")) : Result;
	};
	TestEqual(TEXT("Relative realization: unloaded"), Realize(ActorGuid), FString(TEXT("subject_unloaded")));
	TestEqual(TEXT("Relative realization: missing"), Realize(Absent), FString(TEXT("subject_not_found")));

	// Loading the actor's descriptor makes the same GUID resolve.
	{
		FWorldPartitionReference Loaded(World->GetWorldPartition(), SubjectGuid);
		UUEShedCameraReviewLibrary::InspectReviewSubjectByGuid(ActorGuid, Output);
		auto Selected = UEShedCameraJson(Output);
		TestEqual(TEXT("A loaded subject resolves"), Selected->GetStringField(TEXT("status")),
				  FString(TEXT("selected")));
		TestEqual(TEXT("A loaded subject keeps selection minor 1"),
				  Selected->GetObjectField(TEXT("contract"))->GetObjectField(TEXT("version"))->GetIntegerField(TEXT("minor")),
				  1);
	}
	TestFalse(TEXT("Inspection does not dirty the map"), World->GetOutermost()->IsDirty());
	return true;
}
#endif
