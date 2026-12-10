import { describe, expect, it } from "vitest";
import { evaluateCookedTexturePolicy, type CookedTexturePolicy } from "./cooked-texture-audit.js";
import { AuditRuleId } from "./schema.js";
import type { TextureCookFacts } from "./cooked-texture.js";

const texture = (name: string, changes: Partial<TextureCookFacts> = {}): TextureCookFacts => ({
	objectPath: `/Game/Textures/${name}.${name}`,
	sourceWidth: 1024,
	sourceHeight: 1024,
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

const policy = (rules: CookedTexturePolicy["rules"], exclude?: string[]): CookedTexturePolicy => {
	const base: CookedTexturePolicy = { schemaVersion: 1, name: "Test policy", rules };
	return exclude ? { ...base, exclude } : base;
};

describe("evaluateCookedTexturePolicy", () => {
	it("reports the largest MaxTextureSize that fits a byte maximum", () => {
		const report = evaluateCookedTexturePolicy(
			[texture("T_Big"), texture("T_Small", { sourceWidth: 128, sourceHeight: 128 })],
			policy([
				{
					id: AuditRuleId.make("world-bytes"),
					kind: "cooked_bytes_maximum",
					measure: "total",
					maximumBytes: 200_000,
					severity: "warning"
				}
			])
		);
		expect(report.findings).toHaveLength(1);
		expect(report.findings[0]).toMatchObject({
			ruleId: "world-bytes",
			objectPath: "/Game/Textures/T_Big.T_Big",
			remediation: { kind: "max_texture_size", maxTextureSize: 512, totalBytes: 174_776 }
		});
		expect(report.totals.totalBytes).toBe(699_064 + 10_936);
	});

	it("applies matches and exclusions from the policy only", () => {
		const report = evaluateCookedTexturePolicy(
			[
				texture("T_Odd", { sourceWidth: 130, sourceHeight: 66 }),
				texture("T_OddUI", {
					sourceWidth: 130,
					sourceHeight: 66,
					lodGroup: "TEXTUREGROUP_UI"
				}),
				texture("T_Skipped", { sourceWidth: 6, sourceHeight: 6 })
			],
			policy(
				[
					{
						id: AuditRuleId.make("fallback"),
						kind: "uncompressed_fallback",
						match: { textureGroups: ["TEXTUREGROUP_World"] },
						severity: "error"
					}
				],
				["/Game/Textures/T_Skipped"]
			)
		);
		expect(report.excluded).toBe(1);
		expect(report.findings.map((finding) => finding.objectPath)).toEqual([
			"/Game/Textures/T_Odd.T_Odd"
		]);
		expect(report.findings[0]?.remediation).toEqual({
			kind: "pad_to_multiple_of_4",
			width: 132,
			height: 68,
			pixelFormat: "PF_DXT1",
			totalBytes: 6_176
		});
	});

	it("counts textures the model declines without judging them", () => {
		const report = evaluateCookedTexturePolicy(
			[texture("T_Virtual", { unmodelled: ["virtual texture"] })],
			policy([
				{
					id: AuditRuleId.make("formats"),
					kind: "pixel_format_allowed",
					pixelFormats: ["PF_BC7"],
					severity: "warning"
				}
			])
		);
		expect(report.unavailable).toBe(1);
		expect(report.findings).toEqual([]);
		expect(report.totals.totalBytes).toBe(0);
	});
});
