import { fileURLToPath } from "node:url";
import { ManagedRuntime } from "effect";
import { afterAll, describe, expect, it } from "vitest";
import { assetReaderLayer, type SavedAssetInspection } from "@ue-shed/unreal-assets";
import { TEXTURE_COOK_PROPERTIES, textureCookFactsFromInspection } from "./cooked-texture.js";
import {
	PAPER_SPRITE_PROPERTIES,
	TEXTURE_IMPORTED_SIZE_PROPERTIES,
	paperSpriteFacts,
	textureImportedSize
} from "./paper-sprite.js";
import { foldProjectAssets } from "./saved-assets.js";

const executable = process.env.UE_SHED_UASSET_EXECUTABLE;
const projectRoot =
	process.env.UE_SHED_TEXTURE_AUDIT_PROJECT ??
	fileURLToPath(new URL("../../../fixtures/unreal-project/", import.meta.url));
const runtime = ManagedRuntime.make(assetReaderLayer({ executable: executable! }));
afterAll(() => runtime.dispose());

const extract = (classes: readonly string[], properties?: readonly string[]) =>
	runtime.runPromise(
		foldProjectAssets(
			{ projectRoot, classes, ...(properties === undefined ? undefined : { properties }) },
			new Array<SavedAssetInspection>(),
			(inspections, inspection) => {
				inspections.push(inspection);
			}
		)
	);

describe.skipIf(!executable)("asset extraction keeping only named properties", () => {
	it("keeps every property the cook facts and sprite checks read", async () => {
		const texture = "/Script/Engine.Texture2D";
		const textures = await extract([texture]);
		const cook = await extract([texture], TEXTURE_COOK_PROPERTIES);
		const sizes = await extract([texture], TEXTURE_IMPORTED_SIZE_PROPERTIES);
		const cookFacts = (folded: typeof textures) =>
			folded.state.flatMap(textureCookFactsFromInspection);
		const importedSizes = (folded: typeof textures) =>
			folded.state.flatMap((inspection) => inspection.assets.map(textureImportedSize));
		expect(cookFacts(textures).length).toBeGreaterThan(0);
		expect(cookFacts(cook)).toEqual(cookFacts(textures));
		expect(importedSizes(sizes)).toEqual(importedSizes(textures));
		expect(JSON.stringify(cook.state).length).toBeLessThan(
			JSON.stringify(textures.state).length
		);

		const sprite = "/Script/Paper2D.PaperSprite";
		const spriteFacts = (folded: typeof textures) =>
			folded.state.flatMap((inspection) => inspection.assets.map(paperSpriteFacts));
		const sprites = await extract([sprite]);
		expect(spriteFacts(sprites).length).toBeGreaterThan(0);
		expect(spriteFacts(await extract([sprite], PAPER_SPRITE_PROPERTIES))).toEqual(
			spriteFacts(sprites)
		);
	}, 60_000);
});
