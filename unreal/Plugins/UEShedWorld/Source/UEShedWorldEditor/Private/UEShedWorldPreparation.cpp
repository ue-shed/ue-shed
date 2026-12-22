#include "UEShedWorldPreparation.h"
#include "Containers/Ticker.h"
#include "DataLayer/DataLayerEditorSubsystem.h"
#include "Editor.h"
#include "Engine/Level.h"
#include "Engine/World.h"
#include "EngineUtils.h"
#include "Misc/App.h"
#include "Serialization/JsonReader.h"
#include "Serialization/JsonSerializer.h"
#include "Serialization/JsonWriter.h"
#include "UEShedWorldLibrary.h"
#include "UEShedWorldPreparationTest.h"
#include "WorldPartition/ActorDescContainerInstance.h"
#include "WorldPartition/DataLayer/DataLayerAsset.h"
#include "WorldPartition/DataLayer/DataLayerInstance.h"
#include "WorldPartition/DataLayer/DataLayerManager.h"
#include "WorldPartition/DataLayer/ExternalDataLayerInstance.h"
#include "WorldPartition/LoaderAdapter/LoaderAdapterActorList.h"
#include "WorldPartition/LoaderAdapter/LoaderAdapterShape.h"
#include "WorldPartition/WorldPartition.h"
#include "WorldPartition/WorldPartitionActorDescInstance.h"
#include "WorldPartition/WorldPartitionEditorLoaderAdapter.h"

#if WITH_DEV_AUTOMATION_TESTS
namespace UEShedWorldPreparationTest
{
TFunction<double()> Clock;
TFunction<void()> BeforeLoad;
} // namespace UEShedWorldPreparationTest
#endif

namespace
{
constexpr int32 MaximumActiveLeases = 128;
// Active leases reserve a recovery slot so release never needs new capacity.
constexpr int32 MaximumRecoverySlots = 4096;
constexpr double RetentionSeconds = 120;
constexpr int32 MaxInventory = 4000000;
constexpr int32 MaxDataLayersDescribed = 512;
constexpr double AsyncChunkTargetExtent = 100000.0;
constexpr int32 AsyncMaxGridAxis = 8;

double NowSeconds()
{
#if WITH_DEV_AUTOMATION_TESTS
	if (UEShedWorldPreparationTest::Clock)
		return UEShedWorldPreparationTest::Clock();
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
const FValues &Array(const FJson &O, const TCHAR *Key)
{
	static const FValues Empty;
	const FValues *Value = nullptr;
	return O && O->TryGetArrayField(Key, Value) ? *Value : Empty;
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
	double N;
	return O && O->TryGetNumberField(Key, N) && FMath::IsFinite(N) && N >= Min && N <= Max &&
		   (!Integer || FMath::FloorToDouble(N) == N);
}
bool Bool(const FJson &O, const TCHAR *Key)
{
	bool B;
	return O && O->TryGetBoolField(Key, B);
}
bool Vector(const FJson &O, bool Extent = false)
{
	if (!Fields(O, {TEXT("x"), TEXT("y"), TEXT("z")}))
		return false;
	for (const TCHAR *K : {TEXT("x"), TEXT("y"), TEXT("z")})
		if (!Number(O, K, Extent ? 0 : -DBL_MAX, Extent ? 1e7 : DBL_MAX, false))
			return false;
	return true;
}
FVector ReadVector(const FJson &O)
{
	return FVector(O->GetNumberField(TEXT("x")), O->GetNumberField(TEXT("y")),
				   O->GetNumberField(TEXT("z")));
}
FJson WriteVector(const FVector &V)
{
	auto O = Obj();
	O->SetNumberField(TEXT("x"), V.X);
	O->SetNumberField(TEXT("y"), V.Y);
	O->SetNumberField(TEXT("z"), V.Z);
	return O;
}
FJson WriteBox(const FBox &B)
{
	auto O = Obj();
	O->SetObjectField(TEXT("center"), WriteVector(B.GetCenter()));
	O->SetObjectField(TEXT("extent"), WriteVector(B.GetExtent()));
	return O;
}
FBox ReadBox(const FJson &O)
{
	const FVector Center = ReadVector(Child(O, TEXT("center"))),
				  Extent = ReadVector(Child(O, TEXT("extent")));
	return FBox(Center - Extent, Center + Extent);
}
bool ValidTargets(const FJson &O, int32 Minor)
{
	const FValues *Targets;
	if (!O || !O->TryGetArrayField(TEXT("targets"), Targets) || Targets->Num() > 64)
		return false;
	for (const auto &V : *Targets)
	{
		const FJson *Target;
		if (!V || !V->TryGetObject(Target))
			return false;
		const FString Kind = Str(*Target, TEXT("kind"));
		if (Kind == TEXT("region"))
		{
			auto R = Child(*Target, TEXT("region"));
			if (!Fields(*Target, {TEXT("kind"), TEXT("region")}) ||
				!Fields(R, {TEXT("center"), TEXT("extent")}) || !Vector(Child(R, TEXT("center"))) ||
				!Vector(Child(R, TEXT("extent")), true))
				return false;
			const FBox Box = ReadBox(R);
			if (Box.Min.ContainsNaN() || Box.Max.ContainsNaN() ||
				!FMath::IsFinite(Box.GetCenter().X) || !FMath::IsFinite(Box.GetCenter().Y) ||
				!FMath::IsFinite(Box.GetCenter().Z))
				return false;
		}
		else if (Kind == TEXT("actor"))
		{
			auto A = Child(*Target, TEXT("actor"));
			FGuid Guid;
			if (!Fields(*Target, {TEXT("kind"), TEXT("actor"), TEXT("contextExtent")}) ||
				!Fields(A, {TEXT("actorGuid"), TEXT("containerId")}) ||
				!Text(A, TEXT("actorGuid")) || !FGuid::Parse(Str(A, TEXT("actorGuid")), Guid) ||
				Guid.ToString(EGuidFormats::DigitsWithHyphensLower) != Str(A, TEXT("actorGuid")) ||
				!Text(A, TEXT("containerId")) ||
				!Vector(Child(*Target, TEXT("contextExtent")), true))
				return false;
		}
		else if (Minor >= 1 && Kind == TEXT("world_bounds"))
		{
			if (!Fields(*Target, {TEXT("kind")}))
				return false;
		}
		else
			return false;
	}
	return true;
}
bool ValidRequirements(const FJson &O, int32 Minor)
{
	const bool ValidKeys =
		Minor >= 1
			? Fields(O, {TEXT("world"), TEXT("targets"), TEXT("dataLayers"), TEXT("maximumActors")},
					 {TEXT("loaderMode"), TEXT("includeNestedContainers"), TEXT("detail"),
					  TEXT("persistence")})
			: Fields(O,
					 {TEXT("world"), TEXT("targets"), TEXT("dataLayers"), TEXT("maximumActors")});
	if (!ValidKeys || !ValidTargets(O, Minor) ||
		!Number(O, TEXT("maximumActors"), 1, Minor >= 1 ? MaxInventory : 100000))
		return false;
	auto W = Child(O, TEXT("world"));
	if (!Fields(W, {TEXT("worldId"), TEXT("mapPath"), TEXT("projectName"), TEXT("partitioned"),
					TEXT("streamingEnabled")}) ||
		!Identifier(W, TEXT("worldId")) || !Text(W, TEXT("mapPath")) ||
		!Text(W, TEXT("projectName")) || !Bool(W, TEXT("partitioned")) ||
		!Bool(W, TEXT("streamingEnabled")))
		return false;
	const FValues *Layers;
	if (!O->TryGetArrayField(TEXT("dataLayers"), Layers) || Layers->Num() > 64)
		return false;
	for (const auto &V : *Layers)
	{
		const FJson *L;
		if (!V || !V->TryGetObject(L) ||
			!Fields(*L, {TEXT("assetPath"), TEXT("loaded"), TEXT("visible")}) ||
			!Text(*L, TEXT("assetPath")) || !Bool(*L, TEXT("loaded")) || !Bool(*L, TEXT("visible")))
			return false;
	}
	if (Minor >= 1)
	{
		const FString Mode =
			O->HasField(TEXT("loaderMode")) ? Str(O, TEXT("loaderMode")) : TEXT("actor_list");
		if (Mode != TEXT("actor_list") && Mode != TEXT("spatial"))
			return false;
		if (O->HasField(TEXT("includeNestedContainers")) &&
			!Bool(O, TEXT("includeNestedContainers")))
			return false;
		const bool Nested = O->HasField(TEXT("includeNestedContainers")) &&
							O->GetBoolField(TEXT("includeNestedContainers"));
		if (Nested && Mode != TEXT("spatial"))
			return false;
		const FString Detail =
			O->HasField(TEXT("detail")) ? Str(O, TEXT("detail")) : TEXT("actors");
		if (Detail != TEXT("actors") && Detail != TEXT("summary"))
			return false;
		const FString Persistence =
			O->HasField(TEXT("persistence")) ? Str(O, TEXT("persistence")) : TEXT("lease");
		if (Persistence != TEXT("lease") && Persistence != TEXT("editor_region"))
			return false;
		if (Persistence == TEXT("editor_region") && Mode != TEXT("spatial"))
			return false;
	}
	return true;
}
FJson Fail(const FString &Code, const FString &Message)
{
	auto O = Obj();
	O->SetStringField(TEXT("status"), TEXT("failed"));
	O->SetStringField(TEXT("code"), Code);
	O->SetStringField(TEXT("message"), Message);
	O->SetStringField(
		TEXT("recovery"),
		TEXT("Inspect the requested world, actors, layers and existing lease before retrying."));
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
TWeakObjectPtr<UWorld> CurrentWorld;
FString CurrentWorldId;
UWorld *EditorWorld()
{
	return GEditor && !GEditor->PlayWorld ? GEditor->GetEditorWorldContext().World() : nullptr;
}
FJson WorldIdentity(UWorld *World)
{
	if (CurrentWorld.Get() != World)
	{
		CurrentWorld = World;
		CurrentWorldId = FGuid::NewGuid().ToString(EGuidFormats::DigitsWithHyphensLower);
	}
	auto O = Obj();
	O->SetStringField(TEXT("worldId"), CurrentWorldId);
	O->SetStringField(TEXT("mapPath"), World->GetOutermost()->GetName());
	O->SetStringField(TEXT("projectName"), FApp::GetProjectName());
	O->SetBoolField(TEXT("partitioned"), World->GetWorldPartition() != nullptr);
	O->SetBoolField(TEXT("streamingEnabled"),
					World->GetWorldPartition() &&
						World->GetWorldPartition()->IsStreamingEnabledInEditor());
	return O;
}
FBox ComputeEditorWorldBounds(UWorld *World)
{
	if (auto *WP = World->GetWorldPartition())
	{
		const FBox Bounds = WP->GetEditorWorldBounds();
		if (Bounds.IsValid && !Bounds.Min.ContainsNaN() && !Bounds.Max.ContainsNaN())
			return Bounds;
		return FBox(ForceInit);
	}
	FBox Combined(ForceInit);
	for (TActorIterator<AActor> It(World); It; ++It)
	{
		if (It->HasAnyFlags(RF_Transient))
			continue;
		const FBox ActorBounds = It->GetComponentsBoundingBox(true);
		if (ActorBounds.IsValid)
			Combined += ActorBounds;
	}
	return Combined;
}
FString ContainerId(const FWorldPartitionHandle &H)
{
	return H->GetContainerInstance()->GetContainerPackage().ToString() + TEXT(":") +
		   H->GetContainerInstance()->GetContainerID().ToString();
}
struct FActor
{
	FWorldPartitionHandle Handle;
	TWeakObjectPtr<AActor> Direct;
	bool Dependency = false;
	AActor *Loaded() const
	{
		return Handle.IsValid() ? Handle->GetActor(false) : Direct.Get();
	}
	FString Guid() const
	{
		return (Handle.IsValid()   ? Handle->GetGuid()
				: Direct.IsValid() ? Direct->GetActorGuid()
								   : FGuid())
			.ToString(EGuidFormats::DigitsWithHyphensLower);
	}
	FString Container() const
	{
		return Handle.IsValid() ? ContainerId(Handle) : TEXT("persistent");
	}
	FBox Bounds() const
	{
		return Handle.IsValid()	  ? Handle->GetEditorBounds()
			   : Direct.IsValid() ? Direct->GetComponentsBoundingBox(true)
								  : FBox(ForceInit);
	}
};
struct FLayer
{
	TWeakObjectPtr<UDataLayerInstance> Layer;
	bool Loaded, Visible, AppliedLoaded, AppliedVisible;
};
struct FSummaryCounts
{
	int32 TotalDescriptors = 0;
	int32 Loaded = 0;
	int32 Registered = 0;
	int32 Unloaded = 0;
	int32 NestedContainers = 0;
	int32 DataLayerBlocked = 0;
};
struct FLease
{
	FString Id;
	int32 ContractMinor = 0;
	bool SpatialMode = false;
	bool IncludeNestedContainers = false;
	bool SummaryDetail = false;
	bool PersistEditorRegion = false;
	bool AsyncExecution = false;
	bool Loading = false;
	int32 CompletedChunks = 0;
	int32 TotalChunks = 0;
	// Persistent-level actor count when async loading began; progress reports the growth since.
	int32 LoadingBaselineActors = 0;
	TArray<FBox> PendingChunks;
	FJson Requirements, World, Input, LastReplacement;
	TWeakObjectPtr<UWorld> WorldPtr;
	TArray<FActor> Actors;
	TArray<FBox> Regions;
	TArray<FLayer> Layers;
	TUniquePtr<FLoaderAdapterActorList> Loader;
	TArray<TUniquePtr<FLoaderAdapterShape>> ShapeLoaders;
	FValues Issues;
	int32 Revision = 0;
	double Touched = NowSeconds(), LeaseSeconds = 120, ClosedAt = 0;
	bool Closed = false;
};
TMap<FString, TSharedPtr<FLease>> Leases;
FTSTicker::FDelegateHandle TickHandle;
FDelegateHandle WorldHandle, PIEHandle;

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
					TEXT("All 128 active lease slots are in use. Release an active lease before "
						 "acquiring another."));
	if (Leases.Num() >= MaximumRecoverySlots)
		return Fail(TEXT("retention_budget_exceeded"),
					FString::Printf(
						TEXT("All 4096 recovery slots are reserved or retained. Retry in at least "
							 "%.0f seconds; existing leases can still poll, replace and release."),
						FMath::Max(1.0, FMath::CeilToDouble(EarliestExpiry - NowSeconds()) + 1.0)));
	return nullptr;
}

bool IsDataLayerBlocked(const FWorldPartitionHandle &Handle, const UDataLayerManager *Manager)
{
	if (!Handle.IsValid() || !Manager)
		return false;
	const FDataLayerInstanceNames &Names = Handle->GetDataLayerInstanceNames();
	if (Names.IsEmpty())
		return false;
	const TArray<const UDataLayerInstance *> Instances =
		Manager->GetDataLayerInstances(Names.ToArray());
	if (Instances.IsEmpty())
		return false;
	bool bHasExternal = false, bExternalLoaded = false;
	bool bHasRegular = false, bRegularLoaded = false;
	for (const UDataLayerInstance *Instance : Instances)
	{
		if (!Instance)
			continue;
		if (Instance->IsA<UExternalDataLayerInstance>())
		{
			bHasExternal = true;
			bExternalLoaded |= Instance->IsEffectiveLoadedInEditor();
		}
		else
		{
			bHasRegular = true;
			bRegularLoaded |= Instance->IsEffectiveLoadedInEditor();
		}
	}
	if (bHasExternal && !bExternalLoaded)
		return true;
	if (bHasRegular && !bRegularLoaded)
		return true;
	return false;
}

// Data Layers this lease explicitly asked to be loaded. Only an actor in one of these is expected
// to load; an actor held back by any other unloaded layer is intentionally absent.
TSet<const UDataLayerInstance *> RequestedLoadedLayers(const FLease &Lease)
{
	TSet<const UDataLayerInstance *> Requested;
	for (const auto &L : Lease.Layers)
		if (L.AppliedLoaded && L.Layer.IsValid())
			Requested.Add(L.Layer.Get());
	return Requested;
}

bool UsesRequestedLayer(const FWorldPartitionHandle &Handle, const UDataLayerManager *Manager,
						const TSet<const UDataLayerInstance *> &Requested)
{
	if (Requested.IsEmpty() || !Handle.IsValid() || !Manager)
		return false;
	const FDataLayerInstanceNames &Names = Handle->GetDataLayerInstanceNames();
	if (Names.IsEmpty())
		return false;
	for (const UDataLayerInstance *Instance : Manager->GetDataLayerInstances(Names.ToArray()))
		if (Instance && Requested.Contains(Instance))
			return true;
	return false;
}

int32 PersistentLevelActorCount(const UWorld *World)
{
	return World && World->PersistentLevel ? World->PersistentLevel->Actors.Num() : 0;
}

void LoadShapeBox(FLease &Lease, const FBox &Box, bool bPersistent)
{
	UWorld *World = Lease.WorldPtr.Get();
	UWorldPartition *WP = World ? World->GetWorldPartition() : nullptr;
	if (!WP || !Box.IsValid)
		return;
	if (bPersistent)
	{
		UWorldPartitionEditorLoaderAdapter *EditorAdapter =
			WP->CreateEditorLoaderAdapter<FLoaderAdapterShape>(
				World, Box, TEXT("UE Shed Prepared Region"));
		if (EditorAdapter && EditorAdapter->GetLoaderAdapter())
		{
			EditorAdapter->GetLoaderAdapter()->SetUserCreated(true);
			EditorAdapter->GetLoaderAdapter()->Load();
		}
		return;
	}
	auto Adapter = MakeUnique<FLoaderAdapterShape>(World, Box, TEXT("UE Shed Lease Region"));
	Adapter->Load();
	Lease.ShapeLoaders.Add(MoveTemp(Adapter));
}

void BuildChunksForBox(const FBox &Box, TArray<FBox> &OutChunks)
{
	if (!Box.IsValid)
		return;
	const FVector Size = Box.GetSize();
	const int32 Nx = FMath::Clamp(
		static_cast<int32>(FMath::CeilToDouble(Size.X / AsyncChunkTargetExtent)), 1,
		AsyncMaxGridAxis);
	const int32 Ny = FMath::Clamp(
		static_cast<int32>(FMath::CeilToDouble(Size.Y / AsyncChunkTargetExtent)), 1,
		AsyncMaxGridAxis);
	const double StepX = Size.X / Nx;
	const double StepY = Size.Y / Ny;
	for (int32 Iy = 0; Iy < Ny; ++Iy)
		for (int32 Ix = 0; Ix < Nx; ++Ix)
		{
			const double MinX = Box.Min.X + Ix * StepX;
			const double MaxX = Ix + 1 == Nx ? Box.Max.X : Box.Min.X + (Ix + 1) * StepX;
			const double MinY = Box.Min.Y + Iy * StepY;
			const double MaxY = Iy + 1 == Ny ? Box.Max.Y : Box.Min.Y + (Iy + 1) * StepY;
			OutChunks.Add(FBox(FVector(MinX, MinY, Box.Min.Z), FVector(MaxX, MaxY, Box.Max.Z)));
		}
}

void StepAsyncLoads()
{
	for (auto &Pair : Leases)
	{
		auto &L = *Pair.Value;
		if (L.Closed || !L.Loading || !L.WorldPtr.IsValid())
			continue;
		if (L.CompletedChunks < L.PendingChunks.Num())
		{
			// Chunks are always lease-owned temporaries; a persistent editor region is created once
			// per requested region when the last chunk completes.
			LoadShapeBox(L, L.PendingChunks[L.CompletedChunks], false);
			++L.CompletedChunks;
			L.Touched = NowSeconds();
		}
		if (L.CompletedChunks >= L.PendingChunks.Num())
		{
			if (L.PersistEditorRegion)
			{
				// Reference the actors through the persistent regions first, then drop the chunk
				// references, so nothing unloads in between.
				for (const FBox &Region : L.Regions)
					LoadShapeBox(L, Region, true);
				for (auto &Shape : L.ShapeLoaders)
					if (Shape)
						Shape->Unload();
				L.ShapeLoaders.Reset();
			}
			L.PendingChunks.Reset();
			L.Loading = false;
			L.Touched = NowSeconds();
		}
	}
}

FJson WriteSummary(const FSummaryCounts &S)
{
	auto O = Obj();
	O->SetNumberField(TEXT("totalDescriptors"), S.TotalDescriptors);
	O->SetNumberField(TEXT("loaded"), S.Loaded);
	O->SetNumberField(TEXT("registered"), S.Registered);
	O->SetNumberField(TEXT("unloaded"), S.Unloaded);
	O->SetNumberField(TEXT("nestedContainers"), S.NestedContainers);
	O->SetNumberField(TEXT("dataLayerBlocked"), S.DataLayerBlocked);
	return O;
}

FJson Snapshot(FLease &Lease, bool Planned = false)
{
	FValues Actors, Issues = Lease.Issues, Regions;
	FSummaryCounts Summary;
	int32 LoadedActorsProgress = 0;
	if (!Lease.Closed && Lease.Loading)
	{
		// Async loading is polled often. Report chunk progress only; the descriptor, Data Layer
		// and registration verification runs once, after the last chunk.
		LoadedActorsProgress = FMath::Max(
			0, PersistentLevelActorCount(Lease.WorldPtr.Get()) - Lease.LoadingBaselineActors);
	}
	else if (!Lease.Closed)
	{
		UWorld *World = Lease.WorldPtr.Get();
		const UDataLayerManager *LayerManager =
			World ? UDataLayerManager::GetDataLayerManager(World) : nullptr;
		const TSet<const UDataLayerInstance *> RequestedLayers = RequestedLoadedLayers(Lease);
		if (Lease.SpatialMode && Lease.SummaryDetail)
		{
			if (auto *WP = World ? World->GetWorldPartition() : nullptr)
			{
				for (FActorDescContainerInstanceCollection::TIterator<> It(WP); It; ++It)
				{
					if (!It->IsEditorRelevant())
						continue;
					const FBox Bounds = It->GetEditorBounds();
					bool Matches = false;
					for (const FBox &R : Lease.Regions)
						if (Bounds.IsValid && Bounds.Intersect(R))
						{
							Matches = true;
							break;
						}
					if (!Matches)
						continue;
					FWorldPartitionHandle Handle(It->GetContainerInstance(), It->GetGuid());
					++Summary.TotalDescriptors;
					if (Handle.IsValid() && Handle->IsChildContainerInstance())
						++Summary.NestedContainers;
					AActor *Loaded = Handle.IsValid() ? Handle->GetActor(false) : nullptr;
					if (Loaded)
					{
						++Summary.Loaded;
						if (Loaded->HasActorRegisteredAllComponents())
							++Summary.Registered;
						else
							Issue(Issues, TEXT("actor_unregistered"),
								  Handle->GetGuid().ToString(EGuidFormats::DigitsWithHyphensLower),
								  TEXT("Actor components are not registered."));
					}
					else
					{
						++Summary.Unloaded;
						const bool BlockedByLayer = IsDataLayerBlocked(Handle, LayerManager);
						if (BlockedByLayer)
							++Summary.DataLayerBlocked;
						// An area request does not ask for actors held back by unrequested
						// Data Layers; only a layer the lease asked to load makes them required.
						const bool Required =
							!BlockedByLayer ||
							UsesRequestedLayer(Handle, LayerManager, RequestedLayers);
						if (Required && !Planned)
							Issue(Issues, TEXT("actor_unloaded"),
								  Handle.IsValid()
									  ? Handle->GetGuid().ToString(
											EGuidFormats::DigitsWithHyphensLower)
									  : TEXT("unknown"),
								  Handle.IsValid() && !Handle->GetUnloadedReason().IsEmpty()
									  ? Handle->GetUnloadedReason().ToString()
									  : TEXT("The requested actor is not loaded."));
					}
				}
			}
			else if (World)
			{
				for (TActorIterator<AActor> It(World); It; ++It)
				{
					if (It->HasAnyFlags(RF_Transient))
						continue;
					const FBox Bounds = It->GetComponentsBoundingBox(true);
					bool Matches = false;
					for (const FBox &R : Lease.Regions)
						if (Bounds.IsValid && Bounds.Intersect(R))
						{
							Matches = true;
							break;
						}
					if (!Matches)
						continue;
					++Summary.TotalDescriptors;
					++Summary.Loaded;
					if (It->HasActorRegisteredAllComponents())
						++Summary.Registered;
				}
			}
		}
		else
		{
			for (const auto &A : Lease.Actors)
			{
				auto *Loaded = A.Loaded();
				const FBox Bounds = A.Bounds();
				++Summary.TotalDescriptors;
				if (A.Handle.IsValid() && A.Handle->IsChildContainerInstance())
					++Summary.NestedContainers;
				if (Loaded)
				{
					++Summary.Loaded;
					if (Loaded->HasActorRegisteredAllComponents())
						++Summary.Registered;
				}
				bool Required = true;
				if (!Loaded)
				{
					++Summary.Unloaded;
					if (IsDataLayerBlocked(A.Handle, LayerManager))
					{
						++Summary.DataLayerBlocked;
						// Spatial selections are areas: see the summary branch above.
						Required = !Lease.SpatialMode ||
								   UsesRequestedLayer(A.Handle, LayerManager, RequestedLayers);
					}
				}
				if (!Lease.SummaryDetail)
				{
					auto O = Obj();
					O->SetStringField(TEXT("actorGuid"), A.Guid());
					O->SetStringField(TEXT("containerId"), A.Container());
					O->SetStringField(TEXT("label"), A.Handle.IsValid()
														 ? A.Handle->GetActorLabel().ToString()
													 : Loaded ? Loaded->GetActorLabel()
															  : TEXT(""));
					const UClass *Class = A.Handle.IsValid() ? A.Handle->GetActorNativeClass()
										  : Loaded			 ? Loaded->GetClass()
															 : nullptr;
					O->SetStringField(TEXT("classPath"),
									  Class ? Class->GetPathName() : TEXT("unknown"));
					if (Bounds.IsValid)
						O->SetObjectField(TEXT("region"), WriteBox(Bounds));
					else
						O->SetField(TEXT("region"), MakeShared<FJsonValueNull>());
					O->SetBoolField(TEXT("spatiallyLoaded"),
									A.Handle.IsValid() && A.Handle->GetIsSpatiallyLoaded());
					O->SetBoolField(TEXT("loaded"), Loaded != nullptr);
					O->SetBoolField(TEXT("registered"),
									Loaded && Loaded->HasActorRegisteredAllComponents());
					O->SetBoolField(TEXT("visible"),
									Loaded && !Loaded->IsHiddenEd() && !Loaded->IsHidden());
					O->SetBoolField(TEXT("dependency"), A.Dependency);
					Actors.Add(MakeShared<FJsonValueObject>(O));
				}
				if (!Loaded)
				{
					if (Required)
						Issue(Issues, TEXT("actor_unloaded"), A.Guid(),
							  A.Handle.IsValid() && !A.Handle->GetUnloadedReason().IsEmpty()
								  ? A.Handle->GetUnloadedReason().ToString()
								  : TEXT("The requested actor is not loaded."));
				}
				else if (!Loaded->HasActorRegisteredAllComponents())
					Issue(Issues, TEXT("actor_unregistered"), A.Guid(),
						  TEXT("Actor components are not registered."));
			}
		}
		for (const auto &L : Lease.Layers)
			if (!L.Layer.IsValid() || L.Layer->IsEffectiveLoadedInEditor() != L.AppliedLoaded ||
				L.Layer->IsEffectiveVisible() != L.AppliedVisible)
				Issue(Issues, TEXT("layer_blocked"),
					  L.Layer.IsValid() ? L.Layer->GetPathName() : TEXT("removed"),
					  TEXT("The required effective Data Layer state is unavailable."));
	}
	for (const auto &R : Lease.Regions)
		Regions.Add(MakeShared<FJsonValueObject>(WriteBox(R)));
	auto O = Obj();
	O->SetStringField(TEXT("status"), Lease.Closed		 ? TEXT("released")
									  : Planned			 ? TEXT("planned")
									  : Lease.Loading	 ? TEXT("loading")
									  : Issues.IsEmpty() ? TEXT("ready")
														 : TEXT("blocked"));
	O->SetObjectField(TEXT("world"), Lease.World);
	O->SetStringField(TEXT("leaseId"), Lease.Id);
	O->SetNumberField(TEXT("revision"), Lease.Revision);
	O->SetArrayField(TEXT("regions"), Regions);
	O->SetArrayField(TEXT("actors"), Actors);
	O->SetArrayField(TEXT("issues"), Issues);
	O->SetStringField(TEXT("renderReadiness"), TEXT("not_assessed"));
	if (Lease.ContractMinor >= 1)
	{
		O->SetObjectField(TEXT("summary"), WriteSummary(Summary));
		if (Lease.TotalChunks > 0)
		{
			auto P = Obj();
			P->SetNumberField(TEXT("completedChunks"), Lease.CompletedChunks);
			P->SetNumberField(TEXT("totalChunks"), Lease.TotalChunks);
			P->SetNumberField(TEXT("loadedActors"),
							  Lease.Loading ? LoadedActorsProgress : Summary.Loaded);
			O->SetObjectField(TEXT("progress"), P);
		}
	}
	return O;
}
FJson RenewedSnapshot(FLease &Lease)
{
	auto Result = Snapshot(Lease);
	// Selection, synchronous loading and evidence construction do not consume the
	// caller's renewal window. A short lease is still usable when loading was slow.
	Lease.Touched = NowSeconds();
	return Result;
}
void UnloadOwnedLoaders(FLease &Lease)
{
	Lease.PendingChunks.Reset();
	Lease.Loading = false;
	if (Lease.Loader && Lease.WorldPtr.IsValid())
		Lease.Loader->Unload();
	Lease.Loader.Reset();
	if (Lease.WorldPtr.IsValid())
	{
		for (auto &Shape : Lease.ShapeLoaders)
			if (Shape)
				Shape->Unload();
	}
	Lease.ShapeLoaders.Reset();
}
bool Close(FLease &Lease)
{
	if (Lease.Closed)
		return Lease.Issues.IsEmpty();
	UnloadOwnedLoaders(Lease);
	Lease.Actors.Reset();
	auto *Subsystem = GEditor ? GEditor->GetEditorSubsystem<UDataLayerEditorSubsystem>() : nullptr;
	for (auto &L : Lease.Layers)
	{
		if (!L.Layer.IsValid() || !Subsystem)
		{
			Issue(Lease.Issues, TEXT("restoration_conflict"), Lease.Id,
				  TEXT("The owned Data Layer is no longer available."));
			continue;
		}
		if (L.Layer->IsLoadedInEditor() != L.AppliedLoaded ||
			L.Layer->IsVisible() != L.AppliedVisible)
		{
			Issue(Lease.Issues, TEXT("restoration_conflict"), L.Layer->GetPathName(),
				  TEXT("Data Layer changed outside this lease; preserved that change."));
			continue;
		}
		Subsystem->SetDataLayerIsLoadedInEditor(L.Layer.Get(), L.Loaded, false);
		Subsystem->SetDataLayerVisibility(L.Layer.Get(), L.Visible);
		if (L.Layer->IsLoadedInEditor() != L.Loaded || L.Layer->IsVisible() != L.Visible)
			Issue(Lease.Issues, TEXT("restoration_conflict"), L.Layer->GetPathName(),
				  TEXT("The editor did not restore the original layer state."));
	}
	Lease.Layers.Reset();
	Lease.Closed = true;
	Lease.ClosedAt = NowSeconds();
	Lease.Requirements.Reset();
	Lease.LastReplacement.Reset();
	return Lease.Issues.IsEmpty();
}
FJson Select(FLease &Lease)
{
	UWorld *World = Lease.WorldPtr.Get();
	const int32 Budget = Lease.Requirements->GetIntegerField(TEXT("maximumActors"));
	TArray<FActor> Inventory;
	if (auto *WP = World->GetWorldPartition())
	{
		for (FActorDescContainerInstanceCollection::TIterator<> It(WP); It; ++It)
		{
			if (!It->IsEditorRelevant())
				continue;
			FActor A;
			A.Handle = FWorldPartitionHandle(It->GetContainerInstance(), It->GetGuid());
			Inventory.Add(MoveTemp(A));
			if (Inventory.Num() > MaxInventory)
				return Fail(TEXT("budget_exceeded"),
							TEXT("The world has more than 4,000,000 actor descriptors, the native "
								 "scan limit."));
		}
	}
	else
		for (TActorIterator<AActor> It(World); It; ++It)
		{
			if (It->HasAnyFlags(RF_Transient))
				continue;
			FActor A;
			A.Direct = *It;
			Inventory.Add(MoveTemp(A));
			if (Inventory.Num() > MaxInventory)
				return Fail(TEXT("budget_exceeded"),
							TEXT("The world has more than 4,000,000 loaded actors, the native scan "
								 "limit."));
		}
	TSet<FString> Selected;
	auto Add = [&](const FActor &A, bool Dependency) {
		const FString Key = A.Container() + TEXT(":") + A.Guid();
		if (!Selected.Contains(Key))
		{
			Selected.Add(Key);
			FActor Copy = A;
			Copy.Dependency = Dependency;
			Lease.Actors.Add(MoveTemp(Copy));
		}
	};
	for (const auto &V : Array(Lease.Requirements, TEXT("targets")))
	{
		auto T = V->AsObject();
		const FString Kind = Str(T, TEXT("kind"));
		FBox B(ForceInit);
		if (Kind == TEXT("region"))
			B = ReadBox(Child(T, TEXT("region")));
		else if (Kind == TEXT("world_bounds"))
		{
			B = ComputeEditorWorldBounds(World);
			if (!B.IsValid)
			{
				if (World->GetWorldPartition())
					B = FBox(FVector(-HALF_WORLD_MAX), FVector(HALF_WORLD_MAX));
				else
					continue;
			}
		}
		else
		{
			auto Identity = Child(T, TEXT("actor"));
			FGuid Guid;
			FGuid::Parse(Str(Identity, TEXT("actorGuid")), Guid);
			const FString Canonical = Guid.ToString(EGuidFormats::DigitsWithHyphensLower);
			const FActor *Actor = Inventory.FindByPredicate([&](const FActor &A) {
				return A.Guid() == Canonical && A.Container() == Str(Identity, TEXT("containerId"));
			});
			if (!Actor)
				return Fail(
					TEXT("actor_missing"),
					TEXT("The actor instance is absent from the supported editor inventory."));
			if (!Lease.SpatialMode || !Lease.SummaryDetail)
				Add(*Actor, false);
			B = Actor->Bounds();
			if (!B.IsValid)
				return Fail(TEXT("bounds_unavailable"),
							TEXT("Actor context requires valid actor bounds."));
			B = B.ExpandBy(ReadVector(Child(T, TEXT("contextExtent"))));
			if (B.GetExtent().GetMax() > 1e7)
				return Fail(TEXT("budget_exceeded"),
							TEXT("Actor context exceeds the region extent limit."));
		}
		Lease.Regions.Add(B);
	}
	if (Lease.SpatialMode)
	{
		int32 Count = 0;
		for (const FActor &A : Inventory)
		{
			bool Matches = false;
			for (const FBox &B : Lease.Regions)
				if (A.Bounds().IsValid && A.Bounds().Intersect(B))
				{
					Matches = true;
					break;
				}
			if (!Matches)
				continue;
			++Count;
			if (Count > Budget)
				return Fail(TEXT("budget_exceeded"),
							TEXT("Intersecting descriptor count exceeds maximumActors before "
								 "loading."));
			if (!Lease.IncludeNestedContainers && A.Handle.IsValid() &&
				A.Handle->IsChildContainerInstance())
				return Fail(TEXT("container_unavailable"),
							TEXT("Nested actor containers require includeNestedContainers in "
								 "spatial mode; no partial area was loaded."));
			if (!Lease.SummaryDetail)
			{
				if (Count > 100000)
					return Fail(TEXT("budget_exceeded"),
								TEXT("Detailed actor snapshots support at most 100,000 actors. "
									 "Use detail: \"summary\" for larger spatial selections."));
				Add(A, false);
			}
		}
		return nullptr;
	}
	for (const FActor &A : Inventory)
		for (const FBox &B : Lease.Regions)
			if (A.Bounds().IsValid && A.Bounds().Intersect(B))
			{
				Add(A, false);
				break;
			}
	for (int32 I = 0; I < Lease.Actors.Num(); ++I)
	{
		if (Lease.Actors.Num() > Budget)
			return Fail(TEXT("budget_exceeded"),
						TEXT("Actor and dependency count exceeds maximumActors before loading."));
		// Copy before Add can reallocate the selected array.
		FWorldPartitionHandle Handle = Lease.Actors[I].Handle;
		if (!Handle.IsValid())
			continue;
		if (Handle->IsChildContainerInstance())
			return Fail(TEXT("container_unavailable"),
						TEXT("Nested actor containers require a future preparation capability; no "
							 "partial area was loaded."));
		for (const FGuid &Reference : Handle->GetReferences())
		{
			FActor A;
			A.Handle = FWorldPartitionHandle(Handle->GetContainerInstance(), Reference);
			if (!A.Handle.IsValid())
				return Fail(TEXT("actor_missing"),
							TEXT("A required actor dependency has no descriptor."));
			Add(A, true);
		}
	}
	if (!Lease.SummaryDetail && Lease.Actors.Num() > 100000)
		return Fail(TEXT("budget_exceeded"),
					TEXT("Detailed actor snapshots support at most 100,000 actors."));
	// Unreal stores a recursive reference map for every root. Bound that expansion as well as
	// unique actors, and reject graphs deeper than the native recursive loader can safely visit.
	int32 ReferenceCount = 0, EdgeCount = 0;
	for (const auto &Root : Lease.Actors)
	{
		if (Root.Dependency || !Root.Handle.IsValid())
			continue;
		TSet<FGuid> Visited;
		TArray<TPair<FWorldPartitionHandle, int32>> Pending;
		Pending.Emplace(Root.Handle, 0);
		while (!Pending.IsEmpty())
		{
			auto Entry = Pending.Pop();
			if (Visited.Contains(Entry.Key->GetGuid()))
				continue;
			Visited.Add(Entry.Key->GetGuid());
			if (++ReferenceCount > 100000 || Entry.Value > 512)
				return Fail(TEXT("dependency_budget_exceeded"),
							TEXT("Native recursive reference storage or depth exceeds the "
								 "preparation limit."));
			const auto &References = Entry.Key->GetReferences();
			for (int32 J = References.Num() - 1; J >= 0; --J)
			{
				if (++EdgeCount > 250000)
					return Fail(TEXT("dependency_budget_exceeded"),
								TEXT("Dependency graph traversal exceeds the preparation limit."));
				FWorldPartitionHandle Reference(Entry.Key->GetContainerInstance(), References[J]);
				if (Reference.IsValid())
					Pending.Emplace(MoveTemp(Reference), Entry.Value + 1);
			}
		}
	}
	return nullptr;
}
FJson ApplyLayers(FLease &Lease, bool Planned = false)
{
	auto *Manager = UDataLayerManager::GetDataLayerManager(Lease.WorldPtr.Get());
	auto *Subsystem = GEditor->GetEditorSubsystem<UDataLayerEditorSubsystem>();
	TSet<UDataLayerInstance *> Seen;
	for (const auto &V : Array(Lease.Requirements, TEXT("dataLayers")))
	{
		auto L = V->AsObject();
		UDataLayerInstance *Found = nullptr;
		if (Manager)
			Manager->ForEachDataLayerInstance([&](UDataLayerInstance *Candidate) {
				if (Candidate->GetAsset() &&
					Candidate->GetAsset()->GetPathName() == Str(L, TEXT("assetPath")))
					Found = Candidate;
				return true;
			});
		if (!Found || !Subsystem)
			return Fail(TEXT("layer_missing"),
						TEXT("The requested Data Layer asset has no instance in this world."));
		if (Seen.Contains(Found))
			return Fail(TEXT("layer_conflict"), TEXT("A Data Layer was requested more than once."));
		Seen.Add(Found);
		for (const auto &Pair : Leases)
			if (!Pair.Value->Closed && Pair.Value->Id != Lease.Id)
				if (!Pair.Value->Layers.IsEmpty())
					return Fail(
						TEXT("layer_conflict"),
						TEXT(
							"Another world preparation lease owns Data Layer state. Layer-changing "
							"leases are serialized to protect hierarchy restoration."));
	}
	if (Planned)
		return nullptr;
	for (const auto &V : Array(Lease.Requirements, TEXT("dataLayers")))
	{
		auto L = V->AsObject();
		for (auto *Found : Seen)
			if (Found->GetAsset()->GetPathName() == Str(L, TEXT("assetPath")))
			{
				Lease.Layers.Add({Found, Found->IsLoadedInEditor(), Found->IsVisible(),
								  L->GetBoolField(TEXT("loaded")),
								  L->GetBoolField(TEXT("visible"))});
				Subsystem->SetDataLayerIsLoadedInEditor(Found, L->GetBoolField(TEXT("loaded")),
														false);
				Subsystem->SetDataLayerVisibility(Found, L->GetBoolField(TEXT("visible")));
			}
	}
	return nullptr;
}
void Load(FLease &Lease)
{
#if WITH_DEV_AUTOMATION_TESTS
	if (UEShedWorldPreparationTest::BeforeLoad)
		UEShedWorldPreparationTest::BeforeLoad();
#endif
	if (!Lease.WorldPtr->GetWorldPartition())
		return;
	if (Lease.SpatialMode)
	{
		if (Lease.AsyncExecution)
		{
			Lease.PendingChunks.Reset();
			for (const FBox &Box : Lease.Regions)
				BuildChunksForBox(Box, Lease.PendingChunks);
			Lease.CompletedChunks = 0;
			Lease.TotalChunks = Lease.PendingChunks.Num();
			Lease.Loading = Lease.TotalChunks > 0;
			Lease.LoadingBaselineActors = PersistentLevelActorCount(Lease.WorldPtr.Get());
			return;
		}
		Lease.CompletedChunks = 0;
		Lease.TotalChunks = 0;
		Lease.Loading = false;
		for (const FBox &Box : Lease.Regions)
			LoadShapeBox(Lease, Box, Lease.PersistEditorRegion);
		return;
	}
	TArray<FWorldPartitionHandle> Handles;
	for (const auto &A : Lease.Actors)
		if (!A.Dependency && A.Handle.IsValid())
			Handles.Add(A.Handle);
	Lease.Loader = MakeUnique<FLoaderAdapterActorList>(Lease.WorldPtr.Get());
	Lease.Loader->AddActors(Handles);
}
void ConfigureLeaseOptions(FLease &Lease, const FJson &Requirements, int32 Minor,
						   const FJson &Request)
{
	Lease.ContractMinor = Minor;
	Lease.SpatialMode = Minor >= 1 && Requirements->HasField(TEXT("loaderMode")) &&
						Str(Requirements, TEXT("loaderMode")) == TEXT("spatial");
	Lease.IncludeNestedContainers =
		Minor >= 1 && Requirements->HasField(TEXT("includeNestedContainers")) &&
		Requirements->GetBoolField(TEXT("includeNestedContainers"));
	Lease.SummaryDetail = Minor >= 1 && Requirements->HasField(TEXT("detail")) &&
						  Str(Requirements, TEXT("detail")) == TEXT("summary");
	Lease.PersistEditorRegion = Minor >= 1 && Requirements->HasField(TEXT("persistence")) &&
								Str(Requirements, TEXT("persistence")) == TEXT("editor_region");
	Lease.AsyncExecution = Minor >= 1 && Request && Request->HasField(TEXT("execution")) &&
						   Str(Request, TEXT("execution")) == TEXT("async");
}
void Sweep()
{
	const double Now = NowSeconds();
	for (auto It = Leases.CreateIterator(); It; ++It)
	{
		auto &L = *It.Value();
		if (!L.Closed && (Now - L.Touched > L.LeaseSeconds || !L.WorldPtr.IsValid() ||
						  L.WorldPtr.Get() != EditorWorld()))
			Close(L);
		if (!L.Closed && (L.WorldPtr->GetOutermost()->GetName() != Str(L.World, TEXT("mapPath")) ||
						  (L.WorldPtr->GetWorldPartition() &&
						   L.WorldPtr->GetWorldPartition()->IsStreamingEnabledInEditor()) !=
							  L.World->GetBoolField(TEXT("streamingEnabled"))))
			Close(L);
		if (L.Closed && Now - L.ClosedAt > RetentionSeconds)
			It.RemoveCurrent();
	}
}
} // namespace

#if WITH_DEV_AUTOMATION_TESTS
void UEShedWorldPreparationTest::StepAsync()
{
	StepAsyncLoads();
}
#endif

TSharedPtr<FJsonObject> FUEShedWorldPreparation::Describe()
{
	if (auto *World = EditorWorld())
		return WorldIdentity(World);
	return nullptr;
}
TSharedPtr<FJsonObject> FUEShedWorldPreparation::Execute(const FJson &Request)
{
	if (!IsInGameThread())
		return Fail(TEXT("editor_required"),
					TEXT("World preparation must run on the editor game thread."));
	Sweep();
	auto C = Child(Request, TEXT("contract")), V = Child(C, TEXT("version"));
	if (!Fields(C, {TEXT("name"), TEXT("version")}) ||
		Str(C, TEXT("name")) != TEXT("ue-shed-world-preparation") ||
		!Fields(V, {TEXT("major"), TEXT("minor")}) || !Number(V, TEXT("major"), 1, 1) ||
		!Number(V, TEXT("minor"), 0, 1))
		return Fail(TEXT("invalid_request"), TEXT("Expected world preparation contract 1.0 or 1.1."));
	const int32 Minor = V->GetIntegerField(TEXT("minor"));
	const FString Action = Str(Request, TEXT("action"));
	if (Action == TEXT("release") || Action == TEXT("poll") || Action == TEXT("replace"))
	{
		const bool Replace = Action == TEXT("replace");
		const bool ValidShape =
			Replace
				? (Minor >= 1
					   ? Fields(Request,
								{TEXT("contract"), TEXT("action"), TEXT("leaseId"), TEXT("worldId"),
								 TEXT("revision"), TEXT("targets")},
								{TEXT("execution")})
					   : Fields(Request,
								{TEXT("contract"), TEXT("action"), TEXT("leaseId"), TEXT("worldId"),
								 TEXT("revision"), TEXT("targets")}))
				: Fields(Request,
						 {TEXT("contract"), TEXT("action"), TEXT("leaseId"), TEXT("worldId")});
		if (!ValidShape || !Identifier(Request, TEXT("leaseId")) ||
			!Identifier(Request, TEXT("worldId")) ||
			(Replace &&
			 (!Number(Request, TEXT("revision"), 1, 1000000) || !ValidTargets(Request, Minor))))
			return Fail(TEXT("invalid_request"), TEXT("Invalid lease request."));
		if (Replace && Minor >= 1 && Request->HasField(TEXT("execution")) &&
			Str(Request, TEXT("execution")) != TEXT("sync") &&
			Str(Request, TEXT("execution")) != TEXT("async"))
			return Fail(TEXT("invalid_request"), TEXT("Invalid replacement execution mode."));
		auto *Found = Leases.Find(Str(Request, TEXT("leaseId")));
		if (!Found && Action == TEXT("release"))
		{
			// Retain cancellation before acquisition too: a delayed request must not revive
			// ownership after the caller has successfully completed its cleanup.
			auto *World = EditorWorld();
			auto Identity = World ? WorldIdentity(World) : nullptr;
			if (!Identity || Str(Identity, TEXT("worldId")) != Str(Request, TEXT("worldId")))
				return Fail(TEXT("lease_unknown"),
							TEXT("No retained lease or matching editor world has this identity."));
			if (auto Error = AdmissionFailure(false))
				return Error;
			auto Cancelled = MakeShared<FLease>();
			Cancelled->Id = Str(Request, TEXT("leaseId"));
			Cancelled->ContractMinor = Minor;
			Cancelled->World = Identity;
			Cancelled->WorldPtr = World;
			Cancelled->Closed = true;
			Cancelled->ClosedAt = NowSeconds();
			Leases.Add(Cancelled->Id, Cancelled);
			return Snapshot(*Cancelled);
		}
		if (!Found)
			return Fail(TEXT("lease_unknown"), TEXT("No retained lease has this identity."));
		auto &L = **Found;
		if (Str(L.World, TEXT("worldId")) != Str(Request, TEXT("worldId")))
			return Fail(TEXT("world_changed"), TEXT("Lease world identity does not match."));
		if (Action == TEXT("release"))
			return Close(L) ? Snapshot(L)
							: Fail(TEXT("restoration_conflict"),
								   TEXT("An external layer change prevented full restoration; it "
										"was preserved."));
		if (L.Closed)
			return Snapshot(L);
		L.Touched = NowSeconds();
		if (Replace)
		{
			const int32 Revision = Request->GetIntegerField(TEXT("revision"));
			if (Revision == L.Revision && L.LastReplacement &&
				FJsonValue::CompareEqual(FJsonValueObject(Request),
										 FJsonValueObject(L.LastReplacement)))
				return RenewedSnapshot(L);
			if (Revision != L.Revision + 1)
				return Fail(TEXT("revision_conflict"),
							TEXT("Replacement must follow the active revision."));
			const bool AsyncReplace = Minor >= 1 && Request->HasField(TEXT("execution")) &&
									  Str(Request, TEXT("execution")) == TEXT("async");
			if (AsyncReplace && !L.SpatialMode)
				return Fail(TEXT("invalid_request"),
							TEXT("Async execution requires spatial loaderMode."));
			FLease Next;
			Next.Id = L.Id;
			Next.World = L.World;
			Next.WorldPtr = L.WorldPtr;
			Next.Requirements = MakeShared<FJsonObject>(*L.Requirements);
			Next.Requirements->SetArrayField(TEXT("targets"), Array(Request, TEXT("targets")));
			ConfigureLeaseOptions(Next, Next.Requirements, L.ContractMinor, Request);
			if (auto Error = Select(Next))
				return Error;
			if (!L.SpatialMode)
			{
				TSet<FString> TransitionalActors;
				for (const auto &A : L.Actors)
					TransitionalActors.Add(A.Container() + TEXT(":") + A.Guid());
				for (const auto &A : Next.Actors)
					TransitionalActors.Add(A.Container() + TEXT(":") + A.Guid());
				if (TransitionalActors.Num() >
					L.Requirements->GetIntegerField(TEXT("maximumActors")))
					return Fail(
						TEXT("budget_exceeded"),
						TEXT("Replacement overlap exceeds maximumActors. Replace with an empty "
							 "selection before moving to a disjoint area, or increase the "
							 "initial budget."));
			}
			// Keep the old region available during admission/loading, then release only this
			// owner's references.
			Load(Next);
			UnloadOwnedLoaders(L);
			L.Loader = MoveTemp(Next.Loader);
			L.ShapeLoaders = MoveTemp(Next.ShapeLoaders);
			L.PendingChunks = MoveTemp(Next.PendingChunks);
			L.CompletedChunks = Next.CompletedChunks;
			L.TotalChunks = Next.TotalChunks;
			L.LoadingBaselineActors = Next.LoadingBaselineActors;
			L.Loading = Next.Loading;
			L.AsyncExecution = Next.AsyncExecution;
			L.Actors = MoveTemp(Next.Actors);
			L.Regions = MoveTemp(Next.Regions);
			L.Requirements = Next.Requirements;
			L.Revision = Revision;
			L.LastReplacement = MakeShared<FJsonObject>(*Request);
		}
		return RenewedSnapshot(L);
	}
	auto *World = EditorWorld();
	if (!World)
		return Fail(TEXT("editor_required"),
					TEXT("An editor world is required with Play and Simulate stopped."));
	auto Identity = WorldIdentity(World);
	if (Action == TEXT("describe"))
	{
		if (!Fields(Request, {TEXT("contract"), TEXT("action")}))
			return Fail(TEXT("invalid_request"),
						TEXT("Describe takes only its action and contract."));
		auto O = Obj();
		O->SetStringField(TEXT("status"), TEXT("described"));
		O->SetObjectField(TEXT("world"), Identity);
		if (Minor >= 1)
		{
			const FBox WorldBounds = ComputeEditorWorldBounds(World);
			if (WorldBounds.IsValid)
				O->SetObjectField(TEXT("editorWorldBounds"), WriteBox(WorldBounds));
			else
				O->SetField(TEXT("editorWorldBounds"), MakeShared<FJsonValueNull>());
			FValues Layers;
			bool Truncated = false;
			if (auto *Manager = UDataLayerManager::GetDataLayerManager(World))
			{
				Manager->ForEachDataLayerInstance([&](UDataLayerInstance *Candidate) {
					if (!Candidate || !Candidate->GetAsset())
						return true;
					if (Layers.Num() >= MaxDataLayersDescribed)
					{
						Truncated = true;
						return false;
					}
					auto Entry = Obj();
					Entry->SetStringField(TEXT("assetPath"),
										  Candidate->GetAsset()->GetPathName());
					const UDataLayerInstance *Parent = Candidate->GetParent();
					if (Parent && Parent->GetAsset())
						Entry->SetStringField(TEXT("parentAssetPath"),
											  Parent->GetAsset()->GetPathName());
					else
						Entry->SetField(TEXT("parentAssetPath"), MakeShared<FJsonValueNull>());
					Entry->SetBoolField(TEXT("loaded"), Candidate->IsLoadedInEditor());
					Entry->SetBoolField(TEXT("visible"), Candidate->IsVisible());
					Entry->SetBoolField(TEXT("effectiveLoaded"),
										Candidate->IsEffectiveLoadedInEditor());
					Entry->SetBoolField(TEXT("effectiveVisible"), Candidate->IsEffectiveVisible());
					Layers.Add(MakeShared<FJsonValueObject>(Entry));
					return true;
				});
			}
			O->SetArrayField(TEXT("dataLayers"), Layers);
			O->SetBoolField(TEXT("dataLayersTruncated"), Truncated);
		}
		return O;
	}
	const bool Acquire = Action == TEXT("acquire"), Plan = Action == TEXT("plan");
	const bool ValidAcquireOrPlan =
		Acquire
			? (Minor >= 1
				   ? Fields(Request,
							{TEXT("contract"), TEXT("action"), TEXT("leaseId"), TEXT("leaseMs"),
							 TEXT("requirements")},
							{TEXT("execution")})
				   : Fields(Request, {TEXT("contract"), TEXT("action"), TEXT("leaseId"),
									  TEXT("leaseMs"), TEXT("requirements")}))
			: Fields(Request, {TEXT("contract"), TEXT("action"), TEXT("requirements")});
	if ((!Acquire && !Plan) || !ValidAcquireOrPlan ||
		!ValidRequirements(Child(Request, TEXT("requirements")), Minor) ||
		(Acquire && (!Identifier(Request, TEXT("leaseId")) ||
					 !Number(Request, TEXT("leaseMs"), 1000, 120000))))
		return Fail(TEXT("invalid_request"),
					TEXT("Invalid world requirements or acquisition limits."));
	auto Requirements = Child(Request, TEXT("requirements")),
		 Expected = Child(Requirements, TEXT("world"));
	if (Acquire && Minor >= 1 && Request->HasField(TEXT("execution")))
	{
		const FString Execution = Str(Request, TEXT("execution"));
		const FString Mode = Requirements->HasField(TEXT("loaderMode"))
								 ? Str(Requirements, TEXT("loaderMode"))
								 : TEXT("actor_list");
		if ((Execution != TEXT("sync") && Execution != TEXT("async")) ||
			(Execution == TEXT("async") && Mode != TEXT("spatial")))
			return Fail(TEXT("invalid_request"),
						TEXT("Async execution requires spatial loaderMode."));
	}
	for (const TCHAR *Key : {TEXT("worldId"), TEXT("mapPath"), TEXT("projectName")})
		if (Str(Expected, Key) != Str(Identity, Key))
			return Fail(TEXT("world_changed"),
						TEXT("Describe the current editor world before preparing it."));
	if (Expected->GetBoolField(TEXT("partitioned")) !=
			Identity->GetBoolField(TEXT("partitioned")) ||
		Expected->GetBoolField(TEXT("streamingEnabled")) !=
			Identity->GetBoolField(TEXT("streamingEnabled")))
		return Fail(TEXT("world_changed"), TEXT("World streaming policy changed."));
	const FString Id = Acquire ? Str(Request, TEXT("leaseId")) : TEXT("plan");
	if (Acquire)
	{
		if (auto *Existing = Leases.Find(Id))
		{
			if (!(*Existing)->Input)
				return Fail(TEXT("lease_released"),
							TEXT("This lease was cancelled before acquisition. Use a new identity "
								 "for new work."));
			if (!FJsonValue::CompareEqual(FJsonValueObject((*Existing)->Input),
										  FJsonValueObject(Request)))
				return Fail(TEXT("lease_conflict"),
							TEXT("Lease identity already belongs to different requirements."));
			return (*Existing)->Closed ? Snapshot(**Existing) : RenewedSnapshot(**Existing);
		}
		if (auto Error = AdmissionFailure(true))
			return Error;
	}
	auto L = MakeShared<FLease>();
	L->Id = Id;
	L->Requirements = Requirements;
	L->World = Identity;
	L->WorldPtr = World;
	L->Input = MakeShared<FJsonObject>(*Request);
	ConfigureLeaseOptions(*L, Requirements, Minor, Request);
	if (auto Error = Select(*L))
		return Error;
	if (Plan)
	{
		if (auto Error = ApplyLayers(*L, true))
			return Error;
		return Snapshot(*L, true);
	}
	if (auto Error = ApplyLayers(*L))
	{
		Close(*L);
		return Error;
	}
	L->LeaseSeconds = Request->GetNumberField(TEXT("leaseMs")) / 1000;
	Load(*L);
	Leases.Add(Id, L);
	return RenewedSnapshot(*L);
}
void FUEShedWorldPreparation::Startup()
{
	TickHandle = FTSTicker::GetCoreTicker().AddTicker(FTickerDelegate::CreateLambda([](float) {
														  Sweep();
														  StepAsyncLoads();
														  return true;
													  }),
													  0.25f);
	WorldHandle = FWorldDelegates::OnWorldCleanup.AddLambda([](UWorld *W, bool, bool) {
		for (auto &Pair : Leases)
			if (Pair.Value->WorldPtr.Get() == W)
				Close(*Pair.Value);
		if (CurrentWorld.Get() == W)
		{
			CurrentWorld.Reset();
			CurrentWorldId.Empty();
		}
	});
	PIEHandle = FEditorDelegates::PreBeginPIE.AddLambda([](bool) {
		for (auto &Pair : Leases)
			Close(*Pair.Value);
	});
}
void FUEShedWorldPreparation::Shutdown()
{
	FTSTicker::GetCoreTicker().RemoveTicker(TickHandle);
	FWorldDelegates::OnWorldCleanup.Remove(WorldHandle);
	FEditorDelegates::PreBeginPIE.Remove(PIEHandle);
	for (auto &Pair : Leases)
		Close(*Pair.Value);
	Leases.Empty();
	CurrentWorld.Reset();
	CurrentWorldId.Empty();
}
void UUEShedWorldLibrary::ExecuteWorldPreparation(const FString &RequestJson, FString &ResultJson)
{
	FJson Request;
	const bool Parsed =
		RequestJson.Len() <= 1024 * 1024 &&
		FJsonSerializer::Deserialize(TJsonReaderFactory<>::Create(RequestJson), Request);
	ResultJson =
		JsonText(Parsed ? FUEShedWorldPreparation::Execute(Request)
						: Fail(TEXT("invalid_request"),
							   TEXT("Expected a JSON object no larger than one megacharacter.")));
}
