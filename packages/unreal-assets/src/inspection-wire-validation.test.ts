import { describe, expect, it } from "vitest";
import { Schema } from "effect";
import {
	UAssetIoEvent,
	isValidAuthoringTableSnapshotV2,
	isValidSavedAssetInspection
} from "@ue-shed/protocol";
import { isValidInspectOrAuthoringEvent } from "./inspection-wire-validation.js";

const decodeStrictEvent = Schema.decodeUnknownSync(UAssetIoEvent, { onExcessProperty: "error" });

const baseInspection = () => ({
	schema_version: 8 as const,
	status: "ok" as const,
	path: "Content/Test.uasset",
	package: {
		name: "/Game/Test",
		version: { legacy_file: -8, legacy_ue3: 864, ue4: 522, ue5: 1014, licensee: 0 },
		package_flags: 0,
		summary_size: 256,
		total_header_size: 1024
	},
	assets: [
		{
			kind: "UObject" as const,
			object_path: "/Game/Test.Test",
			class_path: "/Script/Engine.Actor",
			properties: [
				{
					name: "bHidden",
					type: "BoolProperty",
					value_kind: "bool" as const,
					value: false
				},
				{
					name: "Location",
					type: "StructProperty",
					value_kind: "vector" as const,
					x: 1,
					y: 2,
					z: null
				},
				{
					name: "Label",
					type: "TextProperty",
					value_kind: "text" as const,
					value: "Hello",
					history: "base" as const,
					namespace: "NS",
					key: "K",
					dev_notes: "Note"
				}
			]
		}
	],
	decode_errors: []
});

const baseInspectEvent = () => ({
	contract: { name: "uasset-io" as const, version: { major: 1 as const, minor: 27 } },
	kind: "result" as const,
	requestId: "req-1",
	sequence: 1,
	result: {
		kind: "inspect" as const,
		inspection: baseInspection()
	}
});

const baseAuthoringSnapshot = () => ({
	contract: { name: "unreal-authoring" as const, version: { major: 2 as const, minor: 1 } },
	authority: { kind: "project_files" as const, packageName: "/Game/DT_Test" },
	completeness: "complete" as const,
	diagnostics: [],
	fingerprint: { status: "unavailable" as const, reason: "not_available" },
	producer: { name: "uasset-parser", version: "0.34.1" },
	table: {
		kind: "data_table" as const,
		objectPath: "/Game/DT_Test.DT_Test",
		rowStruct: "/Script/Test.Row",
		parentTables: [],
		packageName: "/Game/DT_Test",
		schema: { status: "unavailable" as const, reason: "not_available" },
		rows: [
			{
				id: "row:First",
				name: "First",
				fields: [
					{
						name: "Count",
						typeName: "IntProperty",
						value: { kind: "int" as const, value: "42" }
					},
					{
						name: "Ratio",
						typeName: "FloatProperty",
						value: { kind: "float" as const, value: 0.5 }
					}
				]
			}
		]
	}
});

const baseAuthoringEvent = () => ({
	contract: { name: "uasset-io" as const, version: { major: 1 as const, minor: 27 } },
	kind: "result" as const,
	requestId: "req-2",
	sequence: 1,
	result: {
		kind: "authoring" as const,
		snapshot: baseAuthoringSnapshot()
	}
});

describe("inspection-wire-validation", () => {
	it("accepts valid inspect and authoring protocol events matching UAssetIoEvent", () => {
		const inspectEvent = baseInspectEvent();
		expect(isValidSavedAssetInspection(inspectEvent.result.inspection, true)).toBe(true);
		expect(isValidInspectOrAuthoringEvent(inspectEvent)).toBe(true);
		expect(decodeStrictEvent(inspectEvent)).toEqual(inspectEvent);

		const authoringEvent = baseAuthoringEvent();
		expect(isValidAuthoringTableSnapshotV2(authoringEvent.result.snapshot, true)).toBe(true);
		expect(isValidInspectOrAuthoringEvent(authoringEvent)).toBe(true);
		expect(decodeStrictEvent(authoringEvent)).toEqual(authoringEvent);
	});

	it("rejects excess keys, invalid schema versions, and malformed fields so the schema handles them", () => {
		const extraRoot = { ...baseInspectEvent(), unexpected: true };
		expect(isValidInspectOrAuthoringEvent(extraRoot)).toBe(false);
		expect(() => decodeStrictEvent(extraRoot)).toThrow();

		const extraProperty = baseInspectEvent();
		const firstProp = extraProperty.result.inspection.assets[0]?.properties[0];
		expect(firstProp).toBeDefined();
		if (firstProp) Object.assign(firstProp, { extra: 1 });
		expect(isValidInspectOrAuthoringEvent(extraProperty)).toBe(false);
		expect(() => decodeStrictEvent(extraProperty)).toThrow();

		const badVersion = baseInspectEvent();
		Object.assign(badVersion.result.inspection, { schema_version: 7 });
		expect(isValidInspectOrAuthoringEvent(badVersion)).toBe(false);
		expect(() => decodeStrictEvent(badVersion)).toThrow();

		const extraAuthoring = baseAuthoringEvent();
		const firstRow = extraAuthoring.result.snapshot.table.rows[0];
		expect(firstRow).toBeDefined();
		if (firstRow) Object.assign(firstRow, { extra: "nope" });
		expect(isValidInspectOrAuthoringEvent(extraAuthoring)).toBe(false);
		expect(() => decodeStrictEvent(extraAuthoring)).toThrow();

		const nanFloat = baseAuthoringEvent();
		const floatField = nanFloat.result.snapshot.table.rows[0]?.fields[1];
		expect(floatField).toBeDefined();
		if (floatField) Object.assign(floatField.value, { value: Number.NaN });
		expect(isValidInspectOrAuthoringEvent(nanFloat)).toBe(false);
		expect(() => decodeStrictEvent(nanFloat)).toThrow();
	});

	it("accepts extract_assets package frames and rejects malformed ones", () => {
		const assetEvent = () => {
			const { result, ...event } = baseInspectEvent();
			return {
				...event,
				result: {
					kind: "extract_assets" as const,
					event: {
						event: "asset_package" as const,
						fileBytes: 68_932,
						inspection: result.inspection
					}
				}
			};
		};
		expect(isValidInspectOrAuthoringEvent(assetEvent())).toBe(true);
		expect(decodeStrictEvent(assetEvent())).toEqual(assetEvent());

		const negativeBytes = assetEvent();
		Object.assign(negativeBytes.result.event, { fileBytes: -1 });
		expect(isValidInspectOrAuthoringEvent(negativeBytes)).toBe(false);
		expect(() => decodeStrictEvent(negativeBytes)).toThrow();

		const extraKey = assetEvent();
		Object.assign(extraKey.result.event, { extra: true });
		expect(isValidInspectOrAuthoringEvent(extraKey)).toBe(false);
		expect(() => decodeStrictEvent(extraKey)).toThrow();
	});
});
