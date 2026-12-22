import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { ManagedRuntime } from "effect";
import { afterAll, describe, expect, it } from "vitest";
import { assetReaderLayer, readSavedAsset } from "@ue-shed/unreal-assets";
import {
	checkPaperSprite,
	paperSpriteFacts,
	textureImportedSize,
	type Vector2
} from "./paper-sprite.js";

interface LoadedSprite {
	readonly objectPath: string;
	readonly sourceTexture: string;
	readonly textureImportedSize: { readonly width: number; readonly height: number };
	readonly loadedSourceUV: Vector2;
	readonly loadedSourceDimension: Vector2;
	readonly loadedSourceTextureDimension: Vector2;
}

const executable = process.env.UE_SHED_UASSET_EXECUTABLE;
// The engine matrix points this at a project the other engine generated.
const generatedProject = process.env.UE_SHED_TEXTURE_AUDIT_PROJECT;
const fixtureRoot = fileURLToPath(new URL("../../../fixtures/unreal-project/", import.meta.url));
const expected = join(fixtureRoot, "FixtureExpected", "texture-audit");
const runtime = ManagedRuntime.make(assetReaderLayer({ executable: executable! }));
afterAll(() => runtime.dispose());

const read = async (objectPath: string) => {
	const file = `${objectPath.slice("/Game/".length).split(".")[0]}.uasset`;
	const inspection = await runtime.runPromise(
		readSavedAsset({ assetPath: join(generatedProject ?? fixtureRoot, "Content", file) })
	);
	return inspection.assets;
};

describe.skipIf(!executable)("Paper2D sprite rescale against Unreal", () => {
	it.each(["5.7", "5.8"])(
		"predicts the rectangles Unreal %s has after loading each sprite",
		async (engine) => {
			// SAFETY: the fixture commandlet writes this file with exactly these fields.
			const evidence = JSON.parse(
				await readFile(join(expected, `paper-sprites.ue${engine}.json`), "utf8")
			) as { sprites: readonly LoadedSprite[] };
			const statuses: string[] = [];
			for (const loaded of evidence.sprites) {
				const sprite = (await read(loaded.objectPath)).flatMap((asset) => {
					const facts = paperSpriteFacts(asset);
					return facts ? [facts] : [];
				})[0]!;
				const textureSize = (await read(loaded.sourceTexture)).flatMap((asset) => {
					const size = textureImportedSize(asset);
					return size ? [size] : [];
				})[0];
				expect(textureSize).toEqual({
					x: loaded.textureImportedSize.width,
					y: loaded.textureImportedSize.height
				});
				const check = checkPaperSprite(sprite, textureSize, true);
				statuses.push(
					`${loaded.objectPath.split(".")[1]} ${check.status}` +
						("coverage" in check ? ` ${check.coverage}` : "")
				);
				const predicted =
					check.status === "rescaled_on_load"
						? {
								uv: check.loaded?.uv,
								dimension: check.loaded?.dimension,
								texture: check.textureSize
							}
						: {
								uv: sprite.sourceUV,
								dimension: sprite.sourceDimension,
								texture: sprite.sourceTextureDimension
							};
				expect(predicted, loaded.objectPath).toEqual({
					uv: loaded.loadedSourceUV,
					dimension: loaded.loadedSourceDimension,
					texture: loaded.loadedSourceTextureDimension
				});
			}
			expect(statuses).toEqual([
				"SPR_Resized_SubRect rescaled_on_load sub_rect",
				"SPR_Resized_Whole rescaled_on_load whole",
				"SPR_Stable_SubRect matches"
			]);
		},
		60_000
	);
});
