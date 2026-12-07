#include "AssetCompilingManager.h"
#include "Components/ChildActorComponent.h"
#include "DistanceFieldAtlas.h"
#include "Editor.h"
#include "EditorViewportClient.h"
#include "Engine/World.h"
#include "EngineUtils.h"
#include "GameFramework/Actor.h"
#include "LevelEditorViewport.h"
#include "Modules/ModuleManager.h"
#include "ShaderCompiler.h"
#include "UEShedSceneOverrides.h"
#include "UObject/ObjectSaveContext.h"
#include "UObject/Package.h"

namespace
{
struct FPreviewHold
{
	int32 Holders = 0;
	bool bSuspended = false;
};

struct FViewportSnapshot
{
	FEditorViewportClient *Client = nullptr;
	EViewModeIndex OrigPersp = VMI_Lit;
	EViewModeIndex OrigOrtho = VMI_Lit;
	EViewModeIndex AppliedPersp = VMI_Lit;
	EViewModeIndex AppliedOrtho = VMI_Lit;
	FExposureSettings OrigExposure;
	FExposureSettings AppliedExposure;
	bool bOrigGameView = false;
	bool bAppliedGameView = false;
	bool bSetViewMode = false;
	bool bSetExposure = false;
	bool bSetGameView = false;
};

TMap<TWeakObjectPtr<AActor>, FPreviewHold> PreviewLedger;
TMap<FString, TArray<TWeakObjectPtr<AActor>>> PreviewByLease;
TMap<FString, FViewportSnapshot> ViewportByLease;

bool IsEditorPreviewCandidate(const AActor *Actor, const TSet<const AActor *> &Revealed)
{
	if (!Actor || !Actor->bIsEditorOnlyActor)
		return false;
	const UChildActorComponent *Parent = Actor->GetParentComponent();
	if (!Parent || Parent->GetChildActor() != Actor)
		return false;
	const AActor *Owner = Parent->GetOwner();
	return Parent->IsEditorOnly() || (Owner && (Owner->IsEditorOnly() || Revealed.Contains(Owner)));
}

int32 ApplyPreviewsForLease(UWorld *World, const FString &LeaseId)
{
	for (auto It = PreviewLedger.CreateIterator(); It; ++It)
		if (!It.Key().IsValid())
			It.RemoveCurrent();
	TArray<TWeakObjectPtr<AActor>> &Mine = PreviewByLease.FindOrAdd(LeaseId);
	Mine.RemoveAll([](const TWeakObjectPtr<AActor> &A) { return !A.IsValid(); });
	if (!World)
		return Mine.Num();
	TSet<const AActor *> MineSet, KnownSet;
	for (const auto &A : Mine)
		MineSet.Add(A.Get());
	for (const auto &Pair : PreviewLedger)
		KnownSet.Add(Pair.Key.Get());
	bool bChanged = false;
	for (TActorIterator<AActor> It(World); It; ++It)
	{
		AActor *Actor = *It;
		if (MineSet.Contains(Actor))
		{
			if (!Actor->bIsEditorOnlyActor)
				continue;
			Actor->bIsEditorOnlyActor = false;
			PreviewLedger.FindOrAdd(Actor).bSuspended = false;
			Actor->MarkComponentsRenderStateDirty();
			bChanged = true;
			continue;
		}
		const bool bShared = KnownSet.Contains(Actor);
		if (!bShared && !IsEditorPreviewCandidate(Actor, KnownSet))
			continue;
		if (Actor->bIsEditorOnlyActor)
		{
			Actor->bIsEditorOnlyActor = false;
			if (Actor->IsEditorOnly())
			{
				Actor->bIsEditorOnlyActor = true;
				continue;
			}
			Actor->MarkComponentsRenderStateDirty();
			bChanged = true;
		}
		FPreviewHold &Hold = PreviewLedger.FindOrAdd(Actor);
		Hold.bSuspended = false;
		++Hold.Holders;
		KnownSet.Add(Actor);
		MineSet.Add(Actor);
		Mine.Add(Actor);
	}
	if (bChanged)
		World->SendAllEndOfFrameUpdates();
	return Mine.Num();
}

void RestorePreviewsForLease(const FString &LeaseId, bool bRecreateRenderState)
{
	TArray<TWeakObjectPtr<AActor>> Revealed;
	if (!PreviewByLease.RemoveAndCopyValue(LeaseId, Revealed))
		return;
	for (const auto &Weak : Revealed)
	{
		FPreviewHold *Hold = PreviewLedger.Find(Weak);
		if (!Hold || --Hold->Holders > 0)
			continue;
		PreviewLedger.Remove(Weak);
		if (AActor *Actor = Weak.Get())
		{
			Actor->bIsEditorOnlyActor = true;
			if (bRecreateRenderState)
				Actor->MarkComponentsRenderStateDirty();
		}
	}
}

void PreSaveObject(UObject *Object, FObjectPreSaveContext)
{
	AActor *Actor = Cast<AActor>(Object);
	if (!Actor || Actor->bIsEditorOnlyActor)
		return;
	if (FPreviewHold *Hold = PreviewLedger.Find(Actor))
	{
		Actor->bIsEditorOnlyActor = true;
		Hold->bSuspended = true;
	}
}

void PostSavePackage(const FString &, UPackage *Package, FObjectPostSaveContext)
{
	if (!Package)
		return;
	for (auto &Pair : PreviewLedger)
	{
		AActor *Actor = Pair.Key.Get();
		if (Actor && Pair.Value.bSuspended && Actor->GetOutermost() == Package)
		{
			Actor->bIsEditorOnlyActor = false;
			Pair.Value.bSuspended = false;
		}
	}
}

FEditorViewportClient *FindActiveEditorViewport(UWorld *World)
{
	if (!GEditor)
		return nullptr;
	for (FLevelEditorViewportClient *Client : GEditor->GetLevelViewportClients())
		if (Client && Client->GetWorld() == World && Client->IsPerspective())
			return Client;
	for (FLevelEditorViewportClient *Client : GEditor->GetLevelViewportClients())
		if (Client && Client->GetWorld() == World)
			return Client;
	return nullptr;
}

EViewModeIndex ParseViewMode(const FString &Name)
{
	if (Name == TEXT("unlit"))
		return VMI_Unlit;
	if (Name == TEXT("lighting_only"))
		return VMI_LightingOnly;
	if (Name == TEXT("detail_lighting"))
		return VMI_Lit_DetailLighting;
	if (Name == TEXT("wireframe"))
		return VMI_BrushWireframe;
	return VMI_Lit;
}

bool ApplyEditorViewportForLease(UWorld *World, const TSharedPtr<FJsonObject> &Spec,
								 const FString &LeaseId, FString &OutErrorCode,
								 FString &OutErrorMessage)
{
	FEditorViewportClient *Client = FindActiveEditorViewport(World);
	if (!Client)
	{
		OutErrorCode = TEXT("editor_viewport_unavailable");
		OutErrorMessage = TEXT("No active Level Editor viewport is open for this world.");
		return false;
	}
	FViewportSnapshot Snap;
	Snap.Client = Client;
	Snap.OrigPersp = Client->GetPerspViewMode();
	Snap.OrigOrtho = Client->GetOrthoViewMode();
	Snap.OrigExposure = Client->ExposureSettings;
	Snap.bOrigGameView = Client->IsInGameView();
	if (Spec->HasField(TEXT("viewMode")))
	{
		const EViewModeIndex Mode = ParseViewMode(Spec->GetStringField(TEXT("viewMode")));
		Client->SetViewModes(Mode, Mode);
		Snap.AppliedPersp = Client->GetPerspViewMode();
		Snap.AppliedOrtho = Client->GetOrthoViewMode();
		Snap.bSetViewMode = true;
	}
	if (Spec->HasField(TEXT("fixedEV100")))
	{
		Client->ExposureSettings.bFixed = true;
		Client->ExposureSettings.FixedEV100 =
			static_cast<float>(Spec->GetNumberField(TEXT("fixedEV100")));
		Snap.AppliedExposure = Client->ExposureSettings;
		Snap.bSetExposure = true;
	}
	if (Spec->HasField(TEXT("gameView")))
	{
		Client->SetGameView(Spec->GetBoolField(TEXT("gameView")));
		Snap.bAppliedGameView = Client->IsInGameView();
		Snap.bSetGameView = true;
	}
	ViewportByLease.Add(LeaseId, Snap);
	return true;
}

bool RestoreEditorViewportForLease(const FString &LeaseId, FString &OutConflict)
{
	FViewportSnapshot Snap;
	if (!ViewportByLease.RemoveAndCopyValue(LeaseId, Snap) || !Snap.Client)
		return true;
	bool bAlive = false;
	if (GEditor)
		for (FLevelEditorViewportClient *Client : GEditor->GetLevelViewportClients())
			if (Client == Snap.Client)
				bAlive = true;
	if (!bAlive)
		return true;
	bool bClean = true;
	if (Snap.bSetViewMode)
	{
		if (Snap.Client->GetPerspViewMode() != Snap.AppliedPersp ||
			Snap.Client->GetOrthoViewMode() != Snap.AppliedOrtho)
		{
			OutConflict = TEXT("Viewport view mode changed outside this lease; preserved it.");
			bClean = false;
		}
		else
			Snap.Client->SetViewModes(Snap.OrigPersp, Snap.OrigOrtho);
	}
	if (Snap.bSetExposure)
	{
		if (Snap.Client->ExposureSettings.bFixed != Snap.AppliedExposure.bFixed ||
			!FMath::IsNearlyEqual(Snap.Client->ExposureSettings.FixedEV100,
								  Snap.AppliedExposure.FixedEV100))
		{
			OutConflict = TEXT("Viewport exposure changed outside this lease; preserved it.");
			bClean = false;
		}
		else
			Snap.Client->ExposureSettings = Snap.OrigExposure;
	}
	if (Snap.bSetGameView)
	{
		if (Snap.Client->IsInGameView() != Snap.bAppliedGameView)
		{
			OutConflict = TEXT("Viewport game view changed outside this lease; preserved it.");
			bClean = false;
		}
		else
			Snap.Client->SetGameView(Snap.bOrigGameView);
	}
	return bClean;
}
} // namespace

class FUEShedSceneEditorModule final : public IModuleInterface
{
  public:
	void StartupModule() override
	{
		FUEShedSceneEditorHooks Hooks;
		Hooks.GetEditorWorld = []() -> UWorld * {
			return GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
		};
		Hooks.GetPlayWorld = []() -> UWorld * {
			return GEditor ? GEditor->PlayWorld.Get() : nullptr;
		};
		Hooks.ReadCompilation = [](int32 &OutAssets, int32 &OutShaders, int32 &OutDistanceFields) {
			OutAssets = FAssetCompilingManager::Get().GetNumRemainingAssets();
			OutShaders = GShaderCompilingManager ? GShaderCompilingManager->GetNumRemainingJobs() : 0;
			OutDistanceFields =
				GDistanceFieldAsyncQueue ? GDistanceFieldAsyncQueue->GetNumOutstandingTasks() : 0;
		};
		Hooks.FlushCompilation = [](bool bFinishAll, int32 TimeLimitMs) -> bool {
			if (bFinishAll)
			{
				FAssetCompilingManager::Get().FinishAllCompilation();
				if (GShaderCompilingManager)
					GShaderCompilingManager->FinishAllCompilation();
				if (GDistanceFieldAsyncQueue)
					GDistanceFieldAsyncQueue->ProcessAsyncTasks(false);
				return FAssetCompilingManager::Get().GetNumRemainingAssets() == 0 &&
					   (!GShaderCompilingManager ||
						GShaderCompilingManager->GetNumRemainingJobs() == 0) &&
					   (!GDistanceFieldAsyncQueue ||
						GDistanceFieldAsyncQueue->GetNumOutstandingTasks() == 0);
			}
			const double Deadline = FPlatformTime::Seconds() + (TimeLimitMs / 1000.0);
			while (FPlatformTime::Seconds() < Deadline)
			{
				// GShaderCompilingManager registers itself with FAssetCompilingManager (UE 5.7 and
				// 5.8), so this also pumps finished shader jobs (its ProcessAsyncTasks is private).
				FAssetCompilingManager::Get().ProcessAsyncTasks(true);
				if (GDistanceFieldAsyncQueue)
					GDistanceFieldAsyncQueue->ProcessAsyncTasks(true);
				if (FAssetCompilingManager::Get().GetNumRemainingAssets() == 0 &&
					(!GShaderCompilingManager ||
					 GShaderCompilingManager->GetNumRemainingJobs() == 0) &&
					(!GDistanceFieldAsyncQueue ||
					 GDistanceFieldAsyncQueue->GetNumOutstandingTasks() == 0))
					return true;
				FPlatformProcess::Sleep(0.01f);
			}
			return false;
		};
		Hooks.ApplyEditorPreviews = &ApplyPreviewsForLease;
		Hooks.RestoreEditorPreviews = &RestorePreviewsForLease;
		Hooks.ApplyEditorViewport = &ApplyEditorViewportForLease;
		Hooks.RestoreEditorViewport = &RestoreEditorViewportForLease;
		FUEShedSceneOverrides::RegisterEditorHooks(Hooks);

		PreBeginPIEHandle =
			FEditorDelegates::PreBeginPIE.AddLambda([](bool) { FUEShedSceneOverrides::OnPreBeginPIE(); });
		EndPIEHandle =
			FEditorDelegates::EndPIE.AddLambda([](bool) { FUEShedSceneOverrides::OnEndPIE(); });
		PreSaveHandle = FCoreUObjectDelegates::OnObjectPreSave.AddStatic(&PreSaveObject);
		PostSaveHandle = UPackage::PackageSavedWithContextEvent.AddStatic(&PostSavePackage);
	}

	void ShutdownModule() override
	{
		FEditorDelegates::PreBeginPIE.Remove(PreBeginPIEHandle);
		FEditorDelegates::EndPIE.Remove(EndPIEHandle);
		FCoreUObjectDelegates::OnObjectPreSave.Remove(PreSaveHandle);
		UPackage::PackageSavedWithContextEvent.Remove(PostSaveHandle);
		FUEShedSceneOverrides::UnregisterEditorHooks();
		PreviewByLease.Empty();
		PreviewLedger.Empty();
		ViewportByLease.Empty();
	}

  private:
	FDelegateHandle PreBeginPIEHandle;
	FDelegateHandle EndPIEHandle;
	FDelegateHandle PreSaveHandle;
	FDelegateHandle PostSaveHandle;
};
IMPLEMENT_MODULE(FUEShedSceneEditorModule, UEShedSceneEditor)
