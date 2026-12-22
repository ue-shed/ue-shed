#if WITH_DEV_AUTOMATION_TESTS
#include "Camera/CameraActor.h"
#include "Components/ChildActorComponent.h"
#include "Components/SceneCaptureComponent2D.h"
#include "Components/StaticMeshComponent.h"
#include "DataLayer/DataLayerEditorSubsystem.h"
#include "Editor.h"
#include "EditorLevelUtils.h"
#include "Engine/LevelStreamingDynamic.h"
#include "Engine/StaticMesh.h"
#include "Engine/StaticMeshActor.h"
#include "Engine/TextureRenderTarget2D.h"
#include "EngineUtils.h"
#include "Engine/GameViewportClient.h"
#include "FileHelpers.h"
#include "Framework/Application/SlateApplication.h"
#include "HAL/FileManager.h"
#include "HAL/IConsoleManager.h"
#include "UEShedCameraEngine.h"
#include "HAL/PlatformProcess.h"
#include "HighResScreenshot.h"
#include "ImageCore.h"
#include "ImageUtils.h"
#include "LevelEditorViewport.h"
#include "Misc/App.h"
#include "Misc/AutomationTest.h"
#include "Misc/CommandLine.h"
#include "Misc/FileHelper.h"
#include "Misc/Parse.h"
#include "Misc/Paths.h"
#include "Misc/ScopeExit.h"
#include "Application/ThrottleManager.h"
#include "SceneViewExtension.h"
#include "StaticMeshCompiler.h"
#include "TextureResource.h"
#include "UEShedCameraEditorOwnership.h"
#include "UEShedCameraLibrary.h"
#include "UEShedCameraRenderSession.h"
#include "UEShedCameraRenderingLibrary.h"
#include "UEShedCameraReviewLibrary.h"
#include "UEShedCameraSource.h"
#include "UEShedCameraSubsystem.h"
#include "UEShedEditorPreviews.h"
#include "UEShedTransientCapture.h"
#include "UnrealClient.h"
#include "WorldPartition/DataLayer/DataLayerAsset.h"
#include "WorldPartition/DataLayer/DataLayerInstance.h"

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedCameraRenderLifecycleTest,
								 "UEShed.Cameras.Rendering.LifecycleAndReference",
								 EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedHighResolutionCaptureTest,
    "UEShed.Cameras.Rendering.HighResolutionCapture",
    EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedCameraRenderOpeningLeaseTest,
    "UEShed.Cameras.Rendering.OpeningLease",
    EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

bool FUEShedCameraRenderOpeningLeaseTest::RunTest(const FString& Parameters)
{
    UWorld* World = GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
    if (!World || !GCurrentLevelEditingViewportClient) return false;
    bool bDelayed = false;
    const auto Handle = World->AddOnActorSpawnedHandler(FOnActorSpawned::FDelegate::CreateLambda(
        [&bDelayed](AActor* Actor) {
            if (!bDelayed && Actor->IsA<ACameraActor>() && Actor->HasAnyFlags(RF_Transient))
            {
                bDelayed = true;
                // Model synchronous preparation that exceeds the client's shortest valid lease.
                FPlatformProcess::Sleep(1.1f);
            }
        }));
    ON_SCOPE_EXIT { World->RemoveOnActorSpawnedHandler(Handle); };
    auto Request = UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, true);
    Request->SetNumberField(TEXT("leaseMs"), 1000);
    TSharedPtr<FJsonObject> Error;
    auto Session = FUEShedCameraRenderSession::Open(Request, Error);
    if (!Session) { AddError(UEShedCameraJsonText(Error)); return false; }
    ON_SCOPE_EXIT { Session->Close(); };
    TestTrue(TEXT("Opening includes slow preparation"), bDelayed);
    Session->Tick();
    TestFalse(TEXT("Opening grants a fresh client lease after preparation"), Session->IsClosed());
    return true;
}

bool FUEShedHighResolutionCaptureTest::RunTest(const FString& Parameters)
{
    UWorld* World = GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
    if (!World || !GCurrentLevelEditingViewportClient) return false;
    auto Request = UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, true);
    Request->GetObjectField(TEXT("policy"))->GetObjectField(TEXT("settling"))->SetNumberField(TEXT("minimumFrames"), 8);
    TSharedPtr<FJsonObject> Error;
    auto Session = FUEShedCameraRenderSession::Open(Request, Error);
    if (!Session) { AddError(UEShedCameraJsonText(Error)); return false; }
    ON_SCOPE_EXIT { Session->Close(); };
    const auto Camera = UEShedCameraPose(FVector(1000, 1000, 900), FRotator(-30, -135, 0), 60, false);
    const auto Result = Session->RenderBlocking(UEShedRenderFrame(Session->Id(), TEXT("high-resolution"), Camera, 640, 360));
    if (!TestEqual(TEXT("High-resolution capture completes"), Result->GetStringField(TEXT("status")), FString(TEXT("captured"))))
    { AddError(UEShedCameraJsonText(Result)); return false; }
    const auto Renderer = Result->GetObjectField(TEXT("evidence"))->GetObjectField(TEXT("policy"))->GetObjectField(TEXT("renderer"));
    TestEqual(TEXT("Actual backend is editor viewport"), Renderer->GetStringField(TEXT("kind")), FString(TEXT("editor_viewport")));
    TestEqual(TEXT("Actual strategy is Unreal high-resolution screenshot"), Renderer->GetStringField(TEXT("strategy")), FString(TEXT("high_resolution_screenshot")));
    const FString Artifact = FPaths::Combine(FPaths::ProjectSavedDir(), TEXT("UEShed/CameraRenderStaging"), Result->GetObjectField(TEXT("artifact"))->GetStringField(TEXT("relativePath")));
    FImage Pixels;
    TestTrue(TEXT("High-resolution PNG is readable"), FImageUtils::LoadImage(*Artifact, Pixels));
    TestEqual(TEXT("Requested screenshot width"), Pixels.SizeX, 640);
    TestEqual(TEXT("Requested screenshot height"), Pixels.SizeY, 360);
    const FString Directory = FPaths::Combine(FPaths::ProjectSavedDir(), TEXT("UEShed/HighResolutionValidation"));
    IFileManager::Get().MakeDirectory(*Directory, true);
    IFileManager::Get().Copy(*FPaths::Combine(Directory, TEXT("capture.png")), *Artifact);
    FFileHelper::SaveStringToFile(UEShedCameraJsonText(Result), *FPaths::Combine(Directory, TEXT("result.json")));
    return true;
}

bool FUEShedCameraRenderLifecycleTest::RunTest(const FString &Parameters)
{
	UWorld *World = GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
	auto *Client = GCurrentLevelEditingViewportClient;
	if (!World || !Client || !Client->Viewport || GEditor->PlayWorld)
	{
		AddError(TEXT("Open a rendering editor fixture without Play or Simulate."));
		return false;
	}
	const FVector BeforeLocation = Client->GetViewLocation();
	const FRotator BeforeRotation = Client->GetViewRotation();
	const auto BeforeType = Client->GetViewportType();
	const auto BeforeFlags = Client->EngineShowFlags.ToString();
	const auto BeforeExposure = Client->ExposureSettings;
	const bool BeforeGame = Client->IsInGameView(), BeforeInput = Client->bDisableInput;
	const bool BeforeRealtime = Client->IsRealtime(), BeforeDirty = World->GetOutermost()->IsDirty();
	const auto Screenshot = GetHighResScreenshotConfig();
	auto Restored = [&]() {
		TestEqual(TEXT("Viewport location restored"), Client->GetViewLocation(), BeforeLocation);
		TestEqual(TEXT("Viewport rotation restored"), Client->GetViewRotation(), BeforeRotation);
		TestEqual(TEXT("Viewport type restored"), Client->GetViewportType(), BeforeType);
		TestEqual(TEXT("Show flags restored"), Client->EngineShowFlags.ToString(), BeforeFlags);
		TestEqual(TEXT("Exposure mode restored"), Client->ExposureSettings.bFixed, BeforeExposure.bFixed);
		TestEqual(TEXT("Exposure value restored"), Client->ExposureSettings.FixedEV100,
				  BeforeExposure.FixedEV100);
		TestEqual(TEXT("Game view restored"), Client->IsInGameView(), BeforeGame);
		TestEqual(TEXT("Input restored"), Client->bDisableInput, BeforeInput);
		TestEqual(TEXT("Realtime restored"), Client->IsRealtime(), BeforeRealtime);
		TestFalse(TEXT("Transient actor lock released"), Client->IsAnyActorLocked());
		TestEqual(TEXT("Map dirty state preserved"), World->GetOutermost()->IsDirty(), BeforeDirty);
		TestEqual(TEXT("Screenshot filename restored"), GetHighResScreenshotConfig().FilenameOverride,
				  Screenshot.FilenameOverride);
	};
	const FString Directory = FPaths::Combine(FPaths::ProjectSavedDir(), TEXT("UEShed/RenderingValidation"));
	IFileManager::Get().MakeDirectory(*Directory, true);
	TArray<TSharedPtr<FJsonValue>> Comparisons;
	for (bool Ortho : {false, true})
	{
		FImage Reference;
		const FString Projection = Ortho ? TEXT("orthographic") : TEXT("perspective");
		const FVector Location(1000, 1000, 900);
		const FRotator Rotation(-30, -135, 0);
		const auto Camera = UEShedCameraPose(Location, Rotation, Ortho ? 2400 : 60, Ortho);
		const FIntPoint Size = Client->Viewport->GetSizeXY();
		for (bool Viewport : {true, false})
		{
			const FString Backend = Viewport ? TEXT("editor_viewport") : TEXT("scene_capture");
			auto Request = UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World,
													 Viewport, TEXT("full_fidelity"));
			auto Policy = Request->GetObjectField(TEXT("policy"));
			Policy->SetObjectField(
				TEXT("exposure"),
				UEShedCameraJson(
					TEXT("{\"mode\":\"fixed_ev100\",\"ev100\":1,\"compensation\":\"project\"}")));
			Policy->GetObjectField(TEXT("settling"))->SetNumberField(TEXT("minimumFrames"), 32);
			if (Viewport)
				Policy->GetObjectField(TEXT("renderer"))->SetStringField(TEXT("vignette"), TEXT("project"));
			TSharedPtr<FJsonObject> Error;
			auto Session = FUEShedCameraRenderSession::Open(Request, Error);
			if (!Session)
			{
				AddError(UEShedCameraJsonText(Error));
				return false;
			}
			auto Contender = UEShedLegacyRenderRequest(TEXT("contender"), World, !Viewport);
			TestEqual(TEXT("Cross-backend contention rejected"),
					  FUEShedCameraRenderSession::Preflight(Contender)->GetStringField(TEXT("status")),
					  FString(TEXT("blocked")));
			auto Frame = UEShedRenderFrame(Session->Id(), TEXT("frame"), Camera, Size.X, Size.Y);
			auto Result = Session->RenderBlocking(Frame);
			if (Result->GetStringField(TEXT("status")) != TEXT("captured"))
			{
				AddError(UEShedCameraJsonText(Result));
				Session->Close();
				return false;
			}
			if (Viewport)
			{
				TestEqual(TEXT("Actual viewport camera position"),
						  Client->GetActorLock().GetLockedActor()->GetActorLocation(), Location);
				TestTrue(TEXT("Actual viewport camera rotation"),
						 Client->GetActorLock().GetLockedActor()->GetActorRotation().Equals(Rotation, .001));
			}
			else
			{
				TestEqual(TEXT("Actual SceneCapture position"),
						  Session->SceneComponent()->GetComponentLocation(), Location);
				TestTrue(TEXT("Actual SceneCapture rotation"),
						 Session->SceneComponent()->GetComponentRotation().Equals(Rotation, .001));
			}
			const FString Raw = FPaths::Combine(
				FPaths::ProjectSavedDir(), TEXT("UEShed/CameraRenderStaging"),
				Result->GetObjectField(TEXT("artifact"))->GetStringField(TEXT("relativePath")));
			FImage Captured;
			TestTrue(TEXT("Decode captured PNG"), FImageUtils::LoadImage(*Raw, Captured));
			Captured.ChangeFormat(ERawImageFormat::BGRA8, EGammaSpace::sRGB);
			IFileManager::Get().Copy(
				*FPaths::Combine(Directory, Backend + TEXT("-") + Projection + TEXT(".png")), *Raw);
			if (Viewport)
			{
				// Read ordinary editor viewport pixels, independently of the high-resolution
				// screenshot.
				for (int32 I = 0; I < 32; ++I)
					Client->Viewport->Draw(false);
				TArray<FColor> Pixels;
				TestTrue(TEXT("Read matching editor reference"),
						 GetViewportScreenShot(Client->Viewport, Pixels));
				for (auto &Pixel : Pixels)
					Pixel.A = 255;
				const FString Path =
					FPaths::Combine(Directory, TEXT("editor-reference-") + Projection + TEXT(".png"));
				TestTrue(
					TEXT("Write editor reference"),
					FImageUtils::SaveImageByExtension(*Path, FImageView(Pixels.GetData(), Size.X, Size.Y)));
				FImageUtils::LoadImage(*Path, Reference);
				Reference.ChangeFormat(ERawImageFormat::BGRA8, EGammaSpace::sRGB);
			}
			if (Captured.SizeX == Reference.SizeX && Captured.SizeY == Reference.SizeY)
			{
				double Absolute = 0, Squared = 0;
				for (int64 I = 0; I < Captured.RawData.Num(); ++I)
					if (I % 4 != 3)
					{
						const double D = (double(Captured.RawData[I]) - Reference.RawData[I]) / 255.0;
						Absolute += FMath::Abs(D);
						Squared += D * D;
					}
				const double Samples = double(Captured.SizeX) * Captured.SizeY * 3;
				auto Comparison = MakeShared<FJsonObject>();
				Comparison->SetStringField(TEXT("renderer"), Backend);
				Comparison->SetStringField(TEXT("projection"), Projection);
				Comparison->SetNumberField(TEXT("width"), Size.X);
				Comparison->SetNumberField(TEXT("height"), Size.Y);
				Comparison->SetNumberField(TEXT("meanAbsoluteError"), Absolute / Samples);
				Comparison->SetNumberField(TEXT("rootMeanSquareError"), FMath::Sqrt(Squared / Samples));
				Comparison->SetObjectField(TEXT("renderEvidence"), Result->GetObjectField(TEXT("evidence")));
				Comparisons.Add(MakeShared<FJsonValueObject>(Comparison));
			}
			TestEqual(TEXT("Same operation is pollable"),
					  Session->Start(Frame)->GetStringField(TEXT("status")), FString(TEXT("captured")));
			auto Conflict = UEShedCameraJson(UEShedCameraJsonText(Frame));
			Conflict->GetObjectField(TEXT("size"))->SetNumberField(TEXT("width"), 160);
			TestEqual(TEXT("Changed input cannot reuse operation ID"),
					  Session->Start(Conflict)->GetStringField(TEXT("code")),
					  FString(TEXT("operation_conflict")));
			TestEqual(TEXT("Successful restoration"), Session->Close()->GetStringField(TEXT("status")),
					  FString(TEXT("closed")));
			Restored();
		}
	}
	for (const FString Mode : {TEXT("cancel"), TEXT("lease"), TEXT("shutdown")})
	{
		auto Request =
			UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, true);
		Request->SetNumberField(TEXT("leaseMs"), 1000);
		Request->GetObjectField(TEXT("policy"))
			->SetStringField(TEXT("time"), TEXT("freeze_materials_and_ticks"));
		TSharedPtr<FJsonObject> Error;
		auto Session = FUEShedCameraRenderSession::Open(Request, Error);
		if (!Session)
		{
			AddError(UEShedCameraJsonText(Error));
			return false;
		}
		Session->Start(UEShedRenderFrame(
			Session->Id(), TEXT("interrupted"),
			UEShedCameraPose(FVector(1000, 1000, 900), FRotator(-30, -135, 0), 60, false), 320, 180));
		Session->Tick(true);
		if (Mode == TEXT("lease"))
		{
			FPlatformProcess::Sleep(1.05f);
			Session->Tick();
			TestEqual(TEXT("Lease expiry is explicit"),
					  Session->Poll(TEXT("interrupted"))->GetStringField(TEXT("code")),
					  FString(TEXT("lease_expired")));
		}
		else if (Mode == TEXT("shutdown"))
			FUEShedCameraRenderSession::Shutdown();
		else
			Session->Close();
		TestTrue(TEXT("Interrupted owner is closed"), Session->IsClosed());
		Restored();
	}
	auto Evidence = MakeShared<FJsonObject>();
	Evidence->SetArrayField(TEXT("comparisons"), Comparisons);
	Evidence->SetStringField(TEXT("qualityStatus"), TEXT("requires_visual_review"));
	FFileHelper::SaveStringToFile(UEShedCameraJsonText(Evidence),
								  *FPaths::Combine(Directory, TEXT("comparison.json")));
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedCameraScreenshotWarmupTest,
                                 "UEShed.Cameras.Rendering.ScreenshotWarmup",
                                 EAutomationTestFlags::EditorContext |
                                     EAutomationTestFlags::EngineFilter)

bool FUEShedCameraScreenshotWarmupTest::RunTest(const FString &Parameters)
{
	auto& Manager = IConsoleManager::Get();
	const TCHAR* HistoryVariableName = TEXT("UEShed.Tests.ScreenshotWarmupHistory");
	auto* HistoryVariable = Manager.RegisterConsoleVariable(HistoryVariableName, 1, TEXT("Warmup history test"));
	ON_SCOPE_EXIT { Manager.UnregisterConsoleObject(HistoryVariableName, false); };
	const FName OriginalTag(TEXT("UEShedWarmupHistoryTest"));
	for (const auto Priority : { ECVF_SetByScalability, ECVF_SetByPluginLowPriority,
		ECVF_SetByDeviceProfile, ECVF_SetByPluginHighPriority, ECVF_SetByHotfix, ECVF_SetByPreview })
	{
		HistoryVariable->Set(4, Priority, OriginalTag);
		UEShedCameraEngine::SetScreenshotWarmupValue(HistoryVariable, 32);
		TestEqual(TEXT("Tagged warmup applied"), HistoryVariable->GetInt(), 32);
		TestEqual(TEXT("Tagged priority preserved"), HistoryVariable->GetFlags() & ECVF_SetByMask,
			static_cast<uint32>(Priority));
		UEShedCameraEngine::RestoreScreenshotWarmupValue(HistoryVariable, 4);
		TestEqual(TEXT("Tagged warmup restored"), HistoryVariable->GetInt(), 4);
		HistoryVariable->Unset(Priority, OriginalTag);
		TestEqual(TEXT("No temporary tag remains after restoration"), HistoryVariable->GetInt(), 1);
#if ENGINE_MAJOR_VERSION > 5 || (ENGINE_MAJOR_VERSION == 5 && ENGINE_MINOR_VERSION >= 7)
#else
		const FName ExternalTag(TEXT("UEShedWarmupExternalTest"));
		HistoryVariable->Set(4, Priority, OriginalTag);
		UEShedCameraEngine::SetScreenshotWarmupValue(HistoryVariable, 32);
		HistoryVariable->Set(64, Priority, ExternalTag);
		UEShedCameraEngine::ReleaseScreenshotWarmupValue(HistoryVariable, Priority);
		TestEqual(TEXT("Takeover value survives warmup release"), HistoryVariable->GetInt(), 64);
		HistoryVariable->Unset(Priority, ExternalTag);
		TestEqual(TEXT("Takeover release cannot revive temporary warmup"), HistoryVariable->GetInt(), 4);
		HistoryVariable->Unset(Priority, OriginalTag);
#endif
	}
	auto *World = GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
	auto *Client = GCurrentLevelEditingViewportClient;
	auto *Variable = IConsoleManager::Get().FindConsoleVariable(TEXT("r.HighResScreenshotDelay"));
	if (!World || !Client || !Client->Viewport || !Variable)
		return false;
	const int32 Before = Variable->GetInt();
	const auto BeforeFlags = Variable->GetFlags();
	const bool BeforeDirty = World->GetOutermost()->IsDirty();
	const auto Pose = UEShedCameraPose(FVector(1000, 1000, 900), FRotator(-30, -135, 0), 60, false);
	const auto Capabilities = FUEShedCameraRenderSession::Capabilities();
	FString LegacyJson, ExtendedJson;
	UUEShedCameraRenderingLibrary::GetCameraRenderCapabilities(LegacyJson);
	UUEShedCameraRenderingLibrary::GetCameraRenderCapabilitiesV2(ExtendedJson);
	TestFalse(TEXT("Legacy discovery preserves the previous strict client shape"),
	          UEShedCameraJson(LegacyJson)->HasField(TEXT("highResolutionScreenshot")));
	TestTrue(TEXT("Extended discovery includes native warmup controls"),
	         UEShedCameraJson(ExtendedJson)->HasField(TEXT("highResolutionScreenshot")));
	TestFalse(TEXT("Legacy discovery omits cloud control"),
	          UEShedCameraJson(LegacyJson)->HasField(TEXT("clouds")));
	TestTrue(TEXT("Extended discovery offers cloud control on both renderers"),
	         Capabilities->GetObjectField(TEXT("clouds"))->GetBoolField(TEXT("viewport")) &&
	             Capabilities->GetObjectField(TEXT("clouds"))->GetBoolField(TEXT("sceneCapture")));
	TestEqual(TEXT("Advertised native warmup limit"),
	          Capabilities->GetObjectField(TEXT("highResolutionScreenshot"))
	              ->GetIntegerField(TEXT("maximumWarmupFrames")),
	          256);
	for (double Invalid : {0.0, 257.0, 1.5})
	{
		auto Request =
		    UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, true);
		Request->GetObjectField(TEXT("policy"))
		    ->GetObjectField(TEXT("renderer"))
		    ->SetNumberField(TEXT("screenshotWarmupFrames"), Invalid);
		TestEqual(TEXT("Invalid native warmup rejected before ownership"),
		          FUEShedCameraRenderSession::Preflight(Request)
		              ->GetArrayField(TEXT("issues"))[0]
		              ->AsObject()
		              ->GetStringField(TEXT("code")),
		          FString(TEXT("invalid_policy")));
	}
	const TArray<TSharedPtr<FJsonValue>> InvalidTypes{MakeShared<FJsonValueString>(TEXT("128")),
	                                                  MakeShared<FJsonValueBoolean>(true),
	                                                  MakeShared<FJsonValueNull>()};
	for (const auto &Invalid : InvalidTypes)
	{
		auto Request =
		    UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, true);
		Request->GetObjectField(TEXT("policy"))
		    ->GetObjectField(TEXT("renderer"))
		    ->SetField(TEXT("screenshotWarmupFrames"), Invalid);
		TestEqual(TEXT("Invalid native warmup type rejected before ownership"),
		          FUEShedCameraRenderSession::Preflight(Request)
		              ->GetArrayField(TEXT("issues"))[0]
		              ->AsObject()
		              ->GetStringField(TEXT("code")),
		          FString(TEXT("invalid_policy")));
	}
	for (const FString Mode : {TEXT("32"), TEXT("128"), TEXT("cancel"), TEXT("lease"),
	                           TEXT("takeover"), TEXT("same-value"), TEXT("omit")})
	{
		auto Request =
		    UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, true);
		const int32 Frames = Mode == TEXT("128") ? 128 : 32;
		if (Mode != TEXT("omit"))
			Request->GetObjectField(TEXT("policy"))
			    ->GetObjectField(TEXT("renderer"))
			    ->SetNumberField(TEXT("screenshotWarmupFrames"), Frames);
		if (Mode == TEXT("lease"))
			Request->SetNumberField(TEXT("leaseMs"), 1000);
		TSharedPtr<FJsonObject> Error;
		auto Session = FUEShedCameraRenderSession::Open(Request, Error);
		if (!Session)
		{
			AddError(UEShedCameraJsonText(Error));
			return false;
		}
		ON_SCOPE_EXIT
		{
			Session->Close();
		};
		TestEqual(TEXT("Begin does not change global warmup"), Variable->GetInt(), Before);
		auto Frame = UEShedRenderFrame(Session->Id(), TEXT("warmup"), Pose, 640, 360);
		Session->Start(Frame);
		Session->Tick(true);
		TestTrue(TEXT("Native screenshot is pending"), GIsHighResScreenshot);
		TestEqual(TEXT("Requested warmup is applied at native capture"), Variable->GetInt(),
		          Mode == TEXT("omit") ? Before : Frames);
		TestEqual(TEXT("Console priority is preserved"), Variable->GetFlags(), BeforeFlags);
		if (Mode == TEXT("cancel"))
			Session->Close();
		else if (Mode == TEXT("lease"))
		{
			FPlatformProcess::Sleep(1.05f);
			Session->Tick();
			TestEqual(TEXT("Pending lease expiry is reported"),
			          Session->Poll(TEXT("warmup"))->GetStringField(TEXT("code")),
			          FString(TEXT("lease_expired")));
		}
		else if (Mode == TEXT("takeover") || Mode == TEXT("same-value"))
		{
			const int32 ExternalValue = Mode == TEXT("same-value") ? Frames : 64;
			Variable->Set(ExternalValue,
			              static_cast<EConsoleVariableFlags>(BeforeFlags & ECVF_SetByMask));
			Session->Tick();
			TestEqual(TEXT("External warmup takeover is reported"),
			          Session->Poll(TEXT("warmup"))->GetStringField(TEXT("code")),
			          FString(TEXT("editor_busy")));
			TestEqual(TEXT("External console value is preserved"), Variable->GetInt(),
			          ExternalValue);
			TestEqual(TEXT("Loss of restoration is explicit"),
			          Session->Close()->GetStringField(TEXT("restoration")),
			          FString(TEXT("failed")));
			Variable->Set(Before, static_cast<EConsoleVariableFlags>(BeforeFlags & ECVF_SetByMask));
		}
		else
		{
			const auto Result = Session->RenderBlocking(Frame);
			if (!TestEqual(TEXT("Configured native capture completes"),
			               Result->GetStringField(TEXT("status")), FString(TEXT("captured"))))
			{
				AddError(UEShedCameraJsonText(Result));
				return false;
			}
			const auto Renderer = Result->GetObjectField(TEXT("evidence"))
			                          ->GetObjectField(TEXT("policy"))
			                          ->GetObjectField(TEXT("renderer"));
			TestEqual(TEXT("Warmup omission is preserved in evidence"),
			          Renderer->HasField(TEXT("screenshotWarmupFrames")), Mode != TEXT("omit"));
			if (Mode != TEXT("omit"))
				TestEqual(TEXT("Requested warmup is recorded"),
				          Renderer->GetIntegerField(TEXT("screenshotWarmupFrames")), Frames);
			TestEqual(TEXT("Warmup restored after each frame, before close"), Variable->GetInt(),
			          Before);
			TestEqual(TEXT("Clean capture session closes"),
			          Session->Close()->GetStringField(TEXT("status")), FString(TEXT("closed")));
		}
		TestEqual(TEXT("Original warmup value restored"), Variable->GetInt(), Before);
		TestEqual(TEXT("Original console priority restored"), Variable->GetFlags(), BeforeFlags);
		TestEqual(TEXT("Map dirty state preserved"), World->GetOutermost()->IsDirty(), BeforeDirty);
		// Drain a cancelled viewport request in the disposable fixture before starting the next
		// case.
		Client->Viewport->Draw(false);
	}
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedCameraScreenshotOwnershipTest,
                                 "UEShed.Cameras.Rendering.ScreenshotOwnership",
                                 EAutomationTestFlags::EditorContext |
                                     EAutomationTestFlags::EngineFilter)

bool FUEShedCameraScreenshotOwnershipTest::RunTest(const FString &Parameters)
{
	auto *World = GEditor->GetEditorWorldContext().World();
	auto *Client = GCurrentLevelEditingViewportClient;
	const auto BeforeConfig = GetHighResScreenshotConfig();
	const uint32 BeforeX = GScreenshotResolutionX, BeforeY = GScreenshotResolutionY;
	ON_SCOPE_EXIT
	{
		FScreenshotRequest::Reset();
		GIsHighResScreenshot = false;
		GetHighResScreenshotConfig() = BeforeConfig;
		GScreenshotResolutionX = BeforeX;
		GScreenshotResolutionY = BeforeY;
	};
	for (const FString Stage : {TEXT("warmup"), TEXT("pending"), TEXT("completed")})
	{
		auto Request =
			UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, true);
		TSharedPtr<FJsonObject> Error;
		auto Session = FUEShedCameraRenderSession::Open(Request, Error);
		if (!Session)
		{
			AddError(UEShedCameraJsonText(Error));
			return false;
		}
		auto Frame = UEShedRenderFrame(
			Session->Id(), TEXT("ownership"),
			UEShedCameraPose(FVector(1000, 1000, 900), FRotator(-30, -135, 0), 60, false), 160, 90);
		Session->Start(Frame);
		if (Stage == TEXT("pending"))
		{
			Session->Tick(true);
			TestTrue(TEXT("Own screenshot pending before takeover"), GIsHighResScreenshot);
		}
		else if (Stage == TEXT("completed"))
			TestEqual(TEXT("Complete owned frame"),
					  Session->RenderBlocking(Frame)->GetStringField(TEXT("status")),
					  FString(TEXT("captured")));
		auto &Config = GetHighResScreenshotConfig();
		Config.SetFilename(FPaths::Combine(FPaths::ProjectSavedDir(),
										   TEXT("UEShed/RenderingValidation/other-tool.png")));
		Config.SetResolution(128, 128);
		Config.SetMaskEnabled(true);
		Config.bDateTimeBasedNaming = true;
		FScreenshotRequest::RequestScreenshot(Config.FilenameOverride, true, false);
		const FString OtherFilename = FScreenshotRequest::GetFilename();
		const FString OtherConfigFilename = Config.FilenameOverride;
		if (Stage == TEXT("warmup"))
			Session->Tick(true);
		const auto Closed = Session->Close();
		TestEqual(TEXT("Ownership loss is reported"), Closed->GetStringField(TEXT("status")),
				  FString(Stage == TEXT("pending") ? TEXT("failed") : TEXT("closed")));
		TestTrue(TEXT("Other screenshot request survives cleanup"),
				 FScreenshotRequest::IsScreenshotRequested());
		TestTrue(TEXT("Other high-resolution request survives cleanup"), GIsHighResScreenshot);
		TestEqual(TEXT("Other request filename preserved"), FScreenshotRequest::GetFilename(),
				  OtherFilename);
		TestEqual(TEXT("Other config filename preserved"), Config.FilenameOverride,
				  OtherConfigFilename);
		TestEqual(TEXT("Other resolution preserved"), GScreenshotResolutionX, uint32(128));
		TestTrue(TEXT("Other mask preserved"), Config.bMaskEnabled);
		TestTrue(TEXT("Other naming preserved"), Config.bDateTimeBasedNaming);
		// Consume the viewport's queued screenshot only after asserting the external owner's state.
		if (Stage == TEXT("pending"))
			Client->Viewport->Draw(false);
		FScreenshotRequest::Reset();
		GIsHighResScreenshot = false;
		Config = BeforeConfig;
		GScreenshotResolutionX = BeforeX;
		GScreenshotResolutionY = BeforeY;
	}
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedCameraRenderAuthoringOwnershipTest,
								 "UEShed.Cameras.Rendering.AuthoringOwnership",
								 EAutomationTestFlags::EditorContext |
									 EAutomationTestFlags::EngineFilter)

bool FUEShedCameraRenderAuthoringOwnershipTest::RunTest(const FString &Parameters)
{
	UWorld *World = GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
	if (!World || !GCurrentLevelEditingViewportClient)
		return false;
	auto Codes = [](const TSharedPtr<FJsonObject> &Preflight)
	{
		TArray<FString> Out;
		for (const auto &Value : Preflight->GetArrayField(TEXT("issues")))
			Out.Add(Value->AsObject()->GetStringField(TEXT("code")));
		return Out;
	};
	const FString AuthoringOwner = TEXT("authoring-ownership-test");
	{
		if (!TestTrue(TEXT("Camera set ownership acquired"),
					  FUEShedCameraEditorOwnership::TryAcquire(AuthoringOwner)))
			return false;
		ON_SCOPE_EXIT { FUEShedCameraEditorOwnership::Release(AuthoringOwner); };
		const auto Request =
			UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, false);
		const auto Blocked = Codes(FUEShedCameraRenderSession::Preflight(Request));
		TestTrue(TEXT("An open camera set reports authoring_open"), Blocked.Contains(TEXT("authoring_open")));
		TestFalse(TEXT("An open camera set is not another render session"), Blocked.Contains(TEXT("editor_busy")));
		TSharedPtr<FJsonObject> Error;
		auto Session = FUEShedCameraRenderSession::Open(Request, Error);
		if (Session)
		{
			Session->Close();
			AddError(TEXT("A render session opened while a camera set owned the editor."));
			return false;
		}
		TestEqual(TEXT("Open failure code"), Error->GetStringField(TEXT("code")), FString(TEXT("authoring_open")));
		TestEqual(TEXT("Open failure message"), Error->GetStringField(TEXT("message")),
				  FString(TEXT("A camera set is open in the editor.")));
		TestEqual(TEXT("Open failure recovery"), Error->GetStringField(TEXT("recovery")),
				  FString(TEXT("Close the camera set, then retry.")));
		TestEqual(TEXT("Nothing was acquired"), Error->GetStringField(TEXT("restoration")),
				  FString(TEXT("not_acquired")));
	}
	TestFalse(TEXT("Camera set ownership released"), FUEShedCameraEditorOwnership::HasAuthoringOwner());
	auto Request = UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, false);
	TSharedPtr<FJsonObject> Error;
	auto Session = FUEShedCameraRenderSession::Open(Request, Error);
	if (!Session)
	{
		AddError(UEShedCameraJsonText(Error));
		return false;
	}
	ON_SCOPE_EXIT { Session->Close(); };
	const auto Contender = Codes(FUEShedCameraRenderSession::Preflight(
		UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, false)));
	TestTrue(TEXT("Another render session reports editor_busy"), Contender.Contains(TEXT("editor_busy")));
	TestFalse(TEXT("Another render session is not a camera set"), Contender.Contains(TEXT("authoring_open")));
	TestFalse(TEXT("Camera sets cannot open during a render session"),
			  FUEShedCameraEditorOwnership::TryAcquire(AuthoringOwner));
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedMapMinorCompatibilityTest,
								 "UEShed.Cameras.Rendering.MapMinorCompatibility",
								 EAutomationTestFlags::EditorContext |
									 EAutomationTestFlags::EngineFilter)

bool FUEShedMapMinorCompatibilityTest::RunTest(const FString &Parameters)
{
	auto *World = GEditor->GetEditorWorldContext().World();
	for (const FString Backend :
		 {TEXT("scene_capture_tiles"), TEXT("viewport_high_resolution"), TEXT("lit_camera_tiles")})
		for (int32 Minor : {0, 1})
		{
			auto Request = UEShedCameraJson(TEXT(
				R"({"contract":{"name":"ue-shed-map-tile-capture","version":{"major":1,"minor":0}},"operationId":"compatibility","correlationId":"compatibility","planId":"compatibility","runId":"compatibility","tilePixelSize":64,"gutterPixels":0,"capture":{"z":2000,"orientation":{"pitch":-90,"yaw":0,"roll":0},"dataLayers":{"mode":"unchanged"},"render":{"profile":"full_fidelity","lodPolicy":"natural","effects":{"fog":false,"volumetricFog":false}}},"tiles":[{"key":{"zoom":0,"row":0,"column":0},"unitsPerPixel":32,"worldBounds":{"minX":0,"minY":0,"maxX":2048,"maxY":2048}}]})"));
			Request->SetStringField(TEXT("runId"), FGuid::NewGuid().ToString(EGuidFormats::Digits));
			Request->SetStringField(TEXT("expectedMapPath"), World->GetOutermost()->GetName());
			Request->SetStringField(TEXT("captureBackend"), Backend);
			Request->GetObjectField(TEXT("contract"))
				->GetObjectField(TEXT("version"))
				->SetNumberField(TEXT("minor"), Minor);
			FString Text;
			if (Backend == TEXT("lit_camera_tiles"))
			{
				UUEShedCameraReviewLibrary::BeginMapTileCapture(UEShedCameraJsonText(Request), Text);
				const double Deadline = FPlatformTime::Seconds() + 120;
				while (UEShedCameraJson(Text)->GetStringField(TEXT("state")) == TEXT("running") &&
					   FPlatformTime::Seconds() < Deadline)
				{
					// Drive the production capture callbacks without nesting Slate paint inside automation.
					FSlateApplication::Get().OnPostTick().Broadcast(0.0f);
					UUEShedCameraReviewLibrary::PollMapTileCapture(
						Request->GetStringField(TEXT("runId")), TEXT("compatibility"), Text);
				}
				Text = UEShedCameraJsonText(UEShedCameraJson(Text)->GetObjectField(TEXT("response")));
				FString Release;
				UUEShedCameraReviewLibrary::EndMapTileCapture(Request->GetStringField(TEXT("runId")),
															  Release);
				TestEqual(TEXT("Map session restored"),
						  UEShedCameraJson(Release)->GetStringField(TEXT("restoration")),
						  FString(TEXT("restored")));
			}
			else
				UUEShedCameraReviewLibrary::CaptureMapTiles(UEShedCameraJsonText(Request), Text);
			const auto Response = UEShedCameraJson(Text);
			TestEqual(*Text, Response->GetStringField(TEXT("status")), FString(TEXT("completed")));
			TestEqual(TEXT("Response honors requested minor"),
					  Response->GetObjectField(TEXT("contract"))
						  ->GetObjectField(TEXT("version"))
						  ->GetIntegerField(TEXT("minor")),
					  Minor);
			for (const auto &Tile : Response->GetArrayField(TEXT("results")))
				TestEqual(TEXT("Evidence is emitted only for minor 1"),
						  Tile->AsObject()->HasField(TEXT("renderEvidence")), Minor == 1);
			Request->SetStringField(TEXT("expectedMapPath"), TEXT("/Game/Unavailable"));
			UUEShedCameraReviewLibrary::CaptureMapTiles(UEShedCameraJsonText(Request), Text);
			TestEqual(TEXT("Failure honors requested minor"),
					  UEShedCameraJson(Text)
						  ->GetObjectField(TEXT("contract"))
						  ->GetObjectField(TEXT("version"))
						  ->GetIntegerField(TEXT("minor")),
					  Minor);
		}
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedMapTimingAndCloudsTest, "UEShed.Cameras.Rendering.MapTimingAndClouds",
								 EAutomationTestFlags::EditorContext |
									 EAutomationTestFlags::EngineFilter)

bool FUEShedMapTimingAndCloudsTest::RunTest(const FString &Parameters)
{
	auto *World = GEditor->GetEditorWorldContext().World();
	const auto Make = [World](const FString &Backend, int32 Minor) {
		auto Request = UEShedCameraJson(TEXT(
			R"({"contract":{"name":"ue-shed-map-tile-capture","version":{"major":1,"minor":0}},"operationId":"compatibility","correlationId":"compatibility","planId":"compatibility","runId":"compatibility","tilePixelSize":64,"gutterPixels":0,"capture":{"z":2000,"orientation":{"pitch":-90,"yaw":0,"roll":0},"dataLayers":{"mode":"unchanged"},"render":{"profile":"full_fidelity","lodPolicy":"natural","effects":{"fog":false,"volumetricFog":false}}},"tiles":[{"key":{"zoom":0,"row":0,"column":0},"unitsPerPixel":32,"worldBounds":{"minX":0,"minY":0,"maxX":2048,"maxY":2048}}]})"));
		Request->SetStringField(TEXT("runId"), FGuid::NewGuid().ToString(EGuidFormats::Digits));
		Request->SetStringField(TEXT("expectedMapPath"), World->GetOutermost()->GetName());
		Request->SetStringField(TEXT("captureBackend"), Backend);
		Request->GetObjectField(TEXT("contract"))->GetObjectField(TEXT("version"))->SetNumberField(TEXT("minor"), Minor);
		const auto Render = Request->GetObjectField(TEXT("capture"))->GetObjectField(TEXT("render"));
		Render->GetObjectField(TEXT("effects"))->SetBoolField(TEXT("clouds"), false);
		Render->SetObjectField(TEXT("timing"),
							   UEShedCameraJson(TEXT(R"({"frameTimeoutMs":60000,"settleFrames":2,"overviewFrames":2,"screenshotWarmupFrames":2})")));
		return Request;
	};
	for (const FString Backend :
		 {TEXT("scene_capture_tiles"), TEXT("viewport_high_resolution"), TEXT("lit_camera_tiles")})
	{
		FString Text;
		UUEShedCameraReviewLibrary::CaptureMapTiles(UEShedCameraJsonText(Make(Backend, 2)), Text);
		TestEqual(*(Backend + TEXT(": 1.3 fields need minor 3")), UEShedCameraJson(Text)->GetStringField(TEXT("status")),
				  FString(TEXT("failed")));
		const auto Request = Make(Backend, 3);
		if (Backend == TEXT("lit_camera_tiles"))
		{
			UUEShedCameraReviewLibrary::BeginMapTileCapture(UEShedCameraJsonText(Request), Text);
			const double Deadline = FPlatformTime::Seconds() + 120;
			while (UEShedCameraJson(Text)->GetStringField(TEXT("state")) == TEXT("running") &&
				   FPlatformTime::Seconds() < Deadline)
			{
				FSlateApplication::Get().OnPostTick().Broadcast(0.0f);
				UUEShedCameraReviewLibrary::PollMapTileCapture(Request->GetStringField(TEXT("runId")), TEXT("compatibility"),
															   Text);
			}
			Text = UEShedCameraJsonText(UEShedCameraJson(Text)->GetObjectField(TEXT("response")));
			FString Release;
			UUEShedCameraReviewLibrary::EndMapTileCapture(Request->GetStringField(TEXT("runId")), Release);
		}
		else
			UUEShedCameraReviewLibrary::CaptureMapTiles(UEShedCameraJsonText(Request), Text);
		const auto Response = UEShedCameraJson(Text);
		TestEqual(*(Backend + TEXT(": ") + Text), Response->GetStringField(TEXT("status")), FString(TEXT("completed")));
		int32 Checked = 0;
		for (const auto &Tile : Response->GetArrayField(TEXT("results")))
		{
			const TSharedPtr<FJsonObject> *Evidence = nullptr;
			if (!Tile->AsObject()->TryGetObjectField(TEXT("renderEvidence"), Evidence))
				continue;
			const auto Policy = (*Evidence)->GetObjectField(TEXT("policy"));
			const auto Renderer = Policy->GetObjectField(TEXT("renderer"));
			const auto Settling = Policy->GetObjectField(TEXT("settling"));
			TestFalse(*(Backend + TEXT(": clouds off")), Renderer->GetBoolField(TEXT("clouds")));
			TestEqual(*(Backend + TEXT(": settle frames")), Settling->GetIntegerField(TEXT("minimumFrames")), 2);
			TestEqual(*(Backend + TEXT(": frame deadline")), Settling->GetIntegerField(TEXT("timeoutMs")), 60000);
			if (Renderer->GetStringField(TEXT("kind")) == TEXT("editor_viewport"))
				TestEqual(*(Backend + TEXT(": warm-up")), Renderer->GetIntegerField(TEXT("screenshotWarmupFrames")), 2);
			++Checked;
		}
		TestTrue(*(Backend + TEXT(": render evidence was checked")), Checked > 0);
	}
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedLitMapDynamicSublevelTest,
								 "UEShed.Cameras.MapCapture.LitDynamicSublevel",
								 EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

// The editor loads a dynamic sublevel that is not initially loaded, and may keep it hidden. The game
// rule calls that level pending for good, so neither readiness nor a frame may wait for it.
bool FUEShedLitMapDynamicSublevelTest::RunTest(const FString &Parameters)
{
	// This test intentionally adds a sublevel to the map of the disposable, generic fixture editor.
	if (FString(FApp::GetProjectName()) != TEXT("UEShedFixture") && FString(FApp::GetProjectName()) != TEXT("UEShedPluginCompatibility"))
	{
		AddError(TEXT("Run sublevel validation in UEShedFixture."));
		return false;
	}
	auto *World = GEditor->GetEditorWorldContext().World();
	const FString Map = World->GetOutermost()->GetName();
	ON_SCOPE_EXIT
	{
		TestTrue(TEXT("Return to original fixture without saving"), FEditorFileUtils::LoadMap(Map, false, false));
	};
	auto *Sublevel = UEditorLevelUtils::AddLevelToWorld(World, TEXT("/Engine/Maps/Entry"),
														ULevelStreamingDynamic::StaticClass());
	if (!Sublevel || !Sublevel->GetLoadedLevel())
	{
		AddError(TEXT("Could not add the dynamic fixture sublevel."));
		return false;
	}
	World->SetCurrentLevel(World->PersistentLevel);
	UEditorLevelUtils::SetLevelVisibility(Sublevel->GetLoadedLevel(), false, false);
	TestTrue(TEXT("The game rule calls the settled sublevel pending"), Sublevel->IsStreamingStatePending());

	FString Text;
	UUEShedCameraReviewLibrary::InspectMapCaptureReadiness(Map, Text);
	TestTrue(*(TEXT("Ready with a hidden dynamic sublevel: ") + Text), UEShedCameraJson(Text)->GetBoolField(TEXT("ready")));

	const auto Request = UEShedCameraJson(TEXT(
		R"({"contract":{"name":"ue-shed-map-tile-capture","version":{"major":1,"minor":3}},"operationId":"sublevel","correlationId":"sublevel","planId":"sublevel","captureBackend":"lit_camera_tiles","tilePixelSize":64,"gutterPixels":0,"capture":{"z":2000,"orientation":{"pitch":-90,"yaw":0,"roll":0},"dataLayers":{"mode":"unchanged"},"render":{"profile":"full_fidelity","lodPolicy":"natural","effects":{"fog":false,"volumetricFog":false},"timing":{"frameTimeoutMs":60000,"settleFrames":2,"overviewFrames":2,"screenshotWarmupFrames":2}}},"tiles":[{"key":{"zoom":0,"row":0,"column":0},"unitsPerPixel":32,"worldBounds":{"minX":0,"minY":0,"maxX":2048,"maxY":2048}}]})"));
	const FString RunId = FGuid::NewGuid().ToString(EGuidFormats::Digits);
	Request->SetStringField(TEXT("runId"), RunId);
	Request->SetStringField(TEXT("expectedMapPath"), Map);
	UUEShedCameraReviewLibrary::BeginMapTileCapture(UEShedCameraJsonText(Request), Text);
	const double Deadline = FPlatformTime::Seconds() + 120;
	while (UEShedCameraJson(Text)->GetStringField(TEXT("state")) == TEXT("running") && FPlatformTime::Seconds() < Deadline)
	{
		FSlateApplication::Get().OnPostTick().Broadcast(0.0f);
		UUEShedCameraReviewLibrary::PollMapTileCapture(RunId, TEXT("sublevel"), Text);
	}
	const auto Finished = UEShedCameraJson(Text);
	const TSharedPtr<FJsonObject> *Response = nullptr;
	if (TestTrue(*(TEXT("Capture finished: ") + Text), Finished->TryGetObjectField(TEXT("response"), Response)))
		TestEqual(*(TEXT("Capture draws the tile: ") + Text), (*Response)->GetStringField(TEXT("status")),
				  FString(TEXT("completed")));
	FString Release;
	UUEShedCameraReviewLibrary::EndMapTileCapture(RunId, Release);
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedCameraRenderPreparationTest,
								 "UEShed.Cameras.Rendering.PreparationAndWorldChange",
								 EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

bool FUEShedCameraRenderPreparationTest::RunTest(const FString &Parameters)
{
	// This test intentionally changes maps in the disposable, generic fixture editor.
	if (FString(FApp::GetProjectName()) != TEXT("UEShedFixture") && FString(FApp::GetProjectName()) != TEXT("UEShedPluginCompatibility"))
	{
		AddError(TEXT("Run preparation validation in UEShedFixture."));
		return false;
	}
	UWorld *Original = GEditor->GetEditorWorldContext().World();
	const FString OriginalMap = Original->GetOutermost()->GetName();
	TSharedPtr<FJsonObject> Error;
	auto Session = FUEShedCameraRenderSession::Open(
		UEShedLegacyRenderRequest(TEXT("world-change-validation"), Original, true), Error);
	if (!Session)
	{
		AddError(UEShedCameraJsonText(Error));
		return false;
	}
	TestTrue(TEXT("Create partitioned generic fixture"), GEditor->NewMap(true) != nullptr);
	TestTrue(TEXT("World change closes render owner"), Session->IsClosed());
	TestEqual(TEXT("World change restores ownership"), Session->Close()->GetStringField(TEXT("status")),
			  FString(TEXT("closed")));
	UWorld *World = GEditor->GetEditorWorldContext().World();
	if (!World->GetWorldPartition())
	{
		AddError(TEXT("Expected a partitioned fixture world."));
		return false;
	}
	auto *Layers = GEditor->GetEditorSubsystem<UDataLayerEditorSubsystem>();
	FDataLayerCreationParameters Creation;
	Creation.DataLayerAsset = NewObject<UDataLayerAsset>(
		GetTransientPackage(), FName(*FGuid::NewGuid().ToString(EGuidFormats::Digits)), RF_Transient);
	auto *Layer = Layers->CreateDataLayerInstance(Creation);
	if (!Layer)
	{
		AddError(TEXT("Could not create a transient fixture Data Layer."));
		return false;
	}
	Layers->SetDataLayerIsLoadedInEditor(Layer, false, false);
	Layers->SetDataLayerVisibility(Layer, false);
	for (bool Viewport : {false, true})
	{
		auto Request =
			UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, Viewport);
		auto Prep = Request->GetObjectField(TEXT("policy"))->GetObjectField(TEXT("preparation"));
		Prep->SetObjectField(TEXT("geometry"),
							 UEShedCameraJson(TEXT("{\"mode\":\"camera_regions\",\"maximumRegions\":1,"
												   "\"extent\":{\"x\":2000,\"y\":2000,\"z\":2000}}")));
		auto Requirement = MakeShared<FJsonObject>();
		Requirement->SetStringField(TEXT("assetPath"), Creation.DataLayerAsset->GetPathName());
		Requirement->SetBoolField(TEXT("loaded"), true);
		Requirement->SetBoolField(TEXT("visible"), true);
		Prep->SetArrayField(TEXT("dataLayers"), {MakeShared<FJsonValueObject>(Requirement)});
		Session = FUEShedCameraRenderSession::Open(Request, Error);
		if (!Session)
		{
			AddError(UEShedCameraJsonText(Error));
			break;
		}
		TestTrue(TEXT("Required layer effectively loaded"), Layer->IsEffectiveLoadedInEditor());
		TestTrue(TEXT("Required layer effectively visible"), Layer->IsEffectiveVisible());
		auto Frame = UEShedRenderFrame(Session->Id(), TEXT("region"),
									   UEShedCameraPose(FVector(0, 0, 1000), FRotator(-90, 0, 0), 2000, true),
									   160, 90);
		auto Result = Session->RenderBlocking(Frame);
		TestEqual(TEXT("Prepared frame captured"), Result->GetStringField(TEXT("status")),
				  FString(TEXT("captured")));
		if (Result->HasField(TEXT("evidence")))
			TestEqual(TEXT("One region held"),
					  Result->GetObjectField(TEXT("evidence"))
						  ->GetObjectField(TEXT("preparation"))
						  ->GetIntegerField(TEXT("regionsHeld")),
					  1);
		Frame->SetStringField(TEXT("operationId"), TEXT("over-budget"));
		Frame->GetObjectField(TEXT("camera"))
			->GetObjectField(TEXT("location"))
			->SetNumberField(TEXT("x"), 10000);
		TestEqual(TEXT("Region budget enforced"), Session->Start(Frame)->GetStringField(TEXT("code")),
				  FString(TEXT("preparation_budget_exceeded")));
		TestEqual(TEXT("Prepared session restored"), Session->Close()->GetStringField(TEXT("status")),
				  FString(TEXT("closed")));
		TestFalse(TEXT("Layer loading restored"), Layer->IsLoadedInEditor());
		TestFalse(TEXT("Layer visibility restored"), Layer->IsVisible());
	}
	Layers->DeleteDataLayer(Layer);
	TestTrue(TEXT("Return to original fixture without saving"),
			 FEditorFileUtils::LoadMap(OriginalMap, false, false));
	return true;
}
namespace
{
// An editor-only owner whose ChildActorComponent previews what it will spawn (a large cube), plus
// its own editor visualization that must stay hidden. Returns the preview child.
AStaticMeshActor *SpawnEditorPreviewFixture(UWorld *World, const FVector &Location, UStaticMesh *Cube,
											AActor *&Owner, FString &Error)
{
	FActorSpawnParameters Spawn;
	Spawn.ObjectFlags = RF_Transient;
	Spawn.bTemporaryEditorActor = true;
	Spawn.bHideFromSceneOutliner = true;
	Spawn.bCreateActorPackage = false;
	Owner = World->SpawnActor<AActor>(Location, FRotator::ZeroRotator, Spawn);
	if (!Owner)
	{
		Error = TEXT("Could not create the transient editor-only owner.");
		return nullptr;
	}
	auto *Root = NewObject<USceneComponent>(Owner, TEXT("Root"), RF_Transient);
	Owner->SetRootComponent(Root);
	Root->RegisterComponent();
	Owner->SetActorLocation(Location);
	Owner->bIsEditorOnlyActor = true;
	auto *Preview = NewObject<UChildActorComponent>(Owner, TEXT("Preview"), RF_Transient);
	Preview->SetChildActorClass(AStaticMeshActor::StaticClass());
	Preview->SetupAttachment(Root);
	Preview->RegisterComponent();
	auto *Child = Cast<AStaticMeshActor>(Preview->GetChildActor());
	if (!Child)
	{
		Error = TEXT("The ChildActorComponent did not spawn its preview.");
		return nullptr;
	}
	Child->GetStaticMeshComponent()->SetStaticMesh(Cube);
	Child->SetActorScale3D(FVector(20));
	return Child;
}
} // namespace

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedCameraEditorPreviewsTest, "UEShed.Cameras.Rendering.EditorPreviews",
								 EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

bool FUEShedCameraEditorPreviewsTest::RunTest(const FString &Parameters)
{
	UWorld *World = GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
	auto *Cube = LoadObject<UStaticMesh>(nullptr, TEXT("/Engine/BasicShapes/Cube.Cube"));
	if (!World || !GCurrentLevelEditingViewportClient || GEditor->PlayWorld || !Cube)
	{
		AddError(TEXT("Open a rendering editor fixture without Play or Simulate."));
		return false;
	}
	// A fresh project compiles the engine cube asynchronously. Components using it get no render
	// state until that finishes, and a blocking test never pumps the step that completes it.
	FStaticMeshCompilingManager::Get().FinishCompilation({Cube});
	const bool DirtyBefore = World->GetOutermost()->IsDirty();
	const FVector Location(0, 0, 50000);
	FString FixtureError;
	AActor *Owner = nullptr;
	AStaticMeshActor *Child = SpawnEditorPreviewFixture(World, Location, Cube, Owner, FixtureError);
	ON_SCOPE_EXIT
	{
		if (Owner)
			World->DestroyActor(Owner);
	};
	if (!Child)
	{
		AddError(FixtureError);
		return false;
	}
	TestNotNull(TEXT("Preview mesh is in the scene"), Child->GetStaticMeshComponent()->SceneProxy);
	TestTrue(TEXT("Engine marks the preview child editor-only"), Child->IsEditorOnly());

	// Saves must see the original flag even while a session reveals the preview.
	FUEShedEditorPreviews Direct;
	TestTrue(TEXT("Preview child qualifies"), Direct.Apply(World) >= 1);
	TestFalse(TEXT("Applied reveal clears the child flag"), Child->bIsEditorOnlyActor);
	TestTrue(TEXT("Owner stays editor-only"), Owner->IsEditorOnly());
	Direct.PreSave(Child);
	TestTrue(TEXT("Pre-save writes the original flag"), Child->bIsEditorOnlyActor);
	Direct.PostSave(Child->GetPackage());
	TestFalse(TEXT("Post-save re-reveals the child"), Child->bIsEditorOnlyActor);
	Direct.Restore(true);
	TestTrue(TEXT("Restore marks the child editor-only again"), Child->IsEditorOnly());
	TestEqual(TEXT("Restore releases every revealed child"), Direct.Num(), 0);

	const auto Camera = UEShedCameraPose(Location - FVector(4000, 0, 0), FRotator::ZeroRotator, 60, false);
	auto Center = [](const FString &Path, FColor &Out) {
		FImage Image, Pixels;
		if (!FImageUtils::LoadImage(*Path, Image))
			return false;
		Image.CopyTo(Pixels, ERawImageFormat::BGRA8, EGammaSpace::sRGB);
		Out = Pixels.AsBGRA8()[int64(Pixels.SizeY / 2) * Pixels.SizeX + Pixels.SizeX / 2];
		return true;
	};
	for (bool Viewport : {true, false})
	{
		const FString Backend = Viewport ? TEXT("editor_viewport") : TEXT("scene_capture");
		FColor Pixels[2] = {FColor::Black, FColor::Black};
		for (bool Reveal : {false, true})
		{
			auto Request = UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World,
													 Viewport, TEXT("full_fidelity"));
			const auto Policy = Request->GetObjectField(TEXT("policy"));
			Policy->GetObjectField(TEXT("settling"))->SetNumberField(TEXT("minimumFrames"), 8);
			Policy->GetObjectField(TEXT("renderer"))->SetBoolField(TEXT("editorPreviews"), Reveal);
			TSharedPtr<FJsonObject> Error;
			auto Session = FUEShedCameraRenderSession::Open(Request, Error);
			if (!Session)
			{
				AddError(UEShedCameraJsonText(Error));
				return false;
			}
			const auto Result =
				Session->RenderBlocking(UEShedRenderFrame(Session->Id(), TEXT("preview"), Camera, 320, 180));
			const bool Captured = Result->GetStringField(TEXT("status")) == TEXT("captured");
			if (!TestTrue(*(Backend + TEXT(" preview frame captured")), Captured))
				AddError(UEShedCameraJsonText(Result));
			TestEqual(*(Backend + TEXT(" reveal holds the child flag only while open")),
					  Child->IsEditorOnly(), !Reveal);
			TestTrue(*(Backend + TEXT(" owner never revealed")), Owner->IsEditorOnly());
			if (Captured)
			{
				const auto Evidence = Result->GetObjectField(TEXT("evidence"));
				TestEqual(*(Backend + TEXT(" evidence reports previews only when enabled")),
						  Evidence->HasField(TEXT("editorPreviews")), Reveal);
				if (Reveal && Evidence->HasField(TEXT("editorPreviews")))
					TestTrue(*(Backend + TEXT(" evidence counts the revealed child")),
							 Evidence->GetObjectField(TEXT("editorPreviews"))
									 ->GetIntegerField(TEXT("revealedChildActors")) >= 1);
				TestTrue(*(Backend + TEXT(" staged PNG readable")),
						 Center(FPaths::Combine(FPaths::ProjectSavedDir(), TEXT("UEShed/CameraRenderStaging"),
												Result->GetObjectField(TEXT("artifact"))
													->GetStringField(TEXT("relativePath"))),
								Pixels[Reveal ? 1 : 0]));
			}
			TestEqual(*(Backend + TEXT(" session restored")), Session->Close()->GetStringField(TEXT("status")),
					  FString(TEXT("closed")));
			TestTrue(*(Backend + TEXT(" child editor-only after restore")), Child->IsEditorOnly());
		}
		const int32 Difference = FMath::Abs(Pixels[0].R - Pixels[1].R) + FMath::Abs(Pixels[0].G - Pixels[1].G) +
								 FMath::Abs(Pixels[0].B - Pixels[1].B);
		TestTrue(*(Backend + TEXT(" preview geometry appears only when revealed")), Difference > 24);
	}
	TestEqual(TEXT("Map dirty state preserved"), World->GetOutermost()->IsDirty(), DirtyBefore);
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedCameraEditorPreviewRebuildTest,
								 "UEShed.Cameras.Rendering.EditorPreviewRebuild",
								 EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

bool FUEShedCameraEditorPreviewRebuildTest::RunTest(const FString &Parameters)
{
	UWorld *World = GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
	auto *Cube = LoadObject<UStaticMesh>(nullptr, TEXT("/Engine/BasicShapes/Cube.Cube"));
	if (!World || GEditor->PlayWorld || !Cube)
	{
		AddError(TEXT("Open a rendering editor fixture without Play or Simulate."));
		return false;
	}
	FStaticMeshCompilingManager::Get().FinishCompilation({Cube});
	const bool DirtyBefore = World->GetOutermost()->IsDirty();
	const FVector Location(0, 0, 50000);
	FString FixtureError;
	AActor *Owner = nullptr;
	AStaticMeshActor *Child = SpawnEditorPreviewFixture(World, Location, Cube, Owner, FixtureError);
	ON_SCOPE_EXIT
	{
		if (Owner)
			World->DestroyActor(Owner);
	};
	if (!Child)
	{
		AddError(FixtureError);
		return false;
	}
	const auto Camera = UEShedCameraPose(Location - FVector(4000, 0, 0), FRotator::ZeroRotator, 60, false);
	auto Center = [](const TSharedPtr<FJsonObject> &Result, FColor &Out) {
		FImage Image, Pixels;
		const FString Path = FPaths::Combine(FPaths::ProjectSavedDir(), TEXT("UEShed/CameraRenderStaging"),
											 Result->GetObjectField(TEXT("artifact"))->GetStringField(TEXT("relativePath")));
		if (!FImageUtils::LoadImage(*Path, Image))
			return false;
		Image.CopyTo(Pixels, ERawImageFormat::BGRA8, EGammaSpace::sRGB);
		Out = Pixels.AsBGRA8()[int64(Pixels.SizeY / 2) * Pixels.SizeX + Pixels.SizeX / 2];
		return true;
	};
	auto Open = [&](bool Reveal) {
		auto Request = UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, false,
												 TEXT("full_fidelity"));
		const auto Policy = Request->GetObjectField(TEXT("policy"));
		Policy->GetObjectField(TEXT("settling"))->SetNumberField(TEXT("minimumFrames"), 8);
		Policy->GetObjectField(TEXT("renderer"))->SetBoolField(TEXT("editorPreviews"), Reveal);
		TSharedPtr<FJsonObject> Error;
		auto Session = FUEShedCameraRenderSession::Open(Request, Error);
		if (!Session)
			AddError(UEShedCameraJsonText(Error));
		return Session;
	};

	// References: the preview absent, and the original child revealed in the same view.
	auto Reference = [&](bool Reveal, FColor &Out) {
		auto Session = Open(Reveal);
		if (!Session)
			return false;
		const auto Result = Session->RenderBlocking(
			UEShedRenderFrame(Session->Id(), Reveal ? TEXT("revealed") : TEXT("hidden"), Camera, 320, 180));
		Session->Close();
		return TestEqual(TEXT("Reference frame captured"), Result->GetStringField(TEXT("status")), FString(TEXT("captured"))) &&
			   TestTrue(TEXT("Reference PNG readable"), Center(Result, Out));
	};
	FColor Hidden = FColor::Black, Shown = FColor::Black;
	if (!Reference(false, Hidden) || !Reference(true, Shown))
		return false;

	auto Session = Open(true);
	if (!Session)
		return false;
	ON_SCOPE_EXIT { Session->Close(); };
	const FString Operation = TEXT("rebuilt");
	auto Result = Session->Start(UEShedRenderFrame(Session->Id(), Operation, Camera, 320, 180));
	for (int32 Tick = 0; Tick < 2 && Result->GetStringField(TEXT("status")) == TEXT("running"); ++Tick)
	{
		Session->Tick(true);
		Result = Session->Poll(Operation);
	}
	if (!TestEqual(TEXT("The view is configured and settling"), Result->GetStringField(TEXT("phase")),
				   FString(TEXT("frame_warmup"))))
	{
		AddError(UEShedCameraJsonText(Result));
		return false;
	}
	TestFalse(TEXT("Configure revealed the original child"), Child->bIsEditorOnlyActor);

	// A construction-script rerun replaces the child between settling ticks.
	auto *Preview = Owner->FindComponentByClass<UChildActorComponent>();
	Preview->DestroyChildActor();
	Preview->CreateChildActor();
	auto *Replacement = Cast<AStaticMeshActor>(Preview->GetChildActor());
	if (!TestNotNull(TEXT("The component spawned a replacement child"), Replacement))
		return false;
	Replacement->GetStaticMeshComponent()->SetStaticMesh(Cube);
	Replacement->SetActorScale3D(FVector(20));
	TestTrue(TEXT("The replacement is a different actor"), Replacement != Child);
	TestTrue(TEXT("The engine marks the replacement editor-only"), Replacement->bIsEditorOnlyActor);
	// Its proxies were created before the engine set the flag; any later render update hides it.
	Replacement->MarkComponentsRenderStateDirty();
	World->SendAllEndOfFrameUpdates();

	while (Result->GetStringField(TEXT("status")) == TEXT("running"))
	{
		Session->Tick(true);
		Result = Session->Poll(Operation);
	}
	if (!TestEqual(TEXT("Settled frame captured"), Result->GetStringField(TEXT("status")), FString(TEXT("captured"))))
	{
		AddError(UEShedCameraJsonText(Result));
		return false;
	}
	TestFalse(TEXT("The replacement was revealed before the final frame"), Replacement->bIsEditorOnlyActor);
	TestTrue(TEXT("The owner was never revealed"), Owner->IsEditorOnly());
	TestTrue(TEXT("Evidence counts the revealed replacement"),
			 Result->GetObjectField(TEXT("evidence"))
					 ->GetObjectField(TEXT("editorPreviews"))
					 ->GetIntegerField(TEXT("revealedChildActors")) >= 1);
	FColor Final = FColor::Black;
	if (TestTrue(TEXT("Settled PNG readable"), Center(Result, Final)))
	{
		auto Distance = [](const FColor &A, const FColor &B) {
			return FMath::Abs(A.R - B.R) + FMath::Abs(A.G - B.G) + FMath::Abs(A.B - B.B);
		};
		AddInfo(FString::Printf(TEXT("Hidden center %s, revealed center %s, final center %s"), *Hidden.ToString(),
								*Shown.ToString(), *Final.ToString()));
		TestTrue(TEXT("The references differ"), Distance(Hidden, Shown) > 24);
		TestTrue(TEXT("The final frame shows the replacement like the revealed reference"),
				 Distance(Final, Shown) < Distance(Final, Hidden));
	}
	TestEqual(TEXT("Session restored"), Session->Close()->GetStringField(TEXT("status")), FString(TEXT("closed")));
	TestTrue(TEXT("Close restores the replacement's editor-only flag"), Replacement->IsEditorOnly());
	TestEqual(TEXT("Map dirty state preserved"), World->GetOutermost()->IsDirty(), DirtyBefore);
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedProvisionedEditorPreviewsTest,
								 "UEShed.Cameras.Streaming.ProvisionedEditorPreviews",
								 EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

bool FUEShedProvisionedEditorPreviewsTest::RunTest(const FString &Parameters)
{
	UWorld *World = GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
	auto *Cameras = World ? World->GetSubsystem<UUEShedCameraSubsystem>() : nullptr;
	auto *Cube = LoadObject<UStaticMesh>(nullptr, TEXT("/Engine/BasicShapes/Cube.Cube"));
	if (!World || !Cameras || GEditor->PlayWorld || !Cube)
	{
		AddError(TEXT("Open an editor fixture with UEShedCameras, without Play or Simulate."));
		return false;
	}
	// A fresh project compiles the engine cube asynchronously. Components using it get no render
	// state until that finishes, and a blocking test never pumps the step that completes it.
	FStaticMeshCompilingManager::Get().FinishCompilation({Cube});
	const bool DirtyBefore = World->GetOutermost()->IsDirty();
	const FVector Location(0, 0, 50000);
	FString FixtureError;
	AActor *Owner = nullptr;
	AStaticMeshActor *Child = SpawnEditorPreviewFixture(World, Location, Cube, Owner, FixtureError);
	ON_SCOPE_EXIT
	{
		if (Owner)
			World->DestroyActor(Owner);
	};
	if (!Child)
	{
		AddError(FixtureError);
		return false;
	}
	TestTrue(TEXT("Engine marks the preview child editor-only"), Child->IsEditorOnly());

	// Holders share one ledger: a child stays revealed until the last holder releases it.
	{
		FUEShedEditorPreviews First, Second;
		TestTrue(TEXT("First holder reveals the child"), First.Apply(World) >= 1);
		TestTrue(TEXT("Second holder holds the already revealed child"), Second.Apply(World) >= 1);
		First.Restore(true);
		TestFalse(TEXT("Child stays revealed while another holder holds it"), Child->bIsEditorOnlyActor);
		Second.Restore(true);
		TestTrue(TEXT("Last holder restores the child flag"), Child->IsEditorOnly());
	}

	ON_SCOPE_EXIT
	{
		FString Ignored;
		UUEShedCameraLibrary::ClearProvisionedCameras(Ignored);
	};
	const FString MapPath = UWorld::RemovePIEPrefix(World->GetOutermost()->GetName());
	const FVector Eye = Location - FVector(4000, 0, 0);
	auto Provision = [&](int32 Version, const TCHAR *EditorPreviews) {
		const FString Request = FString::Printf(
			TEXT("{\"schemaVersion\":%d,\"expectedMapPath\":\"%s\",\"previewFps\":1,%s")
				TEXT("\"cameras\":[{\"correlation\":{\"type\":\"review_view\",\"reviewViewId\":\"editor-previews\"},")
					TEXT("\"projection\":{\"type\":\"perspective\",\"fieldOfViewDegrees\":60},")
						TEXT("\"location\":{\"x\":%f,\"y\":%f,\"z\":%f},")
							TEXT("\"rotation\":{\"pitch\":0,\"yaw\":0,\"roll\":0},\"width\":320,\"height\":180}]}"),
			Version, *MapPath, EditorPreviews, Eye.X, Eye.Y, Eye.Z);
		FString Result;
		UUEShedCameraLibrary::EnsureProvisionedCameras(Request, Result);
		return UEShedCameraJson(Result);
	};
	auto Revealed = [](const TSharedPtr<FJsonObject> &Status) {
		const TSharedPtr<FJsonObject> *Previews = nullptr;
		return Status && Status->TryGetObjectField(TEXT("editorPreviews"), Previews)
				   ? (*Previews)->GetIntegerField(TEXT("revealedChildActors"))
				   : -1;
	};
	auto Failure = [](const TSharedPtr<FJsonObject> &Status) {
		FString Error;
		if (Status)
			Status->TryGetStringField(TEXT("error"), Error);
		return Error;
	};
	auto Captures = [&]() -> int64 {
		return UEShedCameraJson(Cameras->StatusJson())
			->GetObjectField(TEXT("stats"))
			->GetIntegerField(TEXT("capturesRequested"));
	};
	// Renders one scheduled preview frame through the feed and reads its center pixel. Automation
	// has no host on the camera pipe, so the frame renders without delivery.
	auto RenderCenter = [&](FColor &Out) {
		FString Error;
		if (!Cameras->ApplyConfigJson(TEXT("{\"activeCameraCount\":1,\"backgroundFps\":1,\"captureBudgetPerTick\":1,")
										  TEXT("\"focusedCameraIndex\":0,\"focusedFps\":1,\"paused\":false,")
											  TEXT("\"pipelineMode\":\"render_only\",\"renderProfile\":\"observation\",")
												  TEXT("\"resolution\":\"320x180\",\"viewMode\":\"posed\"}"),
									  Error))
		{
			AddError(Error);
			return false;
		}
		const int64 Before = Captures();
		Cameras->Tick(0.f);
		if (!TestEqual(TEXT("Feed rendered one preview frame"), Captures(), Before + 1))
			return false;
		AUEShedCameraSource *Source = nullptr;
		for (TActorIterator<AUEShedCameraSource> It(World); It && !Source; ++It)
			if (It->bTransientProvisionedCamera)
				Source = *It;
		UTextureRenderTarget2D *Target = Source ? Source->GetCaptureComponent2D()->TextureTarget.Get() : nullptr;
		TArray<FColor> Pixels;
		if (!Target || !Target->GameThread_GetRenderTargetResource()->ReadPixels(Pixels) ||
			Pixels.Num() != 320 * 180)
		{
			AddError(TEXT("Could not read the provisioned camera's preview frame."));
			return false;
		}
		Out = Pixels[90 * 320 + 160];
		return true;
	};

	TestEqual(TEXT("editorPreviews requires provisioning version 5"),
			  Failure(Provision(4, TEXT("\"editorPreviews\":true,"))), FString(TEXT("invalid-editor-previews")));
	TestEqual(TEXT("editorPreviews must be a boolean"), Failure(Provision(5, TEXT("\"editorPreviews\":1,"))),
			  FString(TEXT("invalid-editor-previews")));
	TestTrue(TEXT("A rejected request reveals nothing"), Child->IsEditorOnly());

	FColor Centers[2] = {FColor::Black, FColor::Black};
	for (bool Reveal : {false, true})
	{
		const FString Mode = Reveal ? TEXT("With editorPreviews") : TEXT("Without editorPreviews");
		const auto Status = Reveal ? Provision(5, TEXT("\"editorPreviews\":true,")) : Provision(3, TEXT(""));
		if (!TestEqual(*(Mode + TEXT(" provisioning succeeds")), Failure(Status), FString()))
			return false;
		TestEqual(*(Mode + TEXT(" echoes the requested version")), int32(Status->GetNumberField(TEXT("schemaVersion"))),
				  Reveal ? 5 : 1);
		TestEqual(*(Mode + TEXT(" reports previews only when enabled")), Revealed(Status) >= 1, Reveal);
		TestEqual(*(Mode + TEXT(" child flag")), Child->IsEditorOnly(), !Reveal);
		TestTrue(*(Mode + TEXT(" owner never revealed")), Owner->IsEditorOnly());
		RenderCenter(Centers[Reveal ? 1 : 0]);
		TestEqual(*(Mode + TEXT(" child flag after a frame")), Child->IsEditorOnly(), !Reveal);
		if (Reveal)
		{
			TestTrue(TEXT("Status counts the revealed child"), Revealed(UEShedCameraJson(Cameras->StatusJson())) >= 1);
			// Saves must see the original flag while the feed reveals the preview.
			FUEShedEditorPreviews::PreSave(Child);
			TestTrue(TEXT("Pre-save writes the original flag for the feed"), Child->bIsEditorOnlyActor);
			FUEShedEditorPreviews::PostSave(Child->GetPackage());
			TestFalse(TEXT("Post-save re-reveals the feed's child"), Child->bIsEditorOnlyActor);
		}
		FString Cleared;
		UUEShedCameraLibrary::ClearProvisionedCameras(Cleared);
		TestTrue(*(Mode + TEXT(" child editor-only after clear")), Child->IsEditorOnly());
		TestEqual(*(Mode + TEXT(" status drops previews after clear")), Revealed(UEShedCameraJson(Cleared)), -1);
	}
	const int32 Difference = FMath::Abs(Centers[0].R - Centers[1].R) + FMath::Abs(Centers[0].G - Centers[1].G) +
							 FMath::Abs(Centers[0].B - Centers[1].B);
	if (!TestTrue(TEXT("Preview geometry appears in the feed only when revealed"), Difference > 24))
		AddInfo(FString::Printf(TEXT("Hidden center %s, revealed center %s"), *Centers[0].ToString(),
								*Centers[1].ToString()));

	// Reconfiguring the same feed without the option restores the flag.
	TestTrue(TEXT("Feed reveals again"), Revealed(Provision(5, TEXT("\"editorPreviews\":true,"))) >= 1);
	TestFalse(TEXT("Feed holds the child"), Child->IsEditorOnly());
	TestEqual(TEXT("Reconfigure without previews succeeds"), Failure(Provision(3, TEXT(""))), FString());
	TestTrue(TEXT("Reconfigure without previews restores the child"), Child->IsEditorOnly());
	TestEqual(TEXT("Explicit false is accepted"), Failure(Provision(5, TEXT("\"editorPreviews\":false,"))),
			  FString());
	TestTrue(TEXT("Explicit false keeps the child editor-only"), Child->IsEditorOnly());

	// A render session revealing the same child alongside the feed must not restore it on close.
	TestTrue(TEXT("Feed reveals for the shared check"), Revealed(Provision(5, TEXT("\"editorPreviews\":true,"))) >= 1);
	{
		auto Request = UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, false);
		Request->GetObjectField(TEXT("policy"))
			->GetObjectField(TEXT("renderer"))
			->SetBoolField(TEXT("editorPreviews"), true);
		TSharedPtr<FJsonObject> Error;
		auto Session = FUEShedCameraRenderSession::Open(Request, Error);
		if (!Session)
		{
			AddError(UEShedCameraJsonText(Error));
			return false;
		}
		const auto Result = Session->RenderBlocking(UEShedRenderFrame(
			Session->Id(), TEXT("shared"), UEShedCameraPose(Eye, FRotator::ZeroRotator, 60, false), 160, 90));
		TestEqual(TEXT("Render session captures alongside the feed"), Result->GetStringField(TEXT("status")),
				  FString(TEXT("captured")));
		TestEqual(TEXT("Render session restored"), Session->Close()->GetStringField(TEXT("status")),
				  FString(TEXT("closed")));
		TestFalse(TEXT("Closing the render session leaves the feed's reveal"), Child->IsEditorOnly());
	}
	FString Cleared;
	UUEShedCameraLibrary::ClearProvisionedCameras(Cleared);
	TestTrue(TEXT("Clearing the feed after the session restores the child"), Child->IsEditorOnly());
	TestEqual(TEXT("Map dirty state preserved"), World->GetOutermost()->IsDirty(), DirtyBefore);
	return true;
}

namespace
{
TSharedPtr<FJsonObject> OffscreenRequest(UWorld *World, const TCHAR *Lod = TEXT("highest"))
{
	auto Request = UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits), World, true);
	auto Renderer = Request->GetObjectField(TEXT("policy"))->GetObjectField(TEXT("renderer"));
	Renderer->SetStringField(TEXT("strategy"), TEXT("offscreen_viewport"));
	Renderer->SetStringField(TEXT("resolution"), TEXT("native"));
	Renderer->SetStringField(TEXT("lod"), Lod);
	Request->GetObjectField(TEXT("policy"))->GetObjectField(TEXT("settling"))->SetNumberField(TEXT("minimumFrames"), 8);
	return Request;
}
bool HasInvalidPolicy(const TSharedPtr<FJsonObject> &Preflight)
{
	for (const auto &Issue : Preflight->GetArrayField(TEXT("issues")))
		if (Issue->AsObject()->GetStringField(TEXT("code")) == TEXT("invalid_policy"))
			return true;
	return false;
}
TArray<FString> ViewportStrategies(const TSharedPtr<FJsonObject> &Capabilities)
{
	TArray<FString> Out;
	for (const auto &Value : Capabilities->GetArrayField(TEXT("renderers")))
		if (Value->AsObject()->GetStringField(TEXT("kind")) == TEXT("editor_viewport"))
			for (const auto &Strategy : Value->AsObject()->GetArrayField(TEXT("strategies")))
				Out.Add(Strategy->AsString());
	return Out;
}
} // namespace

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedOffscreenViewportContractTest,
                                 "UEShed.Cameras.Rendering.OffscreenViewportContract",
                                 EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

bool FUEShedOffscreenViewportContractTest::RunTest(const FString &Parameters)
{
	FString V1Json, V2Json, V3Json;
	UUEShedCameraRenderingLibrary::GetCameraRenderCapabilities(V1Json);
	UUEShedCameraRenderingLibrary::GetCameraRenderCapabilitiesV2(V2Json);
	UUEShedCameraRenderingLibrary::GetCameraRenderCapabilitiesV3(V3Json);
	TestFalse(TEXT("v1 never names the offscreen strategy"), V1Json.Contains(TEXT("offscreen")));
	TestFalse(TEXT("v2 never names the offscreen strategy"), V2Json.Contains(TEXT("offscreen")));
	TestEqual(TEXT("v2 is the shared capability response"), V2Json,
	          UEShedCameraJsonText(FUEShedCameraRenderSession::Capabilities()));
	const auto V3 = UEShedCameraJson(V3Json);
	TestEqual(TEXT("v3 adds the offscreen strategy to the viewport renderer"),
	          FString::Join(ViewportStrategies(V3), TEXT(",")),
	          FString(TEXT("high_resolution_screenshot,offscreen_viewport")));
	for (const auto &Value : V3->GetArrayField(TEXT("renderers")))
		if (Value->AsObject()->GetStringField(TEXT("kind")) == TEXT("scene_capture"))
			TestEqual(TEXT("Scene capture keeps its strategy"),
			          Value->AsObject()->GetArrayField(TEXT("strategies")).Num(), 1);
	const auto Options = V3->GetObjectField(TEXT("offscreenViewport"));
	TestEqual(TEXT("Offscreen options version"), Options->GetIntegerField(TEXT("version")), 1);
	const auto StringArray = [](const TArray<TSharedPtr<FJsonValue>> &Items)
	{
		TArray<FString> Values;
		for (const auto &Item : Items)
			Values.Add(Item->AsString());
		return FString::Join(Values, TEXT(","));
	};
	TestEqual(TEXT("Offscreen resolutions"), StringArray(Options->GetArrayField(TEXT("resolutions"))),
	          FString(TEXT("native")));
	TestEqual(TEXT("Offscreen lods"), StringArray(Options->GetArrayField(TEXT("lods"))),
	          FString(TEXT("highest,natural")));
	// v3 minus its additions is byte-identical to v2.
	V3->RemoveField(TEXT("offscreenViewport"));
	for (const auto &Value : V3->GetArrayField(TEXT("renderers")))
		if (Value->AsObject()->GetStringField(TEXT("kind")) == TEXT("editor_viewport"))
		{
			auto Strategies = Value->AsObject()->GetArrayField(TEXT("strategies"));
			Strategies.RemoveAll([](const TSharedPtr<FJsonValue> &S) { return S->AsString() == TEXT("offscreen_viewport"); });
			Value->AsObject()->SetArrayField(TEXT("strategies"), Strategies);
		}
	TestEqual(TEXT("v3 shares everything else with v2"), UEShedCameraJsonText(V3), V2Json);

	UWorld *World = GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
	if (!World)
		return false;
	for (const TCHAR *Lod : {TEXT("highest"), TEXT("natural")})
		TestFalse(*FString::Printf(TEXT("Offscreen policy with lod %s is valid"), Lod),
		          HasInvalidPolicy(FUEShedCameraRenderSession::Preflight(OffscreenRequest(World, Lod))));
	auto Optional = OffscreenRequest(World);
	Optional->GetObjectField(TEXT("policy"))->GetObjectField(TEXT("renderer"))->SetBoolField(TEXT("clouds"), false);
	Optional->GetObjectField(TEXT("policy"))->GetObjectField(TEXT("renderer"))->SetBoolField(TEXT("editorPreviews"), true);
	TestFalse(TEXT("Offscreen policy takes clouds and editor previews"),
	          HasInvalidPolicy(FUEShedCameraRenderSession::Preflight(Optional)));
	const TArray<TPair<FString, TSharedPtr<FJsonValue>>> Invalid{
	    {TEXT("screenshotWarmupFrames"), MakeShared<FJsonValueNumber>(8)},
	    {TEXT("resolution"), MakeShared<FJsonValueString>(TEXT("half"))},
	    {TEXT("resolution"), nullptr},
	    {TEXT("lod"), MakeShared<FJsonValueString>(TEXT("lowest"))},
	    {TEXT("lod"), MakeShared<FJsonValueNumber>(0)},
	    {TEXT("lod"), nullptr}};
	for (const auto &[Field, Value] : Invalid)
	{
		auto Request = OffscreenRequest(World);
		auto Renderer = Request->GetObjectField(TEXT("policy"))->GetObjectField(TEXT("renderer"));
		if (Value)
			Renderer->SetField(Field, Value);
		else
			Renderer->RemoveField(Field);
		TestTrue(*FString::Printf(TEXT("Offscreen policy rejects %s %s"), *Field,
		                          Value ? *UEShedCameraJsonText(Renderer) : TEXT("absence")),
		         HasInvalidPolicy(FUEShedCameraRenderSession::Preflight(Request)));
	}
	auto Screenshot = UEShedLegacyRenderRequest(TEXT("screenshot-lod"), World, true);
	Screenshot->GetObjectField(TEXT("policy"))->GetObjectField(TEXT("renderer"))->SetStringField(TEXT("lod"), TEXT("highest"));
	TestTrue(TEXT("The screenshot strategy rejects offscreen fields"),
	         HasInvalidPolicy(FUEShedCameraRenderSession::Preflight(Screenshot)));

	const FString Directory = FPaths::Combine(FPaths::ProjectSavedDir(), TEXT("UEShed/RenderingValidation"));
	const FString Png = FPaths::Combine(Directory, TEXT("png-header.png"));
	const FString Truncated = FPaths::Combine(Directory, TEXT("png-header-truncated.png"));
	ON_SCOPE_EXIT
	{
		IFileManager::Get().Delete(*Png);
		IFileManager::Get().Delete(*Truncated);
	};
	FImage Image(40, 24, ERawImageFormat::BGRA8, EGammaSpace::sRGB);
	TestTrue(TEXT("Write a small PNG"), FUEShedTransientCapture::WritePng(Png, Image));
	FIntPoint Size;
	TestTrue(TEXT("Header of a whole PNG is readable"), UEShedCameraPngSizeForTests(Png, Size));
	TestTrue(TEXT("Header size matches the image"), Size == FIntPoint(40, 24));
	TArray<uint8> Bytes;
	FFileHelper::LoadFileToArray(Bytes, *Png);
	Bytes.SetNum(20);
	FFileHelper::SaveArrayToFile(Bytes, *Truncated);
	TestFalse(TEXT("A PNG still being written is not ready"), UEShedCameraPngSizeForTests(Truncated, Size));
	FFileHelper::SaveStringToFile(TEXT("not a png file, but long enough to hold a header"), *Truncated);
	TestFalse(TEXT("Other files are not PNGs"), UEShedCameraPngSizeForTests(Truncated, Size));
	TestFalse(TEXT("A missing file is not ready"),
	          UEShedCameraPngSizeForTests(FPaths::Combine(Directory, TEXT("missing.png")), Size));
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedOffscreenViewportCaptureTest,
                                 "UEShed.Cameras.Rendering.OffscreenViewportCapture",
                                 EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

bool FUEShedOffscreenViewportCaptureTest::RunTest(const FString &Parameters)
{
	UWorld *World = GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
	auto *Client = GCurrentLevelEditingViewportClient;
	if (!World || !Client || !Client->Viewport || GEditor->PlayWorld)
	{
		AddError(TEXT("Open a rendering editor fixture without Play or Simulate."));
		return false;
	}
	// The live viewport's default screen percentage is 50% here (editor cvars, restored exactly, so
	// the shared viewport never stores a preview value); the offscreen frame must not be scaled by it.
	struct FSavedCVar
	{
		IConsoleVariable *Variable;
		FString Value;
		EConsoleVariableFlags SetBy;
	};
	TArray<FSavedCVar> EditorScreenPercentage;
	// Manual 50%, without the minimum rendering resolution that keeps small frames at 100%.
	const TPair<const TCHAR *, const TCHAR *> EditorDefaults[] = {
	    {TEXT("r.Editor.Viewport.ScreenPercentageMode.RealTime"), TEXT("0")},
	    {TEXT("r.Editor.Viewport.ScreenPercentageMode.NonRealTime"), TEXT("0")},
	    {TEXT("r.Editor.Viewport.ScreenPercentage"), TEXT("50")},
	    {TEXT("r.Editor.Viewport.MinRenderingResolution"), TEXT("0")}};
	for (const auto &[Name, Value] : EditorDefaults)
		if (auto *Variable = IConsoleManager::Get().FindConsoleVariable(Name))
		{
			// Set and restored at the variable's own priority, so its set-by flags never move.
			const auto SetBy = static_cast<EConsoleVariableFlags>(Variable->GetFlags() & ECVF_SetByMask);
			EditorScreenPercentage.Add({Variable, Variable->GetString(), SetBy});
			Variable->Set(Value, SetBy);
		}
	ON_SCOPE_EXIT {
		for (const auto &Saved : EditorScreenPercentage)
			Saved.Variable->Set(*Saved.Value, Saved.SetBy);
	};
	// The default applies only while custom preview is off; that flag is a plain bool, restored exactly.
	const bool FixturePreviewing = Client->IsPreviewingScreenPercentage();
	Client->SetPreviewingScreenPercentage(false);
	ON_SCOPE_EXIT { Client->SetPreviewingScreenPercentage(FixturePreviewing); };
	const bool LiveDefaultScaled = EditorScreenPercentage.Num() == UE_ARRAY_COUNT(EditorDefaults);
	const bool BeforePreviewing = Client->IsPreviewingScreenPercentage();
	const int32 BeforePercentage = Client->GetPreviewScreenPercentage();
	const bool BeforeLowDPI = Client->IsLowDPIPreview();
	const bool BeforeRealtime = Client->IsRealtime();
	const bool BeforeDisableInput = Client->bDisableInput;
	const FString BeforeFlags = Client->EngineShowFlags.ToString();
	const FEngineShowFlags BeforeShowFlags = Client->EngineShowFlags;
	const bool BeforeGameView = Client->IsInGameView();
	// An unpilot leaves the view as the session set it; the unpilot case puts all of it back.
	const ELevelViewportType BeforeViewportType = Client->GetViewportType();
	const EViewModeIndex BeforePerspMode = Client->GetPerspViewMode(), BeforeOrthoMode = Client->GetOrthoViewMode();
	const FExposureSettings BeforeExposure = Client->ExposureSettings;
	const bool BeforeLockedCamera = Client->bLockedCameraView, BeforeEnableFading = Client->bEnableFading,
	           BeforeDrawAxes = Client->bDrawAxes, BeforeDrawAxesGame = Client->bDrawAxesGame;
	const bool BeforeDirty = World->GetOutermost()->IsDirty();
	const auto Screenshot = GetHighResScreenshotConfig();
	const uint32 BeforeResolutionX = GScreenshotResolutionX;
	auto *ForceLod = IConsoleManager::Get().FindConsoleVariable(TEXT("r.ForceLOD"));
	const int32 BeforeForceLod = ForceLod ? ForceLod->GetInt() : -1;
	auto Restored = [&]() {
		TestEqual(TEXT("Custom screen percentage restored"), Client->IsPreviewingScreenPercentage(), BeforePreviewing);
		TestEqual(TEXT("Screen percentage restored"), Client->GetPreviewScreenPercentage(), BeforePercentage);
		TestEqual(TEXT("Low DPI preview restored"), Client->IsLowDPIPreview(), BeforeLowDPI);
		TestEqual(TEXT("Realtime restored"), Client->IsRealtime(), BeforeRealtime);
		TestEqual(TEXT("Show flags restored"), Client->EngineShowFlags.ToString(), BeforeFlags);
		TestFalse(TEXT("Transient actor lock released"), Client->IsAnyActorLocked());
		TestEqual(TEXT("Map dirty state preserved"), World->GetOutermost()->IsDirty(), BeforeDirty);
	};
	auto Untouched = [&]() {
		TestFalse(TEXT("No high-resolution screenshot"), GIsHighResScreenshot);
		TestEqual(TEXT("Screenshot filename untouched"), GetHighResScreenshotConfig().FilenameOverride,
		          Screenshot.FilenameOverride);
		TestEqual(TEXT("Screenshot resolution untouched"), GScreenshotResolutionX, BeforeResolutionX);
		if (ForceLod)
			TestEqual(TEXT("r.ForceLOD untouched"), ForceLod->GetInt(), BeforeForceLod);
	};
	struct FOffscreenAAProbe final : public FWorldSceneViewExtension
	{
		FOffscreenAAProbe(const FAutoRegister &AutoRegister, UWorld *InWorld)
		    : FWorldSceneViewExtension(AutoRegister, InWorld) {}
		virtual void SetupView(FSceneViewFamily &Family, FSceneView &View) override
		{
			LastAA = View.AntiAliasingMethod;
			LastRealtime = Family.bRealtimeUpdate;
		}
		virtual void BeginRenderViewFamily(FSceneViewFamily &Family) override
		{
			LastScreenPercentage = Family.EngineShowFlags.ScreenPercentage;
			LastSecondaryFraction = Family.SecondaryViewFraction;
		}
		EAntiAliasingMethod LastAA = AAM_None;
		bool LastRealtime = false, LastScreenPercentage = true;
		float LastSecondaryFraction = 0;
	};
	auto Probe = FSceneViewExtensions::NewExtension<FOffscreenAAProbe>(World);
	const auto Pose = UEShedCameraPose(FVector(1000, 1000, 900), FRotator(-30, -135, 0), 60, false);
	{
		TSharedPtr<FJsonObject> Error;
		auto Session = FUEShedCameraRenderSession::Open(OffscreenRequest(World), Error);
		if (!Session)
		{
			AddError(UEShedCameraJsonText(Error));
			return false;
		}
		ON_SCOPE_EXIT { Session->Close(); };
		// 100% and low DPI off apply only around the session's own offscreen draws.
		TestEqual(TEXT("Live custom screen percentage untouched while open"), Client->IsPreviewingScreenPercentage(),
		          BeforePreviewing);
		TestEqual(TEXT("Live screen percentage untouched while open"), Client->GetPreviewScreenPercentage(),
		          BeforePercentage);
		TestEqual(TEXT("Live low DPI preview untouched while open"), Client->IsLowDPIPreview(), BeforeLowDPI);
		TestFalse(TEXT("The live viewport is not realtime between offscreen draws"), Client->IsRealtime());
		// Simulate an unfocused editor throttled by Slate responsive mode: offscreen draws must still
		// render with bRealtimeUpdate=true so temporal anti-aliasing is not downgraded to FXAA.
		FThrottleRequest SlateThrottle = FSlateThrottleManager::Get().EnterResponsiveMode();
		const FText BackgroundOverride = NSLOCTEXT("UEShed", "TestBackgroundOverride", "Background Process");
		Client->AddRealtimeOverride(false, BackgroundOverride);
		ON_SCOPE_EXIT {
			Client->RemoveRealtimeOverride(BackgroundOverride, false);
			FSlateThrottleManager::Get().LeaveResponsiveMode(SlateThrottle);
		};
		const auto Frame = UEShedRenderFrame(Session->Id(), TEXT("offscreen"), Pose, 640, 360);
		const auto Result = Session->RenderBlocking(Frame);
		if (!TestEqual(TEXT("Offscreen capture completes"), Result->GetStringField(TEXT("status")),
		               FString(TEXT("captured"))))
		{
			AddError(UEShedCameraJsonText(Result));
			return false;
		}
		Untouched();
		TestTrue(TEXT("Offscreen draw marks view family realtime despite Slate throttle"), Probe->LastRealtime);
		TestTrue(TEXT("The live viewport defaults to 50% for this check"), LiveDefaultScaled);
		TestFalse(TEXT("Offscreen draw ignores the live 50% default"), Probe->LastScreenPercentage);
		TestEqual(TEXT("Offscreen draw has no low-DPI scaling"), Probe->LastSecondaryFraction, 1.0f);
		if (const auto *AACVar = IConsoleManager::Get().FindTConsoleVariableDataInt(TEXT("r.AntiAliasingMethod"));
		    AACVar && AACVar->GetValueOnGameThread() == AAM_TSR)
			TestEqual(TEXT("Offscreen draw keeps TSR under Slate throttle"), static_cast<int32>(Probe->LastAA),
			          static_cast<int32>(AAM_TSR));
		TestEqual(TEXT("Evidence names the offscreen strategy"),
		          Result->GetObjectField(TEXT("evidence"))
		              ->GetObjectField(TEXT("policy"))
		              ->GetObjectField(TEXT("renderer"))
		              ->GetStringField(TEXT("strategy")),
		          FString(TEXT("offscreen_viewport")));
		const FString Artifact = FPaths::Combine(FPaths::ProjectSavedDir(), TEXT("UEShed/CameraRenderStaging"),
		                                         Result->GetObjectField(TEXT("artifact"))->GetStringField(TEXT("relativePath")));
		FImage Pixels;
		TestTrue(TEXT("Offscreen PNG decodes"), FImageUtils::LoadImage(*Artifact, Pixels));
		TestEqual(TEXT("Offscreen PNG width"), Pixels.SizeX, 640);
		TestEqual(TEXT("Offscreen PNG height"), Pixels.SizeY, 360);
		const FString Directory = FPaths::Combine(FPaths::ProjectSavedDir(), TEXT("UEShed/RenderingValidation"));
		IFileManager::Get().Copy(*FPaths::Combine(Directory, TEXT("offscreen-viewport.png")), *Artifact);
		TestTrue(TEXT("Target is the frame size"), Session->OffscreenTargetSize() == FIntPoint(640, 360));
		const FViewport *Target = Session->OffscreenTarget();
		TestEqual(TEXT("Second frame of the same size captures"),
		          Session->RenderBlocking(UEShedRenderFrame(Session->Id(), TEXT("same-size"), Pose, 640, 360))
		              ->GetStringField(TEXT("status")),
		          FString(TEXT("captured")));
		TestTrue(TEXT("Same-size frames reuse the target"), Session->OffscreenTarget() == Target);
		const auto Smaller = UEShedRenderFrame(Session->Id(), TEXT("smaller"), Pose, 320, 180);
		Session->Start(Smaller);
		for (int32 I = 0; I < 4; ++I)
			Session->Tick(true);
		TestTrue(TEXT("A new size replaces the target"), Session->OffscreenTargetSize() == FIntPoint(320, 180));
		TestTrue(TEXT("Settling frames are counted"),
		         Session->Poll(TEXT("smaller"))->GetNumberField(TEXT("renderedFrames")) > 0);
		UGameViewportClient::OnViewportRendered().Broadcast(const_cast<FViewport *>(Session->OffscreenTarget()));
		TestTrue(TEXT("Offscreen draws keep settling"),
		         Session->Poll(TEXT("smaller"))->GetNumberField(TEXT("renderedFrames")) > 0);
		Client->Viewport->Draw(false);
		TestEqual(TEXT("A live viewport draw restarts settling"),
		          Session->Poll(TEXT("smaller"))->GetNumberField(TEXT("renderedFrames")), 0.0);
		TestEqual(TEXT("The frame still completes after a restart"),
		          Session->RenderBlocking(Smaller)->GetStringField(TEXT("status")), FString(TEXT("captured")));
		TestEqual(TEXT("Clean offscreen session closes"), Session->Close()->GetStringField(TEXT("status")),
		          FString(TEXT("closed")));
		TestTrue(TEXT("Close releases the target"), Session->OffscreenTarget() == nullptr);
		Restored();
		Untouched();
	}
	for (const FString Mode : {TEXT("cancel"), TEXT("encoding"), TEXT("lease"), TEXT("shutdown"), TEXT("unpilot")})
	{
		auto Request = OffscreenRequest(World, TEXT("natural"));
		if (Mode == TEXT("lease"))
			Request->SetNumberField(TEXT("leaseMs"), 1000);
		TSharedPtr<FJsonObject> Error;
		auto Session = FUEShedCameraRenderSession::Open(Request, Error);
		if (!Session)
		{
			AddError(UEShedCameraJsonText(Error));
			return false;
		}
		Session->Start(UEShedRenderFrame(Session->Id(), TEXT("interrupted"), Pose, 1280, 720));
		Session->Tick(true);
		if (Mode == TEXT("encoding"))
		{
			// Close while the PNG may still be written; cleanup waits for the worker.
			for (int32 I = 0; I < 64 && !Session->IsClosed() &&
			                  Session->Poll(TEXT("interrupted"))->GetStringField(TEXT("phase")) != TEXT("capturing");
			     ++I)
				Session->Tick(true);
			Session->Close();
		}
		else if (Mode == TEXT("lease"))
		{
			FPlatformProcess::Sleep(1.05f);
			Session->Tick();
			TestEqual(TEXT("Lease expiry is explicit"),
			          Session->Poll(TEXT("interrupted"))->GetStringField(TEXT("code")),
			          FString(TEXT("lease_expired")));
		}
		else if (Mode == TEXT("shutdown"))
			FUEShedCameraRenderSession::Shutdown();
		else if (Mode == TEXT("unpilot"))
		{
			// The user unpilots mid-capture: the session fails without taking the viewport back, and
			// leaves none of its capture settings on it.
			Client->SetActorLock(nullptr);
			Session->Tick(true);
			TestEqual(TEXT("Unpilot is explicit"), Session->Poll(TEXT("interrupted"))->GetStringField(TEXT("code")),
			          FString(TEXT("world_changed")));
			Session->Close();
			TestEqual(TEXT("Unpilot: screen percentage untouched"), Client->GetPreviewScreenPercentage(),
			          BeforePercentage);
			TestEqual(TEXT("Unpilot: custom screen percentage untouched"), Client->IsPreviewingScreenPercentage(),
			          BeforePreviewing);
			TestEqual(TEXT("Unpilot: low DPI preview untouched"), Client->IsLowDPIPreview(), BeforeLowDPI);
			TestEqual(TEXT("Unpilot: realtime override released"), Client->IsRealtime(), BeforeRealtime);
			TestEqual(TEXT("Unpilot: input restored"), Client->bDisableInput, BeforeDisableInput);
			// The view itself stays as the user left it; put the fixture back for the next case.
			Client->DisableOverrideEngineShowFlags();
			Client->SetViewportType(BeforeViewportType);
			Client->SetGameView(BeforeGameView);
			Client->SetViewModes(BeforePerspMode, BeforeOrthoMode);
			Client->EngineShowFlags = BeforeShowFlags;
			Client->ExposureSettings = BeforeExposure;
			Client->bLockedCameraView = BeforeLockedCamera;
			Client->bEnableFading = BeforeEnableFading;
			Client->bDrawAxes = BeforeDrawAxes;
			Client->bDrawAxesGame = BeforeDrawAxesGame;
		}
		else
			Session->Close();
		TestTrue(*(Mode + TEXT(": interrupted owner is closed")), Session->IsClosed());
		TestTrue(*(Mode + TEXT(": interrupted owner releases the target")), Session->OffscreenTarget() == nullptr);
		Restored();
		Untouched();
	}
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedOffscreenScreenMessagesTest,
                                 "UEShed.Cameras.Rendering.OffscreenScreenMessages",
                                 EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

bool FUEShedOffscreenScreenMessagesTest::RunTest(const FString &Parameters)
{
	UWorld *World = GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
	auto *Client = GCurrentLevelEditingViewportClient;
	if (!World || !Client || !Client->Viewport || GEditor->PlayWorld || !GEngine)
	{
		AddError(TEXT("Open a rendering editor fixture without Play or Simulate."));
		return false;
	}
	// What the live viewport would paint over a frame: stats, and a large on-screen message.
	const bool BeforeStats = Client->ShouldShowStats();
	const bool BeforeMessages = GAreScreenMessagesEnabled;
	const bool BeforeEnabled = GEngine->bEnableOnScreenDebugMessages;
	const bool BeforeDisplay = GEngine->bEnableOnScreenDebugMessagesDisplay;
	const uint64 MessageKey = 0x5545536865644253ull;
	Client->SetShowStats(true);
	GAreScreenMessagesEnabled = true;
	GEngine->bEnableOnScreenDebugMessages = true;
	GEngine->bEnableOnScreenDebugMessagesDisplay = true;
	ON_SCOPE_EXIT {
		GEngine->RemoveOnScreenDebugMessage(MessageKey);
		Client->SetShowStats(BeforeStats);
		GAreScreenMessagesEnabled = BeforeMessages;
		GEngine->bEnableOnScreenDebugMessages = BeforeEnabled;
		GEngine->bEnableOnScreenDebugMessagesDisplay = BeforeDisplay;
	};
	struct FMessageProbe final : public FWorldSceneViewExtension
	{
		FMessageProbe(const FAutoRegister &AutoRegister, UWorld *InWorld, const FViewport *InLive)
		    : FWorldSceneViewExtension(AutoRegister, InWorld), Live(InLive) {}
		virtual void SetupView(FSceneViewFamily &Family, FSceneView &View) override
		{
			// Only the offscreen family: the live viewport may still draw between frames.
			if (Family.RenderTarget == Live)
				return;
			++Views;
			MessagesDuringDraw |= GAreScreenMessagesEnabled;
			OnScreenDebugFlag |= Family.EngineShowFlags.OnScreenDebug != 0;
		}
		const FViewport *Live;
		int32 Views = 0;
		bool MessagesDuringDraw = false, OnScreenDebugFlag = false;
	};
	auto Probe = FSceneViewExtensions::NewExtension<FMessageProbe>(World, Client->Viewport);
	auto Request = OffscreenRequest(World);
	// Observation turns anti-aliasing and post processing off, so two frames of one pose match.
	Request->GetObjectField(TEXT("policy"))->GetObjectField(TEXT("renderer"))->SetStringField(TEXT("profile"),
	                                                                                        TEXT("observation"));
	TSharedPtr<FJsonObject> Error;
	auto Session = FUEShedCameraRenderSession::Open(Request, Error);
	if (!Session)
	{
		AddError(UEShedCameraJsonText(Error));
		return false;
	}
	ON_SCOPE_EXIT { Session->Close(); };
	const auto Pose = UEShedCameraPose(FVector(1000, 1000, 900), FRotator(-30, -135, 0), 60, false);
	auto Capture = [&](const TCHAR *Operation, FImage &Out) {
		const auto Result = Session->RenderBlocking(UEShedRenderFrame(Session->Id(), Operation, Pose, 640, 360));
		if (Result->GetStringField(TEXT("status")) != TEXT("captured"))
		{
			AddError(UEShedCameraJsonText(Result));
			return false;
		}
		const FString Path = FPaths::Combine(FPaths::ProjectSavedDir(), TEXT("UEShed/CameraRenderStaging"),
		                                     Result->GetObjectField(TEXT("artifact"))->GetStringField(TEXT("relativePath")));
		if (!FImageUtils::LoadImage(*Path, Out))
			return false;
		Out.ChangeFormat(ERawImageFormat::BGRA8, EGammaSpace::sRGB);
		return true;
	};
	FImage Plain, WithMessage;
	if (!Capture(TEXT("plain"), Plain))
		return false;
	GEngine->AddOnScreenDebugMessage(MessageKey, 600.f, FColor::Magenta,
	                                 TEXT("UE SHED OFFSCREEN BLEED PROBE UE SHED OFFSCREEN BLEED PROBE"), true,
	                                 FVector2D(4, 4));
	TestTrue(TEXT("The probe message is queued"), GEngine->OnScreenDebugMessageExists(MessageKey));
	if (!Capture(TEXT("with-message"), WithMessage))
		return false;
	auto *Target = const_cast<FViewport *>(Session->OffscreenTarget());
	TestTrue(TEXT("The offscreen target exists"), Target != nullptr);
	TestTrue(TEXT("The offscreen target has no debug canvas"), Target && Target->GetDebugCanvas() == nullptr);
	TestTrue(TEXT("The offscreen view was drawn"), Probe->Views > 0);
	TestFalse(TEXT("Screen messages are off while the offscreen frame draws"), Probe->MessagesDuringDraw);
	TestFalse(TEXT("The on-screen debug show flag is off for the offscreen frame"), Probe->OnScreenDebugFlag);
	TestTrue(TEXT("Screen messages are back on after the draw"), GAreScreenMessagesEnabled);
	int64 Changed = 0;
	if (TestEqual(TEXT("Both frames are the same size"), WithMessage.RawData.Num(), Plain.RawData.Num()))
		for (int64 I = 0; I + 3 < Plain.RawData.Num(); I += 4)
		{
			int32 Difference = 0;
			for (int32 C = 0; C < 3; ++C)
				Difference = FMath::Max(Difference, FMath::Abs(int32(Plain.RawData[I + C]) - int32(WithMessage.RawData[I + C])));
			if (Difference > 40)
				++Changed;
		}
	AddInfo(FString::Printf(TEXT("Pixels changed by the queued message: %lld"), Changed));
	TestTrue(TEXT("The on-screen message does not paint into the offscreen frame"), Changed < 64);
	Session->Close();
	TestTrue(TEXT("Screen messages stay on after close"), GAreScreenMessagesEnabled);
	return true;
}

IMPLEMENT_SIMPLE_AUTOMATION_TEST(FUEShedCameraRenderContractTest, "UEShed.Cameras.Rendering.WireConformance",
								 EAutomationTestFlags::EditorContext | EAutomationTestFlags::EngineFilter)

bool FUEShedCameraRenderContractTest::RunTest(const FString &Parameters)
{
	FString Directory =
		Parameters.IsEmpty()
			? FPaths::ConvertRelativePathToFull(FPaths::Combine(
				  FPaths::ProjectDir(), TEXT("../../packages/protocol/contracts/cameras/render/v1/fixtures")))
			: Parameters;
	FParse::Value(FCommandLine::Get(), TEXT("UEShedCameraRenderContractFixtures="), Directory);
	TArray<FString> Files;
	IFileManager::Get().FindFiles(Files, *FPaths::Combine(Directory, TEXT("*.json")), true, false);
	if (Files.IsEmpty())
	{
		AddError(
			TEXT("Pass the camera render wire fixture directory or run in the repository fixture project."));
		return false;
	}
	for (const FString &File : Files)
	{
		FString Text;
		FFileHelper::LoadFileToString(Text, *FPaths::Combine(Directory, File));
		auto Input = UEShedCameraJson(Text);
		const bool Invalid = File.StartsWith(TEXT("invalid-"));
		if (File.Contains(TEXT("session-")))
		{
			auto Result = FUEShedCameraRenderSession::Preflight(Input);
			bool InvalidPolicy = false;
			for (const auto &Issue : Result->GetArrayField(TEXT("issues")))
				InvalidPolicy |= Issue->AsObject()->GetStringField(TEXT("code")) == TEXT("invalid_policy");
			TestEqual(*File, InvalidPolicy, Invalid);
		}
		else
		{
			TSharedPtr<FJsonObject> Error;
			auto Session = FUEShedCameraRenderSession::Open(
				UEShedLegacyRenderRequest(FGuid::NewGuid().ToString(EGuidFormats::Digits),
										  GEditor->GetEditorWorldContext().World(), false),
				Error);
			if (!Session)
			{
				AddError(UEShedCameraJsonText(Error));
				return false;
			}
			Input->SetStringField(TEXT("sessionId"), Session->Id());
			const auto Result = Session->Start(Input);
			TestEqual(*File, Result->GetStringField(TEXT("status")),
					  FString(Invalid ? TEXT("failed") : TEXT("running")));
			Session->Close();
		}
	}
	return true;
}
#endif
