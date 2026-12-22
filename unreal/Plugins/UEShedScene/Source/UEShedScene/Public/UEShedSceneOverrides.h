#pragma once

#include "CoreMinimal.h"
#include "Dom/JsonObject.h"

class UWorld;

/** Optional editor-only bridge registered by UEShedSceneEditor; absent in Runtime/Test builds. */
struct UESHEDSCENE_API FUEShedSceneEditorHooks
{
	TFunction<UWorld *()> GetEditorWorld;
	TFunction<UWorld *()> GetPlayWorld;
	TFunction<void(int32 &OutAssets, int32 &OutShaders, int32 &OutDistanceFields)> ReadCompilation;
	TFunction<bool(bool bFinishAll, int32 TimeLimitMs)> FlushCompilation;
	TFunction<int32(UWorld *World, const FString &LeaseId)> ApplyEditorPreviews;
	TFunction<void(const FString &LeaseId, bool bRecreateRenderState)> RestoreEditorPreviews;
	TFunction<bool(UWorld *World, const TSharedPtr<FJsonObject> &ViewportSpec, const FString &LeaseId,
				   FString &OutErrorCode, FString &OutErrorMessage)>
		ApplyEditorViewport;
	TFunction<bool(const FString &LeaseId, FString &OutConflictMessage)> RestoreEditorViewport;
};

/** Game-thread-only shared native boundary. Requests match ue-shed-scene-overrides 1.0. */
class UESHEDSCENE_API FUEShedSceneOverrides
{
  public:
	static TSharedPtr<FJsonObject> Execute(const TSharedPtr<FJsonObject> &Request);
	static void RegisterEditorHooks(const FUEShedSceneEditorHooks &InHooks);
	static void UnregisterEditorHooks();
	static void OnPreBeginPIE();
	static void OnEndPIE();
	static void Startup();
	static void Shutdown();
};
