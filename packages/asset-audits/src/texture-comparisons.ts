import type {
	TextureAuditComparison,
	TextureAuditFinding,
	TextureMetricComparison,
	TextureRecord
} from "./schema.js";

function textureFolder(objectPath: string): string {
	const slash = objectPath.lastIndexOf("/");
	return slash > 0 ? objectPath.slice(0, slash) : objectPath;
}

function maximumDimension(record: TextureRecord): number | undefined {
	return record.dimensions.status === "available"
		? Math.max(record.dimensions.value.width, record.dimensions.value.height)
		: undefined;
}

function packageFileBytes(record: TextureRecord): number | undefined {
	return record.packageFileBytes.status === "available"
		? record.packageFileBytes.value
		: undefined;
}

function metricComparison(
	selected: number | undefined,
	values: readonly number[]
): TextureMetricComparison {
	const availableCount = values.length;
	const minimum = values[0];
	const maximum = values.at(-1);
	if (selected === undefined || minimum === undefined || maximum === undefined) {
		return { availableCount, status: "unavailable" };
	}
	const middle = Math.floor(availableCount / 2);
	const upper = values[middle] ?? maximum;
	const median =
		availableCount % 2 === 0
			? Math.round(((values[middle - 1] ?? minimum) + upper) / 2)
			: upper;
	const above = values.findIndex((value) => value > selected);
	const rank = above < 0 ? availableCount : above;
	return {
		availableCount,
		maximum,
		median,
		minimum,
		percentile: Math.round((rank / availableCount) * 100),
		selected,
		status: "available"
	};
}

interface Member {
	readonly record: TextureRecord;
	readonly dimension: number | undefined;
	readonly findingCount: number;
}

type MeasuredMember = Member & { readonly dimension: number };

function prepare(members: readonly Member[]) {
	const measured = members
		.filter((member): member is MeasuredMember => member.dimension !== undefined)
		.sort((left, right) => left.dimension - right.dimension);
	return {
		findingCount: members.reduce((sum, member) => sum + member.findingCount, 0),
		measured,
		dimensions: measured.map((member) => member.dimension),
		fileSizes: members
			.map(({ record }) => packageFileBytes(record))
			.filter((value) => value !== undefined)
			.sort((a, b) => a - b)
	};
}

interface Cohort {
	readonly members: Member[];
	metrics?: ReturnType<typeof prepare>;
}

function representativePeers(
	selected: TextureRecord,
	members: readonly Member[],
	measured: readonly Member[]
): TextureAuditComparison["peers"] {
	// Peer scoring uses the upper middle dimension with the selected path removed.
	// The reported metric uses the rounded median of the whole cohort.
	const others = measured.filter(({ record }) => record.objectPath !== selected.objectPath);
	const dimension = maximumDimension(selected);
	const median = others[Math.floor(others.length / 2)]?.dimension ?? dimension ?? 0;
	const selectedDimension = dimension ?? median;
	const best: { member: Member; score: number }[] = [];
	for (const member of members) {
		if (member.record.objectPath === selected.objectPath) continue;
		const size = member.dimension ?? median;
		const score =
			Math.min(Math.abs(size - median), Math.abs(size - selectedDimension)) -
			member.findingCount * 0.01;
		// Members are already in object-path order, so equal scores keep their tie break.
		const index = best.findIndex((peer) => score < peer.score);
		if (index === -1 && best.length === 5) continue;
		best.splice(index < 0 ? best.length : index, 0, { member, score });
		if (best.length > 5) best.pop();
	}
	return best.map(({ member: { record, findingCount } }) => ({
		dimensions: record.dimensions,
		findingCount,
		objectPath: record.objectPath,
		textureGroup: record.textureGroup
	}));
}

function compare(
	selected: TextureRecord,
	kind: TextureAuditComparison["kind"],
	label: string,
	cohort: Cohort
): TextureAuditComparison {
	cohort.metrics ??= prepare(cohort.members);
	const { metrics } = cohort;
	return {
		findingCount: metrics.findingCount,
		kind,
		label,
		maximumDimension: metricComparison(maximumDimension(selected), metrics.dimensions),
		memberCount: cohort.members.length,
		packageFileBytes: metricComparison(packageFileBytes(selected), metrics.fileSizes),
		peers: representativePeers(selected, cohort.members, metrics.measured)
	};
}

function addMember(cohorts: Map<string, Cohort>, key: string, member: Member) {
	const cohort = cohorts.get(key);
	if (cohort) cohort.members.push(member);
	else cohorts.set(key, { members: [member] });
}

/** Build membership once from path-ordered facts. Sort metrics only for cohorts a user opens. */
export function textureComparisons(
	records: readonly TextureRecord[],
	findings: ReadonlyMap<string, readonly TextureAuditFinding[]>
) {
	const project: Cohort = { members: [] };
	const groups = new Map<string, Cohort>();
	const folders = new Map<string, Cohort>();
	for (const record of records) {
		const member = {
			record,
			dimension: maximumDimension(record),
			findingCount: findings.get(record.objectPath)?.length ?? 0
		};
		project.members.push(member);
		addMember(folders, textureFolder(record.objectPath), member);
		if (record.textureGroup.status === "available")
			addMember(groups, record.textureGroup.value, member);
	}
	return (selected: TextureRecord) => {
		const comparisons: TextureAuditComparison[] = [];
		if (selected.textureGroup.status === "available") {
			const name = selected.textureGroup.value;
			const group = groups.get(name);
			if (group)
				comparisons.push(
					compare(selected, "texture_group", name.replace("TEXTUREGROUP_", ""), group)
				);
		}
		const path = textureFolder(selected.objectPath);
		const folder = folders.get(path);
		if (folder) comparisons.push(compare(selected, "folder", path, folder));
		comparisons.push(compare(selected, "project", "Whole project", project));
		return comparisons;
	};
}
