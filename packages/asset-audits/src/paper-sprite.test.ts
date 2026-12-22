import { describe, expect, it } from "vitest";
import { checkPaperSprite, type PaperSpriteFacts } from "./paper-sprite.js";

const sprite = (changes: Partial<PaperSpriteFacts> = {}): PaperSpriteFacts => ({
	objectPath: "/Game/Sprites/SPR_Hero.SPR_Hero",
	sourceTexture: "/Game/Sprites/T_Sheet.T_Sheet",
	sourceTextureDimension: { x: 256, y: 128 },
	sourceUV: { x: 36, y: 20 },
	sourceDimension: { x: 50, y: 30 },
	...changes
});

describe("checkPaperSprite", () => {
	it("rescales a sub-rectangle by the texture's size change, without snapping", () => {
		expect(checkPaperSprite(sprite(), { x: 384, y: 128 }, true)).toMatchObject({
			status: "rescaled_on_load",
			coverage: "sub_rect",
			scale: { x: 1.5, y: 1 },
			loaded: { uv: { x: 54, y: 20 }, dimension: { x: 75, y: 30 } },
			fractionalPixels: false
		});
		expect(
			checkPaperSprite(sprite({ sourceUV: { x: 35, y: 20 } }), { x: 384, y: 128 }, true)
		).toMatchObject({ loaded: { uv: { x: 52.5, y: 20 } }, fractionalPixels: true });
	});

	it("marks a sprite covering the whole texture", () => {
		const whole = sprite({ sourceUV: { x: 0, y: 0 }, sourceDimension: { x: 256, y: 128 } });
		expect(checkPaperSprite(whole, { x: 512, y: 256 }, true)).toMatchObject({
			coverage: "whole",
			loaded: { uv: { x: 0, y: 0 }, dimension: { x: 512, y: 256 } }
		});
	});

	it("keeps the saved rectangle when the project turns rescaling off", () => {
		const check = checkPaperSprite(sprite(), { x: 512, y: 256 }, false);
		expect(check).toMatchObject({ status: "stale_rectangle", coverage: "sub_rect" });
		expect(check).not.toHaveProperty("loaded");
	});

	it("says when Unreal has nothing to compare against", () => {
		const unrecorded = sprite({ sourceTextureDimension: { x: 0, y: 0 } });
		expect(checkPaperSprite(unrecorded, { x: 512, y: 256 }, true).status).toBe(
			"no_recorded_size"
		);
		expect(checkPaperSprite(sprite(), undefined, true).status).toBe("texture_not_found");
		expect(checkPaperSprite(sprite({ sourceTexture: undefined }), undefined, true).status).toBe(
			"no_source_texture"
		);
		expect(checkPaperSprite(sprite(), { x: 256, y: 128 }, true).status).toBe("matches");
	});
});
