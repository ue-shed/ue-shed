import {
	AuthoringCommand as AuthoringCommandSchema,
	AuthoringOperationError as AuthoringOperationErrorSchema,
	AuthoringTableSnapshot as AuthoringTableSnapshotSchema,
	ErrorGuidanceFields,
	type AuthoringFieldValue,
	type AuthoringCommand,
	type AuthoringRow,
	type AuthoringTableSnapshot,
	type AuthoringValue,
	type ErrorNextStep
} from "@ue-shed/protocol";
import { type Brand, Effect, Schema } from "effect";
import { authoringValueCompatibility, sameAuthoringValue, tableFields } from "./values.js";

export { authoringValueCompatibility } from "./values.js";
export type { AuthoringCommand } from "@ue-shed/protocol";

const CommandEnvelopeSchema = Schema.Struct({
	author: Schema.optional(Schema.String),
	authoredAt: Schema.String,
	baseFingerprint: Schema.String,
	body: AuthoringCommandSchema,
	groupId: Schema.String,
	id: Schema.String,
	tableObjectPath: Schema.String
});

const ApplyReceiptsSchema = Schema.Array(
	Schema.Struct({
		appliedAt: Schema.String,
		errors: Schema.optionalKey(Schema.Array(AuthoringOperationErrorSchema)),
		operationId: Schema.String,
		status: Schema.Literals(["committed", "rolled_back", "rejected", "indeterminate"]),
		tableObjectPaths: Schema.Array(Schema.String)
	})
);

const draftFields = {
	applyReceipts: ApplyReceiptsSchema,
	awaitingSave: Schema.Array(Schema.String),
	base: Schema.Record(Schema.String, AuthoringTableSnapshotSchema),
	commands: Schema.Array(CommandEnvelopeSchema),
	fingerprints: Schema.Record(Schema.String, Schema.String),
	id: Schema.String,
	undoPointer: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0))
};

const DraftSessionV1Schema = Schema.Struct({ ...draftFields, version: Schema.Literal(1) });

export const DraftSessionSchema = Schema.Struct({
	...draftFields,
	saveReceipts: Schema.Array(
		Schema.Struct({
			packages: Schema.Array(
				Schema.Struct({
					message: Schema.optional(Schema.String),
					objectPath: Schema.String,
					packageName: Schema.String,
					retrySafe: Schema.Boolean,
					status: Schema.Literals(["saved", "failed"])
				})
			),
			requestId: Schema.String,
			savedAt: Schema.String,
			status: Schema.Literals(["complete", "partial", "failed"])
		})
	),
	version: Schema.Literal(2)
});
export type DraftSession = Schema.Schema.Type<typeof DraftSessionSchema>;
export type CommandEnvelope = DraftSession["commands"][number];
export type ApplyReceipt = DraftSession["applyReceipts"][number];
export type SaveReceipt = DraftSession["saveReceipts"][number];

const decodePersistedDraftSession = Schema.decodeUnknownEffect(
	Schema.Union([DraftSessionV1Schema, DraftSessionSchema])
);

export function decodeDraftSession<Input>(input: Input) {
	return decodeDraftSessionWithMigration(input).pipe(Effect.map(({ draft }) => draft));
}

export function decodeDraftSessionWithMigration<Input>(input: Input) {
	return decodePersistedDraftSession(input).pipe(
		Effect.map((session) =>
			session.version === 1
				? {
						draft: { ...session, saveReceipts: [], version: 2 } satisfies DraftSession,
						migrated: true as const
					}
				: { draft: session, migrated: false as const }
		)
	);
}

/** A recorded command no longer matches the draft it folds onto. */
export class DraftFoldError extends Schema.TaggedError<
	DraftFoldError,
	Brand.Brand<"packages/authoring/src/draft/DraftFoldError">
>()("DraftFoldError", {
	commandId: Schema.String,
	...ErrorGuidanceFields
}) {}

export class DraftBuildError extends Schema.TaggedError<
	DraftBuildError,
	Brand.Brand<"packages/authoring/src/draft/DraftBuildError">
>()("DraftBuildError", {
	...ErrorGuidanceFields
}) {}

export class DraftIntentError extends Schema.TaggedError<
	DraftIntentError,
	Brand.Brand<"packages/authoring/src/draft/DraftIntentError">
>()("DraftIntentError", {
	code: Schema.Literals([
		"duplicate_row_name",
		"incompatible_value",
		"invalid_row_name",
		"invalid_row_order",
		"missing_field",
		"row_not_found",
		"stale_fingerprint",
		"unsupported_edit",
		"unsupported_add"
	]),
	...ErrorGuidanceFields
}) {}

/**
 * Intents that name rows, fields or an order the caller no longer sees need a fresh read of the
 * session; the rest are wrong values the caller corrects. A rejected intent changed nothing, and
 * repeating it unchanged is rejected again.
 */
export function draftIntentNextStep(code: DraftIntentError["code"]): ErrorNextStep {
	switch (code) {
		case "row_not_found":
		case "missing_field":
		case "stale_fingerprint":
		case "invalid_row_order":
			return "reconcile";
		default:
			return "fix_input";
	}
}

function fail(command: CommandEnvelope, message: string): never {
	throw new DraftFoldError({
		commandId: command.id,
		message,
		recovery: "Refresh the session, then repeat the gesture against the current rows.",
		retrySafe: false,
		nextStep: "reconcile"
	});
}

/** Positions survive cell edits and renames. Discard the lookup when the row order changes. */
function rowPositions(rows: readonly AuthoringRow[]) {
	// Indexing costs several full scans. Count actual rows visited so short runs of
	// edits near the top of a large table stay cheap, even across structural changes.
	let remaining = 4 * rows.length;
	let positions: Map<string, number> | undefined;
	return (id: string) => {
		if (remaining > 0) {
			const index = rows.findIndex((row) => row.id === id);
			remaining -= index < 0 ? rows.length : index + 1;
			return index;
		}
		if (!positions) {
			positions = new Map();
			for (const [index, row] of rows.entries()) {
				if (!positions.has(row.id)) positions.set(row.id, index);
			}
		}
		return positions.get(id) ?? -1;
	};
}

function isRowPermutation(rows: readonly AuthoringRow[], order: readonly string[]): boolean {
	if (order.length !== rows.length) return false;
	const remaining = new Set(rows.map((row) => row.id));
	for (const id of order) {
		if (!remaining.delete(id)) return false;
	}
	return true;
}

export function foldTable(
	base: AuthoringTableSnapshot,
	commands: readonly CommandEnvelope[]
): AuthoringTableSnapshot {
	if (commands.length === 0) return base;
	let rows = [...base.table.rows];
	let position: ReturnType<typeof rowPositions> | undefined;
	for (const command of commands) {
		if (command.tableObjectPath !== base.table.objectPath) {
			continue;
		}
		const body = command.body;
		switch (body.kind) {
			case "set_cell": {
				position ??= rowPositions(rows);
				const index = position(body.rowId);
				const row = rows[index];
				if (!row) fail(command, `Row ${body.rowId} does not exist`);
				const fieldIndex = row.fields.findIndex((field) => field.name === body.fieldName);
				const current = row.fields[fieldIndex];
				if (!current || !sameAuthoringValue(current.value, body.oldValue)) {
					fail(
						command,
						`Field ${body.fieldName} no longer matches its recorded old value`
					);
				}
				rows[index] = {
					...row,
					fields: row.fields.with(fieldIndex, { ...current, value: body.newValue })
				};
				break;
			}
			case "add_row": {
				if (rows.some((row) => row.id === body.row.id || row.name === body.row.name)) {
					fail(command, `Row ${body.row.name} already exists`);
				}
				if (body.atIndex < 0 || body.atIndex > rows.length)
					fail(command, "Add index is invalid");
				rows.splice(body.atIndex, 0, body.row);
				position = undefined;
				break;
			}
			case "remove_row": {
				const index = rows.findIndex((row) => row.id === body.row.id);
				if (index === -1) fail(command, `Row ${body.row.id} does not exist`);
				if (index !== body.atIndex)
					fail(command, `Row ${body.row.id} moved before removal`);
				rows.splice(index, 1);
				position = undefined;
				break;
			}
			case "rename_row": {
				position ??= rowPositions(rows);
				const index = position(body.rowId);
				const row = rows[index];
				if (!row) fail(command, `Row ${body.rowId} does not exist`);
				if (row.name !== body.oldName) {
					fail(command, `Row ${body.rowId} no longer has its recorded old name`);
				}
				if (rows.some((row) => row.name === body.newName)) {
					fail(command, `Row ${body.newName} already exists`);
				}
				rows[index] = { ...row, name: body.newName };
				break;
			}
			case "reorder_rows": {
				if (
					rows.length !== body.oldOrder.length ||
					rows.some((row, index) => row.id !== body.oldOrder[index])
				) {
					fail(command, "Rows no longer match the recorded old order");
				}
				if (!isRowPermutation(rows, body.newOrder)) {
					fail(command, "Reorder must be a permutation of current row identities");
				}
				const byId = new Map(rows.map((row) => [row.id, row]));
				rows = body.newOrder.map(
					(id) => byId.get(id) ?? fail(command, `Row ${id} does not exist`)
				);
				position = undefined;
				break;
			}
		}
	}
	// Narrow the snapshot version so each table keeps its corresponding contract and schema.
	if ("producer" in base) {
		return { ...base, table: { ...base.table, rows } };
	}
	return { ...base, table: { ...base.table, rows } };
}

export function appendCommandGroup(
	session: DraftSession,
	commands: readonly CommandEnvelope[]
): DraftSession {
	if (commands.length === 0) return session;
	const groupId = commands[0]!.groupId;
	if (commands.some((command) => command.groupId !== groupId)) {
		throw new Error("One append must contain exactly one command group");
	}
	const active = session.commands.slice(0, session.undoPointer);
	return {
		...session,
		commands: [...active, ...commands],
		undoPointer: active.length + commands.length
	};
}

export function undo(session: DraftSession): DraftSession {
	if (session.undoPointer === 0) return session;
	const groupId = session.commands[session.undoPointer - 1]!.groupId;
	let pointer = session.undoPointer;
	while (pointer > 0 && session.commands[pointer - 1]!.groupId === groupId) pointer--;
	return { ...session, undoPointer: pointer };
}

export function redo(session: DraftSession): DraftSession {
	if (session.undoPointer >= session.commands.length) return session;
	const groupId = session.commands[session.undoPointer]!.groupId;
	let pointer = session.undoPointer;
	while (pointer < session.commands.length && session.commands[pointer]!.groupId === groupId)
		pointer++;
	return { ...session, undoPointer: pointer };
}

export function workingTable(session: DraftSession, objectPath: string): AuthoringTableSnapshot {
	const base = session.base[objectPath];
	if (!base) throw new Error(`Session has no base snapshot for ${objectPath}`);
	return foldTable(
		base,
		session.undoPointer === session.commands.length
			? session.commands
			: session.commands.slice(0, session.undoPointer)
	);
}

export function createDraftSession(
	id: string,
	snapshots: readonly AuthoringTableSnapshot[],
	fingerprint: (snapshot: AuthoringTableSnapshot) => string
): DraftSession {
	const base: Record<string, AuthoringTableSnapshot> = {};
	const fingerprints: Record<string, string> = {};
	for (const snapshot of snapshots) {
		base[snapshot.table.objectPath] = snapshot;
		fingerprints[snapshot.table.objectPath] = fingerprint(snapshot);
	}
	return {
		applyReceipts: [],
		awaitingSave: [],
		base,
		commands: [],
		fingerprints,
		id,
		saveReceipts: [],
		undoPointer: 0,
		version: 2
	};
}

export function buildSetCellCommand(
	args: RowCommandMetadata & {
		readonly rowName: string;
		readonly fieldName: string;
		readonly value: AuthoringValue;
	}
): CommandEnvelope {
	const table = workingTable(args.session, args.tableObjectPath);
	const row = table.table.rows.find((candidate) => candidate.name === args.rowName);
	if (!row) {
		return rowIntentError(
			"row_not_found",
			`Row ${args.rowName} does not exist`,
			"Refresh the session and choose an existing row."
		);
	}
	const field = row.fields.find((candidate) => candidate.name === args.fieldName);
	if (!field) {
		return rowIntentError(
			"missing_field",
			`Field ${args.fieldName} does not exist`,
			"Refresh the session and choose a field declared by the table schema."
		);
	}
	validateCellEdit(tableFields(table), field, args.value);
	return rowEnvelope(args, {
		fieldName: args.fieldName,
		kind: "set_cell",
		newValue: args.value,
		oldValue: field.value,
		rowId: row.id
	});
}

function missingCommandId(): never {
	throw new DraftBuildError({
		message: "Every cell edit requires one command identity",
		recovery: "Pass exactly one command identity for each cell edit.",
		retrySafe: false,
		nextStep: "fix_input"
	});
}

export function buildSetCellCommandGroup(
	args: Omit<RowCommandMetadata, "commandId"> & {
		readonly edits: readonly {
			readonly rowId: string;
			readonly fieldName: string;
			readonly value: AuthoringValue;
		}[];
		readonly commandIds: readonly string[];
	}
): readonly CommandEnvelope[] {
	const { edits, commandIds, ...metadata } = args;
	if (edits.length !== commandIds.length) missingCommandId();
	if (edits.length === 0) return [];

	// A cell gesture cannot change row identity or field layout. Replay history once and
	// remember only the values needed if the gesture visits a cell again.
	const table = workingTable(metadata.session, metadata.tableObjectPath);
	const schema = tableFields(table);
	const position = rowPositions(table.table.rows);
	const staged = new Map<AuthoringRow, Map<string, AuthoringValue>>();
	return Array.from(edits, (edit, index) => {
		if (edit === undefined) {
			throw new DraftBuildError({
				message: `Cell edit ${index + 1} is missing`,
				recovery: "Supply a cell edit for every command identity.",
				retrySafe: false,
				nextStep: "fix_input"
			});
		}
		const commandId = commandIds[index] ?? missingCommandId();
		const row = table.table.rows[position(edit.rowId)];
		if (!row) {
			return rowIntentError(
				"row_not_found",
				`Row ${edit.rowId} does not exist`,
				"Refresh the session and retry the complete gesture against existing rows."
			);
		}
		const field = row.fields.find((candidate) => candidate.name === edit.fieldName);
		if (!field) {
			return rowIntentError(
				"missing_field",
				`Field ${edit.fieldName} does not exist`,
				"Refresh the session and retry the complete gesture against declared fields."
			);
		}
		const values = staged.get(row) ?? new Map<string, AuthoringValue>();
		const oldValue = values.get(field.name) ?? field.value;
		validateCellEdit(schema, { name: field.name, value: oldValue }, edit.value);
		values.set(field.name, edit.value);
		staged.set(row, values);
		return rowEnvelope(
			{ ...metadata, commandId },
			{
				fieldName: edit.fieldName,
				kind: "set_cell",
				newValue: edit.value,
				oldValue,
				rowId: edit.rowId
			}
		);
	});
}

interface RowCommandMetadata {
	readonly session: DraftSession;
	readonly tableObjectPath: string;
	readonly commandId: string;
	readonly groupId: string;
	readonly authoredAt: string;
	readonly author?: string;
}

function rowIntentError(code: DraftIntentError["code"], message: string, recovery: string): never {
	throw new DraftIntentError({
		code,
		message,
		recovery,
		retrySafe: false,
		nextStep: draftIntentNextStep(code)
	});
}

function baseFingerprint(session: DraftSession, tableObjectPath: string): string {
	const fingerprint = session.fingerprints[tableObjectPath];
	if (fingerprint === undefined) {
		return rowIntentError(
			"stale_fingerprint",
			`Session has no base fingerprint for ${tableObjectPath}`,
			"Refresh the table and create a new session from the current authority."
		);
	}
	return fingerprint;
}

function validateCellEdit(
	schema: ReturnType<typeof tableFields>,
	field: Pick<AuthoringFieldValue, "name" | "value">,
	value: AuthoringValue
): void {
	if (!schema) {
		if (field.value.kind === "unsupported") {
			return rowIntentError(
				"unsupported_edit",
				`Field ${field.name} is represented as an unsupported value`,
				"Use a compatible live authoring producer or leave this field unchanged."
			);
		}
		if (field.value.kind !== value.kind) {
			return rowIntentError(
				"incompatible_value",
				`Field ${field.name} requires ${field.value.kind}, received ${value.kind}`,
				"Submit a value with the same typed authoring kind as the current field."
			);
		}
		return;
	}
	const descriptor = schema.byName.get(field.name);
	if (!descriptor) {
		return rowIntentError(
			"missing_field",
			`Field ${field.name} is absent from the table schema`,
			"Refresh the table schema before editing this field."
		);
	}
	if (descriptor.editability.kind === "read_only" || descriptor.annotations.readOnly) {
		return rowIntentError(
			"unsupported_edit",
			`Field ${field.name} is read-only: ${
				descriptor.editability.kind === "read_only"
					? descriptor.editability.reason
					: "schema annotation"
			}`,
			"Leave the field unchanged or edit it through an authority that permits mutation."
		);
	}
	const mismatch = authoringValueCompatibility(value, descriptor.type, field.name);
	if (mismatch !== undefined) {
		return rowIntentError(
			"incompatible_value",
			mismatch,
			"Submit a value compatible with the reflected authoring field schema."
		);
	}
}

function validateNewRowName(table: AuthoringTableSnapshot, rowName: string, rowId?: string): void {
	if (rowName.length === 0 || rowName.toLowerCase() === "none" || rowName.includes("\0")) {
		rowIntentError(
			"invalid_row_name",
			`Row name ${JSON.stringify(rowName)} cannot be represented as an Unreal FName`,
			"Choose a non-empty row name other than None."
		);
	}
	const duplicate = table.table.rows.find(
		(row) => row.id !== rowId && row.name.toLowerCase() === rowName.toLowerCase()
	);
	if (duplicate) {
		rowIntentError(
			"duplicate_row_name",
			`Row ${rowName} conflicts with existing row ${duplicate.name}`,
			"Choose a row name that is unique without regard to letter case."
		);
	}
}

function rowEnvelope(args: RowCommandMetadata, body: AuthoringCommand): CommandEnvelope {
	return {
		authoredAt: args.authoredAt,
		baseFingerprint: baseFingerprint(args.session, args.tableObjectPath),
		body,
		groupId: args.groupId,
		id: args.commandId,
		tableObjectPath: args.tableObjectPath,
		...(args.author === undefined ? undefined : { author: args.author })
	};
}

function defaultRow(table: AuthoringTableSnapshot, rowId: string, rowName: string): AuthoringRow {
	if (!("schema" in table.table) || table.table.schema.status !== "available") {
		return rowIntentError(
			"unsupported_add",
			`Table ${table.table.objectPath} does not expose schema-proven field defaults`,
			"Open the table through an authoring v2 producer with an available schema, or duplicate an existing row."
		);
	}
	const fields = table.table.schema.fields.map((field): AuthoringFieldValue => {
		if (field.defaultValue.status !== "known") {
			return rowIntentError(
				"unsupported_add",
				`Field ${field.name} has no schema-proven default value`,
				"Duplicate an existing row, or use a producer that reports this field's default."
			);
		}
		return { name: field.name, typeName: field.typeName, value: field.defaultValue.value };
	});
	return { fields, id: rowId, name: rowName };
}

export function buildAddRowCommand(
	args: RowCommandMetadata & {
		readonly rowId: string;
		readonly rowName: string;
		readonly atIndex?: number;
	}
): CommandEnvelope {
	const table = workingTable(args.session, args.tableObjectPath);
	validateNewRowName(table, args.rowName);
	const atIndex = args.atIndex ?? table.table.rows.length;
	if (!Number.isInteger(atIndex) || atIndex < 0 || atIndex > table.table.rows.length) {
		return rowIntentError(
			"invalid_row_order",
			`Add index ${atIndex} is outside the table row range`,
			`Choose an insertion index from 0 through ${table.table.rows.length}.`
		);
	}
	return rowEnvelope(args, {
		atIndex,
		kind: "add_row",
		row: defaultRow(table, args.rowId, args.rowName)
	});
}

export function buildDuplicateRowCommand(
	args: RowCommandMetadata & {
		readonly sourceRowId: string;
		readonly rowId: string;
		readonly rowName: string;
		readonly atIndex?: number;
	}
): CommandEnvelope {
	const table = workingTable(args.session, args.tableObjectPath);
	const sourceIndex = table.table.rows.findIndex((row) => row.id === args.sourceRowId);
	if (sourceIndex === -1) {
		return rowIntentError(
			"row_not_found",
			`Row ${args.sourceRowId} does not exist`,
			"Refresh the session and choose an existing row to duplicate."
		);
	}
	validateNewRowName(table, args.rowName);
	const atIndex = args.atIndex ?? sourceIndex + 1;
	if (!Number.isInteger(atIndex) || atIndex < 0 || atIndex > table.table.rows.length) {
		return rowIntentError(
			"invalid_row_order",
			`Duplicate index ${atIndex} is outside the table row range`,
			`Choose an insertion index from 0 through ${table.table.rows.length}.`
		);
	}
	const source = table.table.rows[sourceIndex]!;
	return rowEnvelope(args, {
		atIndex,
		kind: "add_row",
		row: { fields: source.fields, id: args.rowId, name: args.rowName }
	});
}

export function buildRemoveRowCommand(
	args: RowCommandMetadata & { readonly rowId: string }
): CommandEnvelope {
	const table = workingTable(args.session, args.tableObjectPath);
	const atIndex = table.table.rows.findIndex((row) => row.id === args.rowId);
	if (atIndex === -1) {
		return rowIntentError(
			"row_not_found",
			`Row ${args.rowId} does not exist`,
			"Refresh the session and choose an existing row to remove."
		);
	}
	return rowEnvelope(args, { atIndex, kind: "remove_row", row: table.table.rows[atIndex]! });
}

export function buildRenameRowCommand(
	args: RowCommandMetadata & { readonly rowId: string; readonly rowName: string }
): CommandEnvelope {
	const table = workingTable(args.session, args.tableObjectPath);
	const row = table.table.rows.find((candidate) => candidate.id === args.rowId);
	if (!row) {
		return rowIntentError(
			"row_not_found",
			`Row ${args.rowId} does not exist`,
			"Refresh the session and choose an existing row to rename."
		);
	}
	validateNewRowName(table, args.rowName, row.id);
	return rowEnvelope(args, {
		kind: "rename_row",
		newName: args.rowName,
		oldName: row.name,
		rowId: row.id
	});
}

export function buildReorderRowsCommand(
	args: RowCommandMetadata & { readonly rowIds: readonly string[] }
): CommandEnvelope {
	const table = workingTable(args.session, args.tableObjectPath);
	const oldOrder = table.table.rows.map((row) => row.id);
	const requested = [...args.rowIds];
	if (!isRowPermutation(table.table.rows, requested)) {
		return rowIntentError(
			"invalid_row_order",
			"Reorder must name every current row identity exactly once",
			"Refresh the session and submit a complete permutation of the current row identities."
		);
	}
	return rowEnvelope(args, { kind: "reorder_rows", newOrder: requested, oldOrder });
}

export function invertCommand(command: AuthoringCommand): AuthoringCommand {
	switch (command.kind) {
		case "set_cell":
			return { ...command, newValue: command.oldValue, oldValue: command.newValue };
		case "add_row":
			return { atIndex: command.atIndex, kind: "remove_row", row: command.row };
		case "remove_row":
			return { atIndex: command.atIndex, kind: "add_row", row: command.row };
		case "rename_row":
			return {
				kind: "rename_row",
				newName: command.oldName,
				oldName: command.newName,
				rowId: command.rowId
			};
		case "reorder_rows":
			return { kind: "reorder_rows", newOrder: command.oldOrder, oldOrder: command.newOrder };
	}
}
