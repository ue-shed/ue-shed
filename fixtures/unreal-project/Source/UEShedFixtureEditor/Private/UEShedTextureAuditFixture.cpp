#include "UEShedTextureAuditFixture.h"

#include "AssetCompilingManager.h"
#include "AssetRegistry/AssetRegistryModule.h"
#include "Dom/JsonObject.h"
#include "Dom/JsonValue.h"
#include "Engine/Texture.h"
#include "Engine/Texture2D.h"
#include "HAL/FileManager.h"
#include "HAL/PlatformProcess.h"
#include "Interfaces/ITargetPlatform.h"
#include "Interfaces/ITargetPlatformManagerModule.h"
#include "Math/Float16Color.h"
#include "Misc/EngineVersion.h"
#include "Misc/FileHelper.h"
#include "Misc/PackageName.h"
#include "Misc/Paths.h"
#include "PaperSprite.h"
#include "PixelFormat.h"
#include "Serialization/JsonReader.h"
#include "Serialization/JsonSerializer.h"
#include "SpriteEditorOnlyTypes.h"
#include "TextureResource.h"
#include "UObject/Package.h"
#include "UObject/SavePackage.h"
#include "UObject/UnrealType.h"

namespace
{
constexpr const TCHAR* CookedTextureFolder = TEXT("/Game/Fixture/Audits/Cooked");
constexpr const TCHAR* SpriteFolder = TEXT("/Game/Fixture/Audits/Sprites");
constexpr const TCHAR* SpriteSheetName = TEXT("T_SpriteSheet_Resized");
constexpr const TCHAR* SpriteStableSheetName = TEXT("T_SpriteSheet_Stable");

struct FCookTextureDefinition
{
	FString Name;
	int32 Width = 0;
	int32 Height = 0;
	ETextureSourceFormat SourceFormat = TSF_BGRA8;
	FString Pattern;
	TextureGroup Group = TEXTUREGROUP_World;
	TextureCompressionSettings Compression = TC_Default;
	bool bSRGB = true;
	TextureMipGenSettings MipGeneration = TMGS_FromTextureGroup;
	int32 LODBias = 0;
	int32 MaxTextureSize = 0;
	bool bNeverStream = false;
	bool bCompressionNoAlpha = false;
	bool bCompressionForceAlpha = false;
	bool bCompressionNone = false;
	ETexturePowerOfTwoSetting::Type PowerOfTwoMode = ETexturePowerOfTwoSetting::None;
	float AdjustMaxAlpha = 1.0f;
};

template <typename EnumType>
bool ParseEnum(const FString& Text, EnumType& OutValue)
{
	const UEnum* Enum = StaticEnum<EnumType>();
	const int64 Value = Enum ? Enum->GetValueByNameString(Text) : INDEX_NONE;
	if (Value == INDEX_NONE) return false;
	OutValue = static_cast<EnumType>(Value);
	return true;
}

bool ParsePowerOfTwo(const FString& Text, ETexturePowerOfTwoSetting::Type& OutValue)
{
	const UEnum* Enum = StaticEnum<ETexturePowerOfTwoSetting::Type>();
	const int64 Value = Enum ? Enum->GetValueByNameString(Text) : INDEX_NONE;
	if (Value == INDEX_NONE) return false;
	OutValue = static_cast<ETexturePowerOfTwoSetting::Type>(Value);
	return true;
}

bool ReadJsonArray(const TCHAR* RelativePath, TArray<TSharedPtr<FJsonValue>>& OutValues)
{
	const FString Filename = FPaths::ConvertRelativePathToFull(FPaths::ProjectDir(), RelativePath);
	FString Json;
	if (!FFileHelper::LoadFileToString(Json, *Filename))
	{
		UE_LOG(LogTemp, Error, TEXT("Could not read %s"), *Filename);
		return false;
	}
	return FJsonSerializer::Deserialize(TJsonReaderFactory<>::Create(Json), OutValues);
}

bool LoadCookDefinitions(TArray<FCookTextureDefinition>& OutDefinitions)
{
	TArray<TSharedPtr<FJsonValue>> Values;
	if (!ReadJsonArray(TEXT("FixtureSource/Audits/cooked-textures.json"), Values)) return false;
	for (const TSharedPtr<FJsonValue>& Value : Values)
	{
		const TSharedPtr<FJsonObject> Object = Value->AsObject();
		FCookTextureDefinition Definition;
		FString Format;
		FString Group;
		FString Compression;
		if (!Object.IsValid()
			|| !Object->TryGetStringField(TEXT("name"), Definition.Name)
			|| !Object->TryGetNumberField(TEXT("width"), Definition.Width)
			|| !Object->TryGetNumberField(TEXT("height"), Definition.Height)
			|| !Object->TryGetStringField(TEXT("sourceFormat"), Format)
			|| !Object->TryGetStringField(TEXT("pattern"), Definition.Pattern)
			|| !Object->TryGetStringField(TEXT("textureGroup"), Group)
			|| !Object->TryGetStringField(TEXT("compression"), Compression)
			|| !ParseEnum(Format, Definition.SourceFormat)
			|| !ParseEnum(Group, Definition.Group)
			|| !ParseEnum(Compression, Definition.Compression))
		{
			UE_LOG(LogTemp, Error, TEXT("Invalid cooked texture fixture definition"));
			return false;
		}
		FString MipGeneration;
		if (Object->TryGetStringField(TEXT("mipGeneration"), MipGeneration)
			&& !ParseEnum(MipGeneration, Definition.MipGeneration)) return false;
		FString PowerOfTwo;
		if (Object->TryGetStringField(TEXT("powerOfTwoMode"), PowerOfTwo)
			&& !ParsePowerOfTwo(PowerOfTwo, Definition.PowerOfTwoMode)) return false;
		Object->TryGetBoolField(TEXT("sRGB"), Definition.bSRGB);
		Object->TryGetNumberField(TEXT("lodBias"), Definition.LODBias);
		Object->TryGetNumberField(TEXT("maxTextureSize"), Definition.MaxTextureSize);
		Object->TryGetBoolField(TEXT("neverStream"), Definition.bNeverStream);
		Object->TryGetBoolField(TEXT("compressionNoAlpha"), Definition.bCompressionNoAlpha);
		Object->TryGetBoolField(TEXT("compressionForceAlpha"), Definition.bCompressionForceAlpha);
		Object->TryGetBoolField(TEXT("compressionNone"), Definition.bCompressionNone);
		double AdjustMaxAlpha = 1.0;
		if (Object->TryGetNumberField(TEXT("adjustMaxAlpha"), AdjustMaxAlpha))
			Definition.AdjustMaxAlpha = static_cast<float>(AdjustMaxAlpha);
		OutDefinitions.Add(Definition);
	}
	return OutDefinitions.Num() > 0;
}

bool IsAccent(const FString& Pattern, int32 X, int32 Y)
{
	return Pattern == TEXT("stripes") ? (X / 24) % 2 == 0 : ((X / 16) + (Y / 16)) % 2 == 0;
}

// Source pixels in the definition's source format. Accent pixels of "checker-alpha" are
// translucent, so Unreal records a source alpha minimum below one.
TArray<uint8> SourcePixels(const FCookTextureDefinition& Definition)
{
	TArray<uint8> Pixels;
	const bool bAlpha = Definition.Pattern == TEXT("checker-alpha");
	for (int32 Y = 0; Y < Definition.Height; ++Y)
	{
		for (int32 X = 0; X < Definition.Width; ++X)
		{
			const bool bAccent = IsAccent(Definition.Pattern, X, Y);
			if (Definition.SourceFormat == TSF_G8)
			{
				Pixels.Add(bAccent ? 40 : 200);
			}
			else if (Definition.SourceFormat == TSF_RGBA16F)
			{
				const FFloat16Color Color(FLinearColor(bAccent ? 2.0f : 0.25f, 0.5f, 0.125f, 1.0f));
				const uint8* Bytes = reinterpret_cast<const uint8*>(&Color);
				Pixels.Append(Bytes, sizeof(FFloat16Color));
			}
			else
			{
				Pixels.Add(bAccent ? 42 : 188);
				Pixels.Add(bAccent ? 166 : 55);
				Pixels.Add(bAccent ? 232 : 28);
				Pixels.Add(bAlpha && bAccent ? 96 : 255);
			}
		}
	}
	return Pixels;
}

bool SaveAsset(UPackage* Package, UObject* Asset)
{
	const FString Filename = FPackageName::LongPackageNameToFilename(
		Package->GetName(), FPackageName::GetAssetPackageExtension());
	IFileManager::Get().MakeDirectory(*FPaths::GetPath(Filename), true);
	FSavePackageArgs SaveArgs;
	SaveArgs.TopLevelFlags = RF_Public | RF_Standalone;
	SaveArgs.SaveFlags = SAVE_NoError;
	return UPackage::SavePackage(Package, Asset, *Filename, SaveArgs);
}

template <typename AssetType>
AssetType* FindOrCreateAsset(const FString& PackageName, const FString& Name)
{
	UPackage* Package = FPackageName::DoesPackageExist(PackageName)
		? LoadPackage(nullptr, *PackageName, LOAD_None)
		: CreatePackage(*PackageName);
	if (Package == nullptr) return nullptr;
	AssetType* Asset = FindObject<AssetType>(Package, *Name);
	if (Asset == nullptr)
	{
		Asset = NewObject<AssetType>(Package, *Name, RF_Public | RF_Standalone | RF_Transactional);
		FAssetRegistryModule::AssetCreated(Asset);
	}
	return Asset;
}

bool GenerateCookTexture(const FCookTextureDefinition& Definition)
{
	const FString PackageName = FString::Printf(TEXT("%s/%s"), CookedTextureFolder, *Definition.Name);
	UTexture2D* Texture = FindOrCreateAsset<UTexture2D>(PackageName, Definition.Name);
	if (Texture == nullptr) return false;
	const TArray<uint8> Pixels = SourcePixels(Definition);
	Texture->PreEditChange(nullptr);
	Texture->Source.Init(Definition.Width, Definition.Height, 1, 1, Definition.SourceFormat,
		Pixels.GetData());
	Texture->LODGroup = Definition.Group;
	Texture->CompressionSettings = Definition.Compression;
	Texture->SRGB = Definition.bSRGB;
	Texture->MipGenSettings = Definition.MipGeneration;
	Texture->LODBias = Definition.LODBias;
	Texture->MaxTextureSize = Definition.MaxTextureSize;
	Texture->NeverStream = Definition.bNeverStream;
	Texture->CompressionNoAlpha = Definition.bCompressionNoAlpha;
	Texture->CompressionForceAlpha = Definition.bCompressionForceAlpha;
	Texture->CompressionNone = Definition.bCompressionNone;
	Texture->PowerOfTwoMode = Definition.PowerOfTwoMode;
	Texture->AdjustMaxAlpha = Definition.AdjustMaxAlpha;
	Texture->PostEditChange();
	Texture->GetOutermost()->MarkPackageDirty();
	if (!SaveAsset(Texture->GetOutermost(), Texture))
	{
		UE_LOG(LogTemp, Error, TEXT("Could not save %s"), *PackageName);
		return false;
	}
	return true;
}

UTexture2D* WriteSheetTexture(const TCHAR* Name, int32 Width, int32 Height)
{
	FCookTextureDefinition Definition;
	Definition.Name = Name;
	Definition.Width = Width;
	Definition.Height = Height;
	Definition.Pattern = TEXT("checker-alpha");
	Definition.Group = TEXTUREGROUP_Pixels2D;
	Definition.Compression = TC_EditorIcon;
	Definition.MipGeneration = TMGS_NoMipmaps;
	const FString PackageName = FString::Printf(TEXT("%s/%s"), SpriteFolder, Name);
	UTexture2D* Texture = FindOrCreateAsset<UTexture2D>(PackageName, Name);
	if (Texture == nullptr) return nullptr;
	const TArray<uint8> Pixels = SourcePixels(Definition);
	Texture->PreEditChange(nullptr);
	Texture->Source.Init(Width, Height, 1, 1, TSF_BGRA8, Pixels.GetData());
	Texture->LODGroup = Definition.Group;
	Texture->CompressionSettings = Definition.Compression;
	Texture->MipGenSettings = Definition.MipGeneration;
	Texture->PostEditChange();
	Texture->GetOutermost()->MarkPackageDirty();
	return SaveAsset(Texture->GetOutermost(), Texture) ? Texture : nullptr;
}

bool WriteSprite(const TCHAR* Name, UTexture2D* Texture, FIntPoint Offset, FIntPoint Dimension)
{
	const FString PackageName = FString::Printf(TEXT("%s/%s"), SpriteFolder, Name);
	UPaperSprite* Sprite = FindOrCreateAsset<UPaperSprite>(PackageName, Name);
	if (Sprite == nullptr) return false;
	FSpriteAssetInitParameters Parameters;
	Parameters.Texture = Texture;
	Parameters.Offset = Offset;
	Parameters.Dimension = Dimension;
	Sprite->InitializeSprite(Parameters);
	Sprite->GetOutermost()->MarkPackageDirty();
	return SaveAsset(Sprite->GetOutermost(), Sprite);
}

// The sheet is saved at 256x128, the sprites are saved against it, then only the sheet is
// re-imported at 512x256. The sprites keep their stale SourceTextureDimension on disk.
bool GenerateSprites()
{
	UTexture2D* Sheet = WriteSheetTexture(SpriteSheetName, 256, 128);
	UTexture2D* Stable = WriteSheetTexture(SpriteStableSheetName, 128, 64);
	if (Sheet == nullptr || Stable == nullptr) return false;
	bool bSucceeded = WriteSprite(TEXT("SPR_Resized_Whole"), Sheet, FIntPoint(0, 0), FIntPoint(256, 128));
	bSucceeded = WriteSprite(TEXT("SPR_Resized_SubRect"), Sheet, FIntPoint(36, 20), FIntPoint(50, 30))
		&& bSucceeded;
	bSucceeded = WriteSprite(TEXT("SPR_Stable_SubRect"), Stable, FIntPoint(16, 8), FIntPoint(32, 24))
		&& bSucceeded;
	return WriteSheetTexture(SpriteSheetName, 512, 256) != nullptr && bSucceeded;
}

TSharedRef<FJsonObject> Size(int32 X, int32 Y)
{
	const TSharedRef<FJsonObject> Object = MakeShared<FJsonObject>();
	Object->SetNumberField(TEXT("width"), X);
	Object->SetNumberField(TEXT("height"), Y);
	return Object;
}

TSharedRef<FJsonObject> Vector(const FVector2D& Value)
{
	const TSharedRef<FJsonObject> Object = MakeShared<FJsonObject>();
	Object->SetNumberField(TEXT("x"), Value.X);
	Object->SetNumberField(TEXT("y"), Value.Y);
	return Object;
}

TArray<FString> AuditTexturePaths()
{
	TArray<FString> Paths;
	TArray<TSharedPtr<FJsonValue>> Values;
	if (ReadJsonArray(TEXT("FixtureSource/Audits/textures.json"), Values))
	{
		for (const TSharedPtr<FJsonValue>& Value : Values)
		{
			FString Path;
			if (Value->AsObject().IsValid() && Value->AsObject()->TryGetStringField(TEXT("objectPath"), Path))
				Paths.Add(Path);
		}
	}
	TArray<FCookTextureDefinition> Definitions;
	if (LoadCookDefinitions(Definitions))
	{
		for (const FCookTextureDefinition& Definition : Definitions)
			Paths.Add(FString::Printf(TEXT("%s/%s.%s"), CookedTextureFolder, *Definition.Name, *Definition.Name));
	}
	Paths.Sort();
	return Paths;
}

// Builds the texture for the target platform the way a cook does and records the result.
TSharedPtr<FJsonObject> TextureEvidence(UTexture2D* Texture, const ITargetPlatform* Platform)
{
	const TSharedRef<FJsonObject> Entry = MakeShared<FJsonObject>();
	Entry->SetStringField(TEXT("objectPath"), Texture->GetPathName());
	int32 BuiltX = 0, BuiltY = 0, BuiltZ = 0;
	Texture->GetBuiltTextureSize(Platform, BuiltX, BuiltY, BuiltZ);
	Entry->SetObjectField(TEXT("builtSize"), Size(BuiltX, BuiltY));
	TArray<TArray<FName>> Formats;
	Texture->GetPlatformTextureFormatNamesWithPrefix(Platform, Formats);
	Entry->SetStringField(TEXT("textureFormatName"),
		Formats.Num() > 0 && Formats[0].Num() > 0 ? Formats[0][0].ToString() : FString());

	TArray<FTextureSourceLayerColorInfo> ColorInfo;
	Texture->Source.GetLayerColorInfo(ColorInfo);
	if (ColorInfo.Num() > 0)
	{
		Entry->SetNumberField(TEXT("sourceAlphaMin"), ColorInfo[0].ColorMin.A);
		Entry->SetNumberField(TEXT("sourceAlphaMax"), ColorInfo[0].ColorMax.A);
	}

	Texture->BeginCacheForCookedPlatformData(Platform);
	while (!Texture->IsCachedCookedPlatformDataLoaded(Platform))
	{
		FAssetCompilingManager::Get().ProcessAsyncTasks();
		FPlatformProcess::Sleep(0.005f);
	}
	TMap<FString, FTexturePlatformData*>* Cooked = Texture->GetCookedPlatformData();
	FTexturePlatformData* Data = nullptr;
	if (Cooked)
	{
		for (const TPair<FString, FTexturePlatformData*>& Pair : *Cooked)
		{
			Data = Pair.Value;
			break;
		}
	}
	if (Data == nullptr)
	{
		Entry->SetStringField(TEXT("error"), TEXT("no cooked platform data"));
		Texture->ClearAllCachedCookedPlatformData();
		return Entry;
	}
	Data->TryInlineMipData(0, Texture->GetPathName());
	Entry->SetStringField(TEXT("pixelFormat"), GetPixelFormatString(Data->PixelFormat));
	Entry->SetObjectField(TEXT("topMip"), Size(Data->SizeX, Data->SizeY));
	Entry->SetNumberField(TEXT("mipCount"), Data->Mips.Num());
	Entry->SetNumberField(TEXT("mipsInTail"), Data->GetNumMipsInTail());
	TArray<TSharedPtr<FJsonValue>> Mips;
	int64 TotalBytes = 0;
	for (const FTexture2DMipMap& Mip : Data->Mips)
	{
		const TSharedRef<FJsonObject> MipEntry = Size(Mip.SizeX, Mip.SizeY);
		const int64 Bytes = Mip.BulkData.GetBulkDataSize();
		MipEntry->SetNumberField(TEXT("bytes"), Bytes);
		TotalBytes += Bytes;
		Mips.Add(MakeShared<FJsonValueObject>(MipEntry));
	}
	Entry->SetArrayField(TEXT("mips"), Mips);
	Entry->SetNumberField(TEXT("totalBytes"), TotalBytes);
	Texture->ClearAllCachedCookedPlatformData();
	return Entry;
}

FVector2D SpriteVector(const UPaperSprite* Sprite, const TCHAR* Name)
{
	const FStructProperty* Property = FindFProperty<FStructProperty>(UPaperSprite::StaticClass(), Name);
	return Property ? *Property->ContainerPtrToValuePtr<FVector2D>(Sprite) : FVector2D::ZeroVector;
}

bool WriteSpriteEvidence(const FString& OutputDirectory)
{
	TArray<TSharedPtr<FJsonValue>> Sprites;
	for (const TCHAR* Name : { TEXT("SPR_Resized_SubRect"), TEXT("SPR_Resized_Whole"), TEXT("SPR_Stable_SubRect") })
	{
		const FString Path = FString::Printf(TEXT("%s/%s.%s"), SpriteFolder, Name, Name);
		UPaperSprite* Sprite = LoadObject<UPaperSprite>(nullptr, *Path);
		if (Sprite == nullptr) return false;
		UTexture2D* Texture = Sprite->GetSourceTexture();
		const TSharedRef<FJsonObject> Entry = MakeShared<FJsonObject>();
		Entry->SetStringField(TEXT("objectPath"), Sprite->GetPathName());
		Entry->SetStringField(TEXT("sourceTexture"), Texture ? Texture->GetPathName() : FString());
		const FIntPoint Imported = Texture ? Texture->GetImportedSize() : FIntPoint::ZeroValue;
		Entry->SetObjectField(TEXT("textureImportedSize"), Size(Imported.X, Imported.Y));
		Entry->SetObjectField(TEXT("loadedSourceUV"), Vector(Sprite->GetSourceUV()));
		Entry->SetObjectField(TEXT("loadedSourceDimension"), Vector(Sprite->GetSourceSize()));
		Entry->SetObjectField(TEXT("loadedSourceTextureDimension"),
			Vector(SpriteVector(Sprite, TEXT("SourceTextureDimension"))));
		Sprites.Add(MakeShared<FJsonValueObject>(Entry));
	}
	const TSharedRef<FJsonObject> Root = MakeShared<FJsonObject>();
	Root->SetStringField(TEXT("producer"), FString::Printf(TEXT("Unreal %s UPaperSprite::PostLoad"),
		*FEngineVersion::Current().ToString()));
	Root->SetArrayField(TEXT("sprites"), Sprites);
	FString Json;
	FJsonSerializer::Serialize(Root, TJsonWriterFactory<>::Create(&Json));
	return FFileHelper::SaveStringToFile(Json, *FPaths::Combine(OutputDirectory, TEXT("paper-sprites.json")));
}
}

bool GenerateTextureAuditFixtures()
{
	TArray<FCookTextureDefinition> Definitions;
	if (!LoadCookDefinitions(Definitions)) return false;
	bool bSucceeded = true;
	for (const FCookTextureDefinition& Definition : Definitions)
	{
		bSucceeded = GenerateCookTexture(Definition) && bSucceeded;
	}
	bSucceeded = GenerateSprites() && bSucceeded;
	UE_LOG(LogTemp, Display, TEXT("Generated %d cooked-format textures and 3 sprites"), Definitions.Num());
	return bSucceeded;
}

bool WriteTextureAuditEvidence(const FString& OutputDirectory)
{
	const ITargetPlatform* Platform = GetTargetPlatformManagerRef().FindTargetPlatform(TEXT("Windows"));
	if (Platform == nullptr)
	{
		UE_LOG(LogTemp, Error, TEXT("The Windows target platform is not available"));
		return false;
	}
	const FString Directory = FPaths::ConvertRelativePathToFull(OutputDirectory);
	IFileManager::Get().MakeDirectory(*Directory, true);
	TArray<TSharedPtr<FJsonValue>> Textures;
	for (const FString& Path : AuditTexturePaths())
	{
		UTexture2D* Texture = LoadObject<UTexture2D>(nullptr, *Path);
		if (Texture == nullptr)
		{
			UE_LOG(LogTemp, Error, TEXT("Missing audit texture %s"), *Path);
			return false;
		}
		Textures.Add(MakeShared<FJsonValueObject>(TextureEvidence(Texture, Platform).ToSharedRef()));
	}
	const TSharedRef<FJsonObject> Root = MakeShared<FJsonObject>();
	Root->SetStringField(TEXT("producer"), FString::Printf(
		TEXT("Unreal %s BeginCacheForCookedPlatformData(%s)"), *FEngineVersion::Current().ToString(),
		*Platform->PlatformName()));
	Root->SetNumberField(TEXT("minTextureResidentMipCount"), UTexture2D::GetStaticMinTextureResidentMipCount());
	Root->SetArrayField(TEXT("textures"), Textures);
	FString Json;
	FJsonSerializer::Serialize(Root, TJsonWriterFactory<>::Create(&Json));
	if (!FFileHelper::SaveStringToFile(Json, *FPaths::Combine(Directory, TEXT("texture-cook.json"))))
		return false;
	return WriteSpriteEvidence(Directory);
}
