#include "UEShedComposedStateFixture.h"
#include "AssetRegistry/AssetRegistryModule.h"
#include "Components/BoxComponent.h"
#include "Components/CapsuleComponent.h"
#include "Components/SceneComponent.h"
#include "Components/ShapeComponent.h"
#include "Components/SphereComponent.h"
#include "Dom/JsonObject.h"
#include "Engine/Blueprint.h"
#include "Engine/CollisionProfile.h"
#include "Engine/InheritableComponentHandler.h"
#include "Engine/Level.h"
#include "Engine/SCS_Node.h"
#include "Engine/SimpleConstructionScript.h"
#include "Engine/TriggerBox.h"
#include "Engine/TriggerSphere.h"
#include "Engine/World.h"
#include "Factories/WorldFactory.h"
#include "GameFramework/Actor.h"
#include "HAL/FileManager.h"
#include "Kismet2/KismetEditorUtilities.h"
#include "Misc/ConfigCacheIni.h"
#include "Misc/EngineVersion.h"
#include "Misc/FeedbackContext.h"
#include "Misc/FileHelper.h"
#include "Misc/PackageName.h"
#include "Misc/Paths.h"
#include "Serialization/JsonSerializer.h"
#include "UObject/Package.h"
#include "UObject/SavePackage.h"

namespace
{
constexpr const TCHAR* ParentPackageName = TEXT("/Game/Fixture/Composed/BP_ComposedParent");
constexpr const TCHAR* ChildPackageName = TEXT("/Game/Fixture/Composed/BP_ComposedChild");
constexpr const TCHAR* MapPackageName = TEXT("/Game/Fixture/Composed/L_ComposedState");
constexpr const TCHAR* CollisionProfileSection = TEXT("/Script/Engine.CollisionProfile");
// The project's own collision setup (Config/DefaultEngine.ini): a custom object channel that the
// capsule answers, a profile that uses it, and the name the profile was renamed from.
constexpr ECollisionChannel FixtureProbeChannel = ECC_GameTraceChannel1;
constexpr const TCHAR* FixtureSensorProfile = TEXT("FixtureSensor");
constexpr const TCHAR* FixtureOldSensorProfile = TEXT("FixtureOldSensor");

bool SaveComposedPackage(UPackage* Package, UObject* Asset, const FString& Extension)
{
	const FString Filename = FPackageName::LongPackageNameToFilename(Package->GetName(), Extension);
	IFileManager::Get().MakeDirectory(*FPaths::GetPath(Filename), true);
	FSavePackageArgs Args;
	Args.TopLevelFlags = RF_Public | RF_Standalone;
	Args.SaveFlags = SAVE_NoError;
	Package->MarkPackageDirty();
	return UPackage::SavePackage(Package, Asset, *Filename, Args);
}

template <typename T> T* Template(USCS_Node* Node)
{
	return CastChecked<T>(Node->ComponentTemplate);
}

template <typename T> T* NamedComponent(const AActor* Actor, const TCHAR* Name)
{
	for (UActorComponent* Component : Actor->GetComponents())
	{
		if (Component != nullptr && Component->GetFName() == FName(Name)) return Cast<T>(Component);
	}
	return nullptr;
}

UBlueprint* GenerateParentBlueprint()
{
	UPackage* Package = CreatePackage(ParentPackageName);
	UBlueprint* Blueprint = FKismetEditorUtilities::CreateBlueprint(
		AActor::StaticClass(), Package, TEXT("BP_ComposedParent"), BPTYPE_Normal);
	if (Blueprint == nullptr) return nullptr;
	FAssetRegistryModule::AssetCreated(Blueprint);
	USimpleConstructionScript* SCS = Blueprint->SimpleConstructionScript.Get();
	USCS_Node* Root = SCS->CreateNode(USceneComponent::StaticClass(), TEXT("ComposedRoot"));
	USCS_Node* Box = SCS->CreateNode(UBoxComponent::StaticClass(), TEXT("ComposedBox"));
	USCS_Node* Sphere = SCS->CreateNode(USphereComponent::StaticClass(), TEXT("ComposedSphere"));
	USCS_Node* Capsule = SCS->CreateNode(UCapsuleComponent::StaticClass(), TEXT("ComposedCapsule"));
	USCS_Node* Absolute = SCS->CreateNode(UBoxComponent::StaticClass(), TEXT("ComposedAbsoluteBox"));
	SCS->AddNode(Root);
	Root->AddChildNode(Box);
	Box->AddChildNode(Sphere);
	Root->AddChildNode(Capsule);
	Box->AddChildNode(Absolute);

	UBoxComponent* BoxTemplate = Template<UBoxComponent>(Box);
	BoxTemplate->SetRelativeLocation(FVector(100, 0, 0));
	BoxTemplate->SetRelativeRotation(FRotator(0, 30, 0));
	BoxTemplate->InitBoxExtent(FVector(50, 60, 70));
	BoxTemplate->SetCollisionProfileName(TEXT("Trigger"));

	// The radius stays at the engine default, so only the class default can answer it.
	USphereComponent* SphereTemplate = Template<USphereComponent>(Sphere);
	SphereTemplate->SetRelativeLocation(FVector(0, 200, 0));
	SphereTemplate->SetRelativeScale3D(FVector(2, 2, 2));

	UCapsuleComponent* CapsuleTemplate = Template<UCapsuleComponent>(Capsule);
	CapsuleTemplate->SetRelativeLocation(FVector(0, -150, 20));
	CapsuleTemplate->SetRelativeRotation(FRotator(45, 0, 0));
	CapsuleTemplate->SetRelativeScale3D(FVector(1, 2, 3));
	CapsuleTemplate->InitCapsuleSize(30, 80);
	// Not a named profile: the responses are only in the saved body instance.
	CapsuleTemplate->SetCollisionObjectType(ECC_Vehicle);
	CapsuleTemplate->SetCollisionResponseToChannel(ECC_Pawn, ECR_Block);
	// A project channel whose configured default is Overlap.
	CapsuleTemplate->SetCollisionResponseToChannel(FixtureProbeChannel, ECR_Block);

	UBoxComponent* AbsoluteTemplate = Template<UBoxComponent>(Absolute);
	AbsoluteTemplate->SetRelativeLocation(FVector(10, 20, 30));
	AbsoluteTemplate->SetRelativeRotation(FRotator(0, 0, 60));
	AbsoluteTemplate->SetRelativeScale3D(FVector(1.5, 1.5, 1.5));
	AbsoluteTemplate->SetUsingAbsoluteRotation(true);
	AbsoluteTemplate->SetUsingAbsoluteScale(true);
	AbsoluteTemplate->InitBoxExtent(FVector(5, 6, 7));

	FKismetEditorUtilities::CompileBlueprint(Blueprint);
	if (Blueprint->Status == BS_Error
		|| !SaveComposedPackage(Package, Blueprint, FPackageName::GetAssetPackageExtension()))
		return nullptr;
	return Blueprint;
}

UBlueprint* GenerateChildBlueprint(UBlueprint* Parent)
{
	UPackage* Package = CreatePackage(ChildPackageName);
	UBlueprint* Blueprint = FKismetEditorUtilities::CreateBlueprint(
		Parent->GeneratedClass, Package, TEXT("BP_ComposedChild"), BPTYPE_Normal);
	if (Blueprint == nullptr) return nullptr;
	FAssetRegistryModule::AssetCreated(Blueprint);
	USCS_Node* ParentBox = Parent->SimpleConstructionScript->FindSCSNode(TEXT("ComposedBox"));
	if (ParentBox == nullptr) return nullptr;

	// An inherited component override: the child changes the parent's box without owning it.
	UInheritableComponentHandler* Overrides = Blueprint->GetInheritableComponentHandler(true);
	UBoxComponent* BoxOverride = Overrides == nullptr ? nullptr
		: Cast<UBoxComponent>(Overrides->CreateOverridenComponentTemplate(FComponentKey(ParentBox)));
	if (BoxOverride == nullptr) return nullptr;
	BoxOverride->SetBoxExtent(FVector(10, 20, 30), false);
	BoxOverride->SetRelativeLocation(FVector(100, 50, 0));

	USimpleConstructionScript* SCS = Blueprint->SimpleConstructionScript.Get();
	USCS_Node* Sphere = SCS->CreateNode(USphereComponent::StaticClass(), TEXT("ChildSphere"));
	SCS->AddNode(Sphere);
	Sphere->SetParent(ParentBox);
	USphereComponent* SphereTemplate = Template<USphereComponent>(Sphere);
	SphereTemplate->SetRelativeLocation(FVector(0, 0, 120));
	SphereTemplate->InitSphereRadius(75);
	// A profile the project defines.
	SphereTemplate->SetCollisionProfileName(FixtureSensorProfile);

	FKismetEditorUtilities::CompileBlueprint(Blueprint);
	if (Blueprint->Status == BS_Error
		|| !SaveComposedPackage(Package, Blueprint, FPackageName::GetAssetPackageExtension()))
		return nullptr;
	return Blueprint;
}

AActor* Place(UWorld* World, UClass* Class, const TCHAR* Name, const FTransform& Transform)
{
	FActorSpawnParameters Spawn;
	Spawn.Name = Name;
	Spawn.NameMode = FActorSpawnParameters::ESpawnActorNameMode::Required_ErrorAndReturnNull;
	Spawn.bCreateActorPackage = false;
	AActor* Actor = World->SpawnActor(Class, &Transform, Spawn);
	if (Actor == nullptr || Actor->GetRootComponent() == nullptr) return nullptr;
	Actor->GetRootComponent()->SetMobility(EComponentMobility::Movable);
	Actor->SetActorTransform(Transform);
	Actor->SetActorLabel(Name);
	return Actor;
}

bool GenerateMap(UBlueprint* Parent, UBlueprint* Child)
{
	UPackage* Package = CreatePackage(MapPackageName);
	UWorldFactory* Factory = NewObject<UWorldFactory>();
	Factory->WorldType = EWorldType::Editor;
	Factory->bCreateWorldPartition = false;
	UWorld* World = Cast<UWorld>(Factory->FactoryCreateNew(UWorld::StaticClass(), Package,
		TEXT("L_ComposedState"), RF_Public | RF_Standalone, nullptr, GWarn));
	if (World == nullptr || World->IsPartitionedWorld()) return false;

	AActor* Plain = Place(World, Parent->GeneratedClass, TEXT("ComposedPlain"),
		FTransform(FRotator(0, 90, 0), FVector(1000, 0, 0)));
	AActor* Mirrored = Place(World, Parent->GeneratedClass, TEXT("ComposedMirrored"),
		FTransform(FRotator(10, 20, 30), FVector(0, 1000, 0), FVector(-1, 2, 1)));
	AActor* Derived = Place(World, Child->GeneratedClass, TEXT("ComposedDerived"),
		FTransform(FRotator(0, 0, 0), FVector(-500, -500, 50), FVector(2, 2, 2)));
	AActor* Trigger = Place(World, ATriggerBox::StaticClass(), TEXT("ComposedTrigger"),
		FTransform(FRotator(0, 45, 0), FVector(300, 300, 300), FVector(1, 2, 3)));
	AActor* Sized = Place(World, ATriggerBox::StaticClass(), TEXT("ComposedSizedTrigger"),
		FTransform(FRotator(0, 0, 0), FVector(-300, 300, 0)));
	AActor* Attached = Place(World, ATriggerSphere::StaticClass(), TEXT("ComposedAttached"),
		FTransform::Identity);
	bool bPlaced = Plain && Mirrored && Derived && Trigger && Sized && Attached;
	if (bPlaced)
	{
		// Values saved on the placed instance, over what its Blueprint class says.
		USphereComponent* Sphere = NamedComponent<USphereComponent>(Derived, TEXT("ComposedSphere"));
		USceneComponent* Capsule = NamedComponent<USceneComponent>(Derived, TEXT("ComposedCapsule"));
		UBoxComponent* SizedBox = Cast<UBoxComponent>(Sized->GetRootComponent());
		USceneComponent* PlainBox = NamedComponent<USceneComponent>(Plain, TEXT("ComposedBox"));
		USphereComponent* MirroredSphere =
			NamedComponent<USphereComponent>(Mirrored, TEXT("ComposedSphere"));
		bPlaced = Sphere && Capsule && SizedBox && PlainBox && MirroredSphere;
		if (bPlaced)
		{
			Sphere->SetSphereRadius(99, false);
			Capsule->SetRelativeLocation(FVector(5, 6, 7));
			SizedBox->SetBoxExtent(FVector(40, 50, 60), false);
			// Saves a profile name the project redirects, as a package saved before the rename
			// would: the deferred setter stores the name without resolving it.
			MirroredSphere->BodyInstance.SetCollisionProfileNameDeferred(FixtureOldSensorProfile);
			// An actor whose root hangs off a component of another actor.
			bPlaced = Attached->AttachToComponent(PlainBox,
				FAttachmentTransformRules::KeepRelativeTransform);
			Attached->SetActorRelativeLocation(FVector(0, 0, 50));
		}
	}
	const bool bSaved = bPlaced
		&& SaveComposedPackage(Package, World, FPackageName::GetMapPackageExtension());
	World->CleanupWorld();
	return bSaved;
}

TSharedRef<FJsonObject> VectorValue(const FVector& Value)
{
	const TSharedRef<FJsonObject> Result = MakeShared<FJsonObject>();
	Result->SetNumberField(TEXT("x"), Value.X);
	Result->SetNumberField(TEXT("y"), Value.Y);
	Result->SetNumberField(TEXT("z"), Value.Z);
	return Result;
}

FString EnumValueName(const UEnum* Enum, int64 Value)
{
	FString Name = Enum->GetNameStringByValue(Value);
	int32 Separator = INDEX_NONE;
	// Namespaced enums name their values `Namespace::Value`.
	if (Name.FindLastChar(TEXT(':'), Separator)) Name.RightChopInline(Separator + 1);
	return Name;
}

/** What the loaded body instance answers, after the engine applied the project's profiles. */
TSharedRef<FJsonObject> CollisionValue(const UPrimitiveComponent* Component)
{
	const TSharedRef<FJsonObject> Result = MakeShared<FJsonObject>();
	Result->SetStringField(TEXT("profile"), Component->GetCollisionProfileName().ToString());
	// The body's own setting, without the owning actor's collision switch.
	Result->SetStringField(TEXT("enabled"), EnumValueName(StaticEnum<ECollisionEnabled::Type>(),
		Component->BodyInstance.GetCollisionEnabled(false)));
	Result->SetNumberField(TEXT("object_type"), Component->GetCollisionObjectType());
	TArray<TSharedPtr<FJsonValue>> Responses;
	for (int32 Channel = 0; Channel < ECC_OverlapAll_Deprecated; ++Channel)
	{
		Responses.Add(MakeShared<FJsonValueString>(EnumValueName(StaticEnum<ECollisionResponse>(),
			Component->GetCollisionResponseToChannel(static_cast<ECollisionChannel>(Channel)))));
	}
	Result->SetArrayField(TEXT("responses"), Responses);
	return Result;
}

/** The collision config the editor read, merged across its layers, and the channel names it uses. */
TSharedRef<FJsonObject> CollisionConfigValue()
{
	const TSharedRef<FJsonObject> Result = MakeShared<FJsonObject>();
	const TSharedRef<FJsonObject> Keys = MakeShared<FJsonObject>();
	for (const TCHAR* Key : {TEXT("Profiles"), TEXT("DefaultChannelResponses"), TEXT("EditProfiles"),
			 TEXT("ProfileRedirects"), TEXT("CollisionChannelRedirects")})
	{
		TArray<FString> Values;
		GConfig->GetArray(CollisionProfileSection, Key, Values, GEngineIni);
		TArray<TSharedPtr<FJsonValue>> Items;
		for (const FString& Value : Values) Items.Add(MakeShared<FJsonValueString>(Value));
		Keys->SetArrayField(Key, Items);
	}
	Result->SetObjectField(TEXT("values"), Keys);
	TArray<TSharedPtr<FJsonValue>> Channels;
	const UCollisionProfile* Profiles = UCollisionProfile::Get();
	for (int32 Channel = 0; Channel < ECC_OverlapAll_Deprecated; ++Channel)
	{
		Channels.Add(MakeShared<FJsonValueString>(
			Profiles->ReturnChannelNameFromContainerIndex(Channel).ToString()));
	}
	Result->SetArrayField(TEXT("channels"), Channels);
	return Result;
}
}

bool GenerateComposedStateFixture()
{
	if (FPackageName::DoesPackageExist(MapPackageName)) return true;
	UBlueprint* Parent = GenerateParentBlueprint();
	UBlueprint* Child = Parent == nullptr ? nullptr : GenerateChildBlueprint(Parent);
	return Child != nullptr && GenerateMap(Parent, Child);
}

bool WriteComposedStateEvidence(const FString& OutputDirectory)
{
	UPackage* Package = LoadPackage(nullptr, MapPackageName, LOAD_None);
	UWorld* World = Package == nullptr ? nullptr : UWorld::FindWorldInPackage(Package);
	if (World == nullptr || World->PersistentLevel == nullptr) return false;
	const TSharedRef<FJsonObject> Root = MakeShared<FJsonObject>();
	Root->SetStringField(TEXT("producer"),
		FString::Printf(TEXT("Unreal %s loaded components"), *FEngineVersion::Current().ToString()));
	Root->SetStringField(TEXT("map"), MapPackageName);
	TArray<TSharedPtr<FJsonValue>> Components;
	// The profile each native component class's constructor gives its default object: saved
	// packages cannot answer it, so a host supplies it.
	const TSharedRef<FJsonObject> NativeProfiles = MakeShared<FJsonObject>();
	for (const AActor* Actor : World->PersistentLevel->Actors)
	{
		if (Actor == nullptr) continue;
		for (UActorComponent* ActorComponent : Actor->GetComponents())
		{
			USceneComponent* Component = Cast<USceneComponent>(ActorComponent);
			if (Component == nullptr) continue;
			// A package loaded outside an editor world has not registered its components.
			Component->UpdateComponentToWorld();
			const FTransform ToWorld = Component->GetComponentTransform();
			const FRotator Rotation = ToWorld.Rotator();
			const TSharedRef<FJsonObject> Value = MakeShared<FJsonObject>();
			Value->SetStringField(TEXT("actor"), Actor->GetName());
			Value->SetStringField(TEXT("name"), Component->GetName());
			Value->SetStringField(TEXT("path"), Component->GetPathName());
			Value->SetStringField(TEXT("class"), Component->GetClass()->GetPathName());
			Value->SetStringField(TEXT("actor_class"), Actor->GetClass()->GetPathName());
			Value->SetBoolField(TEXT("is_root"), Actor->GetRootComponent() == Component);
			if (const USceneComponent* Parent = Component->GetAttachParent())
			{
				Value->SetStringField(TEXT("attach_parent"), Parent->GetPathName());
				Value->SetStringField(TEXT("attach_socket"), Component->GetAttachSocketName().ToString());
			}
			Value->SetBoolField(TEXT("absolute_location"), Component->IsUsingAbsoluteLocation());
			Value->SetBoolField(TEXT("absolute_rotation"), Component->IsUsingAbsoluteRotation());
			Value->SetBoolField(TEXT("absolute_scale"), Component->IsUsingAbsoluteScale());
			Value->SetObjectField(TEXT("location"), VectorValue(ToWorld.GetLocation()));
			Value->SetObjectField(TEXT("scale"), VectorValue(ToWorld.GetScale3D()));
			const TSharedRef<FJsonObject> RotationValue = MakeShared<FJsonObject>();
			RotationValue->SetNumberField(TEXT("pitch"), Rotation.Pitch);
			RotationValue->SetNumberField(TEXT("yaw"), Rotation.Yaw);
			RotationValue->SetNumberField(TEXT("roll"), Rotation.Roll);
			Value->SetObjectField(TEXT("rotation"), RotationValue);
			const FQuat Quaternion = ToWorld.GetRotation();
			const TSharedRef<FJsonObject> QuaternionValue = MakeShared<FJsonObject>();
			QuaternionValue->SetNumberField(TEXT("x"), Quaternion.X);
			QuaternionValue->SetNumberField(TEXT("y"), Quaternion.Y);
			QuaternionValue->SetNumberField(TEXT("z"), Quaternion.Z);
			QuaternionValue->SetNumberField(TEXT("w"), Quaternion.W);
			Value->SetObjectField(TEXT("quaternion"), QuaternionValue);

			TArray<TSharedPtr<FJsonValue>> Archetypes;
			for (const UObject* Archetype = Component->GetArchetype();
				Archetype != nullptr && Archetypes.Num() < 32; Archetype = Archetype->GetArchetype())
			{
				Archetypes.Add(MakeShared<FJsonValueString>(Archetype->GetPathName()));
			}
			Value->SetArrayField(TEXT("archetypes"), Archetypes);

			if (const UPrimitiveComponent* Primitive = Cast<UPrimitiveComponent>(Component))
			{
				Value->SetObjectField(TEXT("collision"), CollisionValue(Primitive));
				const UClass* Native = Primitive->GetClass();
				while (Native != nullptr && !Native->HasAnyClassFlags(CLASS_Native))
					Native = Native->GetSuperClass();
				if (const UPrimitiveComponent* Default =
						Native == nullptr ? nullptr : Native->GetDefaultObject<UPrimitiveComponent>())
				{
					NativeProfiles->SetStringField(
						Native->GetPathName(), Default->GetCollisionProfileName().ToString());
				}
			}

			if (const UShapeComponent* Shape = Cast<UShapeComponent>(Component))
			{
				const TSharedRef<FJsonObject> ShapeValue = MakeShared<FJsonObject>();
				if (const UBoxComponent* Box = Cast<UBoxComponent>(Shape))
				{
					ShapeValue->SetStringField(TEXT("kind"), TEXT("box"));
					ShapeValue->SetObjectField(TEXT("unscaled"), VectorValue(Box->GetUnscaledBoxExtent()));
					ShapeValue->SetObjectField(TEXT("scaled"), VectorValue(Box->GetScaledBoxExtent()));
				}
				else if (const USphereComponent* Sphere = Cast<USphereComponent>(Shape))
				{
					ShapeValue->SetStringField(TEXT("kind"), TEXT("sphere"));
					ShapeValue->SetNumberField(TEXT("unscaled_radius"), Sphere->GetUnscaledSphereRadius());
					ShapeValue->SetNumberField(TEXT("scaled_radius"), Sphere->GetScaledSphereRadius());
				}
				else if (const UCapsuleComponent* Capsule = Cast<UCapsuleComponent>(Shape))
				{
					ShapeValue->SetStringField(TEXT("kind"), TEXT("capsule"));
					ShapeValue->SetNumberField(TEXT("unscaled_radius"), Capsule->GetUnscaledCapsuleRadius());
					ShapeValue->SetNumberField(TEXT("unscaled_half_height"),
						Capsule->GetUnscaledCapsuleHalfHeight());
					ShapeValue->SetNumberField(TEXT("scaled_radius"), Capsule->GetScaledCapsuleRadius());
					ShapeValue->SetNumberField(TEXT("scaled_half_height"),
						Capsule->GetScaledCapsuleHalfHeight());
				}
				const FBoxSphereBounds Bounds = Shape->CalcBounds(ToWorld);
				ShapeValue->SetObjectField(TEXT("bounds_origin"), VectorValue(Bounds.Origin));
				ShapeValue->SetObjectField(TEXT("bounds_extent"), VectorValue(Bounds.BoxExtent));
				ShapeValue->SetNumberField(TEXT("bounds_radius"), Bounds.SphereRadius);
				ShapeValue->SetStringField(TEXT("collision_profile"),
					Shape->GetCollisionProfileName().ToString());
				Value->SetObjectField(TEXT("shape"), ShapeValue);
			}
			Components.Add(MakeShared<FJsonValueObject>(Value));
		}
	}
	Root->SetArrayField(TEXT("components"), Components);
	Root->SetObjectField(TEXT("collision_config"), CollisionConfigValue());
	Root->SetObjectField(TEXT("native_collision_profiles"), NativeProfiles);
	FString Json;
	FJsonSerializer::Serialize(Root, TJsonWriterFactory<>::Create(&Json));
	IFileManager::Get().MakeDirectory(*OutputDirectory, true);
	return FFileHelper::SaveStringToFile(Json, *FPaths::Combine(OutputDirectory, TEXT("composed-state.json")),
		FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM);
}
