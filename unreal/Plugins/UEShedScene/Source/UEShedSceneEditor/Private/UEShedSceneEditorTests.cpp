#if WITH_DEV_AUTOMATION_TESTS
#include "Editor.h"
#include "EditorViewportClient.h"
#include "Engine/World.h"
#include "LevelEditorViewport.h"
#include "Misc/AutomationTest.h"
#include "Misc/ScopeExit.h"
#include "UEShedSceneOverrides.h"

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedSceneEditorCompositionTest, "UEShed.Scene.EditorComposition",
								 EAutomationTestFlags::EditorContext |
									 EAutomationTestFlags::EngineFilter)

bool FUEShedSceneEditorCompositionTest::RunTest(const FString &Parameters)
{
	if (!GEditor || !GEditor->GetEditorWorldContext().World() || GEditor->PlayWorld)
		return false;
	UWorld *World = GEditor->GetEditorWorldContext().World();
	const bool DirtyBefore = World->GetOutermost()->IsDirty();

	auto MakeObj = []() { return MakeShared<FJsonObject>(); };
	auto Contract = MakeObj(), Version = MakeObj();
	Version->SetNumberField(TEXT("major"), 1);
	Version->SetNumberField(TEXT("minor"), 0);
	Contract->SetStringField(TEXT("name"), TEXT("ue-shed-scene-overrides"));
	Contract->SetObjectField(TEXT("version"), Version);

	auto DescribeReq = MakeObj();
	DescribeReq->SetObjectField(TEXT("contract"), Contract);
	DescribeReq->SetStringField(TEXT("action"), TEXT("describe"));
	DescribeReq->SetStringField(TEXT("targetWorld"), TEXT("active_editor"));
	auto Described = FUEShedSceneOverrides::Execute(DescribeReq);
	if (!TestEqual(TEXT("Editor describe succeeds"), Described->GetStringField(TEXT("status")),
				   FString(TEXT("described"))))
		return false;
	TestTrue(TEXT("Editor capability module reported"),
			 Described->GetObjectField(TEXT("capabilities"))->GetBoolField(TEXT("editorModule")));
	TestTrue(TEXT("Editor compilation readiness reported"),
			 Described->GetObjectField(TEXT("readiness"))->HasField(TEXT("remainingCompiledAssets")));

	const auto WorldId = Described->GetObjectField(TEXT("world"));
	auto FlagCloud = MakeObj();
	FlagCloud->SetStringField(TEXT("name"), TEXT("Cloud"));
	FlagCloud->SetBoolField(TEXT("enabled"), false);
	auto Overrides = MakeObj();
	Overrides->SetObjectField(TEXT("world"), WorldId);
	Overrides->SetArrayField(TEXT("showFlags"), {MakeShared<FJsonValueObject>(FlagCloud)});
	Overrides->SetBoolField(TEXT("editorPreviews"), true);

	auto AcquireReq = MakeObj();
	AcquireReq->SetObjectField(TEXT("contract"), Contract);
	AcquireReq->SetStringField(TEXT("action"), TEXT("acquire"));
	AcquireReq->SetStringField(TEXT("leaseId"), TEXT("editor-comp-1"));
	AcquireReq->SetNumberField(TEXT("leaseMs"), 60000);
	AcquireReq->SetObjectField(TEXT("overrides"), Overrides);

	auto Release = [&]() {
		auto Rel = MakeObj();
		Rel->SetObjectField(TEXT("contract"), Contract);
		Rel->SetStringField(TEXT("action"), TEXT("release"));
		Rel->SetStringField(TEXT("leaseId"), TEXT("editor-comp-1"));
		Rel->SetStringField(TEXT("worldId"), WorldId->GetStringField(TEXT("worldId")));
		return FUEShedSceneOverrides::Execute(Rel);
	};
	ON_SCOPE_EXIT { Release(); };

	auto Acquired = FUEShedSceneOverrides::Execute(AcquireReq);
	if (!TestEqual(TEXT("Editor scene lease acquired"), Acquired->GetStringField(TEXT("status")),
				   FString(TEXT("active"))))
		return false;

	// Prove UEShedScene never sets EnableOverrideEngineShowFlags (zero viewport_locked collision
	// with UEShedCameras).
	for (FLevelEditorViewportClient *Client : GEditor->GetLevelViewportClients())
		if (Client && Client->GetWorld() == World)
			TestFalse(TEXT("Level viewport OverrideShowFlagsFunc remains unused"),
					  Client->IsEngineShowFlagsOverrideEnabled());

	TestEqual(TEXT("Editor scene lease released cleanly"), Release()->GetStringField(TEXT("status")),
			  FString(TEXT("released")));
	TestEqual(TEXT("Map dirty state unchanged"), World->GetOutermost()->IsDirty(), DirtyBefore);
	return true;
}
#endif
