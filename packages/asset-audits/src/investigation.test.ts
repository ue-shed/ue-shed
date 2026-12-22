import { Effect, Schema } from "effect";
import { expect, it } from "vitest";
import { AuditRuleId, TextureObjectPath, type TextureAuditReport } from "./schema.js";
import { textureAuditQuery } from "./query.js";
import {
	exportTextureInvestigation,
	textureInvestigationPreset,
	textureInvestigationCsv,
	TextureInvestigationPreset
} from "./investigation.js";

const decodePreset = Schema.decodeUnknownEffect(TextureInvestigationPreset);

const available = <A>(value: A) => ({
	status: "available" as const,
	source: "serialized" as const,
	value
});
const paths = Array.from({ length: 225 }, (_, i) =>
	TextureObjectPath.make(`/Game/UI/T_${String(i).padStart(3, "0")}.T_${i}`)
);
const report: TextureAuditReport = {
	schemaVersion: 1,
	status: "complete",
	ruleSetName: "Captured rules",
	ruleSet: {
		schemaVersion: 1,
		name: "Captured rules",
		rules: [
			{
				id: AuditRuleId.make("power-two"),
				kind: "dimensions_power_of_two",
				severity: "warning"
			}
		]
	},
	coverage: {
		discoveredPackages: 225,
		inspectedPackages: 225,
		textureAssets: 225,
		partialPackages: 0,
		failedPackages: 0
	},
	diagnostics: [],
	distributions: { compression: [], maximumDimension: [], sRGB: [], textureGroup: [] },
	records: paths.map((objectPath) => ({
		objectPath,
		filePath: "Content/UI/texture.uasset",
		dimensions: available({ width: 300, height: 256 }),
		textureGroup: available("TEXTUREGROUP_UI"),
		compression: available("TC_Default"),
		sRGB: available(true),
		mipGeneration: available("TMGS_FromTextureGroup"),
		sourceFormat: available("TSF_BGRA8"),
		sourceMips: available(1),
		packageFileBytes: available(1024)
	})),
	findings: paths.slice(0, 205).map((objectPath) => ({
		objectPath,
		ruleId: AuditRuleId.make("power-two"),
		severity: "warning",
		explanation: "Width is not a power of two.",
		actual: [{ label: "width", value: "300" }],
		expected: [{ label: "width", value: "power of two" }]
	}))
};

it("exports all matching textures and findings using the captured rules", async () => {
	const model = textureAuditQuery(report);
	const query = {
		findingsOnly: true,
		query: "UI",
		selection: { kind: "textureGroup" as const, key: "TEXTUREGROUP_UI" }
	};
	const preset = await Effect.runPromise(textureInvestigationPreset(model, query));
	expect(preset.rules).toEqual(report.ruleSet);
	const decoded = await Effect.runPromise(decodePreset(JSON.parse(JSON.stringify(preset))));
	const document = exportTextureInvestigation(model, decoded, {
		projectRoot: "/project",
		generation: 9,
		authority: "project_files"
	});
	expect(model.search({ ...query, pageSize: 100 }).records).toHaveLength(100);
	expect(document.result.records).toHaveLength(205);
	expect(document.result.findings).toHaveLength(205);
	expect(document.result.coverage.textureAssets).toBe(225);
	expect(textureInvestigationCsv(document).split("\r\n")).toHaveLength(208);
	expect(model.export({ findingsOnly: false, query: "absent" }).records).toEqual([]);
});

it("looks up preview files and captures presets without reading comparison or filter evidence", async () => {
	const original = report.records[0]!;
	const first = {
		...original,
		get dimensions(): typeof original.dimensions {
			throw new Error("Preview and preset lookups must not inspect dimensions");
		}
	};
	const model = textureAuditQuery({
		...report,
		records: [first, { ...original, filePath: "duplicate.uasset" }]
	});
	expect(model.lookup(original.objectPath)?.filePath).toBe(original.filePath);
	expect(model.lookup("absent")).toBeUndefined();
	const preset = await Effect.runPromise(
		textureInvestigationPreset(model, {
			findingsOnly: false,
			query: "",
			selection: { kind: "maximumDimension", key: "257-512" }
		})
	);
	expect(preset.rules).toEqual(report.ruleSet);
});

it("shares cohort metrics across selections while ranking peers for the selected path", () => {
	const missing = { status: "unavailable", reason: "not_serialized" } as const;
	const records = report.records.slice(0, 9).map((record, index) => ({
		...record,
		dimensions:
			index === 8 ? missing : available({ width: index < 6 ? 256 : 1024, height: 128 }),
		packageFileBytes: index === 8 ? missing : record.packageFileBytes
	}));
	const query = textureAuditQuery({
		...report,
		records: records.toReversed(),
		findings: report.findings.slice(5, 6)
	});
	const group = (index: number) => query.record(paths[index]!)?.comparisons[0];
	const first = group(0);
	expect(first?.maximumDimension).toMatchObject({
		availableCount: 8,
		median: 256,
		percentile: 75
	});
	expect(first?.peers.map((peer) => peer.objectPath)).toEqual([paths[5], ...paths.slice(1, 5)]);
	expect(group(6)?.peers.map((peer) => peer.objectPath)).toEqual([
		paths[5],
		...paths.slice(0, 4)
	]);
	expect(group(8)).toMatchObject({
		maximumDimension: { status: "unavailable", availableCount: 8 },
		packageFileBytes: { status: "unavailable", availableCount: 8 }
	});
	expect(group(0)).toEqual(first);
});

it("fails clearly for legacy reports without retained rules and rejects unknown preset versions", async () => {
	const { ruleSet: _rules, ...legacy } = report;
	await expect(
		Effect.runPromise(
			textureInvestigationPreset(textureAuditQuery(legacy), {
				findingsOnly: false,
				query: ""
			})
		)
	).rejects.toMatchObject({ _tag: "InvestigationError" });
	await expect(Effect.runPromise(decodePreset({ schemaVersion: 2 }))).rejects.toBeDefined();
});
