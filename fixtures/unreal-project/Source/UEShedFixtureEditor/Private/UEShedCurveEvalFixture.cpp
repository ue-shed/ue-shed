#include "UEShedCurveEvalFixture.h"
#include "AssetRegistry/AssetRegistryModule.h"
#include "Curves/CurveFloat.h"
#include "Curves/CurveLinearColor.h"
#include "Curves/CurveVector.h"
#include "Dom/JsonObject.h"
#include "HAL/FileManager.h"
#include "Misc/EngineVersion.h"
#include "Misc/FileHelper.h"
#include "Misc/PackageName.h"
#include "Misc/Paths.h"
#include "Serialization/JsonSerializer.h"
#include "UObject/Package.h"
#include "UObject/SavePackage.h"

// CV_Eval covers the interpolation and extrapolation modes the CF/CV/CC native curves do not:
// oscillate, cycle with offset, constant and none, auto/user tangents, one-sided weights and an
// empty curve. Evidence samples every saved curve with FRichCurve::Eval in a fresh process.
namespace
{
constexpr const TCHAR* FixtureRoot = TEXT("/Game/Fixture/ParserNative/");

FKeyHandle Key(FRichCurve& Curve, float Time, float Value, ERichCurveInterpMode Interp)
{
	const FKeyHandle Handle = Curve.AddKey(Time, Value);
	Curve.GetKey(Handle).InterpMode = Interp;
	return Handle;
}

void Weighted(FRichCurve& Curve, FKeyHandle Handle, ERichCurveTangentWeightMode Mode, float Arrive, float Leave, float ArriveWeight, float LeaveWeight)
{
	FRichCurveKey& Value = Curve.GetKey(Handle);
	Value.TangentMode = RCTM_Break;
	Value.TangentWeightMode = Mode;
	Value.ArriveTangent = Arrive;
	Value.LeaveTangent = Leave;
	Value.ArriveTangentWeight = ArriveWeight;
	Value.LeaveTangentWeight = LeaveWeight;
}

TArray<float> SampleTimes()
{
	TArray<float> Times;
	for (int32 Step = -56; Step <= 112; ++Step) Times.Add(Step * 0.125f);
	for (float Extra : {-1.0f / 3.0f, 0.3f, 1.7f, 2.9999f, 3.0001f, 6.49f, 13.37f, -21.5f, 40.25f}) Times.Add(Extra);
	return Times;
}

TSharedRef<FJsonObject> Samples(const FString& Path, int32 Index, const FRichCurve& Curve)
{
	auto Result = MakeShared<FJsonObject>();
	Result->SetStringField(TEXT("asset"), Path);
	Result->SetNumberField(TEXT("curve"), Index);
	TArray<TSharedPtr<FJsonValue>> Values;
	for (float Time : SampleTimes())
	{
		TArray<TSharedPtr<FJsonValue>> Pair;
		Pair.Add(MakeShared<FJsonValueNumber>(Time));
		Pair.Add(MakeShared<FJsonValueNumber>(Curve.Eval(Time)));
		Values.Add(MakeShared<FJsonValueArray>(Pair));
	}
	Result->SetArrayField(TEXT("samples"), Values);
	return Result;
}
}

bool GenerateCurveEvalFixture()
{
	const FString Name = TEXT("CV_Eval");
	UPackage* Package = CreatePackage(*(FString(FixtureRoot) + Name));
	Package->FullyLoad();
	if (UCurveVector* Existing = FindObject<UCurveVector>(Package, *Name))
		Existing->Rename(nullptr, GetTransientPackage(), REN_DontCreateRedirectors | REN_NonTransactional);
	UCurveVector* Asset = NewObject<UCurveVector>(Package, *Name, RF_Public | RF_Standalone);
	FAssetRegistryModule::AssetCreated(Asset);

	FRichCurve& Mixed = Asset->FloatCurves[0];
	Mixed.Reset();
	Mixed.PreInfinityExtrap = RCCE_Oscillate;
	Mixed.PostInfinityExtrap = RCCE_CycleWithOffset;
	Key(Mixed, 0.0f, 1.0f, RCIM_Linear);
	Key(Mixed, 1.0f, 3.0f, RCIM_Cubic);
	const FKeyHandle User = Key(Mixed, 2.5f, -2.0f, RCIM_Cubic);
	Mixed.GetKey(User).TangentMode = RCTM_User;
	Mixed.GetKey(User).ArriveTangent = 0.5f;
	Mixed.GetKey(User).LeaveTangent = 0.5f;
	Weighted(Mixed, Key(Mixed, 3.0f, 4.0f, RCIM_Cubic), RCTWM_WeightedArrive, 2.0f, -1.0f, 0.8f, 0.0f);
	Key(Mixed, 4.0f, 0.0f, RCIM_Constant);
	Weighted(Mixed, Key(Mixed, 5.0f, 2.0f, RCIM_Cubic), RCTWM_WeightedLeave, -3.0f, 1.5f, 0.0f, 1.25f);
	Weighted(Mixed, Key(Mixed, 6.5f, 1.0f, RCIM_Cubic), RCTWM_WeightedBoth, 0.25f, 0.25f, 0.4f, 0.6f);
	Mixed.AutoSetTangents();

	FRichCurve& Held = Asset->FloatCurves[1];
	Held.Reset();
	Held.DefaultValue = -9.0f;
	Held.PreInfinityExtrap = RCCE_Constant;
	Held.PostInfinityExtrap = RCCE_None;
	Weighted(Held, Key(Held, -2.0f, -1.0f, RCIM_Cubic), RCTWM_WeightedBoth, 4.0f, 4.0f, 2.5f, 3.0f);
	Weighted(Held, Key(Held, 0.75f, 6.0f, RCIM_Cubic), RCTWM_WeightedBoth, -6.0f, 0.0f, 1.5f, 0.5f);
	Key(Held, 2.0f, 6.0f, RCIM_Linear);

	FRichCurve& Empty = Asset->FloatCurves[2];
	Empty.Reset();
	Empty.DefaultValue = 3.5f;

	Package->MarkPackageDirty();
	const FString Filename = FPackageName::LongPackageNameToFilename(Package->GetName(), FPackageName::GetAssetPackageExtension());
	FSavePackageArgs Args;
	Args.TopLevelFlags = RF_Public | RF_Standalone;
	Args.SaveFlags = SAVE_NoError;
	return UPackage::SavePackage(Package, Asset, *Filename, Args);
}

bool WriteCurveEvalEvidence(const FString& OutputDirectory)
{
	const auto* Float = LoadObject<UCurveFloat>(nullptr, *(FString(FixtureRoot) + TEXT("CF_Native.CF_Native")));
	const auto* Vector = LoadObject<UCurveVector>(nullptr, *(FString(FixtureRoot) + TEXT("CV_Native.CV_Native")));
	const auto* Color = LoadObject<UCurveLinearColor>(nullptr, *(FString(FixtureRoot) + TEXT("CC_Native.CC_Native")));
	const auto* Eval = LoadObject<UCurveVector>(nullptr, *(FString(FixtureRoot) + TEXT("CV_Eval.CV_Eval")));
	if (!Float || !Vector || !Color || !Eval) return false;
	auto RootValue = MakeShared<FJsonObject>();
	RootValue->SetStringField(TEXT("producer"), FString::Printf(TEXT("Unreal %s FRichCurve::Eval"), *FEngineVersion::Current().ToString()));
	TArray<TSharedPtr<FJsonValue>> Curves;
	Curves.Add(MakeShared<FJsonValueObject>(Samples(TEXT("CF_Native"), 0, Float->FloatCurve)));
	for (int32 Index = 0; Index < 3; ++Index)
		Curves.Add(MakeShared<FJsonValueObject>(Samples(TEXT("CV_Native"), Index, Vector->FloatCurves[Index])));
	for (int32 Index = 0; Index < 4; ++Index)
		Curves.Add(MakeShared<FJsonValueObject>(Samples(TEXT("CC_Native"), Index, Color->FloatCurves[Index])));
	for (int32 Index = 0; Index < 3; ++Index)
		Curves.Add(MakeShared<FJsonValueObject>(Samples(TEXT("CV_Eval"), Index, Eval->FloatCurves[Index])));
	RootValue->SetArrayField(TEXT("curves"), Curves);
	FString Json;
	if (!FJsonSerializer::Serialize(RootValue, TJsonWriterFactory<>::Create(&Json))) return false;
	IFileManager::Get().MakeDirectory(*OutputDirectory, true);
	return FFileHelper::SaveStringToFile(Json, *FPaths::Combine(OutputDirectory, TEXT("curve-samples.json")), FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM);
}
