import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { ManagedRuntime } from "effect";
import { afterAll, describe, expect, it } from "vitest";
import { assetReaderLayer, readSavedAsset } from "@ue-shed/unreal-assets";
import {
	estimateCookedTexture,
	textureCookFactsFromInspection,
	unrealBaseTextureLodGroups,
	type CookedMip
} from "./cooked-texture.js";

interface EngineTexture {
	readonly objectPath: string;
	readonly builtSize: { readonly width: number; readonly height: number };
	readonly textureFormatName: string;
	readonly pixelFormat: string;
	readonly mips: readonly CookedMip[];
}

const executable = process.env.UE_SHED_UASSET_EXECUTABLE;
// The engine matrix points this at a project the other engine generated.
const generatedProject = process.env.UE_SHED_TEXTURE_AUDIT_PROJECT;
const fixtureRoot = fileURLToPath(new URL("../../../fixtures/unreal-project/", import.meta.url));
const expected = join(fixtureRoot, "FixtureExpected", "texture-audit");
const runtime = ManagedRuntime.make(assetReaderLayer({ executable: executable! }));
afterAll(() => runtime.dispose());

const packageFile = (root: string, objectPath: string) =>
	join(root, "Content", `${objectPath.slice("/Game/".length).split(".")[0]}.uasset`);

describe.skipIf(!executable)("cooked texture estimate against Unreal", () => {
	it.each(["5.7", "5.8"])(
		"matches what Unreal %s builds for every fixture texture",
		async (engine) => {
			// SAFETY: the fixture commandlet writes this file with exactly these fields.
			const evidence = JSON.parse(
				await readFile(join(expected, `texture-cook.ue${engine}.json`), "utf8")
			) as { minTextureResidentMipCount: number; textures: readonly EngineTexture[] };
			const settings = {
				schemaVersion: 1 as const,
				textureLodGroups: unrealBaseTextureLodGroups,
				minTextureResidentMipCount: evidence.minTextureResidentMipCount
			};
			const root = generatedProject ?? fixtureRoot;
			const unavailable: string[] = [];
			for (const texture of evidence.textures) {
				const inspection = await runtime.runPromise(
					readSavedAsset({ assetPath: packageFile(root, texture.objectPath) })
				);
				const [facts] = textureCookFactsFromInspection(inspection);
				expect(facts?.objectPath).toBe(texture.objectPath);
				const estimate = estimateCookedTexture(facts!, settings);
				if (estimate.status === "unavailable") {
					unavailable.push(texture.objectPath.split(".")[1]!);
					continue;
				}
				const cookedTop = texture.mips.findIndex(
					(mip) =>
						mip.width === texture.builtSize.width &&
						mip.height === texture.builtSize.height
				);
				expect(
					{
						objectPath: estimate.objectPath,
						textureFormatName: estimate.textureFormatName,
						pixelFormat: estimate.pixelFormat,
						topMip: estimate.topMip,
						mips: estimate.mips
					},
					texture.objectPath
				).toEqual({
					objectPath: texture.objectPath,
					textureFormatName: texture.textureFormatName.replace(/^TFO_/, ""),
					pixelFormat: texture.pixelFormat,
					topMip: texture.builtSize,
					mips: texture.mips.slice(cookedTop)
				});
			}
			// Colour adjustments change the alpha the cook sees; the model declines them.
			expect(unavailable).toEqual(["T_Cook_Adjusted_128"]);
		},
		60_000
	);

	it.each(["5.7", "5.8"])(
		"streams exactly the mip bytes a Unreal %s Windows cook writes to .ubulk",
		async (engine) => {
			// SAFETY: the committed cook evidence lists each texture with its .ubulk size.
			const cooked = JSON.parse(
				await readFile(join(expected, `cooked-bulk.ue${engine}.json`), "utf8")
			) as { textures: readonly { objectPath: string; streamedBytes: number }[] };
			const settings = {
				schemaVersion: 1 as const,
				textureLodGroups: unrealBaseTextureLodGroups
			};
			const actual: Record<string, number> = {};
			const wanted: Record<string, number> = {};
			for (const texture of cooked.textures) {
				const inspection = await runtime.runPromise(
					readSavedAsset({ assetPath: packageFile(fixtureRoot, texture.objectPath) })
				);
				const estimate = estimateCookedTexture(
					textureCookFactsFromInspection(inspection)[0]!,
					settings
				);
				if (estimate.status !== "estimated") continue;
				actual[texture.objectPath] =
					estimate.streaming.status === "streamed" ? estimate.streaming.streamedBytes : 0;
				wanted[texture.objectPath] = texture.streamedBytes;
			}
			expect(Object.keys(actual)).toHaveLength(cooked.textures.length - 1);
			expect(actual).toEqual(wanted);
		},
		60_000
	);
});
