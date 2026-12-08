#include "UEShedSceneOverrides.h"
#include "Components/ActorComponent.h"
#include "Components/DirectionalLightComponent.h"
#include "Components/ExponentialHeightFogComponent.h"
#include "Components/LocalFogVolumeComponent.h"
#include "Components/PrimitiveComponent.h"
#include "Components/SkyAtmosphereComponent.h"
#include "Components/SkyLightComponent.h"
#include "Components/VolumetricCloudComponent.h"
#include "Containers/Ticker.h"
#include "ContentStreaming.h"
#include "Engine/Engine.h"
#include "Engine/GameViewportClient.h"
#include "Engine/PostProcessVolume.h"
#include "Engine/Scene.h"
#include "Engine/World.h"
#include "EngineUtils.h"
#include "GameFramework/Actor.h"
#include "GameFramework/GameUserSettings.h"
#include "HAL/IConsoleManager.h"
#include "Misc/App.h"
#include "Misc/CoreDelegates.h"
#include "Misc/EngineVersion.h"
#include "RHI.h"
#include "Runtime/Launch/Resources/Version.h"
#include "RenderCommandFence.h"
#include "RenderingThread.h"
#include "Scalability.h"
#include "SceneView.h"
#include "SceneViewExtension.h"
#include "Serialization/JsonReader.h"
#include "Serialization/JsonSerializer.h"
#include "Serialization/JsonWriter.h"
#include "ShaderPipelineCache.h"
#include "ShowFlags.h"
#include "TickableObjectRenderThread.h"
#include "UEShedSceneLibrary.h"
#include "UEShedSceneOverridesTest.h"

#if WITH_DEV_AUTOMATION_TESTS
namespace UEShedSceneOverridesTest
{
TFunction<double()> Clock;
TFunction<UWorld *()> OverrideTargetWorld;
int32 VisibilityRefreshes = 0;
} // namespace UEShedSceneOverridesTest
#endif

namespace
{
constexpr int32 MaximumActiveLeases = 32;
constexpr int32 MaximumRecoverySlots = 1024;
constexpr double RetentionSeconds = 120.0;

double NowSeconds()
{
#if WITH_DEV_AUTOMATION_TESTS
	if (UEShedSceneOverridesTest::Clock)
		return UEShedSceneOverridesTest::Clock();
#endif
	return FPlatformTime::Seconds();
}

using FJson = TSharedPtr<FJsonObject>;
using FValues = TArray<TSharedPtr<FJsonValue>>;

FJson Obj()
{
	return MakeShared<FJsonObject>();
}
FJson Child(const FJson &O, const TCHAR *Key)
{
	const FJson *Value = nullptr;
	return O && O->TryGetObjectField(Key, Value) ? *Value : nullptr;
}
FString Str(const FJson &O, const TCHAR *Key)
{
	FString Value;
	if (O)
		O->TryGetStringField(Key, Value);
	return Value;
}
FString JsonText(const FJson &O)
{
	FString Text;
	FJsonSerializer::Serialize(
		O.ToSharedRef(),
		TJsonWriterFactory<TCHAR, TCondensedJsonPrintPolicy<TCHAR>>::Create(&Text));
	return Text;
}
bool Fields(const FJson &O, std::initializer_list<const TCHAR *> Required,
			std::initializer_list<const TCHAR *> Optional = {})
{
	if (!O)
		return false;
	for (const TCHAR *Key : Required)
		if (!O->HasField(Key))
			return false;
	for (const auto &Pair : O->Values)
	{
		bool Allowed = false;
		for (const TCHAR *Key : Required)
			if (Pair.Key == Key)
				Allowed = true;
		for (const TCHAR *Key : Optional)
			if (Pair.Key == Key)
				Allowed = true;
		if (!Allowed)
			return false;
	}
	return true;
}
bool Text(const FJson &O, const TCHAR *Key, int32 Maximum = 1024)
{
	FString Value;
	return O && O->TryGetStringField(Key, Value) && !Value.IsEmpty() && Value.Len() <= Maximum;
}
bool Identifier(const FJson &O, const TCHAR *Key)
{
	if (!Text(O, Key, 128))
		return false;
	const FString Value = Str(O, Key);
	for (int32 I = 0; I < Value.Len(); ++I)
	{
		const TCHAR C = Value[I];
		const bool Alnum =
			(C >= 'a' && C <= 'z') || (C >= 'A' && C <= 'Z') || (C >= '0' && C <= '9');
		if (!Alnum && (I == 0 || (C != '-' && C != '_' && C != '.')))
			return false;
	}
	return true;
}
bool Number(const FJson &O, const TCHAR *Key, double Min, double Max, bool Integer = true)
{
	double N = 0;
	return O && O->TryGetNumberField(Key, N) && FMath::IsFinite(N) && N >= Min && N <= Max &&
		   (!Integer || FMath::FloorToDouble(N) == N);
}
bool Bool(const FJson &O, const TCHAR *Key)
{
	bool B = false;
	return O && O->TryGetBoolField(Key, B);
}
FJson Fail(const FString &Code, const FString &Message)
{
	auto O = Obj();
	O->SetStringField(TEXT("status"), TEXT("failed"));
	O->SetStringField(TEXT("code"), Code);
	O->SetStringField(TEXT("message"), Message);
	O->SetStringField(
		TEXT("recovery"),
		TEXT("Inspect the requested world, overrides, capabilities and active lease before "
			 "retrying."));
	return O;
}
void Issue(FValues &Issues, const FString &Code, const FString &Subject, const FString &Message)
{
	if (Issues.Num() >= 128)
		return;
	auto O = Obj();
	O->SetStringField(TEXT("code"), Code);
	O->SetStringField(TEXT("subject"), Subject);
	O->SetStringField(TEXT("message"), Message);
	Issues.Add(MakeShared<FJsonValueObject>(O));
}

bool HasEditorHooks = false;
FUEShedSceneEditorHooks EditorHooks;
TMap<TWeakObjectPtr<UWorld>, FString> WorldIds;

FString WorldTypeString(const UWorld *World)
{
	if (!World)
		return TEXT("game");
	if (World->WorldType == EWorldType::Editor)
		return TEXT("editor");
	if (World->WorldType == EWorldType::PIE)
		return TEXT("pie");
	return TEXT("game");
}

UWorld *ResolveTargetWorld(const FString &Target)
{
#if WITH_DEV_AUTOMATION_TESTS
	if (UEShedSceneOverridesTest::OverrideTargetWorld)
		return UEShedSceneOverridesTest::OverrideTargetWorld();
#endif
	if (Target == TEXT("active_editor"))
		return HasEditorHooks && EditorHooks.GetEditorWorld ? EditorHooks.GetEditorWorld()
															: nullptr;
	if (Target == TEXT("active_pie"))
		return HasEditorHooks && EditorHooks.GetPlayWorld ? EditorHooks.GetPlayWorld() : nullptr;
	if (Target == TEXT("active_game"))
	{
		if (GEngine)
		{
			for (const FWorldContext &Ctx : GEngine->GetWorldContexts())
				if (Ctx.World() &&
					(Ctx.WorldType == EWorldType::Game || Ctx.WorldType == EWorldType::PIE))
					return Ctx.World();
		}
		return nullptr;
	}
	if (HasEditorHooks && EditorHooks.GetPlayWorld)
		if (UWorld *Pie = EditorHooks.GetPlayWorld())
			return Pie;
	if (HasEditorHooks && EditorHooks.GetEditorWorld)
		if (UWorld *Ed = EditorHooks.GetEditorWorld())
			return Ed;
	if (GEngine)
	{
		for (const FWorldContext &Ctx : GEngine->GetWorldContexts())
			if (Ctx.World() &&
				(Ctx.WorldType == EWorldType::Game || Ctx.WorldType == EWorldType::PIE))
				return Ctx.World();
	}
	return nullptr;
}

FString GetOrCreateWorldId(UWorld *World)
{
	for (auto It = WorldIds.CreateIterator(); It; ++It)
		if (!It.Key().IsValid())
			It.RemoveCurrent();
	if (const FString *Existing = WorldIds.Find(World))
		return *Existing;
	const FString Created = FGuid::NewGuid().ToString(EGuidFormats::DigitsWithHyphensLower);
	WorldIds.Add(World, Created);
	return Created;
}

FJson WorldIdentityJson(UWorld *World)
{
	auto O = Obj();
	O->SetStringField(TEXT("worldId"), GetOrCreateWorldId(World));
	O->SetStringField(TEXT("worldType"), WorldTypeString(World));
	O->SetStringField(TEXT("mapPath"),
					  World->GetOutermost() ? World->GetOutermost()->GetName() : TEXT("unknown"));
	O->SetStringField(TEXT("projectName"), FApp::GetProjectName());
	O->SetBoolField(TEXT("mapPackageDirty"),
					World->GetOutermost() && World->GetOutermost()->IsDirty());
	return O;
}

FString FeatureLevelString(ERHIFeatureLevel::Type Level)
{
	switch (Level)
	{
	case ERHIFeatureLevel::ES3_1:
		return TEXT("ES3_1");
	case ERHIFeatureLevel::SM5:
		return TEXT("SM5");
	case ERHIFeatureLevel::SM6:
		return TEXT("SM6");
	default:
		return TEXT("Unknown");
	}
}

FString WindowModeString(EWindowMode::Type Mode)
{
	switch (Mode)
	{
	case EWindowMode::Fullscreen:
		return TEXT("fullscreen");
	case EWindowMode::WindowedFullscreen:
		return TEXT("windowed_fullscreen");
	default:
		return TEXT("windowed");
	}
}

EWindowMode::Type ParseWindowMode(const FString &Name)
{
	if (Name == TEXT("fullscreen"))
		return EWindowMode::Fullscreen;
	if (Name == TEXT("windowed_fullscreen"))
		return EWindowMode::WindowedFullscreen;
	return EWindowMode::Windowed;
}

FJson WriteScalabilityLevels(const Scalability::FQualityLevels &Q)
{
	auto O = Obj();
	O->SetNumberField(TEXT("resolutionQuality"), Q.ResolutionQuality);
	O->SetNumberField(TEXT("viewDistanceQuality"), Q.ViewDistanceQuality);
	O->SetNumberField(TEXT("antiAliasingQuality"), Q.AntiAliasingQuality);
	O->SetNumberField(TEXT("shadowQuality"), Q.ShadowQuality);
	O->SetNumberField(TEXT("globalIlluminationQuality"), Q.GlobalIlluminationQuality);
	O->SetNumberField(TEXT("reflectionQuality"), Q.ReflectionQuality);
	O->SetNumberField(TEXT("postProcessQuality"), Q.PostProcessQuality);
	O->SetNumberField(TEXT("textureQuality"), Q.TextureQuality);
	O->SetNumberField(TEXT("effectsQuality"), Q.EffectsQuality);
	O->SetNumberField(TEXT("foliageQuality"), Q.FoliageQuality);
	O->SetNumberField(TEXT("shadingQuality"), Q.ShadingQuality);
	O->SetNumberField(TEXT("landscapeQuality"), Q.LandscapeQuality);
	return O;
}

FJson ReadDisplayJson()
{
	auto O = Obj();
	auto Res = Obj();
	FIntPoint Size(1280, 720);
	EWindowMode::Type Mode = EWindowMode::Windowed;
	bool bVsync = false;
	float Limit = 0.0f;
	bool bDynRes = false;
	if (UGameUserSettings *Settings = GEngine ? GEngine->GetGameUserSettings() : nullptr)
	{
		const FIntPoint Configured = Settings->GetScreenResolution();
		if (Configured.X >= 64 && Configured.Y >= 64)
			Size = Configured;
		Mode = Settings->GetFullscreenMode();
		bVsync = Settings->IsVSyncEnabled();
		Limit = FMath::Clamp(Settings->GetFrameRateLimit(), 0.0f, 10000.0f);
		bDynRes = Settings->IsDynamicResolutionEnabled();
	}
	float ScreenPct = 100.0f;
	if (const IConsoleVariable *Pct =
			IConsoleManager::Get().FindConsoleVariable(TEXT("r.ScreenPercentage")))
		ScreenPct = FMath::Clamp(Pct->GetFloat(), 1.0f, 400.0f);
	Res->SetNumberField(TEXT("width"), FMath::Clamp(Size.X, 64, 16384));
	Res->SetNumberField(TEXT("height"), FMath::Clamp(Size.Y, 64, 16384));
	O->SetObjectField(TEXT("resolution"), Res);
	O->SetStringField(TEXT("windowMode"), WindowModeString(Mode));
	O->SetBoolField(TEXT("vsync"), bVsync);
	O->SetNumberField(TEXT("frameRateLimit"), Limit);
	O->SetBoolField(TEXT("dynamicResolution"), bDynRes);
	O->SetNumberField(TEXT("screenPercentage"), ScreenPct);
	return O;
}

FJson ReadReadinessJson()
{
	auto O = Obj();
	const int32 Wanting =
		FMath::Max(0, IStreamingManager::Get().GetNumWantingResources());
	const int32 PsoRemaining =
		static_cast<int32>(FMath::Min<uint32>(FShaderPipelineCache::NumPrecompilesRemaining(), 10000000u));
	O->SetNumberField(TEXT("wantingStreamingResources"), Wanting);
	O->SetNumberField(TEXT("psoPrecompilesRemaining"), PsoRemaining);
	O->SetBoolField(TEXT("psoBatchingPaused"), FShaderPipelineCache::IsBatchingPaused());
	if (HasEditorHooks && EditorHooks.ReadCompilation)
	{
		int32 Assets = 0, Shaders = 0, DistanceFields = 0;
		EditorHooks.ReadCompilation(Assets, Shaders, DistanceFields);
		O->SetNumberField(TEXT("remainingCompiledAssets"), FMath::Max(0, Assets));
		O->SetNumberField(TEXT("remainingShaderJobs"), FMath::Max(0, Shaders));
		O->SetNumberField(TEXT("remainingDistanceFieldTasks"), FMath::Max(0, DistanceFields));
	}
	return O;
}

// The engine exposes no getter for the current batch mode, so restoration returns to the mode the
// cache starts in (r.ShaderPipelineCache.StartupMode: 2 = background, otherwise fast).
FShaderPipelineCache::BatchMode StartupPsoBatchMode()
{
	const IConsoleVariable *Startup =
		IConsoleManager::Get().FindConsoleVariable(TEXT("r.ShaderPipelineCache.StartupMode"));
	return Startup && Startup->GetInt() == 2 ? FShaderPipelineCache::BatchMode::Background
											 : FShaderPipelineCache::BatchMode::Fast;
}

// Pause and resume are reference counted. Only change the state when it differs, so repeated
// requests never stack pauses or drive the count past another owner's pause.
bool PausePsoBatchingIfRunning()
{
	if (FShaderPipelineCache::IsBatchingPaused())
		return false;
	FShaderPipelineCache::PauseBatching();
	return true;
}
bool ResumePsoBatchingIfPaused()
{
	if (!FShaderPipelineCache::IsBatchingPaused())
		return false;
	FShaderPipelineCache::ResumeBatching();
	return true;
}

// FShaderPipelineCache advances precompiles from its render-thread Tick. Enqueue one tick of the
// render-thread tickables and wait for it, so a game-thread drain loop makes progress even when the
// render thread is otherwise idle. TickRenderingTickables keeps its own rate limit.
void PumpRenderThreadTickables()
{
	ENQUEUE_RENDER_COMMAND(UEShedScenePsoDrainTick)
	([](FRHICommandListImmediate &RHICmdList) {
#if ENGINE_MAJOR_VERSION > 5 || (ENGINE_MAJOR_VERSION == 5 && ENGINE_MINOR_VERSION >= 7)
		TickRenderingTickables(RHICmdList);
#else
		(void)RHICmdList;
		TickRenderingTickables();
#endif
	});
	FRenderCommandFence Fence;
	Fence.BeginFence();
	Fence.Wait();
}

FJson ReadContributorsJson(UWorld *World)
{
	int32 Directional = 0, SkyLights = 0, RealTimeSkyLights = 0, SkyAtmospheres = 0, Clouds = 0,
		  HeightFogs = 0, LocalFogs = 0, PostProcess = 0;
	for (TActorIterator<AActor> It(World); It; ++It)
	{
		AActor *Actor = *It;
		if (!Actor || Actor->HasAnyFlags(RF_Transient))
			continue;
		if (Actor->IsA<APostProcessVolume>())
			++PostProcess;
		TInlineComponentArray<UActorComponent *> Components(Actor);
		for (UActorComponent *Comp : Components)
		{
			if (Comp->IsA<UDirectionalLightComponent>())
				++Directional;
			else if (const auto *SkyLight = Cast<USkyLightComponent>(Comp))
			{
				++SkyLights;
				if (SkyLight->bRealTimeCapture)
					++RealTimeSkyLights;
			}
			else if (Comp->IsA<USkyAtmosphereComponent>())
				++SkyAtmospheres;
			else if (Comp->IsA<UVolumetricCloudComponent>())
				++Clouds;
			else if (Comp->IsA<UExponentialHeightFogComponent>())
				++HeightFogs;
			else if (Comp->IsA<ULocalFogVolumeComponent>())
				++LocalFogs;
		}
	}
	auto O = Obj();
	O->SetNumberField(TEXT("directionalLights"), Directional);
	O->SetNumberField(TEXT("skyLights"), SkyLights);
	O->SetNumberField(TEXT("realTimeSkyLights"), RealTimeSkyLights);
	O->SetNumberField(TEXT("skyAtmospheres"), SkyAtmospheres);
	O->SetNumberField(TEXT("volumetricClouds"), Clouds);
	O->SetNumberField(TEXT("exponentialHeightFogs"), HeightFogs);
	O->SetNumberField(TEXT("localFogVolumes"), LocalFogs);
	O->SetNumberField(TEXT("postProcessVolumes"), PostProcess);
	return O;
}

enum class EVisibilityRuleKind : uint8
{
	ActorGuid,
	ActorPath,
	ClassPath,
	ActorTag
};

struct FVisibilityRule
{
	EVisibilityRuleKind Kind = EVisibilityRuleKind::ActorTag;
	FGuid Guid;
	FString Value;
	FName Tag;
};

struct FIndexedClassRule
{
	FString Path;
	TWeakObjectPtr<UClass> Class;
};

// Rules indexed once when applied, so matching an actor costs set lookups instead of a string
// comparison per rule (and per superclass for class rules).
struct FVisibilityRuleSet
{
	TSet<FGuid> Guids;
	TSet<FString> Paths;
	TSet<FName> Tags;
	TArray<FIndexedClassRule> Classes;

	bool IsEmpty() const
	{
		return Guids.IsEmpty() && Paths.IsEmpty() && Tags.IsEmpty() && Classes.IsEmpty();
	}
	void Reset()
	{
		Guids.Reset();
		Paths.Reset();
		Tags.Reset();
		Classes.Reset();
	}
	void Index(const TArray<FVisibilityRule> &Rules)
	{
		Reset();
		for (const FVisibilityRule &Rule : Rules)
		{
			switch (Rule.Kind)
			{
			case EVisibilityRuleKind::ActorGuid:
				Guids.Add(Rule.Guid);
				break;
			case EVisibilityRuleKind::ActorPath:
				Paths.Add(Rule.Value);
				break;
			case EVisibilityRuleKind::ClassPath:
				if (!Classes.ContainsByPredicate(
						[&](const FIndexedClassRule &C) { return C.Path == Rule.Value; }))
					Classes.Add({Rule.Value, nullptr});
				break;
			case EVisibilityRuleKind::ActorTag:
				Tags.Add(Rule.Tag);
				break;
			}
		}
		ResolveClasses();
	}
	// Classes not loaded yet (or reinstanced since) keep their path and resolve on a later refresh.
	void ResolveClasses()
	{
		for (FIndexedClassRule &Rule : Classes)
			if (!Rule.Class.IsValid())
				Rule.Class = FindObject<UClass>(nullptr, *Rule.Path);
	}
	bool Matches(const AActor *Actor) const
	{
		if (!Actor)
			return false;
		if (!Guids.IsEmpty())
		{
			const FGuid ActorGuid = Actor->GetActorGuid();
			if (ActorGuid.IsValid() && Guids.Contains(ActorGuid))
				return true;
		}
		if (!Tags.IsEmpty())
			for (const FName &Tag : Actor->Tags)
				if (Tags.Contains(Tag))
					return true;
		for (const FIndexedClassRule &Rule : Classes)
		{
			if (const UClass *Class = Rule.Class.Get())
			{
				if (Actor->IsA(Class))
					return true;
			}
			else
				for (const UClass *C = Actor->GetClass(); C; C = C->GetSuperClass())
					if (C->GetPathName() == Rule.Path)
						return true;
		}
		return !Paths.IsEmpty() && Paths.Contains(Actor->GetPathName());
	}
};

void RefreshDirtyVisibility(const FString &LeaseId);

struct FPostProcessState
{
	TOptional<float> FixedEV100;
	TOptional<float> AutoExposureBias;
	TOptional<float> BloomIntensity;
	TOptional<float> VignetteIntensity;
	TOptional<float> AmbientOcclusionIntensity;
	TOptional<float> MotionBlurAmount;
	TOptional<float> DepthOfFieldFstop;
	TOptional<float> LocalExposureContrastScale;
	int32 Count() const
	{
		return (FixedEV100.IsSet() ? 1 : 0) + (AutoExposureBias.IsSet() ? 1 : 0) +
			   (BloomIntensity.IsSet() ? 1 : 0) + (VignetteIntensity.IsSet() ? 1 : 0) +
			   (AmbientOcclusionIntensity.IsSet() ? 1 : 0) + (MotionBlurAmount.IsSet() ? 1 : 0) +
			   (DepthOfFieldFstop.IsSet() ? 1 : 0) + (LocalExposureContrastScale.IsSet() ? 1 : 0);
	}
};

struct FSavedCvar
{
	FString Name;
	IConsoleVariable *Variable = nullptr;
	FString OriginalValue;
	EConsoleVariableFlags OriginalPriority = ECVF_Default;
	FString AppliedValue;
	EConsoleVariableFlags AppliedPriority = ECVF_SetByConsole;
};

struct FSavedDisplay
{
	bool bActive = false;
	FIntPoint Resolution = FIntPoint::ZeroValue;
	EWindowMode::Type WindowMode = EWindowMode::Windowed;
	bool bVsync = false;
	float FrameRateLimit = 0.0f;
	bool bDynamicResolution = false;
	bool bResolutionChanged = false;
	bool bNonResolutionChanged = false;
	bool bHasScreenPercentage = false;
	FSavedCvar ScreenPercentageCvar;
};

class FUEShedSceneViewExtension final : public FWorldSceneViewExtension
{
  public:
	FUEShedSceneViewExtension(const FAutoRegister &AutoRegister, UWorld *InWorld)
		: FWorldSceneViewExtension(AutoRegister, InWorld)
	{
	}

	TArray<TPair<uint32, bool>> ShowFlags;
	FPostProcessState PostProcess;
	bool bHasVisibility = false;
	bool bShowOnly = false;
	TArray<TWeakObjectPtr<UPrimitiveComponent>> VisibilityComponents;
	TOptional<float> LodDistanceFactor;
	FString TimeMode = TEXT("live");
	FGameTime FrozenTime;
	FString LeaseId;

	virtual void SetupViewFamily(FSceneViewFamily &InViewFamily) override
	{
		// Actor-list changes only mark visibility dirty; the next rendered view rebuilds it once.
		if (bHasVisibility && IsInGameThread())
			RefreshDirtyVisibility(LeaseId);
		for (const auto &Flag : ShowFlags)
			InViewFamily.EngineShowFlags.SetSingleFlag(Flag.Key, Flag.Value);
		if (TimeMode == TEXT("freeze_materials") || TimeMode == TEXT("freeze_materials_and_ticks") ||
			TimeMode == TEXT("fixed"))
		{
			InViewFamily.Time = FGameTime::CreateDilated(
				FrozenTime.GetRealTimeSeconds(), InViewFamily.Time.GetDeltaRealTimeSeconds(),
				FrozenTime.GetWorldTimeSeconds(), InViewFamily.Time.GetDeltaWorldTimeSeconds());
		}
	}

	virtual void SetupView(FSceneViewFamily &InViewFamily, FSceneView &InView) override
	{
		if (LodDistanceFactor.IsSet())
			InView.LODDistanceFactor = LodDistanceFactor.GetValue();
		if (PostProcess.FixedEV100.IsSet())
		{
			InView.FinalPostProcessSettings.bOverride_AutoExposureMinBrightness = true;
			InView.FinalPostProcessSettings.bOverride_AutoExposureMaxBrightness = true;
			const auto *Extended = IConsoleManager::Get().FindConsoleVariable(
				TEXT("r.DefaultFeature.AutoExposure.ExtendDefaultLuminanceRange"));
			const auto *Lens =
				IConsoleManager::Get().FindConsoleVariable(TEXT("r.EyeAdaptation.LensAttenuation"));
			const float EV = PostProcess.FixedEV100.GetValue();
			const float Value =
				Extended && Extended->GetInt()
					? EV
					: 0.78f / FMath::Max(0.01f, Lens ? Lens->GetFloat() : 0.78f) *
						  FMath::Pow(2.0f, EV);
			InView.FinalPostProcessSettings.AutoExposureMinBrightness = Value;
			InView.FinalPostProcessSettings.AutoExposureMaxBrightness = Value;
		}
		if (PostProcess.AutoExposureBias.IsSet())
		{
			InView.FinalPostProcessSettings.bOverride_AutoExposureBias = true;
			InView.FinalPostProcessSettings.AutoExposureBias =
				PostProcess.AutoExposureBias.GetValue();
		}
		if (PostProcess.BloomIntensity.IsSet())
		{
			InView.FinalPostProcessSettings.bOverride_BloomIntensity = true;
			InView.FinalPostProcessSettings.BloomIntensity = PostProcess.BloomIntensity.GetValue();
		}
		if (PostProcess.VignetteIntensity.IsSet())
		{
			InView.FinalPostProcessSettings.bOverride_VignetteIntensity = true;
			InView.FinalPostProcessSettings.VignetteIntensity =
				PostProcess.VignetteIntensity.GetValue();
		}
		if (PostProcess.AmbientOcclusionIntensity.IsSet())
		{
			InView.FinalPostProcessSettings.bOverride_AmbientOcclusionIntensity = true;
			InView.FinalPostProcessSettings.AmbientOcclusionIntensity =
				PostProcess.AmbientOcclusionIntensity.GetValue();
		}
		if (PostProcess.MotionBlurAmount.IsSet())
		{
			InView.FinalPostProcessSettings.bOverride_MotionBlurAmount = true;
			InView.FinalPostProcessSettings.MotionBlurAmount =
				PostProcess.MotionBlurAmount.GetValue();
		}
		if (PostProcess.DepthOfFieldFstop.IsSet())
		{
			InView.FinalPostProcessSettings.bOverride_DepthOfFieldFstop = true;
			InView.FinalPostProcessSettings.DepthOfFieldFstop =
				PostProcess.DepthOfFieldFstop.GetValue();
		}
		if (PostProcess.LocalExposureContrastScale.IsSet())
		{
			InView.FinalPostProcessSettings.bOverride_LocalExposureHighlightContrastScale = true;
			InView.FinalPostProcessSettings.bOverride_LocalExposureShadowContrastScale = true;
			const float Scale = PostProcess.LocalExposureContrastScale.GetValue();
			InView.FinalPostProcessSettings.LocalExposureHighlightContrastScale = Scale;
			InView.FinalPostProcessSettings.LocalExposureShadowContrastScale = Scale;
		}
		if (bHasVisibility)
		{
			if (bShowOnly)
			{
				if (!InView.ShowOnlyPrimitives.IsSet())
					InView.ShowOnlyPrimitives.Emplace();
				InView.ShowOnlyPrimitives->Reserve(InView.ShowOnlyPrimitives->Num() +
												   VisibilityComponents.Num());
				for (const auto &Comp : VisibilityComponents)
					if (Comp.IsValid())
						InView.ShowOnlyPrimitives->Add(Comp->GetPrimitiveSceneId());
			}
			else
			{
				InView.HiddenPrimitives.Reserve(InView.HiddenPrimitives.Num() +
												VisibilityComponents.Num());
				for (const auto &Comp : VisibilityComponents)
					if (Comp.IsValid())
						InView.HiddenPrimitives.Add(Comp->GetPrimitiveSceneId());
			}
		}
	}
};

struct FSceneLease
{
	FString Id;
	FJson World, Input, LastReplacement;
	TWeakObjectPtr<UWorld> WorldPtr;
	int32 Revision = 0;
	double Touched = NowSeconds();
	double LeaseSeconds = 120.0;
	double ClosedAt = 0.0;
	bool Closed = false;
	bool OwnsGlobal = false;

	TSharedPtr<FUEShedSceneViewExtension, ESPMode::ThreadSafe> ViewExt;
	bool bHasVisibility = false;
	bool bShowOnly = false;
	bool bVisibilityDirty = false;
	FVisibilityRuleSet VisibilityRules;
	FVisibilityRuleSet ProtectRules;

	FString TimeMode = TEXT("live");
	TArray<TWeakObjectPtr<AActor>> SuspendedActors;
	TArray<TWeakObjectPtr<UActorComponent>> SuspendedComponents;

	bool bOwnsWorldRendering = false;
	TWeakObjectPtr<UGameViewportClient> ViewportClient;
	bool bOrigWorldRenderingDisabled = false;
	bool bAppliedWorldRenderingDisabled = false;

	bool bOwnsScreenMessages = false;
	bool bOrigScreenMessages = true;
	bool bAppliedScreenMessages = true;

	bool bOwnsScalability = false;
	Scalability::FQualityLevels OrigScalability;
	Scalability::FQualityLevels AppliedScalability;

	FSavedDisplay Display;
	TArray<FSavedCvar> Cvars;

	bool bOwnsPsoBatching = false;
	// FShaderPipelineCache pauses by reference count. Record exactly what this lease changed (+1
	// paused an unpaused cache, -1 resumed a paused one) so restoration applies only the inverse.
	int32 PsoPausedDelta = 0;
	bool bPsoBatchModeChanged = false;
	FString AppliedPsoBatching;

	bool bOwnsEditorPreviews = false;
	int32 RevealedEditorPreviews = 0;
	bool bOwnsEditorViewport = false;

	FValues Issues;
};

TMap<FString, TSharedPtr<FSceneLease>> Leases;
FTSTicker::FDelegateHandle TickHandle;
FDelegateHandle WorldCleanupHandle;
FDelegateHandle ActorListChangedHandle;
FDelegateHandle ActorAddedHandle;
FDelegateHandle ActorDeletedHandle;

// Mark visibility stale for leases on World (or every world when null). The rebuild happens once,
// later: on the next sweep, poll or rendered view.
void MarkVisibilityDirty(const UWorld *World)
{
	for (auto &Pair : Leases)
		if (!Pair.Value->Closed && Pair.Value->bHasVisibility &&
			(!World || Pair.Value->WorldPtr.Get() == World))
			Pair.Value->bVisibilityDirty = true;
}

void RefreshLeaseVisibility(FSceneLease &Lease)
{
	Lease.bVisibilityDirty = false;
	if (!Lease.ViewExt)
		return;
	Lease.ViewExt->bHasVisibility = Lease.bHasVisibility;
	Lease.ViewExt->bShowOnly = Lease.bShowOnly;
	Lease.ViewExt->VisibilityComponents.Reset();
	UWorld *World = Lease.WorldPtr.Get();
	if (!Lease.bHasVisibility || !World || Lease.VisibilityRules.IsEmpty())
		return;
#if WITH_DEV_AUTOMATION_TESTS
	++UEShedSceneOverridesTest::VisibilityRefreshes;
#endif
	Lease.VisibilityRules.ResolveClasses();
	Lease.ProtectRules.ResolveClasses();
	const bool bHasProtect = !Lease.ProtectRules.IsEmpty();
	TSet<UPrimitiveComponent *> Seen;
	for (TActorIterator<AActor> It(World); It; ++It)
	{
		AActor *Actor = *It;
		if (!Actor || Actor->HasAnyFlags(RF_Transient))
			continue;
		if (!Lease.VisibilityRules.Matches(Actor))
			continue;
		if (bHasProtect && Lease.ProtectRules.Matches(Actor))
			continue;
		TArray<AActor *> Family{Actor};
		Actor->GetAllChildActors(Family, true);
		for (AActor *Member : Family)
		{
			if (!Member || (bHasProtect && Lease.ProtectRules.Matches(Member)))
				continue;
			TInlineComponentArray<UPrimitiveComponent *> Components(Member);
			for (UPrimitiveComponent *Comp : Components)
			{
				bool bAlreadySeen = false;
				if (Comp)
					Seen.Add(Comp, &bAlreadySeen);
				if (Comp && !bAlreadySeen)
					Lease.ViewExt->VisibilityComponents.Add(Comp);
			}
		}
	}
}

void RestoreSuspendedTicks(FSceneLease &Lease)
{
	for (const auto &Actor : Lease.SuspendedActors)
		if (Actor.IsValid())
			Actor->SetActorTickEnabled(true);
	for (const auto &Comp : Lease.SuspendedComponents)
		if (Comp.IsValid())
			Comp->SetComponentTickEnabled(true);
	Lease.SuspendedActors.Reset();
	Lease.SuspendedComponents.Reset();
}

void SuspendWorldTicks(FSceneLease &Lease)
{
	UWorld *World = Lease.WorldPtr.Get();
	if (!World)
		return;
	for (TActorIterator<AActor> It(World); It; ++It)
	{
		if (It->IsActorTickEnabled())
		{
			Lease.SuspendedActors.Add(*It);
			It->SetActorTickEnabled(false);
		}
		TInlineComponentArray<UActorComponent *> Components(*It);
		for (UActorComponent *Comp : Components)
		{
			if (Comp->IsComponentTickEnabled())
			{
				Lease.SuspendedComponents.Add(Comp);
				Comp->SetComponentTickEnabled(false);
			}
		}
	}
}

bool RestoreCvar(const FSavedCvar &Saved, FValues &Issues)
{
	if (!Saved.Variable)
		return true;
	const FString CurrentValue = Saved.Variable->GetString();
	const EConsoleVariableFlags CurrentPriority =
		static_cast<EConsoleVariableFlags>(Saved.Variable->GetFlags() & ECVF_SetByMask);
	if (CurrentValue != Saved.AppliedValue || CurrentPriority != Saved.AppliedPriority)
	{
		Issue(Issues, TEXT("restoration_conflict"), Saved.Name,
			  TEXT("Console variable changed outside this lease; preserved external value."));
		return false;
	}
	if (Saved.AppliedPriority != Saved.OriginalPriority)
		Saved.Variable->Unset(Saved.AppliedPriority);
	Saved.Variable->SetFlags(static_cast<EConsoleVariableFlags>(
		(Saved.Variable->GetFlags() & ~ECVF_SetByMask) | Saved.OriginalPriority));
	Saved.Variable->Set(*Saved.OriginalValue, Saved.OriginalPriority);
	return true;
}

bool RestoreLeaseState(FSceneLease &Lease, bool bWorldCleaningUp)
{
	bool bClean = true;
	Lease.ViewExt.Reset();
	RestoreSuspendedTicks(Lease);

	if (Lease.bOwnsWorldRendering)
	{
		if (UGameViewportClient *VC = Lease.ViewportClient.Get())
		{
			if (static_cast<bool>(VC->bDisableWorldRendering) != Lease.bAppliedWorldRenderingDisabled)
			{
				Issue(Lease.Issues, TEXT("restoration_conflict"), TEXT("worldRendering"),
					  TEXT("worldRendering changed outside this lease; preserved external value."));
				bClean = false;
			}
			else
				VC->bDisableWorldRendering = Lease.bOrigWorldRenderingDisabled;
		}
		Lease.bOwnsWorldRendering = false;
		Lease.ViewportClient.Reset();
	}

	if (Lease.bOwnsScreenMessages)
	{
		if (GAreScreenMessagesEnabled != Lease.bAppliedScreenMessages)
		{
			Issue(Lease.Issues, TEXT("restoration_conflict"), TEXT("screenMessages"),
				  TEXT("screenMessages changed outside this lease; preserved external value."));
			bClean = false;
		}
		else
			GAreScreenMessagesEnabled = Lease.bOrigScreenMessages;
		Lease.bOwnsScreenMessages = false;
	}

	if (Lease.bOwnsScalability)
	{
		const Scalability::FQualityLevels Current = Scalability::GetQualityLevels();
		if (Current != Lease.AppliedScalability)
		{
			Issue(Lease.Issues, TEXT("restoration_conflict"), TEXT("scalability"),
				  TEXT("Scalability changed outside this lease; preserved external levels."));
			bClean = false;
		}
		else
			Scalability::SetQualityLevels(Lease.OrigScalability);
		Lease.bOwnsScalability = false;
	}

	if (Lease.Display.bActive)
	{
		if (Lease.Display.bHasScreenPercentage)
			bClean &= RestoreCvar(Lease.Display.ScreenPercentageCvar, Lease.Issues);
		if (UGameUserSettings *Settings = GEngine ? GEngine->GetGameUserSettings() : nullptr)
		{
			if (Lease.Display.bResolutionChanged)
			{
				Settings->SetScreenResolution(Lease.Display.Resolution);
				Settings->SetFullscreenMode(Lease.Display.WindowMode);
				Settings->ApplyResolutionSettings(false);
			}
			if (Lease.Display.bNonResolutionChanged)
			{
				Settings->SetVSyncEnabled(Lease.Display.bVsync);
				Settings->SetFrameRateLimit(Lease.Display.FrameRateLimit);
				Settings->SetDynamicResolutionEnabled(Lease.Display.bDynamicResolution);
				Settings->ApplyNonResolutionSettings();
			}
		}
		Lease.Display = FSavedDisplay();
	}

	for (int32 I = Lease.Cvars.Num() - 1; I >= 0; --I)
		bClean &= RestoreCvar(Lease.Cvars[I], Lease.Issues);
	Lease.Cvars.Reset();

	if (Lease.bOwnsPsoBatching)
	{
		// Apply only the inverse of this lease's own change. If something else already undid it
		// (for example a flush resumed the cache this lease paused), do nothing rather than
		// releasing another owner's pause.
		if (Lease.PsoPausedDelta > 0 && FShaderPipelineCache::IsBatchingPaused())
			FShaderPipelineCache::ResumeBatching();
		else if (Lease.PsoPausedDelta < 0)
			FShaderPipelineCache::PauseBatching();
		if (Lease.bPsoBatchModeChanged)
			FShaderPipelineCache::SetBatchMode(StartupPsoBatchMode());
		Lease.bOwnsPsoBatching = false;
		Lease.PsoPausedDelta = 0;
		Lease.bPsoBatchModeChanged = false;
		Lease.AppliedPsoBatching.Empty();
	}

	if (Lease.bOwnsEditorPreviews && HasEditorHooks && EditorHooks.RestoreEditorPreviews)
	{
		EditorHooks.RestoreEditorPreviews(Lease.Id, !bWorldCleaningUp);
		Lease.bOwnsEditorPreviews = false;
		Lease.RevealedEditorPreviews = 0;
	}

	if (Lease.bOwnsEditorViewport && HasEditorHooks && EditorHooks.RestoreEditorViewport)
	{
		FString Conflict;
		if (!EditorHooks.RestoreEditorViewport(Lease.Id, Conflict))
		{
			Issue(Lease.Issues, TEXT("restoration_conflict"), TEXT("editorViewport"),
				  Conflict.IsEmpty()
					  ? TEXT("Editor viewport changed outside this lease; preserved external state.")
					  : Conflict);
			bClean = false;
		}
		Lease.bOwnsEditorViewport = false;
	}

	Lease.OwnsGlobal = false;
	Lease.bHasVisibility = false;
	Lease.VisibilityRules.Reset();
	Lease.ProtectRules.Reset();
	Lease.TimeMode = TEXT("live");
	return bClean;
}

void RefreshDirtyVisibility(const FString &LeaseId)
{
	if (const TSharedPtr<FSceneLease> *Found = Leases.Find(LeaseId))
	{
		FSceneLease &Lease = **Found;
		if (!Lease.Closed && Lease.bHasVisibility && Lease.bVisibilityDirty)
			RefreshLeaseVisibility(Lease);
	}
}

bool CloseLease(FSceneLease &Lease, bool bWorldCleaningUp = false)
{
	if (Lease.Closed)
		return Lease.Issues.IsEmpty();
	const bool bRestored = RestoreLeaseState(Lease, bWorldCleaningUp);
	Lease.Closed = true;
	Lease.ClosedAt = NowSeconds();
	Lease.LastReplacement.Reset();
	return bRestored && Lease.Issues.IsEmpty();
}

FJson AdmissionFailure(bool NeedsActiveLease)
{
	int32 Active = 0;
	double EarliestExpiry = DBL_MAX;
	for (const auto &Pair : Leases)
	{
		if (!Pair.Value->Closed)
			++Active;
		else
			EarliestExpiry = FMath::Min(EarliestExpiry, Pair.Value->ClosedAt + RetentionSeconds);
	}
	if (NeedsActiveLease && Active >= MaximumActiveLeases)
		return Fail(TEXT("active_lease_limit"),
					TEXT("All 32 active scene override leases are in use. Release an active lease "
						 "before acquiring another."));
	if (Leases.Num() >= MaximumRecoverySlots)
		return Fail(TEXT("retention_budget_exceeded"),
					FString::Printf(
						TEXT("All 1024 scene recovery slots are reserved or retained. Retry in at "
							 "least %.0f seconds."),
						FMath::Max(1.0, FMath::CeilToDouble(EarliestExpiry - NowSeconds()) + 1.0)));
	return nullptr;
}

bool ValidWorldIdentity(const FJson &W)
{
	if (!Fields(W, {TEXT("worldId"), TEXT("worldType"), TEXT("mapPath"), TEXT("projectName"),
					TEXT("mapPackageDirty")}) ||
		!Identifier(W, TEXT("worldId")) || !Text(W, TEXT("mapPath")) ||
		!Text(W, TEXT("projectName")) || !Bool(W, TEXT("mapPackageDirty")))
		return false;
	const FString WT = Str(W, TEXT("worldType"));
	return WT == TEXT("editor") || WT == TEXT("game") || WT == TEXT("pie");
}

bool ParseVisibilityRules(const FValues &Input, TArray<FVisibilityRule> &Out)
{
	if (Input.Num() > 256)
		return false;
	for (const auto &V : Input)
	{
		const FJson *RuleObj = nullptr;
		if (!V || !V->TryGetObject(RuleObj))
			return false;
		const FString Kind = Str(*RuleObj, TEXT("kind"));
		FVisibilityRule Rule;
		if (Kind == TEXT("actor_guid"))
		{
			FGuid Parsed;
			if (!Fields(*RuleObj, {TEXT("kind"), TEXT("actorGuid")}) ||
				!Text(*RuleObj, TEXT("actorGuid")) ||
				!FGuid::Parse(Str(*RuleObj, TEXT("actorGuid")), Parsed) ||
				Parsed.ToString(EGuidFormats::DigitsWithHyphensLower) !=
					Str(*RuleObj, TEXT("actorGuid")))
				return false;
			Rule.Kind = EVisibilityRuleKind::ActorGuid;
			Rule.Guid = Parsed;
		}
		else if (Kind == TEXT("actor_path"))
		{
			if (!Fields(*RuleObj, {TEXT("kind"), TEXT("actorPath")}) ||
				!Text(*RuleObj, TEXT("actorPath"), 4096))
				return false;
			Rule.Kind = EVisibilityRuleKind::ActorPath;
			Rule.Value = Str(*RuleObj, TEXT("actorPath"));
		}
		else if (Kind == TEXT("class_path"))
		{
			if (!Fields(*RuleObj, {TEXT("kind"), TEXT("classPath")}) ||
				!Text(*RuleObj, TEXT("classPath"), 4096))
				return false;
			Rule.Kind = EVisibilityRuleKind::ClassPath;
			Rule.Value = Str(*RuleObj, TEXT("classPath"));
		}
		else if (Kind == TEXT("actor_tag"))
		{
			if (!Fields(*RuleObj, {TEXT("kind"), TEXT("tag")}) || !Text(*RuleObj, TEXT("tag")))
				return false;
			Rule.Kind = EVisibilityRuleKind::ActorTag;
			Rule.Tag = FName(*Str(*RuleObj, TEXT("tag")));
		}
		else
			return false;
		Out.Add(MoveTemp(Rule));
	}
	return true;
}

bool ValidOverridesSpec(const FJson &O)
{
	if (!Fields(O, {TEXT("world")},
				{TEXT("showFlags"), TEXT("postProcess"), TEXT("visibility"),
				 TEXT("lodDistanceFactor"), TEXT("time"), TEXT("worldRendering"),
				 TEXT("screenMessages"), TEXT("scalability"), TEXT("display"), TEXT("cvars"),
				 TEXT("psoBatching"), TEXT("editorPreviews"), TEXT("editorViewport")}))
		return false;
	if (!ValidWorldIdentity(Child(O, TEXT("world"))))
		return false;
	if (O->HasField(TEXT("showFlags")))
	{
		const FValues *Arr = nullptr;
		if (!O->TryGetArrayField(TEXT("showFlags"), Arr) || Arr->Num() > 128)
			return false;
		for (const auto &V : *Arr)
		{
			const FJson *Entry = nullptr;
			if (!V || !V->TryGetObject(Entry) || !Fields(*Entry, {TEXT("name"), TEXT("enabled")}) ||
				!Text(*Entry, TEXT("name")) || !Bool(*Entry, TEXT("enabled")))
				return false;
		}
	}
	if (O->HasField(TEXT("postProcess")))
	{
		auto PP = Child(O, TEXT("postProcess"));
		if (!Fields(PP, {},
					{TEXT("fixedEV100"), TEXT("autoExposureBias"), TEXT("bloomIntensity"),
					 TEXT("vignetteIntensity"), TEXT("ambientOcclusionIntensity"),
					 TEXT("motionBlurAmount"), TEXT("depthOfFieldFstop"),
					 TEXT("localExposureContrastScale")}))
			return false;
		if ((PP->HasField(TEXT("fixedEV100")) && !Number(PP, TEXT("fixedEV100"), -20, 20, false)) ||
			(PP->HasField(TEXT("autoExposureBias")) &&
			 !Number(PP, TEXT("autoExposureBias"), -20, 20, false)) ||
			(PP->HasField(TEXT("bloomIntensity")) &&
			 !Number(PP, TEXT("bloomIntensity"), 0, 8, false)) ||
			(PP->HasField(TEXT("vignetteIntensity")) &&
			 !Number(PP, TEXT("vignetteIntensity"), 0, 1, false)) ||
			(PP->HasField(TEXT("ambientOcclusionIntensity")) &&
			 !Number(PP, TEXT("ambientOcclusionIntensity"), 0, 1, false)) ||
			(PP->HasField(TEXT("motionBlurAmount")) &&
			 !Number(PP, TEXT("motionBlurAmount"), 0, 1, false)) ||
			(PP->HasField(TEXT("depthOfFieldFstop")) &&
			 !Number(PP, TEXT("depthOfFieldFstop"), 0.5, 64, false)) ||
			(PP->HasField(TEXT("localExposureContrastScale")) &&
			 !Number(PP, TEXT("localExposureContrastScale"), 0, 2, false)))
			return false;
	}
	if (O->HasField(TEXT("visibility")))
	{
		auto Vis = Child(O, TEXT("visibility"));
		if (!Fields(Vis, {TEXT("mode"), TEXT("rules")}, {TEXT("protect")}))
			return false;
		const FString Mode = Str(Vis, TEXT("mode"));
		if (Mode != TEXT("hide") && Mode != TEXT("show_only"))
			return false;
		const FValues *Rules = nullptr;
		if (!Vis->TryGetArrayField(TEXT("rules"), Rules))
			return false;
		TArray<FVisibilityRule> ParsedRules, ParsedProtect;
		if (!ParseVisibilityRules(*Rules, ParsedRules))
			return false;
		if (Vis->HasField(TEXT("protect")))
		{
			const FValues *Protect = nullptr;
			if (!Vis->TryGetArrayField(TEXT("protect"), Protect) ||
				!ParseVisibilityRules(*Protect, ParsedProtect))
				return false;
		}
	}
	if (O->HasField(TEXT("lodDistanceFactor")) &&
		!Number(O, TEXT("lodDistanceFactor"), 0.01, 100.0, false))
		return false;
	if (O->HasField(TEXT("time")))
	{
		auto T = Child(O, TEXT("time"));
		if (!Fields(T, {TEXT("mode")}, {TEXT("fixedWorldTimeSeconds")}))
			return false;
		const FString M = Str(T, TEXT("mode"));
		if (M != TEXT("live") && M != TEXT("freeze_materials") &&
			M != TEXT("freeze_materials_and_ticks") && M != TEXT("fixed"))
			return false;
		if (T->HasField(TEXT("fixedWorldTimeSeconds")) &&
			!Number(T, TEXT("fixedWorldTimeSeconds"), 0, 1e9, false))
			return false;
	}
	if (O->HasField(TEXT("worldRendering")) && !Bool(O, TEXT("worldRendering")))
		return false;
	if (O->HasField(TEXT("screenMessages")) && !Bool(O, TEXT("screenMessages")))
		return false;
	if (O->HasField(TEXT("scalability")))
	{
		auto S = Child(O, TEXT("scalability"));
		if (!Fields(S, {},
					{TEXT("overall"), TEXT("resolutionQuality"), TEXT("viewDistanceQuality"),
					 TEXT("antiAliasingQuality"), TEXT("shadowQuality"),
					 TEXT("globalIlluminationQuality"), TEXT("reflectionQuality"),
					 TEXT("postProcessQuality"), TEXT("textureQuality"), TEXT("effectsQuality"),
					 TEXT("foliageQuality"), TEXT("shadingQuality"), TEXT("landscapeQuality")}))
			return false;
		if (S->HasField(TEXT("overall")) && !Number(S, TEXT("overall"), 0, 4))
			return false;
		if (S->HasField(TEXT("resolutionQuality")) &&
			!Number(S, TEXT("resolutionQuality"), 10, 200, false))
			return false;
		for (const TCHAR *Axis : {TEXT("viewDistanceQuality"), TEXT("antiAliasingQuality"),
								  TEXT("shadowQuality"), TEXT("globalIlluminationQuality"),
								  TEXT("reflectionQuality"), TEXT("postProcessQuality"),
								  TEXT("textureQuality"), TEXT("effectsQuality"),
								  TEXT("foliageQuality"), TEXT("shadingQuality"),
								  TEXT("landscapeQuality")})
			if (S->HasField(Axis) && !Number(S, Axis, 0, 4))
				return false;
	}
	if (O->HasField(TEXT("display")))
	{
		auto D = Child(O, TEXT("display"));
		if (!Fields(D, {},
					{TEXT("resolution"), TEXT("windowMode"), TEXT("vsync"), TEXT("frameRateLimit"),
					 TEXT("dynamicResolution"), TEXT("screenPercentage")}))
			return false;
		if (D->HasField(TEXT("resolution")))
		{
			auto R = Child(D, TEXT("resolution"));
			if (!Fields(R, {TEXT("width"), TEXT("height")}) || !Number(R, TEXT("width"), 64, 16384) ||
				!Number(R, TEXT("height"), 64, 16384))
				return false;
		}
		if (D->HasField(TEXT("windowMode")))
		{
			const FString M = Str(D, TEXT("windowMode"));
			if (M != TEXT("fullscreen") && M != TEXT("windowed_fullscreen") && M != TEXT("windowed"))
				return false;
		}
		if (D->HasField(TEXT("vsync")) && !Bool(D, TEXT("vsync")))
			return false;
		if (D->HasField(TEXT("frameRateLimit")) &&
			!Number(D, TEXT("frameRateLimit"), 0, 10000, false))
			return false;
		if (D->HasField(TEXT("dynamicResolution")) && !Bool(D, TEXT("dynamicResolution")))
			return false;
		if (D->HasField(TEXT("screenPercentage")) &&
			!Number(D, TEXT("screenPercentage"), 1, 400, false))
			return false;
	}
	if (O->HasField(TEXT("cvars")))
	{
		const FValues *Arr = nullptr;
		if (!O->TryGetArrayField(TEXT("cvars"), Arr) || Arr->Num() > 128)
			return false;
		for (const auto &V : *Arr)
		{
			const FJson *Entry = nullptr;
			if (!V || !V->TryGetObject(Entry) || !Fields(*Entry, {TEXT("name"), TEXT("value")}) ||
				!Text(*Entry, TEXT("name")))
				return false;
			const TSharedPtr<FJsonValue> Val = (*Entry)->Values.FindRef(TEXT("value"));
			if (!Val)
				return false;
			if (Val->Type == EJson::String)
			{
				if (Val->AsString().Len() > 1024)
					return false;
			}
			else if (Val->Type == EJson::Number)
			{
				if (!FMath::IsFinite(Val->AsNumber()))
					return false;
			}
			else if (Val->Type != EJson::Boolean)
				return false;
		}
	}
	if (O->HasField(TEXT("psoBatching")))
	{
		const FString B = Str(O, TEXT("psoBatching"));
		if (B != TEXT("unchanged") && B != TEXT("fast") && B != TEXT("paused"))
			return false;
	}
	if (O->HasField(TEXT("editorPreviews")) && !Bool(O, TEXT("editorPreviews")))
		return false;
	if (O->HasField(TEXT("editorViewport")))
	{
		auto EV = Child(O, TEXT("editorViewport"));
		if (!Fields(EV, {}, {TEXT("viewMode"), TEXT("fixedEV100"), TEXT("gameView")}))
			return false;
		if (EV->HasField(TEXT("viewMode")))
		{
			const FString M = Str(EV, TEXT("viewMode"));
			if (M != TEXT("lit") && M != TEXT("unlit") && M != TEXT("lighting_only") &&
				M != TEXT("detail_lighting") && M != TEXT("wireframe"))
				return false;
		}
		if (EV->HasField(TEXT("fixedEV100")) && !Number(EV, TEXT("fixedEV100"), -20, 20, false))
			return false;
		if (EV->HasField(TEXT("gameView")) && !Bool(EV, TEXT("gameView")))
			return false;
	}
	return true;
}

bool ValidFlushSpec(const FJson &F)
{
	if (!Fields(F, {TEXT("world")},
				{TEXT("streaming"), TEXT("pso"), TEXT("assetCompilation"), TEXT("recaptureSky")}))
		return false;
	if (!ValidWorldIdentity(Child(F, TEXT("world"))))
		return false;
	if (F->HasField(TEXT("streaming")))
	{
		auto S = Child(F, TEXT("streaming"));
		if (!Fields(S, {TEXT("mode"), TEXT("timeLimitMs")}) ||
			!Number(S, TEXT("timeLimitMs"), 0, 120000))
			return false;
		const FString M = Str(S, TEXT("mode"));
		if (M != TEXT("stream_all") && M != TEXT("block_pending"))
			return false;
	}
	if (F->HasField(TEXT("pso")))
	{
		auto P = Child(F, TEXT("pso"));
		if (!Fields(P, {TEXT("mode")}, {TEXT("timeLimitMs")}))
			return false;
		const FString M = Str(P, TEXT("mode"));
		if (M != TEXT("drain") && M != TEXT("drain_then_pause") && M != TEXT("pause") &&
			M != TEXT("resume"))
			return false;
		if (P->HasField(TEXT("timeLimitMs")) && !Number(P, TEXT("timeLimitMs"), 0, 120000))
			return false;
	}
	if (F->HasField(TEXT("assetCompilation")))
	{
		auto A = Child(F, TEXT("assetCompilation"));
		if (!Fields(A, {TEXT("finishAll")}, {TEXT("timeLimitMs")}) || !Bool(A, TEXT("finishAll")))
			return false;
		if (A->HasField(TEXT("timeLimitMs")) && !Number(A, TEXT("timeLimitMs"), 0, 120000))
			return false;
	}
	if (F->HasField(TEXT("recaptureSky")) && !Bool(F, TEXT("recaptureSky")))
		return false;
	return true;
}

bool SpecNeedsGlobalOwnership(const FJson &O)
{
	if (O->HasField(TEXT("worldRendering")) || O->HasField(TEXT("screenMessages")) ||
		O->HasField(TEXT("scalability")) || O->HasField(TEXT("display")) ||
		O->HasField(TEXT("editorViewport")))
		return true;
	if (O->HasField(TEXT("cvars")))
	{
		const FValues *Arr = nullptr;
		if (O->TryGetArrayField(TEXT("cvars"), Arr) && !Arr->IsEmpty())
			return true;
	}
	if (O->HasField(TEXT("psoBatching")) && Str(O, TEXT("psoBatching")) != TEXT("unchanged"))
		return true;
	if (O->HasField(TEXT("time")) &&
		Str(Child(O, TEXT("time")), TEXT("mode")) == TEXT("freeze_materials_and_ticks"))
		return true;
	return false;
}

FString CvarValueToString(const TSharedPtr<FJsonValue> &Val)
{
	if (Val->Type == EJson::String)
		return Val->AsString();
	if (Val->Type == EJson::Boolean)
		return Val->AsBool() ? TEXT("1") : TEXT("0");
	const double N = Val->AsNumber();
	if (FMath::FloorToDouble(N) == N && N >= -2147483648.0 && N <= 2147483647.0)
		return FString::Printf(TEXT("%lld"), static_cast<int64>(N));
	return FString::SanitizeFloat(N);
}

struct FValidatedOverrides
{
	TArray<TPair<uint32, bool>> Flags;
	TArray<TPair<FString, TPair<IConsoleVariable *, FString>>> Cvars;
};

// Read-only preflight: global ownership, show flags, CVars, world type and editor capabilities.
// Runs before any state is touched so a rejected replacement leaves the active lease intact.
FJson ValidateOverridesForWorld(UWorld *World, const FSceneLease &Lease, const FJson &Spec,
								FValidatedOverrides &Out)
{
	if (!World)
		return Fail(TEXT("world_changed"), TEXT("Target world is no longer valid."));

	if (SpecNeedsGlobalOwnership(Spec))
	{
		for (const auto &Pair : Leases)
			if (!Pair.Value->Closed && Pair.Value->Id != Lease.Id && Pair.Value->OwnsGlobal)
				return Fail(
					TEXT("global_conflict"),
					TEXT("Another active scene lease owns process-global overrides. Release it "
						 "before acquiring conflicting global state."));
	}

	TArray<TPair<uint32, bool>> &ValidatedFlags = Out.Flags;
	if (Spec->HasField(TEXT("showFlags")))
	{
		for (const auto &V : Spec->GetArrayField(TEXT("showFlags")))
		{
			auto Entry = V->AsObject();
			const FString Name = Str(Entry, TEXT("name"));
			const int32 Index = FEngineShowFlags::FindIndexByName(*Name);
			if (Index < 0)
				return Fail(TEXT("unknown_show_flag"),
							FString::Printf(TEXT("Show flag '%s' is not available in this engine "
												 "build."),
											*Name));
			ValidatedFlags.Emplace(static_cast<uint32>(Index), Entry->GetBoolField(TEXT("enabled")));
		}
	}

	TArray<TPair<FString, TPair<IConsoleVariable *, FString>>> &ValidatedCvars = Out.Cvars;
	if (Spec->HasField(TEXT("cvars")))
	{
		TSet<FString> SeenNames;
		for (const auto &V : Spec->GetArrayField(TEXT("cvars")))
		{
			auto Entry = V->AsObject();
			const FString Name = Str(Entry, TEXT("name"));
			const FString Lower = Name.ToLower();
			if (SeenNames.Contains(Lower))
				return Fail(TEXT("invalid_request"),
							FString::Printf(TEXT("Duplicate console variable '%s' in request."),
											*Name));
			SeenNames.Add(Lower);
			IConsoleVariable *Var = IConsoleManager::Get().FindConsoleVariable(*Name);
			if (!Var)
				return Fail(TEXT("unknown_cvar"),
							FString::Printf(TEXT("Console variable '%s' does not exist."), *Name));
			if ((Var->GetFlags() & ECVF_ReadOnly) != 0)
				return Fail(TEXT("readonly_cvar"),
							FString::Printf(TEXT("Console variable '%s' is read-only."), *Name));
			ValidatedCvars.Emplace(Name, TPair<IConsoleVariable *, FString>(
											 Var, CvarValueToString(Entry->TryGetField(TEXT("value")))));
		}
	}

	if (Spec->HasField(TEXT("worldRendering")))
	{
		if (World->WorldType == EWorldType::Editor || !World->GetGameViewport())
			return Fail(TEXT("unsupported_in_world_type"),
						TEXT("worldRendering requires a runtime Game or PIE world with a "
							 "GameViewportClient."));
	}
	if (Spec->HasField(TEXT("editorPreviews")) && Spec->GetBoolField(TEXT("editorPreviews")))
	{
		if (!HasEditorHooks || !EditorHooks.ApplyEditorPreviews ||
			World->WorldType != EWorldType::Editor)
			return Fail(TEXT("editor_capability_unavailable"),
						TEXT("editorPreviews requires UEShedSceneEditor and an editor world."));
	}
	if (Spec->HasField(TEXT("editorViewport")))
	{
		if (!HasEditorHooks || !EditorHooks.ApplyEditorViewport ||
			World->WorldType != EWorldType::Editor)
			return Fail(TEXT("editor_capability_unavailable"),
						TEXT("editorViewport requires UEShedSceneEditor and an editor world."));
	}
	return nullptr;
}

FJson ApplyOverrides(FSceneLease &Lease, const FJson &Spec)
{
	UWorld *World = Lease.WorldPtr.Get();
	FValidatedOverrides Validated;
	if (auto Err = ValidateOverridesForWorld(World, Lease, Spec, Validated))
		return Err;
	TArray<TPair<FString, TPair<IConsoleVariable *, FString>>> &ValidatedCvars = Validated.Cvars;

	// Build view extension state.
	Lease.OwnsGlobal = SpecNeedsGlobalOwnership(Spec);
	auto Ext = FSceneViewExtensions::NewExtension<FUEShedSceneViewExtension>(World);
	Ext->ShowFlags = MoveTemp(Validated.Flags);
	Ext->LeaseId = Lease.Id;

	if (Spec->HasField(TEXT("postProcess")))
	{
		auto PP = Child(Spec, TEXT("postProcess"));
		if (PP->HasField(TEXT("fixedEV100")))
			Ext->PostProcess.FixedEV100 = static_cast<float>(PP->GetNumberField(TEXT("fixedEV100")));
		if (PP->HasField(TEXT("autoExposureBias")))
			Ext->PostProcess.AutoExposureBias =
				static_cast<float>(PP->GetNumberField(TEXT("autoExposureBias")));
		if (PP->HasField(TEXT("bloomIntensity")))
			Ext->PostProcess.BloomIntensity =
				static_cast<float>(PP->GetNumberField(TEXT("bloomIntensity")));
		if (PP->HasField(TEXT("vignetteIntensity")))
			Ext->PostProcess.VignetteIntensity =
				static_cast<float>(PP->GetNumberField(TEXT("vignetteIntensity")));
		if (PP->HasField(TEXT("ambientOcclusionIntensity")))
			Ext->PostProcess.AmbientOcclusionIntensity =
				static_cast<float>(PP->GetNumberField(TEXT("ambientOcclusionIntensity")));
		if (PP->HasField(TEXT("motionBlurAmount")))
			Ext->PostProcess.MotionBlurAmount =
				static_cast<float>(PP->GetNumberField(TEXT("motionBlurAmount")));
		if (PP->HasField(TEXT("depthOfFieldFstop")))
			Ext->PostProcess.DepthOfFieldFstop =
				static_cast<float>(PP->GetNumberField(TEXT("depthOfFieldFstop")));
		if (PP->HasField(TEXT("localExposureContrastScale")))
			Ext->PostProcess.LocalExposureContrastScale =
				static_cast<float>(PP->GetNumberField(TEXT("localExposureContrastScale")));
	}
	if (Spec->HasField(TEXT("lodDistanceFactor")))
		Ext->LodDistanceFactor =
			static_cast<float>(Spec->GetNumberField(TEXT("lodDistanceFactor")));

	if (Spec->HasField(TEXT("time")))
	{
		auto T = Child(Spec, TEXT("time"));
		Lease.TimeMode = Str(T, TEXT("mode"));
		Ext->TimeMode = Lease.TimeMode;
		if (Lease.TimeMode == TEXT("fixed") && T->HasField(TEXT("fixedWorldTimeSeconds")))
		{
			const double FixedSec = T->GetNumberField(TEXT("fixedWorldTimeSeconds"));
			Ext->FrozenTime = FGameTime::CreateUndilated(FixedSec, 0.0f);
		}
		else
			Ext->FrozenTime = World->GetTime();
		if (Lease.TimeMode == TEXT("freeze_materials_and_ticks"))
			SuspendWorldTicks(Lease);
	}
	else
	{
		Lease.TimeMode = TEXT("live");
		Ext->TimeMode = TEXT("live");
	}

	Lease.ViewExt = MoveTemp(Ext);

	if (Spec->HasField(TEXT("visibility")))
	{
		auto Vis = Child(Spec, TEXT("visibility"));
		Lease.bHasVisibility = true;
		Lease.bShowOnly = Str(Vis, TEXT("mode")) == TEXT("show_only");
		TArray<FVisibilityRule> Rules, Protect;
		ParseVisibilityRules(Vis->GetArrayField(TEXT("rules")), Rules);
		if (Vis->HasField(TEXT("protect")))
			ParseVisibilityRules(Vis->GetArrayField(TEXT("protect")), Protect);
		Lease.VisibilityRules.Index(Rules);
		Lease.ProtectRules.Index(Protect);
		RefreshLeaseVisibility(Lease);
	}

	if (Spec->HasField(TEXT("worldRendering")))
	{
		UGameViewportClient *VC = World->GetGameViewport();
		Lease.ViewportClient = VC;
		Lease.bOrigWorldRenderingDisabled = static_cast<bool>(VC->bDisableWorldRendering);
		Lease.bAppliedWorldRenderingDisabled = !Spec->GetBoolField(TEXT("worldRendering"));
		VC->bDisableWorldRendering = Lease.bAppliedWorldRenderingDisabled;
		Lease.bOwnsWorldRendering = true;
	}

	if (Spec->HasField(TEXT("screenMessages")))
	{
		Lease.bOrigScreenMessages = GAreScreenMessagesEnabled;
		Lease.bAppliedScreenMessages = Spec->GetBoolField(TEXT("screenMessages"));
		GAreScreenMessagesEnabled = Lease.bAppliedScreenMessages;
		Lease.bOwnsScreenMessages = true;
	}

	if (Spec->HasField(TEXT("scalability")))
	{
		auto S = Child(Spec, TEXT("scalability"));
		Lease.OrigScalability = Scalability::GetQualityLevels();
		Scalability::FQualityLevels Next = Lease.OrigScalability;
		if (S->HasField(TEXT("overall")))
			Next.SetFromSingleQualityLevel(S->GetIntegerField(TEXT("overall")));
		if (S->HasField(TEXT("resolutionQuality")))
			Next.ResolutionQuality = static_cast<float>(S->GetNumberField(TEXT("resolutionQuality")));
		if (S->HasField(TEXT("viewDistanceQuality")))
			Next.ViewDistanceQuality = S->GetIntegerField(TEXT("viewDistanceQuality"));
		if (S->HasField(TEXT("antiAliasingQuality")))
			Next.AntiAliasingQuality = S->GetIntegerField(TEXT("antiAliasingQuality"));
		if (S->HasField(TEXT("shadowQuality")))
			Next.ShadowQuality = S->GetIntegerField(TEXT("shadowQuality"));
		if (S->HasField(TEXT("globalIlluminationQuality")))
			Next.GlobalIlluminationQuality = S->GetIntegerField(TEXT("globalIlluminationQuality"));
		if (S->HasField(TEXT("reflectionQuality")))
			Next.ReflectionQuality = S->GetIntegerField(TEXT("reflectionQuality"));
		if (S->HasField(TEXT("postProcessQuality")))
			Next.PostProcessQuality = S->GetIntegerField(TEXT("postProcessQuality"));
		if (S->HasField(TEXT("textureQuality")))
			Next.TextureQuality = S->GetIntegerField(TEXT("textureQuality"));
		if (S->HasField(TEXT("effectsQuality")))
			Next.EffectsQuality = S->GetIntegerField(TEXT("effectsQuality"));
		if (S->HasField(TEXT("foliageQuality")))
			Next.FoliageQuality = S->GetIntegerField(TEXT("foliageQuality"));
		if (S->HasField(TEXT("shadingQuality")))
			Next.ShadingQuality = S->GetIntegerField(TEXT("shadingQuality"));
		if (S->HasField(TEXT("landscapeQuality")))
			Next.LandscapeQuality = S->GetIntegerField(TEXT("landscapeQuality"));
		Scalability::SetQualityLevels(Next);
		Lease.AppliedScalability = Scalability::GetQualityLevels();
		Lease.bOwnsScalability = true;
	}

	if (Spec->HasField(TEXT("display")))
	{
		auto D = Child(Spec, TEXT("display"));
		Lease.Display.bActive = true;
		if (UGameUserSettings *Settings = GEngine ? GEngine->GetGameUserSettings() : nullptr)
		{
			Lease.Display.Resolution = Settings->GetScreenResolution();
			Lease.Display.WindowMode = Settings->GetFullscreenMode();
			Lease.Display.bVsync = Settings->IsVSyncEnabled();
			Lease.Display.FrameRateLimit = Settings->GetFrameRateLimit();
			Lease.Display.bDynamicResolution = Settings->IsDynamicResolutionEnabled();
			if (D->HasField(TEXT("resolution")))
			{
				auto R = Child(D, TEXT("resolution"));
				Settings->SetScreenResolution(
					FIntPoint(R->GetIntegerField(TEXT("width")),
							  R->GetIntegerField(TEXT("height"))));
				Lease.Display.bResolutionChanged = true;
			}
			if (D->HasField(TEXT("windowMode")))
			{
				Settings->SetFullscreenMode(ParseWindowMode(Str(D, TEXT("windowMode"))));
				Lease.Display.bResolutionChanged = true;
			}
			if (Lease.Display.bResolutionChanged)
				Settings->ApplyResolutionSettings(false);
			if (D->HasField(TEXT("vsync")))
			{
				Settings->SetVSyncEnabled(D->GetBoolField(TEXT("vsync")));
				Lease.Display.bNonResolutionChanged = true;
			}
			if (D->HasField(TEXT("frameRateLimit")))
			{
				Settings->SetFrameRateLimit(
					static_cast<float>(D->GetNumberField(TEXT("frameRateLimit"))));
				Lease.Display.bNonResolutionChanged = true;
			}
			if (D->HasField(TEXT("dynamicResolution")))
			{
				Settings->SetDynamicResolutionEnabled(D->GetBoolField(TEXT("dynamicResolution")));
				Lease.Display.bNonResolutionChanged = true;
			}
			if (Lease.Display.bNonResolutionChanged)
				Settings->ApplyNonResolutionSettings();
		}
		if (D->HasField(TEXT("screenPercentage")))
		{
			if (IConsoleVariable *Pct =
					IConsoleManager::Get().FindConsoleVariable(TEXT("r.ScreenPercentage")))
			{
				FSavedCvar Saved;
				Saved.Name = TEXT("r.ScreenPercentage");
				Saved.Variable = Pct;
				Saved.OriginalValue = Pct->GetString();
				Saved.OriginalPriority =
					static_cast<EConsoleVariableFlags>(Pct->GetFlags() & ECVF_SetByMask);
				const FString NextVal =
					FString::SanitizeFloat(D->GetNumberField(TEXT("screenPercentage")));
				Pct->Set(*NextVal, ECVF_SetByConsole);
				Saved.AppliedValue = Pct->GetString();
				Saved.AppliedPriority =
					static_cast<EConsoleVariableFlags>(Pct->GetFlags() & ECVF_SetByMask);
				Lease.Display.ScreenPercentageCvar = MoveTemp(Saved);
				Lease.Display.bHasScreenPercentage = true;
			}
		}
	}

	for (const auto &Item : ValidatedCvars)
	{
		IConsoleVariable *Var = Item.Value.Key;
		FSavedCvar Saved;
		Saved.Name = Item.Key;
		Saved.Variable = Var;
		Saved.OriginalValue = Var->GetString();
		Saved.OriginalPriority =
			static_cast<EConsoleVariableFlags>(Var->GetFlags() & ECVF_SetByMask);
		Var->Set(*Item.Value.Value, ECVF_SetByConsole);
		Saved.AppliedValue = Var->GetString();
		Saved.AppliedPriority =
			static_cast<EConsoleVariableFlags>(Var->GetFlags() & ECVF_SetByMask);
		Lease.Cvars.Add(MoveTemp(Saved));
	}

	if (Spec->HasField(TEXT("psoBatching")) && Str(Spec, TEXT("psoBatching")) != TEXT("unchanged"))
	{
		const FString Mode = Str(Spec, TEXT("psoBatching"));
		Lease.PsoPausedDelta = 0;
		Lease.bPsoBatchModeChanged = false;
		if (Mode == TEXT("fast"))
		{
			FShaderPipelineCache::SetBatchMode(FShaderPipelineCache::BatchMode::Fast);
			Lease.bPsoBatchModeChanged = true;
			if (ResumePsoBatchingIfPaused())
				Lease.PsoPausedDelta = -1;
		}
		else if (Mode == TEXT("paused") && PausePsoBatchingIfRunning())
			Lease.PsoPausedDelta = 1;
		Lease.AppliedPsoBatching = Mode;
		Lease.bOwnsPsoBatching = true;
	}

	if (Spec->HasField(TEXT("editorPreviews")) && Spec->GetBoolField(TEXT("editorPreviews")))
	{
		Lease.RevealedEditorPreviews = EditorHooks.ApplyEditorPreviews(World, Lease.Id);
		Lease.bOwnsEditorPreviews = true;
	}

	if (Spec->HasField(TEXT("editorViewport")))
	{
		FString ErrCode, ErrMsg;
		if (!EditorHooks.ApplyEditorViewport(World, Child(Spec, TEXT("editorViewport")), Lease.Id,
											 ErrCode, ErrMsg))
		{
			RestoreLeaseState(Lease, false);
			return Fail(ErrCode.IsEmpty() ? TEXT("editor_viewport_unavailable") : ErrCode,
						ErrMsg.IsEmpty() ? TEXT("Could not apply editor viewport override.")
										 : ErrMsg);
		}
		Lease.bOwnsEditorViewport = true;
	}

	return nullptr;
}

FJson Snapshot(FSceneLease &Lease)
{
	auto Applied = Obj();
	const int32 ShowFlagCount = Lease.ViewExt ? Lease.ViewExt->ShowFlags.Num() : 0;
	const int32 PpCount = Lease.ViewExt ? Lease.ViewExt->PostProcess.Count() : 0;
	const int32 VisCount = Lease.ViewExt ? Lease.ViewExt->VisibilityComponents.Num() : 0;
	Applied->SetNumberField(TEXT("showFlags"), ShowFlagCount);
	Applied->SetNumberField(TEXT("postProcessFields"), PpCount);
	Applied->SetNumberField(TEXT("hiddenPrimitives"),
							Lease.bHasVisibility && !Lease.bShowOnly ? VisCount : 0);
	if (Lease.bHasVisibility && Lease.bShowOnly)
		Applied->SetNumberField(TEXT("showOnlyPrimitives"), VisCount);
	else
		Applied->SetField(TEXT("showOnlyPrimitives"), MakeShared<FJsonValueNull>());
	Applied->SetStringField(TEXT("timeMode"), Lease.TimeMode);
	if (Lease.bOwnsWorldRendering)
		Applied->SetBoolField(TEXT("worldRendering"), !Lease.bAppliedWorldRenderingDisabled);
	else
		Applied->SetField(TEXT("worldRendering"), MakeShared<FJsonValueNull>());
	if (Lease.bOwnsScreenMessages)
		Applied->SetBoolField(TEXT("screenMessages"), Lease.bAppliedScreenMessages);
	else
		Applied->SetField(TEXT("screenMessages"), MakeShared<FJsonValueNull>());
	if (Lease.bOwnsScalability)
		Applied->SetNumberField(TEXT("scalabilityHash"),
								static_cast<double>(Lease.AppliedScalability.GetHash()));
	else
		Applied->SetField(TEXT("scalabilityHash"), MakeShared<FJsonValueNull>());
	Applied->SetNumberField(TEXT("cvars"), Lease.Cvars.Num());
	if (Lease.bOwnsPsoBatching)
		Applied->SetStringField(TEXT("psoBatching"), Lease.AppliedPsoBatching);
	else
		Applied->SetField(TEXT("psoBatching"), MakeShared<FJsonValueNull>());
	Applied->SetNumberField(TEXT("editorPreviews"), Lease.RevealedEditorPreviews);
	Applied->SetBoolField(TEXT("editorViewportApplied"), Lease.bOwnsEditorViewport);

	if (UWorld *W = Lease.WorldPtr.Get())
		Lease.World = WorldIdentityJson(W);

	auto O = Obj();
	O->SetStringField(TEXT("status"), Lease.Closed ? TEXT("released") : TEXT("active"));
	O->SetObjectField(TEXT("world"), Lease.World);
	O->SetStringField(TEXT("leaseId"), Lease.Id);
	O->SetNumberField(TEXT("revision"), Lease.Revision);
	O->SetObjectField(TEXT("applied"), Applied);
	O->SetArrayField(TEXT("issues"), Lease.Issues);
	return O;
}

void Sweep()
{
	const double Now = NowSeconds();
	for (auto It = Leases.CreateIterator(); It; ++It)
	{
		auto &L = *It.Value();
		if (!L.Closed && (Now - L.Touched > L.LeaseSeconds || !L.WorldPtr.IsValid()))
			CloseLease(L, !L.WorldPtr.IsValid());
		// Coalesce actor-list changes (for example a burst of World Partition cell loads) into
		// at most one rule scan per sweep.
		if (!L.Closed && L.bHasVisibility && L.bVisibilityDirty)
			RefreshLeaseVisibility(L);
		if (L.Closed && Now - L.ClosedAt > RetentionSeconds)
			It.RemoveCurrent();
	}
}

FJson MatchWorldForRequest(const FJson &ExpectedWorld, UWorld *&OutWorld)
{
	const FString WT = Str(ExpectedWorld, TEXT("worldType"));
	const FString Target = WT == TEXT("editor") ? TEXT("active_editor")
						   : WT == TEXT("pie")	? TEXT("active_pie")
												: TEXT("active_game");
	UWorld *World = ResolveTargetWorld(Target);
	if (!World)
		return Fail(TEXT("world_unavailable"),
					TEXT("No active Unreal world matches the requested worldType."));
	const FJson Identity = WorldIdentityJson(World);
	for (const TCHAR *Key : {TEXT("worldId"), TEXT("worldType"), TEXT("mapPath"), TEXT("projectName")})
		if (Str(ExpectedWorld, Key) != Str(Identity, Key))
			return Fail(TEXT("world_changed"),
						TEXT("Describe the current scene world before applying overrides or "
							 "flushing."));
	OutWorld = World;
	return nullptr;
}
} // namespace

void FUEShedSceneOverrides::RegisterEditorHooks(const FUEShedSceneEditorHooks &InHooks)
{
	EditorHooks = InHooks;
	HasEditorHooks = true;
}

void FUEShedSceneOverrides::UnregisterEditorHooks()
{
	for (auto &Pair : Leases)
		CloseLease(*Pair.Value, false);
	EditorHooks = FUEShedSceneEditorHooks();
	HasEditorHooks = false;
}

void FUEShedSceneOverrides::OnPreBeginPIE()
{
	for (auto &Pair : Leases)
		if (!Pair.Value->Closed &&
			(!Pair.Value->WorldPtr.IsValid() ||
			 Pair.Value->WorldPtr->WorldType == EWorldType::Editor))
			CloseLease(*Pair.Value, false);
}

void FUEShedSceneOverrides::OnEndPIE()
{
	for (auto &Pair : Leases)
		if (!Pair.Value->Closed &&
			(!Pair.Value->WorldPtr.IsValid() || Pair.Value->WorldPtr->WorldType == EWorldType::PIE))
			CloseLease(*Pair.Value, true);
}

TSharedPtr<FJsonObject> FUEShedSceneOverrides::Execute(const FJson &Request)
{
	if (!IsInGameThread())
		return Fail(TEXT("game_thread_required"),
					TEXT("Scene overrides must run on the Unreal game thread."));
	Sweep();
	auto C = Child(Request, TEXT("contract")), V = Child(C, TEXT("version"));
	if (!Fields(C, {TEXT("name"), TEXT("version")}) ||
		Str(C, TEXT("name")) != TEXT("ue-shed-scene-overrides") ||
		!Fields(V, {TEXT("major"), TEXT("minor")}) || !Number(V, TEXT("major"), 1, 1) ||
		!Number(V, TEXT("minor"), 0, 0))
		return Fail(TEXT("invalid_request"), TEXT("Expected scene overrides contract 1.0."));

	const FString Action = Str(Request, TEXT("action"));
	if (Action == TEXT("describe"))
	{
		if (!Fields(Request, {TEXT("contract"), TEXT("action")}, {TEXT("targetWorld")}))
			return Fail(TEXT("invalid_request"), TEXT("Invalid describe request."));
		FString Target;
		if (Request->HasField(TEXT("targetWorld")))
		{
			Target = Str(Request, TEXT("targetWorld"));
			if (Target != TEXT("active_editor") && Target != TEXT("active_game") &&
				Target != TEXT("active_pie"))
				return Fail(TEXT("invalid_request"), TEXT("Invalid targetWorld value."));
		}
		UWorld *World = ResolveTargetWorld(Target);
		if (!World)
			return Fail(TEXT("world_unavailable"),
						TEXT("No active Unreal world is available for describe."));
		auto O = Obj();
		O->SetStringField(TEXT("status"), TEXT("described"));
		O->SetObjectField(TEXT("world"), WorldIdentityJson(World));

		auto Runtime = Obj();
		Runtime->SetStringField(TEXT("producerKind"),
								GIsEditor ? TEXT("unreal_editor") : TEXT("unreal_runtime"));
		Runtime->SetStringField(TEXT("engineVersion"), FEngineVersion::Current().ToString());
		Runtime->SetStringField(TEXT("rhiName"),
								GDynamicRHI ? FString(GDynamicRHI->GetName()) : TEXT("None"));
		Runtime->SetStringField(TEXT("featureLevel"),
								FeatureLevelString(World->GetFeatureLevel()));
		O->SetObjectField(TEXT("runtime"), Runtime);

		auto Caps = Obj();
		Caps->SetBoolField(TEXT("editorModule"), HasEditorHooks);
		FValues Flags;
		for (uint32 Index = 0; Index < FEngineShowFlags::SF_FirstCustom && Flags.Num() < 512;
			 ++Index)
		{
			const FString Name = FEngineShowFlags::FindNameByIndex(Index);
			if (!Name.IsEmpty())
				Flags.Add(MakeShared<FJsonValueString>(Name));
		}
		Caps->SetArrayField(TEXT("availableShowFlags"), Flags);
		Caps->SetBoolField(TEXT("supportsWorldRenderingToggle"),
						   World->WorldType != EWorldType::Editor &&
							   World->GetGameViewport() != nullptr);
		Caps->SetBoolField(TEXT("supportsPsoCache"), true);
		Caps->SetBoolField(TEXT("supportsAssetCompilation"),
						   HasEditorHooks && static_cast<bool>(EditorHooks.FlushCompilation));
		O->SetObjectField(TEXT("capabilities"), Caps);

		const Scalability::FQualityLevels Q = Scalability::GetQualityLevels();
		auto Scal = Obj();
		Scal->SetObjectField(TEXT("levels"), WriteScalabilityLevels(Q));
		Scal->SetNumberField(TEXT("hash"), static_cast<double>(Q.GetHash()));
		O->SetObjectField(TEXT("scalability"), Scal);

		O->SetObjectField(TEXT("display"), ReadDisplayJson());
		O->SetObjectField(TEXT("readiness"), ReadReadinessJson());
		O->SetObjectField(TEXT("contributors"), ReadContributorsJson(World));

		int32 Total = 0, ViewOnly = 0;
		FString GlobalOwner;
		for (const auto &Pair : Leases)
		{
			if (Pair.Value->Closed)
				continue;
			++Total;
			if (Pair.Value->OwnsGlobal)
				GlobalOwner = Pair.Value->Id;
			else
				++ViewOnly;
		}
		auto Active = Obj();
		Active->SetNumberField(TEXT("total"), Total);
		Active->SetNumberField(TEXT("viewOnly"), ViewOnly);
		if (!GlobalOwner.IsEmpty())
			Active->SetStringField(TEXT("globalOwner"), GlobalOwner);
		else
			Active->SetField(TEXT("globalOwner"), MakeShared<FJsonValueNull>());
		O->SetObjectField(TEXT("activeLeases"), Active);
		return O;
	}

	if (Action == TEXT("flush"))
	{
		if (!Fields(Request, {TEXT("contract"), TEXT("action"), TEXT("flush")}) ||
			!ValidFlushSpec(Child(Request, TEXT("flush"))))
			return Fail(TEXT("invalid_request"), TEXT("Invalid flush request."));
		auto Flush = Child(Request, TEXT("flush"));
		UWorld *World = nullptr;
		if (auto Err = MatchWorldForRequest(Child(Flush, TEXT("world")), World))
			return Err;
		if (Flush->HasField(TEXT("assetCompilation")) &&
			(!HasEditorHooks || !EditorHooks.FlushCompilation))
			return Fail(TEXT("editor_capability_unavailable"),
						TEXT("assetCompilation flush requires UEShedSceneEditor."));

		const double Started = FPlatformTime::Seconds();
		FValues TimedOut;
		if (Flush->HasField(TEXT("assetCompilation")))
		{
			auto A = Child(Flush, TEXT("assetCompilation"));
			const int32 LimitMs =
				A->HasField(TEXT("timeLimitMs")) ? A->GetIntegerField(TEXT("timeLimitMs")) : 30000;
			if (!EditorHooks.FlushCompilation(A->GetBoolField(TEXT("finishAll")), LimitMs))
				TimedOut.Add(MakeShared<FJsonValueString>(TEXT("assetCompilation")));
		}
		if (Flush->HasField(TEXT("streaming")))
		{
			auto S = Child(Flush, TEXT("streaming"));
			const float LimitSec = S->GetIntegerField(TEXT("timeLimitMs")) / 1000.0f;
			const int32 Remaining =
				Str(S, TEXT("mode")) == TEXT("stream_all")
					? IStreamingManager::Get().StreamAllResources(LimitSec)
					: IStreamingManager::Get().BlockTillAllRequestsFinished(LimitSec, false);
			if (Remaining > 0)
				TimedOut.Add(MakeShared<FJsonValueString>(TEXT("streaming")));
		}
		if (Flush->HasField(TEXT("pso")))
		{
			auto P = Child(Flush, TEXT("pso"));
			const FString Mode = Str(P, TEXT("mode"));
			const double LimitSec =
				(P->HasField(TEXT("timeLimitMs")) ? P->GetIntegerField(TEXT("timeLimitMs")) : 30000) /
				1000.0;
			if (Mode == TEXT("pause"))
				PausePsoBatchingIfRunning();
			else if (Mode == TEXT("resume"))
				ResumePsoBatchingIfPaused();
			else
			{
				FShaderPipelineCache::SetBatchMode(FShaderPipelineCache::BatchMode::Fast);
				ResumePsoBatchingIfPaused();
				const double Deadline = FPlatformTime::Seconds() + LimitSec;
				while (FShaderPipelineCache::NumPrecompilesRemaining() > 0 &&
					   FPlatformTime::Seconds() < Deadline)
				{
					PumpRenderThreadTickables();
					if (FShaderPipelineCache::NumPrecompilesRemaining() == 0)
						break;
					FPlatformProcess::Sleep(0.01f);
				}
				if (FShaderPipelineCache::NumPrecompilesRemaining() > 0)
					TimedOut.Add(MakeShared<FJsonValueString>(TEXT("pso")));
				if (Mode == TEXT("drain_then_pause"))
					PausePsoBatchingIfRunning();
			}
		}
		if (Flush->HasField(TEXT("recaptureSky")) && Flush->GetBoolField(TEXT("recaptureSky")))
		{
			for (TActorIterator<AActor> It(World); It; ++It)
			{
				TInlineComponentArray<USkyLightComponent *> SkyLights(*It);
				for (USkyLightComponent *Sky : SkyLights)
					if (Sky && !Sky->bRealTimeCapture)
						Sky->RecaptureSky();
			}
			USkyLightComponent::UpdateSkyCaptureContents(World);
		}
		const double ElapsedMs = (FPlatformTime::Seconds() - Started) * 1000.0;
		auto O = Obj();
		O->SetStringField(TEXT("status"), TEXT("flushed"));
		O->SetObjectField(TEXT("world"), WorldIdentityJson(World));
		O->SetBoolField(TEXT("completed"), TimedOut.IsEmpty());
		O->SetNumberField(TEXT("elapsedMs"), FMath::Clamp(ElapsedMs, 0.0, 600000.0));
		O->SetArrayField(TEXT("timedOutSteps"), TimedOut);
		O->SetObjectField(TEXT("readiness"), ReadReadinessJson());
		return O;
	}

	if (Action == TEXT("release") || Action == TEXT("poll") || Action == TEXT("replace"))
	{
		const bool Replace = Action == TEXT("replace");
		const bool Valid =
			Replace ? Fields(Request, {TEXT("contract"), TEXT("action"), TEXT("leaseId"),
									   TEXT("worldId"), TEXT("revision"), TEXT("overrides")})
					: Fields(Request,
							 {TEXT("contract"), TEXT("action"), TEXT("leaseId"), TEXT("worldId")});
		if (!Valid || !Identifier(Request, TEXT("leaseId")) ||
			!Identifier(Request, TEXT("worldId")) ||
			(Replace && (!Number(Request, TEXT("revision"), 1, 1000000) ||
						 !ValidOverridesSpec(Child(Request, TEXT("overrides"))))))
			return Fail(TEXT("invalid_request"), TEXT("Invalid scene lease request."));

		const FString Id = Str(Request, TEXT("leaseId"));
		auto *Found = Leases.Find(Id);
		if (!Found && Action == TEXT("release"))
		{
			UWorld *World = ResolveTargetWorld(TEXT(""));
			FJson Identity = World ? WorldIdentityJson(World) : nullptr;
			if (!Identity || Str(Identity, TEXT("worldId")) != Str(Request, TEXT("worldId")))
				return Fail(TEXT("lease_unknown"),
							TEXT("No retained scene lease or matching world has this identity."));
			if (auto Error = AdmissionFailure(false))
				return Error;
			auto Cancelled = MakeShared<FSceneLease>();
			Cancelled->Id = Id;
			Cancelled->World = Identity;
			Cancelled->WorldPtr = World;
			Cancelled->Closed = true;
			Cancelled->ClosedAt = NowSeconds();
			Leases.Add(Id, Cancelled);
			return Snapshot(*Cancelled);
		}
		if (!Found)
			return Fail(TEXT("lease_unknown"), TEXT("No retained scene lease has this identity."));
		auto &L = **Found;
		if (Str(L.World, TEXT("worldId")) != Str(Request, TEXT("worldId")))
			return Fail(TEXT("world_changed"), TEXT("Scene lease world identity does not match."));
		if (Action == TEXT("release"))
			return CloseLease(L, false)
					   ? Snapshot(L)
					   : Fail(TEXT("restoration_conflict"),
							  TEXT("An external state change prevented full restoration; external "
								   "changes were preserved."));
		if (L.Closed)
			return Snapshot(L);
		L.Touched = NowSeconds();
		if (Replace)
		{
			const int32 Revision = Request->GetIntegerField(TEXT("revision"));
			if (Revision == L.Revision && L.LastReplacement &&
				FJsonValue::CompareEqual(FJsonValueObject(Request),
										 FJsonValueObject(L.LastReplacement)))
				return Snapshot(L);
			if (Revision != L.Revision + 1)
				return Fail(TEXT("revision_conflict"),
							TEXT("Replacement must follow the active scene lease revision."));
			UWorld *World = nullptr;
			if (auto Err = MatchWorldForRequest(Child(Child(Request, TEXT("overrides")), TEXT("world")),
												World))
				return Err;
			if (World != L.WorldPtr.Get())
				return Fail(TEXT("world_changed"), TEXT("Scene lease world changed."));
			// Reject an invalid replacement before tearing anything down: the active lease
			// keeps its state and revision.
			FValidatedOverrides Preflight;
			if (auto Err = ValidateOverridesForWorld(World, L, Child(Request, TEXT("overrides")),
													 Preflight))
				return Err;
			if (!RestoreLeaseState(L, false))
			{
				L.Closed = true;
				L.ClosedAt = NowSeconds();
				return Fail(TEXT("restoration_conflict"),
							TEXT("Previous scene lease state conflicted with external changes "
								 "during replacement."));
			}
			if (auto Err = ApplyOverrides(L, Child(Request, TEXT("overrides"))))
			{
				CloseLease(L, false);
				return Err;
			}
			L.Revision = Revision;
			L.LastReplacement = MakeShared<FJsonObject>(*Request);
		}
		else if (L.bHasVisibility)
			// A poll is a caller-paced observation point; rebuilding here also catches runtime
			// spawns and tag changes that raise no engine event.
			RefreshLeaseVisibility(L);
		L.Touched = NowSeconds();
		return Snapshot(L);
	}

	if (Action == TEXT("acquire"))
	{
		if (!Fields(Request, {TEXT("contract"), TEXT("action"), TEXT("leaseId"), TEXT("leaseMs"),
							  TEXT("overrides")}) ||
			!Identifier(Request, TEXT("leaseId")) || !Number(Request, TEXT("leaseMs"), 1000, 120000) ||
			!ValidOverridesSpec(Child(Request, TEXT("overrides"))))
			return Fail(TEXT("invalid_request"), TEXT("Invalid scene override acquire request."));

		const FString Id = Str(Request, TEXT("leaseId"));
		if (auto *Existing = Leases.Find(Id))
		{
			if (!(*Existing)->Input)
				return Fail(TEXT("lease_released"),
							TEXT("This scene lease was cancelled before acquisition. Use a new "
								 "identity."));
			if (!FJsonValue::CompareEqual(FJsonValueObject((*Existing)->Input),
										  FJsonValueObject(Request)))
				return Fail(TEXT("lease_conflict"),
							TEXT("Scene lease identity already belongs to different overrides."));
			if (!(*Existing)->Closed)
				(*Existing)->Touched = NowSeconds();
			return Snapshot(**Existing);
		}
		if (auto Error = AdmissionFailure(true))
			return Error;

		UWorld *World = nullptr;
		if (auto Err =
				MatchWorldForRequest(Child(Child(Request, TEXT("overrides")), TEXT("world")), World))
			return Err;

		auto L = MakeShared<FSceneLease>();
		L->Id = Id;
		L->World = WorldIdentityJson(World);
		L->WorldPtr = World;
		L->Input = MakeShared<FJsonObject>(*Request);
		L->LeaseSeconds = Request->GetNumberField(TEXT("leaseMs")) / 1000.0;
		if (auto Err = ApplyOverrides(*L, Child(Request, TEXT("overrides"))))
		{
			RestoreLeaseState(*L, false);
			return Err;
		}
		L->Touched = NowSeconds();
		Leases.Add(Id, L);
		return Snapshot(*L);
	}

	return Fail(TEXT("invalid_request"), TEXT("Unknown scene overrides action."));
}

namespace
{
FDelegateHandle PostEngineInitHandle;

FSimpleMulticastDelegate &PostEngineInitDelegate()
{
#if ENGINE_MAJOR_VERSION > 5 || (ENGINE_MAJOR_VERSION == 5 && ENGINE_MINOR_VERSION >= 8)
	return FCoreDelegates::GetOnPostEngineInit();
#else
	return FCoreDelegates::OnPostEngineInit;
#endif
}

void BindEngineActorEvents()
{
	if (!GEngine || ActorListChangedHandle.IsValid())
		return;
	// Only mark visibility dirty here: World Partition can broadcast this once per loaded cell,
	// and rescanning the world per broadcast stalls bulk loads.
	ActorListChangedHandle =
		GEngine->OnLevelActorListChanged().AddLambda([]() { MarkVisibilityDirty(nullptr); });
	ActorAddedHandle = GEngine->OnLevelActorAdded().AddLambda(
		[](AActor *Actor) { MarkVisibilityDirty(Actor ? Actor->GetWorld() : nullptr); });
	ActorDeletedHandle = GEngine->OnLevelActorDeleted().AddLambda(
		[](AActor *Actor) { MarkVisibilityDirty(Actor ? Actor->GetWorld() : nullptr); });
}
} // namespace

void FUEShedSceneOverrides::Startup()
{
	TickHandle = FTSTicker::GetCoreTicker().AddTicker(FTickerDelegate::CreateLambda([](float) {
														  Sweep();
														  return true;
													  }),
													  0.25f);
	WorldCleanupHandle = FWorldDelegates::OnWorldCleanup.AddLambda([](UWorld *W, bool, bool) {
		for (auto &Pair : Leases)
			if (Pair.Value->WorldPtr.Get() == W)
				CloseLease(*Pair.Value, true);
		WorldIds.Remove(W);
	});
	// Default-phase modules start before GEngine exists; bind its actor events once it does.
	if (GEngine)
		BindEngineActorEvents();
	else
		PostEngineInitHandle = PostEngineInitDelegate().AddLambda([]() { BindEngineActorEvents(); });
}

void FUEShedSceneOverrides::Shutdown()
{
	FTSTicker::GetCoreTicker().RemoveTicker(TickHandle);
	FWorldDelegates::OnWorldCleanup.Remove(WorldCleanupHandle);
	if (PostEngineInitHandle.IsValid())
		PostEngineInitDelegate().Remove(PostEngineInitHandle);
	PostEngineInitHandle.Reset();
	if (GEngine && ActorListChangedHandle.IsValid())
		GEngine->OnLevelActorListChanged().Remove(ActorListChangedHandle);
	if (GEngine && ActorAddedHandle.IsValid())
		GEngine->OnLevelActorAdded().Remove(ActorAddedHandle);
	if (GEngine && ActorDeletedHandle.IsValid())
		GEngine->OnLevelActorDeleted().Remove(ActorDeletedHandle);
	ActorListChangedHandle.Reset();
	ActorAddedHandle.Reset();
	ActorDeletedHandle.Reset();
	for (auto &Pair : Leases)
		CloseLease(*Pair.Value, false);
	Leases.Empty();
	WorldIds.Empty();
}

void UUEShedSceneLibrary::ExecuteSceneOverrides(const FString &RequestJson, FString &ResultJson)
{
	FJson Request;
	const bool Parsed =
		RequestJson.Len() <= 1024 * 1024 &&
		FJsonSerializer::Deserialize(TJsonReaderFactory<>::Create(RequestJson), Request);
	ResultJson =
		JsonText(Parsed ? FUEShedSceneOverrides::Execute(Request)
						: Fail(TEXT("invalid_request"),
							   TEXT("Expected a JSON object no larger than one megacharacter.")));
}
