import type { AssetReader, SavedAssetInspection, SavedProperty } from "@ue-shed/unreal-assets";
import { Effect } from "effect";
import { foldProjectAssets, packageFiles } from "./saved-assets.js";
import type { ScanDiagnostic } from "./schema.js";
import type { TextureAuditScanError } from "./texture.js";

const PAPER_SPRITE_CLASS = "/Script/Paper2D.PaperSprite";
const TEXTURE2D_CLASS = "/Script/Engine.Texture2D";
/** The tagged properties `paperSpriteFacts` reads; its vectors are native structs. */
export const PAPER_SPRITE_PROPERTIES: readonly string[] = [
	"SourceTexture",
	"SourceTextureDimension",
	"SourceUV",
	"SourceDimension"
];
/** The tagged properties `textureImportedSize` reads, by name at any depth. */
export const TEXTURE_IMPORTED_SIZE_PROPERTIES: readonly string[] = [
	"Source",
	"Blocks",
	"SizeX",
	"SizeY"
];

// Paper2D's load-time sprite rescale (PaperSprite.cpp PostLoad, NeedRescaleSpriteData and
// RescaleSpriteData; identical in Unreal 5.7 and 5.8) predicted from saved packages.

export interface Vector2 {
	readonly x: number;
	readonly y: number;
}

/** The saved sprite rectangle and the texture size it was made against. */
export interface PaperSpriteFacts {
	readonly objectPath: string;
	readonly sourceTexture: string | undefined;
	/** `SourceTextureDimension`: the texture size when the rectangle was last set; zero if never. */
	readonly sourceTextureDimension: Vector2;
	readonly sourceUV: Vector2;
	readonly sourceDimension: Vector2;
}

export type PaperSpriteCheck =
	| { readonly status: "matches"; readonly objectPath: string }
	| {
			readonly status: "no_source_texture" | "texture_not_found" | "no_recorded_size";
			readonly objectPath: string;
			readonly sourceTexture?: string;
	  }
	| {
			/** Unreal rescales the rectangle when it loads the sprite in the editor. */
			readonly status: "rescaled_on_load" | "stale_rectangle";
			readonly objectPath: string;
			readonly sourceTexture: string;
			/** `whole` covers the full texture; `sub_rect` covers part of a sheet. */
			readonly coverage: "whole" | "sub_rect";
			readonly savedTextureSize: Vector2;
			readonly textureSize: Vector2;
			readonly scale: Vector2;
			readonly saved: { readonly uv: Vector2; readonly dimension: Vector2 };
			/** The rectangle after Unreal's rescale; absent when the project turns rescaling off. */
			readonly loaded?: { readonly uv: Vector2; readonly dimension: Vector2 };
			/** True when the rescaled rectangle does not land on whole pixels. */
			readonly fractionalPixels: boolean;
	  };

const find = (properties: readonly SavedProperty[], name: string) =>
	properties.find((property) => property.name === name);

function vector(properties: readonly SavedProperty[], name: string): Vector2 {
	const property = find(properties, name);
	if (property?.value_kind !== "native_struct") return { x: 0, y: 0 };
	const component = (field: string) => {
		const value = property.fields.find((entry) => entry.name === field)?.value;
		return value && (value.value_kind === "double" || value.value_kind === "float")
			? (value.value ?? 0)
			: 0;
	};
	return { x: component("X"), y: component("Y") };
}

type SavedAsset = SavedAssetInspection["assets"][number];

/** Reads the rectangle facts of one decoded `PaperSprite` export. */
export function paperSpriteFacts(asset: SavedAsset): PaperSpriteFacts | undefined {
	if (asset.kind !== "UObject" || asset.class_path !== PAPER_SPRITE_CLASS) {
		return undefined;
	}
	const texture = find(asset.properties, "SourceTexture");
	return {
		objectPath: asset.object_path,
		sourceTexture:
			texture?.value_kind === "soft_object_path" && texture.value ? texture.value : undefined,
		sourceTextureDimension: vector(asset.properties, "SourceTextureDimension"),
		sourceUV: vector(asset.properties, "SourceUV"),
		sourceDimension: vector(asset.properties, "SourceDimension")
	};
}

/**
 * The size Paper2D compares against: UTexture2D::GetImportedSize, which in the editor is the
 * source's logical size (Texture2D.cpp). UDIM sources are left out.
 */
export function textureImportedSize(asset: SavedAsset): Vector2 | undefined {
	if (asset.kind !== "UObject" || asset.class_path !== TEXTURE2D_CLASS) {
		return undefined;
	}
	const source = find(asset.properties, "Source");
	if (source?.value_kind !== "struct" || find(source.properties, "Blocks")) return undefined;
	const size = (name: string) => {
		const property = find(source.properties, name);
		return property?.value_kind === "int" ? property.value : 0;
	};
	return { x: size("SizeX"), y: size("SizeY") };
}

const isWhole = (value: number) => Math.abs(value - Math.round(value)) < 1e-6;

/**
 * Predicts what Unreal does with a sprite's rectangle when it loads. `resizeSpriteData` is the
 * project's `bResizeSpriteDataToMatchTextures` (PaperRuntimeSettings; Unreal's default is true).
 */
export function checkPaperSprite(
	sprite: PaperSpriteFacts,
	textureSize: Vector2 | undefined,
	resizeSpriteData: boolean
): PaperSpriteCheck {
	const { objectPath, sourceTexture } = sprite;
	if (!sourceTexture) return { status: "no_source_texture", objectPath };
	if (!textureSize || textureSize.x === 0 || textureSize.y === 0) {
		return { status: "texture_not_found", objectPath, sourceTexture };
	}
	const saved = sprite.sourceTextureDimension;
	if (saved.x === 0 && saved.y === 0)
		return { status: "no_recorded_size", objectPath, sourceTexture };
	if (saved.x === textureSize.x && saved.y === textureSize.y)
		return { status: "matches", objectPath };
	// RescaleSpriteData skips a zero component instead of dividing by it.
	if (saved.x === 0 || saved.y === 0)
		return { status: "no_recorded_size", objectPath, sourceTexture };
	const scale = { x: textureSize.x / saved.x, y: textureSize.y / saved.y };
	const rescale = (value: Vector2) => ({ x: value.x * scale.x, y: value.y * scale.y });
	const coverage =
		sprite.sourceUV.x === 0 &&
		sprite.sourceUV.y === 0 &&
		sprite.sourceDimension.x === saved.x &&
		sprite.sourceDimension.y === saved.y
			? "whole"
			: "sub_rect";
	const loaded = { uv: rescale(sprite.sourceUV), dimension: rescale(sprite.sourceDimension) };
	const fractionalPixels = ![
		loaded.uv.x,
		loaded.uv.y,
		loaded.dimension.x,
		loaded.dimension.y
	].every(isWhole);
	const result = {
		objectPath,
		sourceTexture,
		coverage,
		savedTextureSize: saved,
		textureSize,
		scale,
		saved: { uv: sprite.sourceUV, dimension: sprite.sourceDimension },
		fractionalPixels
	} as const;
	return resizeSpriteData
		? { status: "rescaled_on_load", ...result, loaded }
		: { status: "stale_rectangle", ...result };
}

export interface PaperSpriteAuditReport {
	readonly schemaVersion: 1;
	readonly status: "complete" | "partial";
	readonly resizeSpriteData: boolean;
	readonly coverage: { readonly sprites: number; readonly failedPackages: number };
	/** Every sprite whose check is not `matches`. */
	readonly sprites: readonly PaperSpriteCheck[];
	readonly diagnostics: readonly ScanDiagnostic[];
}

/** `/Game/A/T_Rock` from an object path such as `/Game/A/T_Rock.T_Rock`. */
const packageName = (objectPath: string) => objectPath.split(".", 1)[0]!;

/** Diagnostics of both passes, each package's once. */
function mergeDiagnostics(
	first: readonly ScanDiagnostic[],
	second: readonly ScanDiagnostic[]
): readonly ScanDiagnostic[] {
	const key = (diagnostic: ScanDiagnostic) =>
		`${diagnostic.filePath}\0${diagnostic.code}\0${diagnostic.message}`;
	const seen = new Set(first.map(key));
	return [...first, ...second.filter((diagnostic) => !seen.has(key(diagnostic)))];
}

/** Checks every saved Paper2D sprite against the current size of its source texture. */
export const auditPaperSprites = Effect.fn("AssetAudits.auditPaperSprites")(function* (options: {
	readonly projectRoot: string;
	readonly resizeSpriteData: boolean;
}): Effect.fn.Return<PaperSpriteAuditReport, TextureAuditScanError, AssetReader> {
	// Sprites first, then only the textures they name: a project holds far more textures than
	// its sprites use. Only the sprites' facts and the texture sizes are kept.
	const spriteScan = yield* foldProjectAssets(
		{
			classes: [PAPER_SPRITE_CLASS],
			projectRoot: options.projectRoot,
			properties: PAPER_SPRITE_PROPERTIES
		},
		new Array<PaperSpriteFacts>(),
		(sprites, inspection) => {
			for (const asset of inspection.assets) {
				const facts = paperSpriteFacts(asset);
				if (facts) sprites.push(facts);
			}
		}
	);
	const sprites = spriteScan.state;
	const files = yield* packageFiles(
		options.projectRoot,
		sprites.flatMap((sprite) =>
			sprite.sourceTexture ? [packageName(sprite.sourceTexture)] : []
		)
	);
	// Texture sizes by lower-cased object path: Unreal names ignore case, so a sprite may
	// reference `/Game/A/t_rock` saved as `T_Rock`.
	const textureScan =
		files.length === 0
			? { state: new Map<string, Vector2>(), diagnostics: [] }
			: yield* foldProjectAssets(
					{
						classes: [TEXTURE2D_CLASS],
						projectRoot: options.projectRoot,
						paths: files,
						properties: TEXTURE_IMPORTED_SIZE_PROPERTIES
					},
					new Map<string, Vector2>(),
					(textures, inspection) => {
						for (const asset of inspection.assets) {
							const size = textureImportedSize(asset);
							if (size && asset.kind === "UObject")
								textures.set(asset.object_path.toLowerCase(), size);
						}
					}
				);
	const textures = textureScan.state;
	const diagnostics = mergeDiagnostics(spriteScan.diagnostics, textureScan.diagnostics);
	const checks = sprites
		.map((sprite) =>
			checkPaperSprite(
				sprite,
				sprite.sourceTexture ? textures.get(sprite.sourceTexture.toLowerCase()) : undefined,
				options.resizeSpriteData
			)
		)
		.filter((check) => check.status !== "matches")
		.sort((left, right) => left.objectPath.localeCompare(right.objectPath));
	return {
		schemaVersion: 1,
		status: diagnostics.length > 0 ? "partial" : "complete",
		resizeSpriteData: options.resizeSpriteData,
		coverage: { sprites: sprites.length, failedPackages: diagnostics.length },
		sprites: checks,
		diagnostics
	};
});
