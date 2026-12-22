#include "UEShedCoreLibrary.h"
#include "UEShedMutationLimits.h"

#include "Dom/JsonObject.h"
#include "Misc/App.h"
#include "Misc/Paths.h"
#include "HAL/PlatformProcess.h"
#include "Misc/EngineVersion.h"
#include "Interfaces/IPluginManager.h"
#include "PluginDescriptor.h"
#include "ModuleDescriptor.h"
#include "Serialization/JsonSerializer.h"
#include "Serialization/JsonWriter.h"
#include "Modules/ModuleManager.h"
#include "UObject/Class.h"
#include "UObject/UObjectGlobals.h"
#include "ProfilingDebugging/CsvProfiler.h"
#include "Misc/ConfigCacheIni.h"

FUEShedAuthoringLimits UEShedReadAuthoringLimits()
{
	FUEShedAuthoringLimits Limits;
	auto Read = [](const TCHAR* Key, int32& Value, int32 Maximum)
	{
		int32 Configured = 0;
		if (GConfig && GConfig->GetInt(UEShedAuthoringLimitsSection, Key, Configured, GEditorIni)
			&& Configured >= 1 && Configured <= Maximum)
		{
			Value = Configured;
		}
	};
	Read(TEXT("MaxCommands"), Limits.MaxCommands, 1000000);
	Read(TEXT("MaxPayloadBytes"), Limits.MaxPayloadBytes, 256 * 1024 * 1024);
	Read(TEXT("MaxTables"), Limits.MaxTables, 10000);
	return Limits;
}

void UUEShedCoreLibrary::GetCapabilityManifest(FString& ResultJson)
{
	const TSharedRef<FJsonObject> Root = MakeShared<FJsonObject>();
	Root->SetNumberField(TEXT("schemaVersion"), 1);
 static const FString SessionId = FGuid::NewGuid().ToString(EGuidFormats::DigitsWithHyphens).ToLower();
 auto Identity = MakeShared<FJsonObject>();
 Identity->SetStringField(TEXT("engineVersion"), FEngineVersion::Current().ToString());
 Identity->SetNumberField(TEXT("processId"), FPlatformProcess::GetCurrentProcessId());
 Identity->SetStringField(TEXT("sessionId"), SessionId);
 TArray<TSharedPtr<FJsonValue>> Plugins;
 for (const auto& Plugin : IPluginManager::Get().GetEnabledPlugins())
 {
  if (!Plugin->GetName().StartsWith(TEXT("UEShed"))) continue;
  TArray<TSharedPtr<FJsonValue>> Modules;
  for (const auto& Module : Plugin->GetDescriptor().Modules)
   if (FModuleManager::Get().IsModuleLoaded(Module.Name)) Modules.Add(MakeShared<FJsonValueString>(Module.Name.ToString()));
  if (Modules.Num() == 0) continue;
  auto Entry = MakeShared<FJsonObject>();
  Entry->SetStringField(TEXT("name"), Plugin->GetName());
  Entry->SetStringField(TEXT("version"), Plugin->GetDescriptor().VersionName);
  Entry->SetArrayField(TEXT("loadedModules"), Modules);
  Plugins.Add(MakeShared<FJsonValueObject>(Entry));
 }
 Identity->SetArrayField(TEXT("plugins"), Plugins);
 Root->SetObjectField(TEXT("identity"), Identity);
	Root->SetStringField(TEXT("producerKind"),
		GIsEditor ? TEXT("unreal_editor") : TEXT("unreal_runtime"));
	Root->SetStringField(TEXT("projectName"), FApp::GetProjectName());
	Root->SetStringField(TEXT("projectRoot"), FPaths::ConvertRelativePathToFull(FPaths::ProjectDir()));
	TArray<TSharedPtr<FJsonValue>> Capabilities;
	if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedWorldEditor")))
	{
		Root->SetStringField(TEXT("worldPreparationObjectPath"),
			TEXT("/Script/UEShedWorldEditor.Default__UEShedWorldLibrary"));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("world.preparation.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("world.preparation.spatial.v1")));
	}
	if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedScene")))
	{
		Root->SetStringField(TEXT("sceneOverridesObjectPath"),
			TEXT("/Script/UEShedScene.Default__UEShedSceneLibrary"));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("scene.overrides.v1")));
		if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedSceneEditor")))
			Capabilities.Add(MakeShared<FJsonValueString>(TEXT("scene.overrides.editor.v1")));
	}
	if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedAuthoring")))
	{
		Root->SetStringField(
			TEXT("authoringObjectPath"),
			TEXT("/Script/UEShedAuthoring.Default__UEShedAuthoringLibrary"));
		const FUEShedAuthoringLimits Configured = UEShedReadAuthoringLimits();
		const TSharedRef<FJsonObject> Limits = MakeShared<FJsonObject>();
		Limits->SetNumberField(TEXT("maxCommands"), Configured.MaxCommands);
		Limits->SetNumberField(TEXT("maxPayloadBytes"), Configured.MaxPayloadBytes);
		Limits->SetNumberField(TEXT("maxTables"), Configured.MaxTables);
		Root->SetObjectField(TEXT("authoringLimits"), Limits);
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("authoring.snapshot.v2")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("authoring.table-list.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("authoring.apply.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("authoring.apply-result.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("authoring.save.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("authoring.defaults.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("authoring.actor-references.v1")));
	}
	if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedGameText")))
	{
		Root->SetStringField(TEXT("gameTextObjectPath"),
			TEXT("/Script/UEShedGameText.Default__UEShedGameTextLibrary"));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("game-text.actions.v1")));
#if ENGINE_MAJOR_VERSION >= 5
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("game-text.actions.authoring.v1")));
#else
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("game-text.actions.key-repairs.v1")));
#endif
	}
	if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedAutomation")))
	{
		Root->SetStringField(TEXT("automationObjectPath"),
			TEXT("/Script/UEShedAutomation.Default__UEShedAutomationLibrary"));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("automation.players.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("automation.input.v1")));
#if CSV_PROFILER
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("automation.csv.v1")));
#endif
	}
	if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedCameras")))
	{
		Root->SetStringField(TEXT("camerasObjectPath"),
			TEXT("/Script/UEShedCameras.Default__UEShedCameraLibrary"));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("cameras.control.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("cameras.frames.bgra8.pipe.v1")));
	}
	if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedCamerasEditor")))
	{
		Root->SetStringField(TEXT("cameraReviewObjectPath"),
			TEXT("/Script/UEShedCamerasEditor.Default__UEShedCameraReviewLibrary"));
		const TSharedRef<FJsonObject> Limits = MakeShared<FJsonObject>();
		Limits->SetNumberField(TEXT("maxTilesPerRequest"), 64);
		Limits->SetNumberField(TEXT("maxTilePixels"), 4096);
		Limits->SetNumberField(TEXT("maxGutterPixels"), 32);
		Root->SetObjectField(TEXT("mapTileCaptureLimits"), Limits);
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("cameras.map-tile-capture.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("cameras.lit-map-tile-capture.v1")));
		const UClass* RenderLibrary = FindObject<UClass>(nullptr,
			TEXT("/Script/UEShedCamerasEditor.UEShedCameraRenderingLibrary"));
		if (RenderLibrary && RenderLibrary->FindFunctionByName(TEXT("BeginCameraRender")))
			Capabilities.Add(MakeShared<FJsonValueString>(TEXT("cameras.render-session.v1")));
		if (RenderLibrary &&
		    RenderLibrary->FindFunctionByName(TEXT("GetCameraRenderCapabilitiesV2")))
			Capabilities.Add(
			    MakeShared<FJsonValueString>(TEXT("cameras.render-session.capabilities.v2")));
		if (RenderLibrary &&
		    RenderLibrary->FindFunctionByName(TEXT("GetCameraRenderCapabilitiesV3")))
			Capabilities.Add(
			    MakeShared<FJsonValueString>(TEXT("cameras.render-session.capabilities.v3")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("cameras.capture-selection.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("cameras.capture-readiness.v1")));
	}
	if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedCameraAuthoringBridge")))
	{
		Root->SetStringField(TEXT("cameraAuthoringObjectPath"), TEXT("/Script/UEShedCameraAuthoringBridge.Default__UEShedCameraAuthoringBridgeLibrary"));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("cameras.authoring.v1")));
	}
	if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedObservatoryEditor")))
	{
		Root->SetStringField(TEXT("observatoryObjectPath"),
			TEXT("/Script/UEShedObservatoryEditor.Default__UEShedObservatoryLibrary"));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("observatory.actors.snapshot.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("observatory.actors.focus.v1")));
	}
	if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedCoreEditor")))
	{
		// UE 4.27 builds only asset navigation and window activation into this module, so each
		// capability follows its own class rather than the module.
		auto EditorClass = [](const TCHAR* Name)
		{
			return FindObject<UClass>(nullptr, *(FString(TEXT("/Script/UEShedCoreEditor.")) + Name));
		};
		const UClass* AssetNavigationLibrary = EditorClass(TEXT("UEShedEditorAssetNavigationLibrary"));
		const bool bPlaySession = EditorClass(TEXT("UEShedEditorPlaySessionLibrary")) != nullptr;
		const bool bWorldControl = EditorClass(TEXT("UEShedEditorWorldControlLibrary")) != nullptr;
		if (AssetNavigationLibrary)
			Root->SetStringField(
				TEXT("assetNavigationObjectPath"),
				TEXT("/Script/UEShedCoreEditor.Default__UEShedEditorAssetNavigationLibrary"));
		if (bPlaySession)
			Root->SetStringField(
				TEXT("playSessionObjectPath"),
				TEXT("/Script/UEShedCoreEditor.Default__UEShedEditorPlaySessionLibrary"));
		if (bWorldControl)
			Root->SetStringField(
				TEXT("worldControlObjectPath"),
				TEXT("/Script/UEShedCoreEditor.Default__UEShedEditorWorldControlLibrary"));
		if (AssetNavigationLibrary)
			Capabilities.Add(MakeShared<FJsonValueString>(TEXT("editor.asset-navigation.v1")));
		if (AssetNavigationLibrary && AssetNavigationLibrary->FindFunctionByName(TEXT("OpenAsset")))
			Capabilities.Add(MakeShared<FJsonValueString>(TEXT("editor.asset-open.v1")));
		if (bPlaySession)
			Capabilities.Add(MakeShared<FJsonValueString>(TEXT("editor.play-session.v1")));
		if (bWorldControl)
		{
			Capabilities.Add(MakeShared<FJsonValueString>(TEXT("editor.world-control.v1")));
			Capabilities.Add(MakeShared<FJsonValueString>(TEXT("editor.world-control.async.v1")));
			Capabilities.Add(MakeShared<FJsonValueString>(TEXT("editor.world-state.v1")));
		}
		if (EditorClass(TEXT("UEShedEditorWindowLibrary")))
		{
			Root->SetStringField(TEXT("windowActivationObjectPath"),
				TEXT("/Script/UEShedCoreEditor.Default__UEShedEditorWindowLibrary"));
			Capabilities.Add(MakeShared<FJsonValueString>(TEXT("editor.window-activation.v1")));
		}
#if PLATFORM_WINDOWS
		if (EditorClass(TEXT("UEShedEditorResponsivenessLibrary")))
		{
			Root->SetStringField(TEXT("foregroundResponsivenessObjectPath"),
				TEXT("/Script/UEShedCoreEditor.Default__UEShedEditorResponsivenessLibrary"));
			Capabilities.Add(MakeShared<FJsonValueString>(TEXT("editor.foreground-responsiveness.v1")));
		}
#endif
	}
	if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedScenariosEditor")))
	{
		Root->SetStringField(TEXT("scenariosObjectPath"),
			TEXT("/Script/UEShedScenariosEditor.Default__UEShedScenarioLibrary"));
		const TSharedRef<FJsonObject> Limits = MakeShared<FJsonObject>();
		Limits->SetNumberField(TEXT("maxActions"), 8);
		Limits->SetNumberField(TEXT("maxDurationMs"), 30000);
		Limits->SetNumberField(TEXT("maxEvidence"), 8);
		Limits->SetNumberField(TEXT("maxKeyframes"), 32);
		Root->SetObjectField(TEXT("scenarioLimits"), Limits);
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("scenarios.execute.pie.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("scenarios.evidence.world-state.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("scenarios.input-isolation.slate.v1")));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("scenarios.input.pre-evaluation.v1")));
	}
	if (FModuleManager::Get().IsModuleLoaded(TEXT("UEShedAssetAudits")))
	{
		Root->SetStringField(TEXT("assetAuditsObjectPath"),
			TEXT("/Script/UEShedAssetAudits.Default__UEShedAssetAuditsLibrary"));
		Capabilities.Add(MakeShared<FJsonValueString>(TEXT("asset-audits.texture-preview.v1")));
	}
	Root->SetArrayField(TEXT("capabilities"), Capabilities);
	const TSharedRef<TJsonWriter<>> Writer = TJsonWriterFactory<>::Create(&ResultJson);
	FJsonSerializer::Serialize(Root, Writer);
}
