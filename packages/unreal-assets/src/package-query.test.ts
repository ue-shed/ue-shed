import { resolve } from "node:path";
import { it as effectIt } from "@effect/vitest";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import {
	diffPackages,
	normalizeMsysUnrealPath,
	queryPackageDataTable,
	queryPackageExports,
	queryPackages,
	readPackageInfo,
	readPackageNames
} from "./package-query.js";

const executable = process.env.UE_SHED_UASSET_EXECUTABLE;
const fixtureRoot = resolve(
	import.meta.dirname,
	"../../../fixtures/unreal-project/Content/Fixture"
);
const dtScalars = resolve(fixtureRoot, "Authoring/DT_Scalars.uasset");
const daNative = resolve(fixtureRoot, "ParserNative/DA_Native.uasset");
const cameraMap = resolve(fixtureRoot, "Cameras/L_CameraLoad.umap");

describe("normalizeMsysUnrealPath", () => {
	it("restores Unreal virtual paths rewritten by Windows Git Bash / MSYS", () => {
		expect(normalizeMsysUnrealPath("C:/Program Files/Git/Game/Maps/L_Town")).toBe(
			"/Game/Maps/L_Town"
		);
		expect(normalizeMsysUnrealPath("C:\\Program Files\\Git\\Script\\Engine.PlayerStart")).toBe(
			"/Script/Engine.PlayerStart"
		);
		expect(normalizeMsysUnrealPath("C:/msys64/Engine/BasicShapes/Cube")).toBe(
			"/Engine/BasicShapes/Cube"
		);
		expect(normalizeMsysUnrealPath("C:/Program Files/Git/Game")).toBe("/Game");
	});

	it("preserves ordinary filesystem paths unchanged", () => {
		expect(normalizeMsysUnrealPath("D:/Projects/Sample/Content/Maps/L_Town.umap")).toBe(
			"D:/Projects/Sample/Content/Maps/L_Town.umap"
		);
		expect(normalizeMsysUnrealPath("/Game/Maps/L_Town")).toBe("/Game/Maps/L_Town");
	});
});

describe.skipIf(!executable)("native package query primitives", () => {
	effectIt.effect("reads package info and complete name tables", () =>
		Effect.gen(function* () {
			const info = yield* readPackageInfo(dtScalars, { reader: executable! });
			expect(info.name_count).toBeGreaterThan(0);
			expect(info.exports.some((entry) => entry.class_name === "DataTable")).toBe(true);

			const names = yield* readPackageNames(dtScalars, { reader: executable! });
			expect(names.length).toBe(info.name_count);

			const filteredNames = yield* readPackageNames(dtScalars, {
				pattern: "^DataTable$",
				reader: executable!
			});
			expect(filteredNames.some((entry) => entry.name === "DataTable")).toBe(true);
		})
	);

	effectIt.effect("filters DataTable rows and map exports across directories", () =>
		Effect.gen(function* () {
			const dt = yield* queryPackageDataTable(dtScalars, {
				rowsPattern: "^Scalar_Alpha$",
				fields: ["Enabled", "Count"],
				reader: executable!
			});
			expect(dt.tables.length).toBe(1);
			expect(dt.tables[0]?.rows.length).toBe(1);
			expect(dt.tables[0]?.rows[0]?.name).toBe("Scalar_Alpha");

			const mapExports = yield* queryPackageExports(cameraMap, {
				classPattern: "^WorldSettings$",
				reader: executable!
			});
			expect(mapExports.exports.length).toBe(1);
			expect(mapExports.exports[0]?.class_name).toBe("WorldSettings");

			const dirQuery = yield* queryPackages([fixtureRoot], {
				extensions: [".umap"],
				classPattern: "^WorldSettings$",
				concurrency: 2,
				reader: executable!
			});
			expect(dirQuery.files_scanned).toBeGreaterThan(0);
			expect(dirQuery.files_matched).toBeGreaterThan(0);
			expect(dirQuery.errors ?? []).toEqual([]);
		})
	);

	effectIt.effect("diffs identical and distinct packages with section and key filters", () =>
		Effect.gen(function* () {
			const identical = yield* diffPackages(dtScalars, dtScalars, { reader: executable! });
			expect(identical.identical_bytes).toBe(true);
			expect(identical.total_changes).toBe(0);

			const distinct = yield* diffPackages(dtScalars, daNative, {
				propertiesOnly: true,
				filterPattern: "^row:",
				reader: executable!
			});
			expect(distinct.identical_bytes).toBe(false);
			expect(distinct.total_changes).toBeGreaterThan(0);
			expect(distinct.imports ?? []).toEqual([]);
			expect(distinct.exports ?? []).toEqual([]);
			expect(distinct.names ?? []).toEqual([]);
			expect(distinct.flags ?? []).toEqual([]);
			expect((distinct.properties ?? []).length).toBeGreaterThan(0);
			expect(
				(distinct.properties ?? []).every((entry) => entry.path.startsWith("row:"))
			).toBe(true);
		})
	);
});
