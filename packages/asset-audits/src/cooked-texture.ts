import type { SavedAssetInspection, SavedProperty } from "@ue-shed/unreal-assets";
import { Schema } from "effect";

// Windows cook of a Texture2D modelled from saved properties, following UE 5.7 and 5.8 source:
// GetDefaultTextureFormatName, GetBuiltTextureSize, CalculateLODBias and the cook streaming split.

export const TextureLodGroupSettings = Schema.Struct({
	group: Schema.String,
	minLodSize: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)),
	maxLodSize: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)),
	lodBias: Schema.Int,
	mipGenSettings: Schema.String,
	/** `MipLoadOptions`; `OnlyFirstMip` strips the mip chain at cook and is not modelled. */
	mipLoadOptions: Schema.optionalKey(Schema.String)
});
export type TextureLodGroupSettings = Schema.Schema.Type<typeof TextureLodGroupSettings>;

/** FTextureLODGroup member defaults; DeviceProfile.cpp gives them to every unlisted group. */
const UNLISTED_GROUP = { minLodSize: 1, maxLodSize: 4096, lodBias: 0 } as const;

const baseGroup = (group: string, mipGenSettings = "TMGS_SimpleAverage", maxLodSize = 16384) => ({
	group,
	minLodSize: 1,
	maxLodSize,
	lodBias: 0,
	mipGenSettings
});

/** Unreal 5.7 and 5.8 BaseDeviceProfiles.ini `[GlobalDefaults DeviceProfile] TextureLODGroups`. */
export const unrealBaseTextureLodGroups: readonly TextureLodGroupSettings[] = [
	...[
		"World",
		"WorldNormalMap",
		"WorldSpecular",
		"Character",
		"CharacterNormalMap",
		"CharacterSpecular",
		"Weapon",
		"WeaponNormalMap",
		"WeaponSpecular",
		"Vehicle",
		"VehicleNormalMap",
		"VehicleSpecular",
		"Cinematic",
		"Effects",
		"EffectsNotFiltered",
		"Skybox"
	].map((group) => baseGroup(`TEXTUREGROUP_${group}`)),
	baseGroup("TEXTUREGROUP_UI", "TMGS_NoMipmaps"),
	...[
		"Lightmap",
		"Shadowmap",
		"RenderTarget",
		"MobileFlattened",
		"Terrain_Heightmap",
		"Terrain_Weightmap"
	].map((group) => baseGroup(`TEXTUREGROUP_${group}`)),
	baseGroup("TEXTUREGROUP_Bokeh", "TMGS_SimpleAverage", 256),
	baseGroup("TEXTUREGROUP_Pixels2D"),
	baseGroup("TEXTUREGROUP_8BitData", "TMGS_NoMipmaps", UNLISTED_GROUP.maxLodSize),
	baseGroup("TEXTUREGROUP_16BitData", "TMGS_NoMipmaps", UNLISTED_GROUP.maxLodSize)
];

/**
 * Project configuration the cook reads and saved packages do not record. Values come from the
 * project's device profiles and engine ini; the defaults are Unreal's own Base ini values.
 */
export const TextureCookSettings = Schema.Struct({
	schemaVersion: Schema.Literal(1),
	/**
	 * `TextureLODGroups` of the Windows device profile. A group left out gets FTextureLODGroup
	 * defaults (MaxLODSize 4096, simple-average mips), as Unreal does.
	 */
	textureLodGroups: Schema.Array(TextureLodGroupSettings),
	/** `[TextureStreaming] MinTextureResidentMipCount`; Unreal's BaseEngine.ini sets 7. */
	minTextureResidentMipCount: Schema.optionalKey(Schema.Int.check(Schema.isGreaterThan(0))),
	/** `[SystemSettings] Compat.UseDXT5NormalMaps`; unset means false. */
	useDxt5NormalMaps: Schema.optionalKey(Schema.Boolean),
	/** `r.GlobalTextureLODBias` at cook time; default 0. */
	globalTextureLodBias: Schema.optionalKey(Schema.Int),
	/** `r.UITextureLODBias` at cook time; default 0. */
	uiTextureLodBias: Schema.optionalKey(Schema.Int)
});
export type TextureCookSettings = Schema.Schema.Type<typeof TextureCookSettings>;

/** Saved Texture2D settings that decide its cooked format and size. */
export interface TextureCookFacts {
	readonly objectPath: string;
	readonly sourceWidth: number;
	readonly sourceHeight: number;
	readonly sourceFormat: string;
	readonly sourceSlices: number;
	readonly sourceLayers: number;
	readonly sourceMips: number;
	/** Smallest alpha Unreal recorded for layer 0 when the source was saved. */
	readonly sourceAlphaMinimum: number | undefined;
	readonly compressionSettings: string;
	readonly compressionNoAlpha: boolean;
	readonly compressionForceAlpha: boolean;
	readonly compressionNone: boolean;
	readonly sRGB: boolean;
	readonly lodGroup: string;
	readonly lodBias: number;
	readonly maxTextureSize: number;
	readonly mipGenSettings: string;
	readonly neverStream: boolean;
	readonly powerOfTwoMode: string;
	readonly resizeDuringBuild: { readonly x: number; readonly y: number };
	readonly availability: string;
	readonly chromaKey: boolean;
	/** Saved settings outside this model; each one makes the estimate unavailable or partial. */
	readonly unmodelled: readonly string[];
}

/** Changes a host proposes to compare against the saved settings. */
export interface TextureCookProposal {
	readonly compressionSettings?: string;
	readonly compressionNoAlpha?: boolean;
	readonly compressionForceAlpha?: boolean;
	readonly compressionNone?: boolean;
	readonly sRGB?: boolean;
	readonly lodGroup?: string;
	readonly lodBias?: number;
	readonly maxTextureSize?: number;
	readonly mipGenSettings?: string;
	readonly neverStream?: boolean;
	/** Source size after an edit outside Unreal, for example edge-replicate padding. */
	readonly sourceSize?: { readonly width: number; readonly height: number };
}

export interface CookedMip {
	readonly width: number;
	readonly height: number;
	readonly bytes: number;
}

export type CookedTextureEstimate =
	| {
			readonly status: "estimated";
			readonly objectPath: string;
			/** Unreal's texture format name before any Oodle prefix, for example `AutoDXT`. */
			readonly textureFormatName: string;
			readonly pixelFormat: string;
			readonly alpha: "opaque" | "translucent" | "forced" | "not_used";
			readonly lodBias: number;
			readonly topMip: { readonly width: number; readonly height: number };
			readonly mips: readonly CookedMip[];
			readonly totalBytes: number;
			readonly streaming:
				| {
						readonly status: "streamed";
						readonly residentMips: number;
						readonly residentBytes: number;
						readonly streamedBytes: number;
				  }
				| { readonly status: "resident"; readonly reason: CookResidentReason };
			readonly uncompressedReason?: UncompressedReason;
	  }
	| {
			readonly status: "unavailable";
			readonly objectPath: string;
			readonly reasons: readonly string[];
	  };

export type CookResidentReason =
	| "never_stream"
	| "ui_texture_group"
	| "no_mipmaps"
	| "non_power_of_two_source"
	| "single_mip";

export type UncompressedReason =
	| "compression_none"
	| "editor_icon_compression"
	| "uncompressed_texture_group"
	| "smaller_than_block"
	| "not_multiple_of_4"
	| "compression_settings_uncompressed";

const ROOT_DEFAULTS = {
	compressionSettings: "TC_Default",
	lodGroup: "TEXTUREGROUP_World",
	mipGenSettings: "TMGS_FromTextureGroup",
	powerOfTwoMode: "None",
	availability: "GPU"
} as const;

/** UTexture constructor values (Texture.cpp) for colour adjustments that change alpha. */
const ADJUSTMENT_DEFAULTS: ReadonlyArray<readonly [string, number]> = [
	["AdjustBrightness", 1],
	["AdjustBrightnessCurve", 1],
	["AdjustVibrance", 0],
	["AdjustSaturation", 1],
	["AdjustRGBCurve", 1],
	["AdjustHue", 0],
	["AdjustMinAlpha", 0],
	["AdjustMaxAlpha", 1]
];

function find(properties: readonly SavedProperty[], name: string): SavedProperty | undefined {
	return properties.find((property) => property.name === name);
}

function enumName(value: string): string {
	const separator = value.lastIndexOf("::");
	return separator === -1 ? value : value.slice(separator + 2);
}

function stringValue(properties: readonly SavedProperty[], name: string, fallback: string) {
	const property = find(properties, name);
	return property && (property.value_kind === "enum" || property.value_kind === "name")
		? enumName(property.value)
		: fallback;
}

function intValue(properties: readonly SavedProperty[], name: string, fallback: number) {
	const property = find(properties, name);
	return property && (property.value_kind === "int" || property.value_kind === "uint")
		? property.value
		: fallback;
}

function boolValue(properties: readonly SavedProperty[], name: string) {
	const property = find(properties, name);
	return property?.value_kind === "bool" ? property.value : false;
}

function floatValue(properties: readonly SavedProperty[], name: string) {
	const property = find(properties, name);
	return property && (property.value_kind === "float" || property.value_kind === "double")
		? property.value
		: undefined;
}

function sourceAlphaMinimum(source: readonly SavedProperty[]): number | undefined {
	const info = find(source, "LayerColorInfo_LockProtected");
	if (info?.value_kind !== "array") return undefined;
	const first = info.values[0];
	if (first?.value_kind !== "struct") return undefined;
	const minimum = find(first.properties, "ColorMin");
	const maximum = find(first.properties, "ColorMax");
	if (minimum?.value_kind !== "linear_color" || maximum?.value_kind !== "linear_color") {
		return undefined;
	}
	if (minimum.a === null || maximum.a === null) return undefined;
	return Math.min(minimum.a, maximum.a);
}

type SavedAsset = SavedAssetInspection["assets"][number];

/**
 * Every tagged property `textureCookFacts` reads, by name at any depth, so a reader can leave the
 * rest out. Add a name here when the facts read a new one.
 */
export const TEXTURE_COOK_PROPERTIES: readonly string[] = [
	...ADJUSTMENT_DEFAULTS.map(([name]) => name),
	"Source",
	"SizeX",
	"SizeY",
	"Format",
	"NumSlices",
	"NumLayers",
	"NumMips",
	"Blocks",
	"bLongLatCubemap",
	"LayerColorInfo_LockProtected",
	"ColorMin",
	"ColorMax",
	"VirtualTextureStreaming",
	"LayerFormatSettings",
	"Downscale",
	"CompositeTexture",
	"NumCinematicMipLevels",
	"CompressionSettings",
	"CompressionNoAlpha",
	"CompressionForceAlpha",
	"CompressionNone",
	"SRGB",
	"LODGroup",
	"LODBias",
	"MaxTextureSize",
	"MipGenSettings",
	"NeverStream",
	"PowerOfTwoMode",
	"ResizeDuringBuildX",
	"ResizeDuringBuildY",
	"Availability",
	"bChromaKeyTexture"
];

/** Reads cook facts from one decoded `Texture2D` export, or `undefined` without editor data. */
export function textureCookFacts(asset: SavedAsset): TextureCookFacts | undefined {
	if (asset.kind !== "UObject" || asset.class_path !== "/Script/Engine.Texture2D") {
		return undefined;
	}
	const properties = asset.properties;
	const sourceProperty = find(properties, "Source");
	if (sourceProperty?.value_kind !== "struct") return undefined;
	const source = sourceProperty.properties;
	const unmodelled: string[] = [];
	for (const [name, initial] of ADJUSTMENT_DEFAULTS) {
		const value = floatValue(properties, name);
		if (value !== undefined && value !== initial) unmodelled.push(`colour adjustment ${name}`);
	}
	if (boolValue(properties, "VirtualTextureStreaming")) unmodelled.push("virtual texture");
	if (find(properties, "LayerFormatSettings")) unmodelled.push("per-layer format settings");
	if (find(properties, "Downscale")) unmodelled.push("Downscale");
	if (find(properties, "CompositeTexture")) unmodelled.push("composite texture");
	if (intValue(properties, "NumCinematicMipLevels", 0) !== 0) unmodelled.push("cinematic mips");
	if (boolValue(source, "bLongLatCubemap")) unmodelled.push("long-lat cubemap source");
	if (find(source, "Blocks")) unmodelled.push("UDIM source blocks");
	return {
		objectPath: asset.object_path,
		sourceWidth: intValue(source, "SizeX", 0),
		sourceHeight: intValue(source, "SizeY", 0),
		sourceFormat: stringValue(source, "Format", "TSF_Invalid"),
		sourceSlices: intValue(source, "NumSlices", 1),
		sourceLayers: intValue(source, "NumLayers", 1),
		sourceMips: intValue(source, "NumMips", 1),
		sourceAlphaMinimum: sourceAlphaMinimum(source),
		compressionSettings: stringValue(
			properties,
			"CompressionSettings",
			ROOT_DEFAULTS.compressionSettings
		),
		compressionNoAlpha: boolValue(properties, "CompressionNoAlpha"),
		compressionForceAlpha: boolValue(properties, "CompressionForceAlpha"),
		compressionNone: boolValue(properties, "CompressionNone"),
		sRGB: find(properties, "SRGB") ? boolValue(properties, "SRGB") : true,
		lodGroup: stringValue(properties, "LODGroup", ROOT_DEFAULTS.lodGroup),
		lodBias: intValue(properties, "LODBias", 0),
		maxTextureSize: intValue(properties, "MaxTextureSize", 0),
		mipGenSettings: stringValue(properties, "MipGenSettings", ROOT_DEFAULTS.mipGenSettings),
		neverStream: boolValue(properties, "NeverStream"),
		powerOfTwoMode: stringValue(properties, "PowerOfTwoMode", ROOT_DEFAULTS.powerOfTwoMode),
		resizeDuringBuild: {
			x: intValue(properties, "ResizeDuringBuildX", 0),
			y: intValue(properties, "ResizeDuringBuildY", 0)
		},
		availability: stringValue(properties, "Availability", ROOT_DEFAULTS.availability),
		chromaKey: boolValue(properties, "bChromaKeyTexture"),
		unmodelled
	};
}

/** Every Texture2D export in one inspected package that still carries editor source data. */
export function textureCookFactsFromInspection(
	inspection: SavedAssetInspection
): readonly TextureCookFacts[] {
	return inspection.assets.flatMap((asset) => {
		const facts = textureCookFacts(asset);
		return facts ? [facts] : [];
	});
}

const floorLog2 = (value: number) => 31 - Math.clz32(value);
const ceilLog2 = (value: number) => (value <= 1 ? 0 : floorLog2(value - 1) + 1);
const roundUpPow2 = (value: number) => 1 << ceilLog2(value);
const isPow2 = (value: number) => value > 0 && (value & (value - 1)) === 0;

/** TextureBuildUtilities.cpp GetPowerOfTwoTargetTextureSize for a non-volume texture. */
function powerOfTwoTarget(facts: TextureCookFacts, width: number, height: number) {
	switch (facts.powerOfTwoMode) {
		case "PadToPowerOfTwo":
		case "StretchToPowerOfTwo":
			return { width: roundUpPow2(width), height: roundUpPow2(height) };
		case "PadToSquarePowerOfTwo":
		case "StretchToSquarePowerOfTwo": {
			const size = Math.max(roundUpPow2(width), roundUpPow2(height), 1);
			return { width: size, height: size };
		}
		case "ResizeToSpecificResolution":
			return {
				width: facts.resizeDuringBuild.x || width,
				height: facts.resizeDuringBuild.y || height
			};
		default:
			return { width, height };
	}
}

/** TextureLODSettings.cpp CalculateLODBias with no cinematic mips and no virtual texture. */
function calculateLodBias(
	width: number,
	height: number,
	facts: TextureCookFacts,
	group: TextureLodGroupSettings,
	settings: TextureCookSettings
): number {
	if (finalMipGenSettings(facts, group) === "TMGS_NoMipmaps") return 0;
	if (facts.maxTextureSize > 0) {
		width = Math.min(width, facts.maxTextureSize);
		height = Math.min(height, facts.maxTextureSize);
	}
	const textureMaxLod = floorLog2(Math.max(width, height, 1));
	let used = facts.lodBias + group.lodBias + (settings.globalTextureLodBias ?? 0);
	if (facts.lodGroup === "TEXTUREGROUP_UI") used += settings.uiTextureLodBias ?? 0;
	const clamp = (value: number, low: number, high: number) =>
		Math.min(Math.max(value, low), high);
	let wanted = clamp(
		textureMaxLod - used,
		ceilLog2(group.minLodSize),
		ceilLog2(group.maxLodSize)
	);
	wanted = clamp(wanted, 0, textureMaxLod);
	return textureMaxLod - wanted;
}

function finalMipGenSettings(facts: TextureCookFacts, group: TextureLodGroupSettings) {
	return facts.mipGenSettings === "TMGS_FromTextureGroup"
		? group.mipGenSettings
		: facts.mipGenSettings;
}

const HDR_SOURCE_FORMATS = new Set([
	"TSF_BGRE8",
	"TSF_RGBA16F",
	"TSF_RGBA32F",
	"TSF_R16F",
	"TSF_R32F"
]);
const COMPRESSED_FORMATS = new Set([
	"DXT1",
	"AutoDXT",
	"DXT5",
	"DXT5n",
	"BC4",
	"BC5",
	"BC6H",
	"BC7"
]);
const UNCOMPRESSED_GROUPS = new Set([
	"TEXTUREGROUP_ColorLookupTable",
	"TEXTUREGROUP_Bokeh",
	"TEXTUREGROUP_IESLightProfile"
]);

/** Texture format name and pixel layout per name, from the Windows texture format modules. */
const PIXEL_FORMATS = {
	DXT1: { name: "PF_DXT1", block: 4, bytes: 8 },
	DXT5: { name: "PF_DXT5", block: 4, bytes: 16 },
	DXT5n: { name: "PF_DXT5", block: 4, bytes: 16 },
	BC4: { name: "PF_BC4", block: 4, bytes: 8 },
	BC5: { name: "PF_BC5", block: 4, bytes: 16 },
	BC6H: { name: "PF_BC6H", block: 4, bytes: 16 },
	BC7: { name: "PF_BC7", block: 4, bytes: 16 },
	BGRA8: { name: "PF_B8G8R8A8", block: 1, bytes: 4 },
	XGXR8: { name: "PF_B8G8R8A8", block: 1, bytes: 4 },
	G8: { name: "PF_G8", block: 1, bytes: 1 },
	G16: { name: "PF_G16", block: 1, bytes: 2 },
	RGBA16F: { name: "PF_FloatRGBA", block: 1, bytes: 8 },
	RGBA32F: { name: "PF_A32B32G32R32F", block: 1, bytes: 16 },
	R16F: { name: "PF_R16F", block: 1, bytes: 2 },
	R32F: { name: "PF_R32F", block: 1, bytes: 4 }
} as const satisfies Record<string, { name: string; block: number; bytes: number }>;
type EncodedFormatName = keyof typeof PIXEL_FORMATS;
/** `AutoDXT` becomes DXT1 or DXT5 once the source alpha is known. */
type TextureFormatName = EncodedFormatName | "AutoDXT";

interface FormatChoice {
	readonly name: TextureFormatName;
	readonly uncompressedReason?: UncompressedReason;
}

/** Texture.cpp GetDefaultTextureFormatName for the Windows target platform. */
function defaultTextureFormatName(
	facts: TextureCookFacts,
	builtWidth: number,
	builtHeight: number,
	settings: TextureCookSettings
): FormatChoice {
	const tc = facts.compressionSettings;
	let noCompression: UncompressedReason | undefined = facts.compressionNone
		? "compression_none"
		: tc === "TC_EditorIcon"
			? "editor_icon_compression"
			: UNCOMPRESSED_GROUPS.has(facts.lodGroup)
				? "uncompressed_texture_group"
				: tc === "TC_EncodedReflectionCapture"
					? "compression_settings_uncompressed"
					: undefined;
	if (noCompression === undefined) {
		if (builtWidth < 4 || builtHeight < 4) noCompression = "smaller_than_block";
		else if (builtWidth % 4 !== 0 || builtHeight % 4 !== 0) noCompression = "not_multiple_of_4";
	}
	const dxt5Normals = settings.useDxt5NormalMaps ?? false;
	const byCompression = new Map<string, TextureFormatName>(
		Object.entries({
			TC_HDR: "RGBA16F",
			TC_HDR_F32: "RGBA32F",
			TC_Normalmap: dxt5Normals ? "DXT5n" : "BC5",
			TC_VectorDisplacementmap: "BGRA8",
			TC_Grayscale: facts.sourceFormat === "TSF_G16" ? "G16" : "G8",
			TC_Displacementmap: facts.sourceFormat === "TSF_G16" ? "G16" : "G8",
			TC_Alpha: "BC4",
			TC_DistanceFieldFont: "G8",
			TC_HDR_Compressed: "BC6H",
			TC_BC7: "BC7",
			TC_HalfFloat: "R16F",
			TC_SingleFloat: "R32F",
			TC_LQ: facts.compressionNoAlpha ? "DXT1" : "DXT5",
			TC_Default: facts.compressionNoAlpha ? "DXT1" : "AutoDXT",
			TC_Masks: facts.compressionNoAlpha ? "DXT1" : "AutoDXT"
		} as const)
	);
	let name = byCompression.get(tc);
	let uncompressedReason: UncompressedReason | undefined;
	if (
		(noCompression !== undefined && name !== undefined && COMPRESSED_FORMATS.has(name)) ||
		!name
	) {
		uncompressedReason = noCompression ?? "compression_settings_uncompressed";
		const grey = tc === "TC_Grayscale" || tc === "TC_Displacementmap";
		name =
			tc === "TC_Normalmap" && dxt5Normals
				? "XGXR8"
				: tc === "TC_HDR_Compressed" || HDR_SOURCE_FORMATS.has(facts.sourceFormat)
					? "RGBA16F"
					: grey && facts.sourceFormat === "TSF_G16"
						? "G16"
						: grey && facts.sourceFormat === "TSF_G8"
							? "G8"
							: "BGRA8";
	}
	// Windows does not support sRGB sampling of G8 (WindowsPlatformProperties SupportsGrayscaleSRGB).
	if (name === "G8" && facts.sRGB) name = "BGRA8";
	if (facts.availability === "CPU") name = "DXT1";
	return uncompressedReason ? { name, uncompressedReason } : { name };
}

function mipChain(
	width: number,
	height: number,
	count: number,
	format: EncodedFormatName
): CookedMip[] {
	const layout = PIXEL_FORMATS[format];
	const mips: CookedMip[] = [];
	for (let index = 0; index < count; index++) {
		const w = Math.max(width >> index, 1);
		const h = Math.max(height >> index, 1);
		const blocks = Math.ceil(w / layout.block) * Math.ceil(h / layout.block);
		mips.push({ width: w, height: h, bytes: blocks * layout.bytes });
	}
	return mips;
}

/** ITextureFormat.h GetNumNonStreamingMipsDirect on PC (no packed mip tail). */
function nonStreamingMips(
	mips: readonly CookedMip[],
	blockAligned: boolean,
	minimumResident: number
): number {
	if (mips.length <= 1) return mips.length;
	let count = Math.min(Math.max(1, minimumResident), mips.length);
	const top = mips[0]!;
	if (blockAligned) {
		if (isPow2(top.width) && isPow2(top.height)) {
			count = Math.max(count, mips.length - floorLog2(Math.max(top.width >> 2, 1)));
			count = Math.max(count, mips.length - floorLog2(Math.max(top.height >> 2, 1)));
		} else {
			count = mips.length;
		}
	}
	return count;
}

/** Texture.cpp IsPossibleToStream, editor branch, as the cook evaluates it. */
function residentReason(facts: TextureCookFacts): CookResidentReason | undefined {
	if (facts.neverStream) return "never_stream";
	if (facts.lodGroup === "TEXTUREGROUP_UI") return "ui_texture_group";
	if (facts.mipGenSettings === "TMGS_NoMipmaps") return "no_mipmaps";
	const pow2 = isPow2(facts.sourceWidth) && isPow2(facts.sourceHeight);
	if (!pow2 && facts.powerOfTwoMode === "None") return "non_power_of_two_source";
	return undefined;
}

function alphaUse(facts: TextureCookFacts, format: TextureFormatName) {
	if (format !== "AutoDXT") return { alpha: "not_used" as const, format };
	if (facts.compressionForceAlpha || facts.chromaKey)
		return { alpha: "forced" as const, format: "DXT5" as const };
	if (facts.sourceAlphaMinimum === undefined) return undefined;
	// TextureCompressorModule.cpp DetermineAlphaChannelTransparency: the U8 threshold 254.5/255.
	return facts.sourceAlphaMinimum <= 254.5 / 255
		? { alpha: "translucent" as const, format: "DXT5" as const }
		: { alpha: "opaque" as const, format: "DXT1" as const };
}

function applyProposal(facts: TextureCookFacts, proposal: TextureCookProposal): TextureCookFacts {
	const { sourceSize, ...settings } = proposal;
	const changed = { ...facts, ...settings };
	if (!sourceSize) return changed;
	return { ...changed, sourceWidth: sourceSize.width, sourceHeight: sourceSize.height };
}

/** Estimates the Windows cook of one texture, optionally with proposed setting changes. */
export function estimateCookedTexture(
	saved: TextureCookFacts,
	settings: TextureCookSettings,
	proposal?: TextureCookProposal
): CookedTextureEstimate {
	const facts = proposal ? applyProposal(saved, proposal) : saved;
	const reasons = [...facts.unmodelled];
	const group = settings.textureLodGroups.find((entry) => entry.group === facts.lodGroup) ?? {
		group: facts.lodGroup,
		...UNLISTED_GROUP,
		mipGenSettings: "TMGS_SimpleAverage"
	};
	if (facts.sourceWidth <= 0 || facts.sourceHeight <= 0) reasons.push("source has no size");
	if (facts.sourceSlices !== 1 || facts.sourceLayers !== 1) reasons.push("layered source");
	if (facts.mipGenSettings === "TMGS_LeaveExistingMips") reasons.push("existing source mips");
	if (group?.mipLoadOptions === "OnlyFirstMip") reasons.push("MipLoadOptions OnlyFirstMip");
	if (reasons.length > 0) {
		return { status: "unavailable", objectPath: facts.objectPath, reasons };
	}
	let { width, height } = powerOfTwoTarget(facts, facts.sourceWidth, facts.sourceHeight);
	if (facts.maxTextureSize > 0) {
		while (width > facts.maxTextureSize || height > facts.maxTextureSize) {
			width = Math.max(width >> 1, 1);
			height = Math.max(height >> 1, 1);
		}
	}
	const lodBias = Math.max(calculateLodBias(width, height, facts, group, settings), 0);
	const built = { width, height };
	width = Math.max(width >> lodBias, 1);
	height = Math.max(height >> lodBias, 1);
	const choice = defaultTextureFormatName(facts, width, height, settings);
	const alpha = alphaUse(facts, choice.name);
	if (!alpha) {
		return {
			status: "unavailable",
			objectPath: facts.objectPath,
			reasons: ["source alpha range not recorded (DXT1 or DXT5)"]
		};
	}
	const noMips = finalMipGenSettings(facts, group) === "TMGS_NoMipmaps";
	const layout = PIXEL_FORMATS[alpha.format];
	// The texture is built with every mip; the cook then drops the first lodBias of them.
	const fullChain = mipChain(
		built.width,
		built.height,
		noMips ? 1 : floorLog2(Math.max(built.width, built.height)) + 1,
		alpha.format
	);
	const mips = fullChain.slice(Math.min(lodBias, fullChain.length - 1));
	const totalBytes = mips.reduce((sum, mip) => sum + mip.bytes, 0);
	const resident = residentReason(facts) ?? (mips.length <= 1 ? "single_mip" : undefined);
	// TextureDerivedData.cpp SerializeCooked: the split uses the full chain, then the kept mips.
	const residentMips = resident
		? mips.length
		: Math.min(
				nonStreamingMips(
					fullChain,
					layout.block === 4,
					settings.minTextureResidentMipCount ?? 7
				),
				mips.length
			);
	const residentBytes = mips
		.slice(mips.length - residentMips)
		.reduce((sum, mip) => sum + mip.bytes, 0);
	const estimate: CookedTextureEstimate = {
		status: "estimated",
		objectPath: facts.objectPath,
		textureFormatName: choice.name,
		pixelFormat: layout.name,
		alpha: alpha.alpha,
		lodBias,
		topMip: { width, height },
		mips,
		totalBytes,
		streaming: resident
			? { status: "resident", reason: resident }
			: {
					status: "streamed",
					residentMips,
					residentBytes,
					streamedBytes: totalBytes - residentBytes
				}
	};
	if (!choice.uncompressedReason) return estimate;
	return { ...estimate, uncompressedReason: choice.uncompressedReason };
}

/**
 * Facts for fixing a block-compressed texture whose built size is not a multiple of 4: the
 * size after padding the source by edge-pixel replication, and what it would then cook to.
 * UE Shed never resizes content; the host or an artist applies any change.
 */
export function multipleOfFourPadding(
	facts: TextureCookFacts,
	settings: TextureCookSettings
):
	| { readonly width: number; readonly height: number; readonly estimate: CookedTextureEstimate }
	| undefined {
	const current = estimateCookedTexture(facts, settings);
	if (current.status !== "estimated" || current.uncompressedReason !== "not_multiple_of_4") {
		return undefined;
	}
	const width = Math.ceil(facts.sourceWidth / 4) * 4;
	const height = Math.ceil(facts.sourceHeight / 4) * 4;
	return {
		width,
		height,
		estimate: estimateCookedTexture(facts, settings, { sourceSize: { width, height } })
	};
}
