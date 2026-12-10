import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { useSavedFixtureProject } from "../../../fixtures/unreal-project/saved-project.test-support.js";
import { runSuccessfulCli } from "./cli-in-process.test-support.js";

const reader = process.env.UE_SHED_UASSET_EXECUTABLE;
const fixture = useSavedFixtureProject();

interface Report {
	readonly status: string;
	readonly coverage: Record<string, number>;
	readonly findings: readonly {
		readonly ruleId: string;
		readonly objectPath: string;
		readonly remediation?: { readonly kind: string };
	}[];
}

describe.skipIf(!reader)("ue-shed audit cooked-textures", () => {
	it("estimates every fixture texture and applies the project policy", async () => {
		const stdout = await runSuccessfulCli([
			"audit",
			"cooked-textures",
			fixture.root,
			"--policy",
			join(fixture.root, "FixtureSource/Audits/cooked-texture-policy.json"),
			"--reader",
			reader!
		]);
		// SAFETY: the command prints one CookedTextureAuditReport as JSON.
		const report = JSON.parse(stdout) as Report;
		expect(report.status).toBe("complete");
		expect(report.coverage).toEqual({
			texturePackages: 44,
			textures: 44,
			excluded: 2,
			estimated: 41,
			unavailable: 1,
			failedPackages: 0
		});
		const name = (objectPath: string) => objectPath.split(".")[1];
		expect(
			report.findings.map(
				(finding) =>
					`${finding.ruleId} ${name(finding.objectPath)} ${finding.remediation?.kind ?? "-"}`
			)
		).toEqual([
			"world-total-bytes T_Cook_BC7_512 max_texture_size",
			"cooked-block-formats T_Cook_ColorLookup_256x16 -",
			"cooked-block-formats T_Cook_CompressionNone_128 -",
			"cooked-block-formats T_Cook_GrayLinear_128 -",
			"cooked-block-formats T_Cook_GraySRGB_128 -",
			"cooked-block-formats T_Cook_HDR_64 -",
			"cooked-block-formats T_Cook_HDRSourceIcon_64 -",
			"cooked-block-formats T_Cook_NonMultiple4_130x66 pad_to_multiple_of_4",
			"uncompressed-fallback T_Cook_NonMultiple4_130x66 pad_to_multiple_of_4",
			"cooked-block-formats T_Cook_Tiny_2x2 -",
			"uncompressed-fallback T_Cook_Tiny_2x2 -",
			"cooked-block-formats T_Cook_UI_300x180 -",
			"ui-resident-bytes T_Audit_UI_1024x512 max_texture_size",
			"ui-resident-bytes T_Audit_UI_2048x1024 max_texture_size",
			"world-total-bytes T_Audit_World_1024 max_texture_size",
			"world-total-bytes T_Audit_World_2048x1024 max_texture_size"
		]);
	});
});

describe.skipIf(!reader)("ue-shed audit sprites", () => {
	it("lists the sprites Unreal rescales when their sheet changed size", async () => {
		const run = async (extra: readonly string[]) =>
			// SAFETY: the command prints one PaperSpriteAuditReport as JSON.
			JSON.parse(
				await runSuccessfulCli([
					"audit",
					"sprites",
					fixture.root,
					...extra,
					"--reader",
					reader!
				])
			) as {
				readonly coverage: { readonly sprites: number };
				readonly sprites: readonly { readonly status: string; readonly coverage: string }[];
			};
		const rescaled = await run([]);
		expect(rescaled.coverage.sprites).toBe(3);
		expect(rescaled.sprites.map((sprite) => `${sprite.status} ${sprite.coverage}`)).toEqual([
			"rescaled_on_load sub_rect",
			"rescaled_on_load whole"
		]);
		const kept = await run(["--no-sprite-resize"]);
		expect(kept.sprites.map((sprite) => sprite.status)).toEqual([
			"stale_rectangle",
			"stale_rectangle"
		]);
	});
});

describe("ue-shed audit texture-log", () => {
	it("summarizes Unreal's texture-memory console output", async () => {
		const stdout = await runSuccessfulCli([
			"audit",
			"texture-log",
			join(fixture.root, "FixtureExpected/texture-audit/console.ue5.7.log"),
			"--top",
			"3"
		]);
		// SAFETY: the command prints one TextureMemoryLogSummary as JSON.
		const summary = JSON.parse(stdout) as {
			readonly listings: readonly { readonly format: string }[];
			readonly residency: { readonly garbageCollectedBetween: boolean };
			readonly holders: readonly { readonly objectPath: string }[];
		};
		expect(summary.listings.map((listing) => listing.format)).toEqual(["text", "text", "csv"]);
		expect(summary.residency.garbageCollectedBetween).toBe(true);
		expect(summary.holders.map((entry) => entry.objectPath)).toEqual([
			"/Engine/EngineResources/DefaultTexture.DefaultTexture"
		]);
	});
});
