import { matchesTextureSelection } from "./report.js";
import { textureComparisons } from "./texture-comparisons.js";
import type {
	TextureAuditFinding,
	TextureAuditQuerySummary,
	TextureAuditRecord,
	TextureAuditReport,
	TextureAuditSearchPage,
	TextureAuditSearchRequest,
	TextureRecord
} from "./schema.js";

/**
 * In-memory, query-scoped view of compact Texture2D facts. Rules and distributions are folded at
 * refresh, while object rows and their details cross the boundary only on demand.
 */
export interface TextureAuditQuery {
	/** Compact facts for consumers such as saved previews that need no comparison statistics. */
	readonly lookup: (objectPath: string) => TextureRecord | undefined;
	readonly record: (objectPath: string) => TextureAuditRecord | undefined;
	readonly ruleSet: TextureAuditReport["ruleSet"];
	readonly search: (request: TextureAuditSearchRequest) => TextureAuditSearchPage;
	readonly export: (
		request: Omit<TextureAuditSearchRequest, "cursor" | "pageSize">
	) => TextureAuditReport;
	readonly summary: () => TextureAuditQuerySummary;
}

export function textureAuditQuery(report: TextureAuditReport): TextureAuditQuery {
	const records = [...report.records].sort((left, right) =>
		left.objectPath.localeCompare(right.objectPath)
	);
	const findingsByPath = new Map<string, TextureAuditFinding[]>();
	for (const finding of report.findings) {
		const findings = findingsByPath.get(finding.objectPath);
		if (findings) findings.push(finding);
		else findingsByPath.set(finding.objectPath, [finding]);
	}
	const byPath = new Map<string, TextureRecord>();
	const flagged: TextureRecord[] = [];
	for (const record of records) {
		if (!byPath.has(record.objectPath)) byPath.set(record.objectPath, record);
		if (findingsByPath.has(record.objectPath)) flagged.push(record);
	}
	let compare: ReturnType<typeof textureComparisons> | undefined;
	const summary: TextureAuditQuerySummary = {
		schemaVersion: 1,
		status: report.status,
		ruleSetName: report.ruleSetName,
		coverage: report.coverage,
		diagnosticCount: report.diagnostics.length,
		findingCount: report.findings.length,
		distributions: report.distributions
	};

	const matching = (request: Omit<TextureAuditSearchRequest, "cursor" | "pageSize">) => {
		const query = request.query.toLocaleLowerCase().trim();
		const candidates = request.findingsOnly ? flagged : records;
		if (!request.selection && query.length === 0) return candidates;
		return candidates.filter((record) => {
			if (request.selection && !matchesTextureSelection(record, request.selection))
				return false;
			return query.length === 0 || record.objectPath.toLocaleLowerCase().includes(query);
		});
	};

	return {
		lookup: (objectPath) => byPath.get(objectPath),
		ruleSet: report.ruleSet,
		export: (request) => {
			const records = matching(request);
			return {
				...report,
				records,
				findings: records.flatMap((record) => findingsByPath.get(record.objectPath) ?? [])
			};
		},
		summary: () => summary,
		search: (request) => {
			const matched = matching(request);
			const afterCursor = request.cursor
				? matched.findIndex((record) => record.objectPath === request.cursor) + 1
				: 0;
			const page = matched.slice(afterCursor, afterCursor + request.pageSize);
			const final = page.at(-1)?.objectPath;
			return {
				findings: page.flatMap((record) => findingsByPath.get(record.objectPath) ?? []),
				records: page,
				total: matched.length,
				...(final !== undefined && afterCursor + page.length < matched.length
					? { nextCursor: final }
					: undefined)
			};
		},
		record: (objectPath) => {
			const record = byPath.get(objectPath);
			if (!record) return undefined;
			compare ??= textureComparisons(records, findingsByPath);
			const comparisons = compare(record);
			// Cohorts run from most specific to broadest.
			const defaultComparison =
				comparisons.find((item) => item.memberCount >= 3)?.kind ?? "project";
			return {
				comparisons,
				defaultComparison,
				record,
				findings: (findingsByPath.get(record.objectPath) ?? []).slice(0, 100)
			};
		}
	};
}
