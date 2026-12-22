import type { AuthoringRow, AuthoringTableSnapshot, AuthoringValue } from "@ue-shed/protocol";

type RowReferenceTarget = Omit<Extract<AuthoringValue, { kind: "row_reference" }>, "kind">;

interface Match<T> {
	readonly value: T;
	count: number;
}

/** Keep the multiplicity so a duplicate never silently chooses an authority or a row. */
function indexMatches<T>(values: readonly T[], key: (value: T) => string) {
	const matches = new Map<string, Match<T>>();
	for (const value of values) {
		const name = key(value);
		const match = matches.get(name);
		if (match) match.count++;
		else matches.set(name, { value, count: 1 });
	}
	return matches;
}

/** One lookup per projection. Only referenced tables need a row-name index. */
export function rowReferenceIndex(snapshots: readonly AuthoringTableSnapshot[]) {
	const tables = indexMatches(snapshots, (snapshot) => snapshot.table.objectPath);
	const rows = new Map<string, Map<string, Match<AuthoringRow>>>();

	function resolve({ rowName, tableObjectPath }: RowReferenceTarget) {
		if (tableObjectPath === null) return { status: "unassigned" } as const;
		const table = tables.get(tableObjectPath);
		if (!table) return { status: "missing_table" } as const;
		if (table.count > 1) return { status: "ambiguous_table", matchCount: table.count } as const;

		let byName = rows.get(tableObjectPath);
		if (!byName) {
			byName = indexMatches(table.value.table.rows, (row) => row.name);
			rows.set(tableObjectPath, byName);
		}
		const row = byName.get(rowName);
		if (!row) return { status: "missing_row" } as const;
		if (row.count > 1) return { status: "ambiguous_row", matchCount: row.count } as const;
		return { status: "resolved", row: row.value, tableObjectPath } as const;
	}

	return { table: (path: string) => tables.get(path), resolve };
}
