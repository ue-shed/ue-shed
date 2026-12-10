import { readFile } from "node:fs/promises";
import { relative } from "node:path";
import { isFullScanEntry, scanSavedProject, type AssetReader } from "@ue-shed/unreal-assets";
import { Effect, Schema } from "effect";
import {
	TextureLodGroupSettings,
	estimateCookedTexture,
	multipleOfFourPadding,
	textureCookFactsFromInspection,
	unrealBaseTextureLodGroups,
	type CookedTextureEstimate,
	type TextureCookFacts,
	type TextureCookSettings
} from "./cooked-texture.js";
import { AuditRuleId, type ScanDiagnostic } from "./schema.js";
import { TextureAuditScanError } from "./texture.js";

const Severity = Schema.Literals(["warning", "error"]);
const PositiveInt = Schema.Int.check(Schema.isGreaterThan(0));

/** Which textures a rule covers; every listed condition must hold. */
export const CookedTextureMatch = Schema.Struct({
	textureGroups: Schema.optionalKey(Schema.Array(Schema.String)),
	/** Object path prefixes such as `/Game/UI/`. */
	pathPrefixes: Schema.optionalKey(Schema.Array(Schema.String))
});
export type CookedTextureMatch = Schema.Schema.Type<typeof CookedTextureMatch>;

export const CookedTextureRule = Schema.Union([
	Schema.Struct({
		id: AuditRuleId,
		kind: Schema.Literal("cooked_bytes_maximum"),
		/** `total` counts every cooked mip; `resident` only those that never stream. */
		measure: Schema.Literals(["total", "resident"]),
		maximumBytes: PositiveInt,
		match: Schema.optionalKey(CookedTextureMatch),
		severity: Severity
	}),
	Schema.Struct({
		id: AuditRuleId,
		kind: Schema.Literal("pixel_format_allowed"),
		/** Unreal pixel format names such as `PF_DXT1` or `PF_BC5`. */
		pixelFormats: Schema.Array(Schema.String).check(Schema.isMinLength(1)),
		match: Schema.optionalKey(CookedTextureMatch),
		severity: Severity
	}),
	Schema.Struct({
		id: AuditRuleId,
		kind: Schema.Literal("uncompressed_fallback"),
		match: Schema.optionalKey(CookedTextureMatch),
		severity: Severity
	})
]);
export type CookedTextureRule = Schema.Schema.Type<typeof CookedTextureRule>;

/** A project's own cooked-texture policy; UE Shed ships no verdicts of its own. */
export const CookedTexturePolicy = Schema.Struct({
	schemaVersion: Schema.Literal(1),
	name: Schema.String,
	/** Project cook configuration; groups default to Unreal's Base ini values. */
	cook: Schema.optionalKey(
		Schema.Struct({
			textureLodGroups: Schema.optionalKey(Schema.Array(TextureLodGroupSettings)),
			minTextureResidentMipCount: Schema.optionalKey(PositiveInt),
			useDxt5NormalMaps: Schema.optionalKey(Schema.Boolean),
			globalTextureLodBias: Schema.optionalKey(Schema.Int),
			uiTextureLodBias: Schema.optionalKey(Schema.Int)
		})
	),
	/** Object path prefixes left out of the audit entirely. */
	exclude: Schema.optionalKey(Schema.Array(Schema.String)),
	rules: Schema.Array(CookedTextureRule)
});
export type CookedTexturePolicy = Schema.Schema.Type<typeof CookedTexturePolicy>;
const decodePolicyJson = Schema.decodeUnknownEffect(Schema.fromJsonString(CookedTexturePolicy));

/** A fact about a change that would clear the finding. UE Shed never applies it. */
export type CookedTextureRemediation =
	| {
			readonly kind: "pad_to_multiple_of_4";
			/** Source size after replicating edge pixels to the next multiple of 4. */
			readonly width: number;
			readonly height: number;
			readonly pixelFormat: string;
			readonly totalBytes: number;
	  }
	| {
			readonly kind: "max_texture_size";
			/** Largest `MaxTextureSize` that brings the measured bytes under the maximum. */
			readonly maxTextureSize: number;
			readonly totalBytes: number;
			readonly residentBytes: number;
	  };

export interface CookedTextureFinding {
	readonly ruleId: string;
	readonly severity: "warning" | "error";
	readonly objectPath: string;
	readonly explanation: string;
	readonly actual: readonly { readonly label: string; readonly value: string }[];
	readonly expected: readonly { readonly label: string; readonly value: string }[];
	readonly remediation?: CookedTextureRemediation;
}

export interface CookedTextureAuditReport {
	readonly schemaVersion: 1;
	readonly policyName: string;
	readonly status: "complete" | "partial";
	readonly coverage: {
		readonly texturePackages: number;
		readonly textures: number;
		readonly excluded: number;
		readonly estimated: number;
		readonly unavailable: number;
		readonly failedPackages: number;
	};
	/** Sums over estimated textures only. */
	readonly totals: {
		readonly totalBytes: number;
		readonly residentBytes: number;
		readonly streamedBytes: number;
	};
	readonly textures: readonly {
		readonly objectPath: string;
		readonly lodGroup: string;
		readonly estimate: CookedTextureEstimate;
	}[];
	readonly findings: readonly CookedTextureFinding[];
	readonly diagnostics: readonly ScanDiagnostic[];
}

/** The cook settings a policy implies, with Unreal's defaults for what it leaves out. */
export function policyCookSettings(policy: CookedTexturePolicy): TextureCookSettings {
	const { textureLodGroups, ...rest } = policy.cook ?? {};
	return {
		schemaVersion: 1,
		textureLodGroups: textureLodGroups ?? unrealBaseTextureLodGroups,
		...rest
	};
}

const startsWithAny = (path: string, prefixes: readonly string[] | undefined) =>
	prefixes?.some((prefix) => path.startsWith(prefix)) ?? false;

function matches(facts: TextureCookFacts, match: CookedTextureMatch | undefined): boolean {
	if (match?.textureGroups && !match.textureGroups.includes(facts.lodGroup)) return false;
	if (match?.pathPrefixes && !startsWithAny(facts.objectPath, match.pathPrefixes)) return false;
	return true;
}

type Estimated = Extract<CookedTextureEstimate, { status: "estimated" }>;

const residentBytes = (estimate: Estimated) =>
	estimate.streaming.status === "resident"
		? estimate.totalBytes
		: estimate.streaming.residentBytes;

const kib = (bytes: number) => `${bytes} bytes (${(bytes / 1024).toFixed(1)} KiB)`;

function paddingRemediation(
	facts: TextureCookFacts,
	settings: TextureCookSettings
): CookedTextureRemediation | undefined {
	const padding = multipleOfFourPadding(facts, settings);
	if (padding?.estimate.status !== "estimated") return undefined;
	return {
		kind: "pad_to_multiple_of_4",
		width: padding.width,
		height: padding.height,
		pixelFormat: padding.estimate.pixelFormat,
		totalBytes: padding.estimate.totalBytes
	};
}

function maxTextureSizeRemediation(
	facts: TextureCookFacts,
	settings: TextureCookSettings,
	measure: "total" | "resident",
	maximumBytes: number
): CookedTextureRemediation | undefined {
	let size = 1 << (31 - Math.clz32(Math.max(facts.sourceWidth, facts.sourceHeight)));
	for (; size >= 1; size >>= 1) {
		const estimate = estimateCookedTexture(facts, settings, { maxTextureSize: size });
		if (estimate.status !== "estimated") return undefined;
		const bytes = measure === "total" ? estimate.totalBytes : residentBytes(estimate);
		if (bytes <= maximumBytes) {
			return {
				kind: "max_texture_size",
				maxTextureSize: size,
				totalBytes: estimate.totalBytes,
				residentBytes: residentBytes(estimate)
			};
		}
	}
	return undefined;
}

function evaluateRule(
	rule: CookedTextureRule,
	facts: TextureCookFacts,
	estimate: Estimated,
	settings: TextureCookSettings
): CookedTextureFinding | undefined {
	if (!matches(facts, rule.match)) return undefined;
	const base = { ruleId: rule.id, severity: rule.severity, objectPath: facts.objectPath };
	const cooked = [
		{ label: "pixel format", value: estimate.pixelFormat },
		{ label: "top mip", value: `${estimate.topMip.width}x${estimate.topMip.height}` }
	];
	if (rule.kind === "cooked_bytes_maximum") {
		const bytes = rule.measure === "total" ? estimate.totalBytes : residentBytes(estimate);
		if (bytes <= rule.maximumBytes) return undefined;
		const finding: CookedTextureFinding = {
			...base,
			explanation: `Cooked ${rule.measure} size is over the policy maximum.`,
			actual: [{ label: `${rule.measure} bytes`, value: kib(bytes) }, ...cooked],
			expected: [{ label: `maximum ${rule.measure} bytes`, value: kib(rule.maximumBytes) }]
		};
		const remediation = maxTextureSizeRemediation(
			facts,
			settings,
			rule.measure,
			rule.maximumBytes
		);
		return remediation ? { ...finding, remediation } : finding;
	}
	if (rule.kind === "pixel_format_allowed") {
		if (rule.pixelFormats.includes(estimate.pixelFormat)) return undefined;
		const finding: CookedTextureFinding = {
			...base,
			explanation: "Cooked pixel format is not one the policy allows.",
			actual: estimate.uncompressedReason
				? [...cooked, { label: "uncompressed because", value: estimate.uncompressedReason }]
				: cooked,
			expected: [{ label: "pixel formats", value: rule.pixelFormats.join(", ") }]
		};
		const remediation = paddingRemediation(facts, settings);
		return remediation ? { ...finding, remediation } : finding;
	}
	const reason = estimate.uncompressedReason;
	if (reason !== "not_multiple_of_4" && reason !== "smaller_than_block") return undefined;
	const finding: CookedTextureFinding = {
		...base,
		explanation:
			"Its compression settings ask for a block format, but its built size forces Unreal to " +
			"cook it uncompressed.",
		actual: [...cooked, { label: "uncompressed because", value: reason }],
		expected: [{ label: "built size", value: "at least 4x4 and a multiple of 4" }]
	};
	const remediation = paddingRemediation(facts, settings);
	return remediation ? { ...finding, remediation } : finding;
}

/** Applies a policy to texture facts already read from saved packages. */
export function evaluateCookedTexturePolicy(
	textures: readonly TextureCookFacts[],
	policy: CookedTexturePolicy
): Omit<CookedTextureAuditReport, "coverage" | "status" | "diagnostics"> & {
	readonly excluded: number;
	readonly unavailable: number;
} {
	const settings = policyCookSettings(policy);
	const included = textures.filter((facts) => !startsWithAny(facts.objectPath, policy.exclude));
	const rows = included
		.map((facts) => ({ facts, estimate: estimateCookedTexture(facts, settings) }))
		.sort((left, right) => left.facts.objectPath.localeCompare(right.facts.objectPath));
	const findings: CookedTextureFinding[] = [];
	const totals = { totalBytes: 0, residentBytes: 0, streamedBytes: 0 };
	for (const { facts, estimate } of rows) {
		if (estimate.status !== "estimated") continue;
		totals.totalBytes += estimate.totalBytes;
		totals.residentBytes += residentBytes(estimate);
		for (const rule of policy.rules) {
			const finding = evaluateRule(rule, facts, estimate, settings);
			if (finding) findings.push(finding);
		}
	}
	totals.streamedBytes = totals.totalBytes - totals.residentBytes;
	return {
		schemaVersion: 1,
		policyName: policy.name,
		totals,
		textures: rows.map(({ facts, estimate }) => ({
			objectPath: facts.objectPath,
			lodGroup: facts.lodGroup,
			estimate
		})),
		findings,
		excluded: textures.length - included.length,
		unavailable: rows.filter((row) => row.estimate.status === "unavailable").length
	};
}

const invalidPolicy = (message: string, cause: unknown) =>
	new TextureAuditScanError({
		cause,
		code: "invalid_rules",
		message,
		recovery: "Fix the cooked texture policy file and run the audit again.",
		retrySafe: false,
		nextStep: "fix_input"
	});

/** Reads and validates a cooked texture policy JSON file. */
export const readCookedTexturePolicy = Effect.fn("AssetAudits.readCookedTexturePolicy")(function* (
	policyFile: string
) {
	const text = yield* Effect.tryPromise({
		try: () => readFile(policyFile, "utf8"),
		catch: (cause) => invalidPolicy(`Cannot read policy file ${policyFile}.`, cause)
	});
	return yield* decodePolicyJson(text).pipe(
		Effect.mapError((cause) =>
			invalidPolicy(
				`Policy file ${policyFile} is not JSON matching the policy schema.`,
				cause
			)
		)
	);
});

/** Estimates every saved Texture2D's cook and applies a project's policy to it. */
export const auditCookedTextures = Effect.fn("AssetAudits.auditCookedTextures")(
	function* (options: {
		readonly projectRoot: string;
		readonly policy: CookedTexturePolicy;
	}): Effect.fn.Return<CookedTextureAuditReport, TextureAuditScanError, AssetReader> {
		const scan = yield* scanSavedProject({
			classes: ["/Script/Engine.Texture2D"],
			projectRoot: options.projectRoot
		}).pipe(
			Effect.mapError(
				(error) =>
					new TextureAuditScanError({
						cause: error,
						code: error.kind === "discovery" ? "invalid_project" : "scan_failed",
						message: error.message,
						recovery:
							error.kind === "discovery"
								? "Choose an Unreal project directory containing a Content folder."
								: "Retry the scan, then verify the saved-asset reader is installed.",
						retrySafe: error.retrySafe,
						nextStep: error.kind === "discovery" ? "fix_input" : error.nextStep
					})
			)
		);
		const entries = scan.assets.filter(isFullScanEntry);
		const textures = entries.flatMap((entry) =>
			textureCookFactsFromInspection(entry.inspection)
		);
		const evaluated = evaluateCookedTexturePolicy(textures, options.policy);
		const { excluded, unavailable, ...report } = evaluated;
		return {
			...report,
			status: scan.failures.length > 0 ? "partial" : "complete",
			coverage: {
				texturePackages: entries.length,
				textures: textures.length,
				excluded,
				estimated: evaluated.textures.length - unavailable,
				unavailable,
				failedPackages: scan.failures.length
			},
			diagnostics: scan.failures.map((failure) => ({
				code: failure.code,
				message: failure.message,
				filePath: relative(options.projectRoot, failure.path)
			}))
		};
	}
);
