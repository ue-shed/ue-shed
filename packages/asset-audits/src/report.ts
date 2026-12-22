import type { TextureAuditReport, TextureDistributionSelection, TextureRecord } from "./schema.js";

export type DistributionSelection = TextureDistributionSelection;

export function maximumDimensionKey(record: TextureRecord): string {
	if (record.dimensions.status !== "available") return "unavailable";
	const maximum = Math.max(record.dimensions.value.width, record.dimensions.value.height);
	if (maximum <= 256) return "le-256";
	if (maximum <= 512) return "257-512";
	if (maximum <= 1024) return "513-1024";
	return "gt-1024";
}

export function matchesTextureSelection(
	record: TextureRecord,
	selection: DistributionSelection
): boolean {
	if (selection.kind === "maximumDimension") return maximumDimensionKey(record) === selection.key;
	const evidence = record[selection.kind];
	const key = evidence.status === "available" ? String(evidence.value) : "Unavailable";
	return key === selection.key;
}

export function filterTextureReport(
	report: TextureAuditReport,
	selection: DistributionSelection | undefined
): readonly TextureRecord[] {
	return selection
		? report.records.filter((record) => matchesTextureSelection(record, selection))
		: report.records;
}
