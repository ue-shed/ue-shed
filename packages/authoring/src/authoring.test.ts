import type { AuthoringTableSnapshotV1, AuthoringValue } from "@ue-shed/protocol";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import {
	DraftFoldError,
	DraftBuildError,
	DraftIntentError,
	appendCommandGroup,
	buildReorderRowsCommand,
	buildSetCellCommandGroup,
	createDraftSession,
	decodeDraftSession,
	diffAuthoringTable,
	fingerprintTable,
	foldTable,
	invertCommand,
	redo,
	undo,
	workingTable,
	type CommandEnvelope,
	type DraftSession
} from "./index.js";

function snapshot(
	authority: AuthoringTableSnapshotV1["authority"],
	value: AuthoringValue = { kind: "int", value: "1" }
): AuthoringTableSnapshotV1 {
	return {
		contract: { name: "unreal-authoring", version: { major: 1, minor: 0 } },
		authority,
		completeness: "complete",
		diagnostics: [],
		table: {
			kind: "data_table",
			objectPath: "/Game/Fixture/DT_Test.DT_Test",
			parentTables: [],
			rowStruct: "/Script/Fixture.Row",
			rows: [
				{
					fields: [
						{
							name: "Count",
							typeName: "IntProperty",
							value
						}
					],
					id: "row:Alpha",
					name: "Alpha"
				}
			]
		}
	};
}

function envelope(id: string, groupId: string, body: CommandEnvelope["body"]): CommandEnvelope {
	return {
		authoredAt: "2026-07-14T00:00:00.000Z",
		baseFingerprint: "sha256-v1:base",
		body,
		groupId,
		id,
		tableObjectPath: "/Game/Fixture/DT_Test.DT_Test"
	};
}

describe("semantic fingerprints", () => {
	it("matches saved and live authorities with identical semantic state", () => {
		const saved = snapshot({ kind: "project_files", packageName: "/Game/Fixture/DT_Test" });
		const live = snapshot({
			kind: "live_editor",
			producerId: "producer",
			sessionId: "session"
		});
		expect(fingerprintTable(saved)).toBe(fingerprintTable(live));
	});

	it("canonicalizes float values to their stored 32-bit semantics", () => {
		const saved = snapshot(
			{ kind: "project_files", packageName: "/Game/Fixture/DT_Test" },
			{ kind: "float", value: 0.01 }
		);
		const live = snapshot(
			{
				kind: "live_editor",
				producerId: "producer",
				sessionId: "session"
			},
			{ kind: "float", value: 0.009999999776482582 }
		);
		expect(fingerprintTable(saved)).toBe(fingerprintTable(live));
	});

	it("leaves text identity out so clients that predate it compute the same fingerprint", () => {
		const authority = { kind: "project_files", packageName: "/Game/Fixture/DT_Test" } as const;
		const withIdentity = snapshot(authority, {
			identity: { key: "K", kind: "localized", namespace: "Items", sourceString: "Sword" },
			kind: "text",
			value: "Sword"
		});
		const withoutIdentity = snapshot(authority, { kind: "text", value: "Sword" });
		expect(fingerprintTable(withIdentity)).toBe(fingerprintTable(withoutIdentity));
	});
});

describe("draft command log", () => {
	it("chains repeated cell edits from the active prefix and keeps duplicated rows independent", () => {
		const base = snapshot({ kind: "project_files", packageName: "/Game/Fixture/DT_Test" });
		const alpha = base.table.rows[0]!;
		const beta = { ...alpha, id: "row:Beta", name: "Beta" };
		const initial = createDraftSession("draft", [base], fingerprintTable);
		const added = appendCommandGroup(initial, [
			envelope("add", "setup", { kind: "add_row", row: beta, atIndex: 1 })
		]);
		const edit = (rowId: string, value: string) => ({
			rowId,
			fieldName: "Count",
			value: { kind: "int" as const, value }
		});
		const metadata = {
			session: added,
			tableObjectPath: base.table.objectPath,
			groupId: "paste",
			author: "Editor",
			authoredAt: "2026-01-01"
		};
		const first = buildSetCellCommandGroup({
			...metadata,
			edits: [edit(alpha.id, "9")],
			commandIds: ["discard"]
		});
		const session = undo(appendCommandGroup(added, first));
		const commands = buildSetCellCommandGroup({
			...metadata,
			session,
			commandIds: ["a", "b", "c"],
			edits: [edit(alpha.id, "2"), edit(beta.id, "3"), edit(alpha.id, "4")]
		});
		expect(commands).toMatchObject([
			{ id: "a", author: "Editor", body: { oldValue: { value: "1" } } },
			{ id: "b", body: { oldValue: { value: "1" } } },
			{ id: "c", body: { oldValue: { value: "2" } } }
		]);
		const pasted = appendCommandGroup(session, commands);
		const rows = (draft: DraftSession) => workingTable(draft, base.table.objectPath).table.rows;
		expect(rows(pasted)).toMatchObject([
			{ fields: [{ value: { value: "4" } }] },
			{ fields: [{ value: { value: "3" } }] }
		]);
		expect(rows(undo(pasted))).toEqual([alpha, beta]);
		expect(rows(redo(undo(pasted)))).toEqual(rows(pasted));
		expect(session.commands.at(-1)?.id).toBe("discard");
		expect(alpha.fields[0]?.value).toEqual({ kind: "int", value: "1" });
		expect(buildSetCellCommandGroup({ ...metadata, edits: [], commandIds: [] })).toEqual([]);
		expect(() =>
			buildSetCellCommandGroup({
				...metadata,
				edits: [edit(alpha.id, "2")],
				commandIds: []
			})
		).toThrow(DraftBuildError);
	});

	it("rejects gaps in row orders and paste batches before they can become persisted nulls", () => {
		const base = snapshot({ kind: "project_files", packageName: "/Game/Fixture/DT_Test" });
		// A sparse array has a length but skips the missing slot in map and every.
		const gap = <T>() => {
			const items: T[] = [];
			items.length = 1;
			return items;
		};
		const command = envelope("move", "move", {
			kind: "reorder_rows",
			oldOrder: ["row:Alpha"],
			newOrder: gap()
		});
		expect(() => foldTable(base, [command])).toThrow(DraftFoldError);
		expect(() =>
			buildSetCellCommandGroup({
				session: createDraftSession("draft", [base], fingerprintTable),
				tableObjectPath: base.table.objectPath,
				groupId: "paste",
				authoredAt: "now",
				edits: gap(),
				commandIds: ["edit"]
			})
		).toThrow(DraftBuildError);
	});

	it("replays local edits without indexing the rest of the table", () => {
		const base = snapshot({ kind: "project_files", packageName: "/Game/Fixture/DT_Test" });
		const alpha = base.table.rows[0]!;
		let unrelatedReads = 0;
		const rows = [
			alpha,
			...Array.from({ length: 100 }, (_, index) => ({
				...alpha,
				name: `Other${index}`,
				get id() {
					unrelatedReads++;
					return `row:Other${index}`;
				}
			}))
		];
		const edits = ["1", "2"].map((from, index) =>
			envelope(from, "edit", {
				kind: "set_cell",
				fieldName: "Count",
				rowId: alpha.id,
				oldValue: { kind: "int", value: from },
				newValue: { kind: "int", value: String(index + 2) }
			})
		);
		const result = foldTable({ ...base, table: { ...base.table, rows } }, edits);
		expect(result.table.rows[0]?.fields[0]?.value).toEqual({ kind: "int", value: "3" });
		expect(unrelatedReads).toBe(0);
	});

	it("keeps row identities and old-value checks across insert, reorder and removal", () => {
		const base = snapshot({ kind: "project_files", packageName: "/Game/Fixture/DT_Test" });
		const alpha = base.table.rows[0]!;
		const beta = { ...alpha, id: "row:Beta", name: "Beta" };
		const set = (from: string, to: string) =>
			envelope(to, "edit", {
				kind: "set_cell",
				fieldName: "Count",
				rowId: alpha.id,
				oldValue: { kind: "int", value: from },
				newValue: { kind: "int", value: to }
			});
		const commands = [
			set("1", "2"),
			envelope("add", "edit", { kind: "add_row", row: beta, atIndex: 0 }),
			// Reorder after enough lookups to exercise invalidation of the row index.
			...Array.from({ length: 20 }, (_, i) => set(String(2 + i), String(3 + i))),
			envelope("swap", "edit", {
				kind: "reorder_rows",
				oldOrder: [beta.id, alpha.id],
				newOrder: [alpha.id, beta.id]
			}),
			set("22", "4"),
			envelope("remove", "edit", { kind: "remove_row", row: beta, atIndex: 1 }),
			set("4", "1")
		];
		expect(diffAuthoringTable(base, foldTable(base, commands))).toEqual([]);
		expect(() => foldTable(base, [...commands, set("4", "5")])).toThrow(DraftFoldError);
		const session = appendCommandGroup(
			createDraftSession("draft", [base], fingerprintTable),
			commands.slice(0, 2)
		);
		expect(() =>
			buildReorderRowsCommand({
				session,
				groupId: "move",
				commandId: "move",
				authoredAt: "now",
				tableObjectPath: base.table.objectPath,
				rowIds: [alpha.id, alpha.id]
			})
		).toThrow(DraftIntentError);
		expect(() =>
			foldTable(base, [
				...session.commands,
				envelope("bad", "move", {
					kind: "reorder_rows",
					oldOrder: [beta.id, alpha.id],
					newOrder: [alpha.id, alpha.id]
				})
			])
		).toThrow(DraftFoldError);
	});

	it("folds rename then cell edit by stable row identity", () => {
		const base = snapshot({ kind: "project_files", packageName: "/Game/Fixture/DT_Test" });
		const commands = [
			envelope("1", "rename-and-edit", {
				kind: "rename_row",
				newName: "Beta",
				oldName: "Alpha",
				rowId: "row:Alpha"
			}),
			envelope("2", "rename-and-edit", {
				fieldName: "Count",
				kind: "set_cell",
				newValue: { kind: "int", value: "2" },
				oldValue: { kind: "int", value: "1" },
				rowId: "row:Alpha"
			})
		];
		const working = foldTable(base, commands);
		expect(working.table.rows[0]).toMatchObject({
			name: "Beta",
			fields: [{ value: { kind: "int", value: "2" } }]
		});
	});

	it("undoes and redoes one command group atomically", () => {
		const base = snapshot({ kind: "project_files", packageName: "/Game/Fixture/DT_Test" });
		const initial: DraftSession = {
			applyReceipts: [],
			awaitingSave: [],
			base: { [base.table.objectPath]: base },
			commands: [],
			fingerprints: { [base.table.objectPath]: fingerprintTable(base) },
			id: "draft",
			saveReceipts: [],
			undoPointer: 0,
			version: 2
		};
		const commands = [
			envelope("1", "gesture", {
				kind: "rename_row",
				newName: "Beta",
				oldName: "Alpha",
				rowId: "row:Alpha"
			}),
			envelope("2", "gesture", {
				fieldName: "Count",
				kind: "set_cell",
				newValue: { kind: "int", value: "2" },
				oldValue: { kind: "int", value: "1" },
				rowId: "row:Alpha"
			})
		];
		const appended = appendCommandGroup(initial, commands);
		expect(undo(appended).undoPointer).toBe(0);
		expect(redo(undo(appended)).undoPointer).toBe(2);
	});

	it("fails instead of silently skipping a structurally invalid command", () => {
		const base = snapshot({ kind: "project_files", packageName: "/Game/Fixture/DT_Test" });
		expect(() =>
			foldTable(base, [
				envelope("bad", "gesture", {
					fieldName: "Count",
					kind: "set_cell",
					newValue: { kind: "int", value: "2" },
					oldValue: { kind: "int", value: "1" },
					rowId: "row:Missing"
				})
			])
		).toThrow(DraftFoldError);
	});

	it("inverts all five canonical command kinds from captured data", () => {
		const row = snapshot({ kind: "project_files", packageName: "/Game/Fixture/DT_Test" }).table
			.rows[0]!;
		expect(
			invertCommand({
				fieldName: "Count",
				kind: "set_cell",
				newValue: { kind: "int", value: "2" },
				oldValue: { kind: "int", value: "1" },
				rowId: row.id
			})
		).toMatchObject({ newValue: { value: "1" }, oldValue: { value: "2" } });
		expect(invertCommand({ atIndex: 0, kind: "add_row", row }).kind).toBe("remove_row");
		expect(invertCommand({ atIndex: 0, kind: "remove_row", row }).kind).toBe("add_row");
		expect(
			invertCommand({ kind: "rename_row", newName: "B", oldName: "A", rowId: row.id })
		).toMatchObject({ newName: "A", oldName: "B" });
		expect(
			invertCommand({ kind: "reorder_rows", newOrder: ["b", "a"], oldOrder: ["a", "b"] })
		).toMatchObject({ newOrder: ["a", "b"], oldOrder: ["b", "a"] });
	});

	it("migrates version 1 sessions with an empty Save receipt history", () => {
		const base = snapshot({ kind: "project_files", packageName: "/Game/Fixture/DT_Test" });
		const migrated = Effect.runSync(
			decodeDraftSession({
				applyReceipts: [],
				awaitingSave: [],
				base: { [base.table.objectPath]: base },
				commands: [],
				fingerprints: { [base.table.objectPath]: fingerprintTable(base) },
				id: "legacy",
				undoPointer: 0,
				version: 1
			})
		);
		expect(migrated.version).toBe(2);
		expect(migrated.saveReceipts).toEqual([]);
	});
});
