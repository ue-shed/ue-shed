import { describe, expect, it } from "vitest";
import {
	estimateCookedTexture,
	multipleOfFourPadding,
	unrealBaseTextureLodGroups,
	type TextureCookFacts,
	type TextureCookSettings
} from "./cooked-texture.js";

const settings: TextureCookSettings = {
	schemaVersion: 1,
	textureLodGroups: unrealBaseTextureLodGroups
};

const facts = (changes: Partial<TextureCookFacts> = {}): TextureCookFacts => ({
	objectPath: "/Game/T_Test.T_Test",
	sourceWidth: 256,
	sourceHeight: 256,
	sourceFormat: "TSF_BGRA8",
	sourceSlices: 1,
	sourceLayers: 1,
	sourceMips: 1,
	sourceAlphaMinimum: 1,
	compressionSettings: "TC_Default",
	compressionNoAlpha: false,
	compressionForceAlpha: false,
	compressionNone: false,
	sRGB: true,
	lodGroup: "TEXTUREGROUP_World",
	lodBias: 0,
	maxTextureSize: 0,
	mipGenSettings: "TMGS_FromTextureGroup",
	neverStream: false,
	powerOfTwoMode: "None",
	resizeDuringBuild: { x: 0, y: 0 },
	availability: "GPU",
	chromaKey: false,
	unmodelled: [],
	...changes
});

describe("estimateCookedTexture", () => {
	it("keeps the smallest seven mips resident and streams the rest", () => {
		const estimate = estimateCookedTexture(facts(), settings);
		expect(estimate).toMatchObject({
			status: "estimated",
			textureFormatName: "AutoDXT",
			pixelFormat: "PF_DXT1",
			alpha: "opaque",
			totalBytes: 43_704,
			streaming: {
				status: "streamed",
				residentMips: 7,
				residentBytes: 2_744,
				streamedBytes: 40_960
			}
		});
	});

	it("drops LOD-biased top mips but splits residency on the full chain", () => {
		const estimate = estimateCookedTexture(
			facts({ sourceWidth: 1024, sourceHeight: 1024, lodBias: 2 }),
			settings
		);
		expect(estimate.status === "estimated" && estimate.mips.length).toBe(9);
		expect(estimate).toMatchObject({
			lodBias: 2,
			topMip: { width: 256, height: 256 },
			streaming: { status: "streamed", residentMips: 7 }
		});
	});

	it("reports why a texture stays resident", () => {
		const reason = (changes: Partial<TextureCookFacts>) => {
			const estimate = estimateCookedTexture(facts(changes), settings);
			return estimate.status === "estimated" && estimate.streaming.status === "resident"
				? estimate.streaming.reason
				: undefined;
		};
		expect(reason({ neverStream: true })).toBe("never_stream");
		expect(reason({ lodGroup: "TEXTUREGROUP_UI" })).toBe("ui_texture_group");
		expect(reason({ mipGenSettings: "TMGS_NoMipmaps" })).toBe("no_mipmaps");
		expect(reason({ sourceWidth: 300, sourceHeight: 180 })).toBe("non_power_of_two_source");
	});

	it("falls back to uncompressed BGRA8 when the built size is not a multiple of 4", () => {
		const current = facts({ sourceWidth: 130, sourceHeight: 66 });
		expect(estimateCookedTexture(current, settings)).toMatchObject({
			textureFormatName: "BGRA8",
			pixelFormat: "PF_B8G8R8A8",
			uncompressedReason: "not_multiple_of_4",
			totalBytes: 45_632
		});
		const padding = multipleOfFourPadding(current, settings);
		expect(padding).toMatchObject({
			width: 132,
			height: 68,
			estimate: { pixelFormat: "PF_DXT1" }
		});
		expect(multipleOfFourPadding(facts(), settings)).toBeUndefined();
	});

	it("compares a proposed compression change against the saved one", () => {
		const saved = facts({ compressionSettings: "TC_BC7" });
		const before = estimateCookedTexture(saved, settings);
		const after = estimateCookedTexture(saved, settings, { compressionSettings: "TC_Default" });
		expect(before.status === "estimated" && before.totalBytes).toBe(87_408);
		expect(after.status === "estimated" && after.totalBytes).toBe(43_704);
	});

	it("gives a group missing from the settings Unreal's FTextureLODGroup defaults", () => {
		const estimate = estimateCookedTexture(
			facts({ lodGroup: "TEXTUREGROUP_ColorLookupTable", sourceWidth: 8192 }),
			settings
		);
		expect(estimate).toMatchObject({
			topMip: { width: 4096 },
			uncompressedReason: "uncompressed_texture_group"
		});
	});

	it("declines settings it does not model", () => {
		expect(estimateCookedTexture(facts({ unmodelled: ["virtual texture"] }), settings)).toEqual(
			{
				status: "unavailable",
				objectPath: "/Game/T_Test.T_Test",
				reasons: ["virtual texture"]
			}
		);
		const onlyFirstMip = estimateCookedTexture(facts(), {
			...settings,
			textureLodGroups: [
				{ ...unrealBaseTextureLodGroups[0]!, mipLoadOptions: "OnlyFirstMip" }
			]
		});
		expect(onlyFirstMip.status).toBe("unavailable");
		expect(
			estimateCookedTexture(facts({ sourceAlphaMinimum: undefined }), settings)
		).toMatchObject({ status: "unavailable" });
	});
});
