#if WITH_DEV_AUTOMATION_TESTS
#include "Components/StaticMeshComponent.h"
#include "Engine/Engine.h"
#include "Engine/StaticMesh.h"
#include "Engine/StaticMeshActor.h"
#include "Engine/World.h"
#include "HAL/FileManager.h"
#include "HAL/IConsoleManager.h"
#include "Misc/AutomationTest.h"
#include "Misc/CommandLine.h"
#include "Misc/EngineVersion.h"
#include "Misc/FileHelper.h"
#include "Misc/Parse.h"
#include "Misc/Paths.h"
#include "Misc/ScopeExit.h"
#include "Scalability.h"
#include "SceneView.h"
#include "SceneViewExtension.h"
#include "Serialization/JsonReader.h"
#include "Serialization/JsonSerializer.h"
#include "ShaderPipelineCache.h"
#include "ShowFlags.h"
#include "UEShedSceneLibrary.h"
#include "UEShedSceneOverrides.h"
#include "UEShedSceneOverridesTest.h"

namespace
{
using FJson = TSharedPtr<FJsonObject>;
FJson MakeObj()
{
	return MakeShared<FJsonObject>();
}
FJson SceneContractJson()
{
	auto C = MakeObj(), V = MakeObj();
	V->SetNumberField(TEXT("major"), 1);
	V->SetNumberField(TEXT("minor"), 0);
	C->SetStringField(TEXT("name"), TEXT("ue-shed-scene-overrides"));
	C->SetObjectField(TEXT("version"), V);
	return C;
}
} // namespace

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedSceneContractTest, "UEShed.Scene.Contract",
								 EAutomationTestFlags::EditorContext |
									 EAutomationTestFlags::EngineFilter)

bool FUEShedSceneContractTest::RunTest(const FString &Parameters)
{
	FString FixtureDirectory;
	if (!FParse::Value(FCommandLine::Get(), TEXT("UEShedSceneContractFixtures="), FixtureDirectory))
	{
		AddError(TEXT("Supply authoritative scene contract fixtures."));
		return false;
	}
	TArray<FString> Fixtures;
	IFileManager::Get().FindFiles(Fixtures, *FPaths::Combine(FixtureDirectory, TEXT("*.json")),
								  true, false);
	TestEqual(TEXT("Authoritative scene fixture count"), Fixtures.Num(), 11);
	for (const FString &File : Fixtures)
	{
		FString Input, Output;
		FFileHelper::LoadFileToString(Input, *FPaths::Combine(FixtureDirectory, File));
		UUEShedSceneLibrary::ExecuteSceneOverrides(Input, Output);
		FJson Result;
		FJsonSerializer::Deserialize(TJsonReaderFactory<>::Create(Output), Result);
		FString Code;
		if (Result)
			Result->TryGetStringField(TEXT("code"), Code);
		TestEqual(*File, Code == TEXT("invalid_request"), File.StartsWith(TEXT("invalid-")));
	}
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedSceneDescribeAndFlushTest, "UEShed.Scene.DescribeAndFlush",
								 EAutomationTestFlags::EditorContext |
									 EAutomationTestFlags::EngineFilter)

bool FUEShedSceneDescribeAndFlushTest::RunTest(const FString &Parameters)
{
	auto DescribeReq = MakeObj();
	DescribeReq->SetObjectField(TEXT("contract"), SceneContractJson());
	DescribeReq->SetStringField(TEXT("action"), TEXT("describe"));
	auto Described = FUEShedSceneOverrides::Execute(DescribeReq);
	if (!TestEqual(TEXT("Describe succeeds"), Described->GetStringField(TEXT("status")),
				   FString(TEXT("described"))))
		return false;
	const FJson Caps = Described->GetObjectField(TEXT("capabilities"));
	TSet<FString> Flags;
	for (const auto &V : Caps->GetArrayField(TEXT("availableShowFlags")))
		Flags.Add(V->AsString());
	TestTrue(TEXT("Cloud show flag advertised"), Flags.Contains(TEXT("Cloud")));
	TestTrue(TEXT("Fog show flag advertised"), Flags.Contains(TEXT("Fog")));
	TestTrue(TEXT("VolumetricFog show flag advertised"), Flags.Contains(TEXT("VolumetricFog")));
	TestTrue(TEXT("OnScreenDebug show flag advertised"), Flags.Contains(TEXT("OnScreenDebug")));
#if ENGINE_MAJOR_VERSION > 5 || (ENGINE_MAJOR_VERSION == 5 && ENGINE_MINOR_VERSION >= 8)
	TestTrue(TEXT("UE 5.8 DeferredAtmospherePass show flag advertised"),
			 Flags.Contains(TEXT("DeferredAtmospherePass")));
#endif
	const FJson Scal = Described->GetObjectField(TEXT("scalability"));
	TestEqual(TEXT("Scalability hash matches engine"),
			  static_cast<uint32>(Scal->GetNumberField(TEXT("hash"))),
			  Scalability::GetQualityLevels().GetHash());

	auto FlushReq = MakeObj(), Flush = MakeObj(), Streaming = MakeObj();
	Streaming->SetStringField(TEXT("mode"), TEXT("block_pending"));
	Streaming->SetNumberField(TEXT("timeLimitMs"), 1000);
	Flush->SetObjectField(TEXT("world"), Described->GetObjectField(TEXT("world")));
	Flush->SetObjectField(TEXT("streaming"), Streaming);
	Flush->SetBoolField(TEXT("recaptureSky"), true);
	FlushReq->SetObjectField(TEXT("contract"), SceneContractJson());
	FlushReq->SetStringField(TEXT("action"), TEXT("flush"));
	FlushReq->SetObjectField(TEXT("flush"), Flush);
	auto Flushed = FUEShedSceneOverrides::Execute(FlushReq);
	TestEqual(TEXT("Flush succeeds"), Flushed->GetStringField(TEXT("status")),
			  FString(TEXT("flushed")));
	TestTrue(TEXT("Flush includes readiness"), Flushed->HasField(TEXT("readiness")));
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedSceneOverridesLifecycleTest,
								 "UEShed.Scene.OverridesAndLifecycle",
								 EAutomationTestFlags::EditorContext |
									 EAutomationTestFlags::EngineFilter)

bool FUEShedSceneOverridesLifecycleTest::RunTest(const FString &Parameters)
{
	UWorld *World = UWorld::CreateWorld(EWorldType::EditorPreview, false);
	UWorld *OtherWorld = UWorld::CreateWorld(EWorldType::EditorPreview, false);
	if (!World || !OtherWorld)
		return false;

	auto *TaggedActor = World->SpawnActor<AStaticMeshActor>();
	TaggedActor->Tags.Add(FName(TEXT("HideMe")));
	TaggedActor->GetStaticMeshComponent()->SetStaticMesh(
		LoadObject<UStaticMesh>(nullptr, TEXT("/Engine/BasicShapes/Cube.Cube")));
	TaggedActor->PrimaryActorTick.bCanEverTick = true;
	TaggedActor->SetActorTickEnabled(true);

	double Now = FPlatformTime::Seconds();
	UEShedSceneOverridesTest::Clock = [&]() { return Now; };
	UEShedSceneOverridesTest::OverrideTargetWorld = [&]() { return World; };

	const Scalability::FQualityLevels InitialScalability = Scalability::GetQualityLevels();
	const bool InitialScreenMessages = GAreScreenMessagesEnabled;
	IConsoleVariable *CloudCvar =
		IConsoleManager::Get().FindConsoleVariable(TEXT("r.VolumetricCloud"));
	const FString InitialCloudVal = CloudCvar ? CloudCvar->GetString() : TEXT("1");

	ON_SCOPE_EXIT
	{
		Now += 200.0;
		auto SweepReq = MakeObj();
		SweepReq->SetObjectField(TEXT("contract"), SceneContractJson());
		SweepReq->SetStringField(TEXT("action"), TEXT("describe"));
		FUEShedSceneOverrides::Execute(SweepReq);
		Now += 200.0;
		FUEShedSceneOverrides::Execute(SweepReq);
		UEShedSceneOverridesTest::OverrideTargetWorld = nullptr;
		UEShedSceneOverridesTest::Clock = nullptr;
		Scalability::SetQualityLevels(InitialScalability);
		GAreScreenMessagesEnabled = InitialScreenMessages;
		if (CloudCvar)
			CloudCvar->Set(*InitialCloudVal, ECVF_SetByConsole);
		World->DestroyWorld(false);
		OtherWorld->DestroyWorld(false);
	};

	auto DescribeReq = MakeObj();
	DescribeReq->SetObjectField(TEXT("contract"), SceneContractJson());
	DescribeReq->SetStringField(TEXT("action"), TEXT("describe"));
	auto Described = FUEShedSceneOverrides::Execute(DescribeReq);
	const FJson WorldId = Described->GetObjectField(TEXT("world"));

	auto MakeFlag = [](const TCHAR *Name, bool bEnabled) {
		auto O = MakeObj();
		O->SetStringField(TEXT("name"), Name);
		O->SetBoolField(TEXT("enabled"), bEnabled);
		return MakeShared<FJsonValueObject>(O);
	};
	auto MakeCvar = [](const TCHAR *Name, int32 Value) {
		auto O = MakeObj();
		O->SetStringField(TEXT("name"), Name);
		O->SetNumberField(TEXT("value"), Value);
		return MakeShared<FJsonValueObject>(O);
	};
	auto MakeTagRule = [](const TCHAR *Tag) {
		auto O = MakeObj();
		O->SetStringField(TEXT("kind"), TEXT("actor_tag"));
		O->SetStringField(TEXT("tag"), Tag);
		return MakeShared<FJsonValueObject>(O);
	};

	auto Overrides = MakeObj();
	Overrides->SetObjectField(TEXT("world"), WorldId);
	Overrides->SetArrayField(TEXT("showFlags"),
							 {MakeFlag(TEXT("Cloud"), false), MakeFlag(TEXT("Fog"), false),
							  MakeFlag(TEXT("OnScreenDebug"), false)});
	auto Vis = MakeObj();
	Vis->SetStringField(TEXT("mode"), TEXT("hide"));
	Vis->SetArrayField(TEXT("rules"), {MakeTagRule(TEXT("HideMe"))});
	Overrides->SetObjectField(TEXT("visibility"), Vis);
	auto Time = MakeObj();
	Time->SetStringField(TEXT("mode"), TEXT("freeze_materials_and_ticks"));
	Overrides->SetObjectField(TEXT("time"), Time);
	Overrides->SetBoolField(TEXT("screenMessages"), false);
	auto Scal = MakeObj();
	Scal->SetNumberField(TEXT("overall"), 1);
	Overrides->SetObjectField(TEXT("scalability"), Scal);
	if (CloudCvar)
		Overrides->SetArrayField(TEXT("cvars"), {MakeCvar(TEXT("r.VolumetricCloud"), 0)});

	auto AcquireReq = MakeObj();
	AcquireReq->SetObjectField(TEXT("contract"), SceneContractJson());
	AcquireReq->SetStringField(TEXT("action"), TEXT("acquire"));
	AcquireReq->SetStringField(TEXT("leaseId"), TEXT("scene-1"));
	AcquireReq->SetNumberField(TEXT("leaseMs"), 10000);
	AcquireReq->SetObjectField(TEXT("overrides"), Overrides);
	auto Acquired = FUEShedSceneOverrides::Execute(AcquireReq);
	if (!TestEqual(TEXT("Scene lease acquired"), Acquired->GetStringField(TEXT("status")),
				   FString(TEXT("active"))))
		return false;

	const FJson Applied = Acquired->GetObjectField(TEXT("applied"));
	TestEqual(TEXT("3 show flags applied"), Applied->GetIntegerField(TEXT("showFlags")), 3);
	TestEqual(TEXT("1 hidden primitive matched by tag"),
			  Applied->GetIntegerField(TEXT("hiddenPrimitives")), 1);
	TestFalse(TEXT("Actor tick suspended"), TaggedActor->IsActorTickEnabled());
	TestFalse(TEXT("Screen messages disabled"), GAreScreenMessagesEnabled);
	TestEqual(TEXT("Scalability lowered to 1"), Scalability::GetQualityLevels().ShadowQuality, 1);
	if (CloudCvar)
		TestEqual(TEXT("CVar applied"), CloudCvar->GetInt(), 0);

	// Verify FWorldSceneViewExtension affects target world only, never OtherWorld.
	FSceneViewFamily TargetFamily(FSceneViewFamily::ConstructionValues(
		nullptr, World->Scene, FEngineShowFlags(ESFIM_Game)));
	TargetFamily.EngineShowFlags.SetCloud(true);
	TargetFamily.EngineShowFlags.SetFog(true);
	TargetFamily.EngineShowFlags.SetOnScreenDebug(true);
	auto TargetExts = GEngine->ViewExtensions->GatherActiveExtensions(
		FSceneViewExtensionContext(World->Scene));
	for (const auto &Ext : TargetExts)
		Ext->SetupViewFamily(TargetFamily);
	TestFalse(TEXT("Target view family Cloud disabled"), TargetFamily.EngineShowFlags.Cloud);
	TestFalse(TEXT("Target view family Fog disabled"), TargetFamily.EngineShowFlags.Fog);
	TestFalse(TEXT("Target view family OnScreenDebug disabled"),
			  TargetFamily.EngineShowFlags.OnScreenDebug);

	FSceneViewFamily OtherFamily(FSceneViewFamily::ConstructionValues(
		nullptr, OtherWorld->Scene, FEngineShowFlags(ESFIM_Game)));
	OtherFamily.EngineShowFlags.SetCloud(true);
	auto OtherExts = GEngine->ViewExtensions->GatherActiveExtensions(
		FSceneViewExtensionContext(OtherWorld->Scene));
	for (const auto &Ext : OtherExts)
		Ext->SetupViewFamily(OtherFamily);
	TestTrue(TEXT("Other world view family unaffected"), OtherFamily.EngineShowFlags.Cloud);

	auto LeaseReq = [&](const TCHAR *Action, const TCHAR *LeaseId) {
		auto O = MakeObj();
		O->SetObjectField(TEXT("contract"), SceneContractJson());
		O->SetStringField(TEXT("action"), Action);
		O->SetStringField(TEXT("leaseId"), LeaseId);
		O->SetStringField(TEXT("worldId"), WorldId->GetStringField(TEXT("worldId")));
		return O;
	};
	auto RenderTargetView = [&]() {
		FSceneViewFamily Family(FSceneViewFamily::ConstructionValues(
			nullptr, World->Scene, FEngineShowFlags(ESFIM_Game)));
		for (const auto &Ext : GEngine->ViewExtensions->GatherActiveExtensions(
				 FSceneViewExtensionContext(World->Scene)))
			Ext->SetupViewFamily(Family);
	};

	// Actor-list broadcasts (one per World Partition cell load) only mark visibility dirty; the
	// next rendered view or poll rebuilds it once.
	auto *SecondTagged = World->SpawnActor<AStaticMeshActor>();
	SecondTagged->Tags.Add(FName(TEXT("HideMe")));
	SecondTagged->GetStaticMeshComponent()->SetStaticMesh(
		LoadObject<UStaticMesh>(nullptr, TEXT("/Engine/BasicShapes/Cube.Cube")));
	const int32 RefreshesBefore = UEShedSceneOverridesTest::VisibilityRefreshes;
	for (int32 I = 0; I < 64; ++I)
		GEngine->BroadcastLevelActorListChanged();
	TestEqual(TEXT("Actor-list broadcasts do not rescan the world"),
			  UEShedSceneOverridesTest::VisibilityRefreshes, RefreshesBefore);
	RenderTargetView();
	TestEqual(TEXT("Next rendered view rebuilds dirty visibility once"),
			  UEShedSceneOverridesTest::VisibilityRefreshes, RefreshesBefore + 1);
	RenderTargetView();
	TestEqual(TEXT("Clean visibility is not rebuilt per view"),
			  UEShedSceneOverridesTest::VisibilityRefreshes, RefreshesBefore + 1);
	const FJson Polled = FUEShedSceneOverrides::Execute(LeaseReq(TEXT("poll"), TEXT("scene-1")));
	TestEqual(TEXT("Coalesced refresh picks up the newly loaded tagged actor"),
			  Polled->GetObjectField(TEXT("applied"))->GetIntegerField(TEXT("hiddenPrimitives")), 2);

	// An invalid replacement fails before teardown: the active lease keeps its state and revision.
	auto ReplaceWith = [&](int32 Revision, const FJson &ReplacementOverrides) {
		auto O = LeaseReq(TEXT("replace"), TEXT("scene-1"));
		O->SetNumberField(TEXT("revision"), Revision);
		O->SetObjectField(TEXT("overrides"), ReplacementOverrides);
		return FUEShedSceneOverrides::Execute(O);
	};
	auto BadReplaceFlag = MakeObj();
	BadReplaceFlag->SetObjectField(TEXT("world"), WorldId);
	BadReplaceFlag->SetArrayField(TEXT("showFlags"), {MakeFlag(TEXT("NotARealShowFlag"), false)});
	auto BadReplaceCvar = MakeObj();
	BadReplaceCvar->SetObjectField(TEXT("world"), WorldId);
	BadReplaceCvar->SetArrayField(TEXT("cvars"),
								  {MakeCvar(TEXT("ueshed.test.NotARealConsoleVariable"), 1)});
	auto BadReplaceEditor = MakeObj();
	BadReplaceEditor->SetObjectField(TEXT("world"), WorldId);
	BadReplaceEditor->SetBoolField(TEXT("editorPreviews"), true);
	const TPair<FJson, const TCHAR *> BadReplacements[] = {
		{BadReplaceFlag, TEXT("unknown_show_flag")},
		{BadReplaceCvar, TEXT("unknown_cvar")},
		{BadReplaceEditor, TEXT("editor_capability_unavailable")}};
	for (const auto &Bad : BadReplacements)
	{
		TestEqual(FString::Printf(TEXT("Invalid replacement rejected with %s"), Bad.Value),
				  ReplaceWith(1, Bad.Key)->GetStringField(TEXT("code")), FString(Bad.Value));
		const FJson After = FUEShedSceneOverrides::Execute(LeaseReq(TEXT("poll"), TEXT("scene-1")));
		TestEqual(TEXT("Rejected replacement keeps the lease active"),
				  After->GetStringField(TEXT("status")), FString(TEXT("active")));
		TestEqual(TEXT("Rejected replacement keeps the revision"),
				  After->GetIntegerField(TEXT("revision")), 0);
		TestEqual(TEXT("Rejected replacement keeps show flags"),
				  After->GetObjectField(TEXT("applied"))->GetIntegerField(TEXT("showFlags")), 3);
		TestEqual(TEXT("Rejected replacement keeps visibility"),
				  After->GetObjectField(TEXT("applied"))->GetIntegerField(TEXT("hiddenPrimitives")),
				  2);
		TestFalse(TEXT("Rejected replacement keeps screen messages override"),
				  GAreScreenMessagesEnabled);
		TestFalse(TEXT("Rejected replacement keeps ticks suspended"),
				  TaggedActor->IsActorTickEnabled());
	}
	const FJson Replaced = ReplaceWith(1, Overrides);
	TestEqual(TEXT("Valid replacement after rejections is active"),
			  Replaced->GetStringField(TEXT("status")), FString(TEXT("active")));
	TestEqual(TEXT("Valid replacement advances the revision"),
			  Replaced->GetIntegerField(TEXT("revision")), 1);

	// Second concurrent global-mutating lease must fail with global_conflict.
	auto ConflictReq = MakeObj();
	ConflictReq->SetObjectField(TEXT("contract"), SceneContractJson());
	ConflictReq->SetStringField(TEXT("action"), TEXT("acquire"));
	ConflictReq->SetStringField(TEXT("leaseId"), TEXT("scene-2"));
	ConflictReq->SetNumberField(TEXT("leaseMs"), 10000);
	ConflictReq->SetObjectField(TEXT("overrides"), Overrides);
	TestEqual(TEXT("Concurrent global lease rejected"),
			  FUEShedSceneOverrides::Execute(ConflictReq)->GetStringField(TEXT("code")),
			  FString(TEXT("global_conflict")));

	// Unknown show flag rejected before mutation.
	auto BadFlagOverrides = MakeObj();
	BadFlagOverrides->SetObjectField(TEXT("world"), WorldId);
	BadFlagOverrides->SetArrayField(TEXT("showFlags"), {MakeFlag(TEXT("NotARealShowFlag"), false)});
	auto BadFlagReq = MakeObj();
	BadFlagReq->SetObjectField(TEXT("contract"), SceneContractJson());
	BadFlagReq->SetStringField(TEXT("action"), TEXT("acquire"));
	BadFlagReq->SetStringField(TEXT("leaseId"), TEXT("scene-badflag"));
	BadFlagReq->SetNumberField(TEXT("leaseMs"), 10000);
	BadFlagReq->SetObjectField(TEXT("overrides"), BadFlagOverrides);
	TestEqual(TEXT("Unknown show flag rejected"),
			  FUEShedSceneOverrides::Execute(BadFlagReq)->GetStringField(TEXT("code")),
			  FString(TEXT("unknown_show_flag")));

	// Release restores everything cleanly.
	auto ReleaseReq = MakeObj();
	ReleaseReq->SetObjectField(TEXT("contract"), SceneContractJson());
	ReleaseReq->SetStringField(TEXT("action"), TEXT("release"));
	ReleaseReq->SetStringField(TEXT("leaseId"), TEXT("scene-1"));
	ReleaseReq->SetStringField(TEXT("worldId"), WorldId->GetStringField(TEXT("worldId")));
	TestEqual(TEXT("Scene lease released cleanly"),
			  FUEShedSceneOverrides::Execute(ReleaseReq)->GetStringField(TEXT("status")),
			  FString(TEXT("released")));
	TestTrue(TEXT("Actor tick restored"), TaggedActor->IsActorTickEnabled());
	TestEqual(TEXT("Screen messages restored"), GAreScreenMessagesEnabled, InitialScreenMessages);
	TestEqual(TEXT("Scalability restored"), Scalability::GetQualityLevels().GetHash(),
			  InitialScalability.GetHash());
	if (CloudCvar)
		TestEqual(TEXT("CVar restored"), CloudCvar->GetString(), InitialCloudVal);

	// External CVar change detected and preserved as restoration_conflict.
	if (CloudCvar)
	{
		auto ConflictOverrides = MakeObj();
		ConflictOverrides->SetObjectField(TEXT("world"), WorldId);
		ConflictOverrides->SetArrayField(TEXT("cvars"), {MakeCvar(TEXT("r.VolumetricCloud"), 0)});
		auto Req = MakeObj();
		Req->SetObjectField(TEXT("contract"), SceneContractJson());
		Req->SetStringField(TEXT("action"), TEXT("acquire"));
		Req->SetStringField(TEXT("leaseId"), TEXT("scene-cvar-conflict"));
		Req->SetNumberField(TEXT("leaseMs"), 10000);
		Req->SetObjectField(TEXT("overrides"), ConflictOverrides);
		TestEqual(TEXT("CVar lease acquired"),
				  FUEShedSceneOverrides::Execute(Req)->GetStringField(TEXT("status")),
				  FString(TEXT("active")));
		CloudCvar->Set(TEXT("1"), ECVF_SetByConsole);
		auto Rel = MakeObj();
		Rel->SetObjectField(TEXT("contract"), SceneContractJson());
		Rel->SetStringField(TEXT("action"), TEXT("release"));
		Rel->SetStringField(TEXT("leaseId"), TEXT("scene-cvar-conflict"));
		Rel->SetStringField(TEXT("worldId"), WorldId->GetStringField(TEXT("worldId")));
		TestEqual(TEXT("External CVar change reports restoration_conflict"),
				  FUEShedSceneOverrides::Execute(Rel)->GetStringField(TEXT("code")),
				  FString(TEXT("restoration_conflict")));
		TestEqual(TEXT("External CVar value preserved"), CloudCvar->GetInt(), 1);
		CloudCvar->Unset(ECVF_SetByConsole);
		CloudCvar->SetFlags(static_cast<EConsoleVariableFlags>(
			(CloudCvar->GetFlags() & ~ECVF_SetByMask) | ECVF_SetByConstructor));
		CloudCvar->Set(*InitialCloudVal, ECVF_SetByConstructor);
	}

	// PSO batching pause is reference counted by the engine. Flushes and leases change it only when
	// the state differs, and a lease restores only its own change.
	auto FlushPso = [&](const TCHAR *Mode) {
		auto Pso = MakeObj(), Flush = MakeObj(), Req = MakeObj();
		Pso->SetStringField(TEXT("mode"), Mode);
		Pso->SetNumberField(TEXT("timeLimitMs"), 0);
		Flush->SetObjectField(TEXT("world"), WorldId);
		Flush->SetObjectField(TEXT("pso"), Pso);
		Req->SetObjectField(TEXT("contract"), SceneContractJson());
		Req->SetStringField(TEXT("action"), TEXT("flush"));
		Req->SetObjectField(TEXT("flush"), Flush);
		return FUEShedSceneOverrides::Execute(Req)->GetStringField(TEXT("status"));
	};
	auto PsoLease = [&](const TCHAR *LeaseId, const TCHAR *Mode) {
		auto PsoOverrides = MakeObj();
		PsoOverrides->SetObjectField(TEXT("world"), WorldId);
		PsoOverrides->SetStringField(TEXT("psoBatching"), Mode);
		auto Req = MakeObj();
		Req->SetObjectField(TEXT("contract"), SceneContractJson());
		Req->SetStringField(TEXT("action"), TEXT("acquire"));
		Req->SetStringField(TEXT("leaseId"), LeaseId);
		Req->SetNumberField(TEXT("leaseMs"), 10000);
		Req->SetObjectField(TEXT("overrides"), PsoOverrides);
		return FUEShedSceneOverrides::Execute(Req)->GetStringField(TEXT("status"));
	};
	auto ReleasePso = [&](const TCHAR *LeaseId) {
		return FUEShedSceneOverrides::Execute(LeaseReq(TEXT("release"), LeaseId))
			->GetStringField(TEXT("status"));
	};
	const bool InitiallyPaused = FShaderPipelineCache::IsBatchingPaused();
	TestEqual(TEXT("PSO resume flush succeeds"), FlushPso(TEXT("resume")), FString(TEXT("flushed")));
	if (FShaderPipelineCache::IsBatchingPaused())
		AddInfo(TEXT("The shader pipeline cache is unavailable or held paused by another owner; "
					 "skipped PSO pause-count checks."));
	else
	{
		FlushPso(TEXT("resume"));
		TestFalse(TEXT("Repeated resume leaves batching running"),
				  FShaderPipelineCache::IsBatchingPaused());
		FlushPso(TEXT("pause"));
		FlushPso(TEXT("pause"));
		TestTrue(TEXT("Pause flush pauses batching"), FShaderPipelineCache::IsBatchingPaused());
		FlushPso(TEXT("resume"));
		TestFalse(TEXT("Repeated pause flushes do not stack the engine pause count"),
				  FShaderPipelineCache::IsBatchingPaused());

		TestEqual(TEXT("Paused PSO lease acquired"), PsoLease(TEXT("pso-pause"), TEXT("paused")),
				  FString(TEXT("active")));
		TestTrue(TEXT("Lease pauses running batching"), FShaderPipelineCache::IsBatchingPaused());
		TestEqual(TEXT("Paused PSO lease released"), ReleasePso(TEXT("pso-pause")),
				  FString(TEXT("released")));
		TestFalse(TEXT("Release undoes the lease's own pause"),
				  FShaderPipelineCache::IsBatchingPaused());

		FlushPso(TEXT("pause"));
		TestEqual(TEXT("Paused PSO lease over an external pause acquired"),
				  PsoLease(TEXT("pso-external"), TEXT("paused")), FString(TEXT("active")));
		ReleasePso(TEXT("pso-external"));
		TestTrue(TEXT("Release preserves a pause the lease did not make"),
				 FShaderPipelineCache::IsBatchingPaused());

		TestEqual(TEXT("Fast PSO lease acquired"), PsoLease(TEXT("pso-fast"), TEXT("fast")),
				  FString(TEXT("active")));
		TestFalse(TEXT("Fast lease resumes paused batching"),
				  FShaderPipelineCache::IsBatchingPaused());
		ReleasePso(TEXT("pso-fast"));
		TestTrue(TEXT("Release re-pauses what the fast lease resumed"),
				 FShaderPipelineCache::IsBatchingPaused());
		FlushPso(TEXT("resume"));
		TestFalse(TEXT("PSO pause count returns to zero"), FShaderPipelineCache::IsBatchingPaused());
	}
	if (InitiallyPaused != FShaderPipelineCache::IsBatchingPaused())
		FlushPso(InitiallyPaused ? TEXT("pause") : TEXT("resume"));
	return true;
}
#endif
