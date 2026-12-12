import { AuthoringRow, type AuthoringTableSnapshot } from "@ue-shed/protocol";
import { Schema } from "effect";
import { rowReferenceIndex } from "./row-reference-index.js";

const NonNegativeInt = Schema.Int.check(Schema.isGreaterThanOrEqualTo(0));

export const JoinedViewQuery = Schema.Struct({
	referenceFieldName: Schema.String,
	sourceTableObjectPath: Schema.String
});
export type JoinedViewQuery = Schema.Schema.Type<typeof JoinedViewQuery>;

const JoinedViewSource = Schema.Struct({
	fieldName: Schema.String,
	rowId: Schema.String,
	rowName: Schema.String,
	tableObjectPath: Schema.String
});

const JoinedViewTarget = Schema.Struct({
	rowId: Schema.String,
	rowName: Schema.String,
	tableObjectPath: Schema.String
});

export const JoinedViewRow = Schema.Union([
	Schema.Struct({
		source: JoinedViewSource,
		sourceRow: AuthoringRow,
		status: Schema.Literal("resolved"),
		target: JoinedViewTarget,
		targetRow: AuthoringRow
	}),
	Schema.Struct({
		reason: Schema.Literals([
			"not_reference",
			"unassigned",
			"missing_table",
			"ambiguous_table",
			"missing_row",
			"ambiguous_row"
		]),
		source: JoinedViewSource,
		sourceRow: AuthoringRow,
		status: Schema.Literal("unresolved")
	})
]);
export type JoinedViewRow = Schema.Schema.Type<typeof JoinedViewRow>;

const JoinedViewContract = Schema.Struct({
	name: Schema.Literal("unreal-authoring-joined-view"),
	version: Schema.Struct({ major: Schema.Literal(1), minor: Schema.Literal(0) })
});

export const JoinedView = Schema.Union([
	Schema.Struct({
		contract: JoinedViewContract,
		editability: Schema.Struct({ kind: Schema.Literal("read_only"), reason: Schema.String }),
		query: JoinedViewQuery,
		rows: Schema.Array(JoinedViewRow),
		status: Schema.Literal("ready"),
		summary: Schema.Struct({
			resolvedCount: NonNegativeInt,
			rowCount: NonNegativeInt,
			unresolvedCount: NonNegativeInt
		})
	}),
	Schema.Struct({
		contract: JoinedViewContract,
		query: JoinedViewQuery,
		reason: Schema.Literals(["source_table_missing", "source_table_ambiguous"]),
		status: Schema.Literal("unavailable")
	})
]);
export type JoinedView = Schema.Schema.Type<typeof JoinedView>;

export function buildJoinedView(args: {
	readonly query: JoinedViewQuery;
	readonly snapshots: readonly AuthoringTableSnapshot[];
}): JoinedView {
	const contract = {
		name: "unreal-authoring-joined-view" as const,
		version: { major: 1 as const, minor: 0 as const }
	};
	const { query, snapshots } = args;
	const index = rowReferenceIndex(snapshots);
	const sourceTable = index.table(query.sourceTableObjectPath);
	if (!sourceTable || sourceTable.count > 1) {
		return {
			contract,
			query,
			reason: sourceTable ? "source_table_ambiguous" : "source_table_missing",
			status: "unavailable"
		};
	}

	const rows = sourceTable.value.table.rows.map((sourceRow): JoinedViewRow => {
		const source = {
			fieldName: query.referenceFieldName,
			rowId: sourceRow.id,
			rowName: sourceRow.name,
			tableObjectPath: query.sourceTableObjectPath
		};
		// A join projects the direct handle only. Nested references belong to the full report.
		const handle = sourceRow.fields.findLast(
			(field) =>
				field.name === query.referenceFieldName && field.value.kind === "row_reference"
		)?.value;
		if (handle?.kind !== "row_reference") {
			return { reason: "not_reference", source, sourceRow, status: "unresolved" };
		}
		const result = index.resolve(handle);
		if (result.status !== "resolved") {
			return { reason: result.status, source, sourceRow, status: "unresolved" };
		}
		const targetRow = result.row;
		return {
			source,
			sourceRow,
			status: "resolved",
			target: {
				rowId: targetRow.id,
				rowName: targetRow.name,
				tableObjectPath: result.tableObjectPath
			},
			targetRow
		};
	});
	const resolvedCount = rows.filter((row) => row.status === "resolved").length;
	return {
		contract,
		editability: {
			kind: "read_only",
			reason: "Joined views are projections. Draft through a canonical source table until one target cell is unambiguous."
		},
		query,
		rows,
		status: "ready",
		summary: {
			resolvedCount,
			rowCount: rows.length,
			unresolvedCount: rows.length - resolvedCount
		}
	};
}
