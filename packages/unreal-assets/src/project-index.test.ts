import { it as effectIt } from "@effect/vitest";
import { ConfigProvider, Effect, Layer, Schema, Stream } from "effect";
import { describe, expect, it } from "vitest";
import {
	countProjectIndex,
	decodeProjectIndexCount,
	foldProjectIndexRefresh,
	decodeProjectIndexPage,
	getProjectIndexCacheRoot,
	getProjectIndexStatus,
	importProjectIndex,
	makeProjectIndexTestLayer,
	PROJECT_INDEX_CACHE_ROOT_ENV,
	PROJECT_INDEX_MAX_PAGE_SIZE,
	ProjectIdentity,
	ProjectIndexConfigLive,
	ProjectIndexGeneration,
	ProjectIndexHeader,
	type ProjectIndexImportTarget,
	type ProjectIndexDependency,
	ProjectIndexMap,
	type ProjectIndexPackage,
	ProjectIndexPage,
	ProjectIndexQuery,
	projectIndexDependencyClosures,
	queryProjectIndex,
	refreshProjectIndex
} from "./project-index.js";
import {
	projectIndexMemoryLayer,
	projectIndexMemoryLayerWithConfig
} from "./project-index-memory.js";
const decodeProjectIndexQuery = Schema.decodeEffect(ProjectIndexQuery);
const decodePage = Schema.decodeUnknownEffect(ProjectIndexPage);

const projectId = ProjectIdentity.make("fixture-project");
const projectRoot = "C:/Fixture";
const cacheRoot = "C:/Caches/project-index";

const maps: readonly ProjectIndexMap[] = [
	{
		kind: "map",
		mapPath: "Content/Maps/L_Fixture.umap",
		packageName: "/Game/Maps/L_Fixture"
	}
];

const headers: readonly ProjectIndexHeader[] = [
	{
		classes: ["/Script/Engine.DataTable", "/Script/EnhancedInput.InputAction"],
		kind: "header",
		packageName: "/Game/Data/DT_Items",
		packagePath: "Content/Data/DT_Items.uasset",
		serializedNames: ["TextProperty", "RowStruct"]
	},
	{
		classes: ["/Script/Engine.Texture2D"],
		kind: "header",
		packageName: "/Game/Textures/T_Icon",
		packagePath: "Content/Textures/T_Icon.uasset",
		serializedNames: ["BulkData"]
	}
];

const memoryLayer = projectIndexMemoryLayerWithConfig({
	cacheRoot,
	seed: { headers, maps, projectId }
});

describe("Project Index public contract", () => {
	effectIt.effect(
		"counts distinct packages across overlapping filters and rejects invalid bounds",
		() =>
			Effect.gen(function* () {
				const summary = yield* foldProjectIndexRefresh(
					yield* Stream.runCollect(refreshProjectIndex({ projectRoot }))
				);
				const request = {
					projectId,
					expectedGeneration: summary.generation,
					filters: [
						{ _tag: "ExactClasses" as const, values: ["/Script/Engine.DataTable"] },
						{ _tag: "SerializedNames" as const, values: ["TextProperty"] }
					]
				};
				expect((yield* countProjectIndex(request)).count).toBe(1);
				expect(
					(yield* countProjectIndex({
						...request,
						filters: [...request.filters, { _tag: "Maps" }]
					})).count
				).toBe(2);
				for (const invalid of [
					{ ...request, filters: [] },
					{ ...request, filters: Array.from({ length: 17 }, () => ({ _tag: "Maps" })) },
					{ ...request, filters: [{ _tag: "ExactClasses", values: [] }] }
				]) {
					expect((yield* Effect.result(decodeProjectIndexCount(invalid)))._tag).toBe(
						"Failure"
					);
				}
			}).pipe(Effect.provide(memoryLayer))
	);
	effectIt.effect(
		"reuses only deeply frozen validated pages across adapter and public boundaries",
		() =>
			Effect.gen(function* () {
				const input = {
					generation: 1,
					projectId: "fixture",
					items: [
						{
							kind: "header",
							packageName: "/Game/A",
							packagePath: "Content/A.uasset",
							classes: ["Class"],
							serializedNames: ["Name"]
						}
					]
				};
				const page = yield* decodeProjectIndexPage(input);
				expect(yield* decodeProjectIndexPage(page)).toBe(page);
				input.generation = 0;
				expect((yield* Effect.result(decodeProjectIndexPage(input)))._tag).toBe("Failure");
				expect(Object.isFrozen(page)).toBe(true);
				expect(Object.isFrozen(page.items)).toBe(true);
				const item = page.items[0];
				if (item?.kind !== "header") throw new Error("expected header");
				expect(Object.isFrozen(item)).toBe(true);
				expect(Object.isFrozen(item.classes)).toBe(true);
				expect(Object.isFrozen(item.serializedNames)).toBe(true);
				expect(() => Object.assign(item.classes, { 0: "changed" })).toThrow();
				expect(() => Object.assign(page, { generation: 0 })).toThrow();
				// Freezing an arbitrary object does not grant validation provenance.
				const invalid = Object.freeze({ ...page, generation: 0 });
				const result = yield* Effect.result(decodeProjectIndexPage(invalid));
				expect(result._tag).toBe("Failure");
				if (result._tag === "Failure")
					expect(result.failure._tag).toBe("ProjectIndexUnavailable");
			})
	);

	effectIt.effect("keeps domain bounds on dictionary-expanded and ordinary page values", () =>
		Effect.gen(function* () {
			const header = {
				kind: "header",
				packageName: "/Game/A",
				packagePath: "Content/A.uasset",
				classes: ["Class"],
				serializedNames: ["Name"]
			};
			for (const change of [
				{ classes: ["x".repeat(1025)] },
				{ serializedNames: Array(65).fill("Name") },
				{ packagePath: "x".repeat(32768) },
				{ packageName: "" }
			]) {
				const result = yield* Effect.result(
					decodeProjectIndexPage({
						generation: 1,
						projectId: "fixture",
						items: [{ ...header, ...change }]
					})
				);
				expect(result._tag).toBe("Failure");
			}
		})
	);
	it("rejects a query above the package-enforced page limit", async () => {
		const result = await Effect.runPromiseExit(
			decodeProjectIndexQuery({
				_tag: "Maps",
				expectedGeneration: ProjectIndexGeneration.make(1),
				limit: PROJECT_INDEX_MAX_PAGE_SIZE + 1,
				projectId
			})
		);
		expect(result._tag).toBe("Failure");
	});

	it("rejects an adapter page above the same bound", async () => {
		const result = await Effect.runPromiseExit(
			decodePage({
				generation: ProjectIndexGeneration.make(1),
				items: Array.from({ length: PROJECT_INDEX_MAX_PAGE_SIZE + 1 }, (_, index) => ({
					classes: [],
					kind: "header",
					packageName: `/Game/Fixture/P_${index}`,
					packagePath: `Content/Fixture/P_${index}.uasset`,
					serializedNames: []
				})),
				projectId
			})
		);
		expect(result._tag).toBe("Failure");
	});
});

effectIt.effect("refreshes and answers bounded queries through the in-memory adapter", () =>
	Effect.gen(function* () {
		expect(yield* getProjectIndexStatus({ projectRoot })).toEqual({ status: "absent" });

		const summary = yield* foldProjectIndexRefresh(
			yield* Stream.runCollect(refreshProjectIndex({ projectRoot }))
		);
		expect(summary.projectId).toBe(projectId);
		expect(summary.generation).toBe(1);
		expect(summary.mapCount).toBe(1);
		expect(summary.packageCount).toBe(3);

		const mapsPage = yield* queryProjectIndex(
			ProjectIndexQuery.cases.Maps.make({
				expectedGeneration: summary.generation,
				limit: 10,
				projectId: summary.projectId
			})
		);
		expect(mapsPage.items).toEqual(maps);

		const tables = yield* queryProjectIndex(
			ProjectIndexQuery.cases.ExactClasses.make({
				expectedGeneration: summary.generation,
				limit: 10,
				projectId: summary.projectId,
				values: ["/Script/Engine.DataTable"]
			})
		);
		expect(tables.items).toEqual([headers[0]]);
		const count = yield* countProjectIndex({
			projectId,
			expectedGeneration: summary.generation,
			filters: [
				{ _tag: "ExactClasses", values: ["/Script/Engine.DataTable"] },
				{ _tag: "ClassPrefixes", values: ["/Script/EnhancedInput."] },
				{ _tag: "ClassNameSuffixes", values: ["Table"] },
				{ _tag: "SerializedNames", values: ["TextProperty"] }
			]
		});
		expect(count).toEqual({ count: 1, projectId, generation: summary.generation });

		const prefixes = yield* queryProjectIndex(
			ProjectIndexQuery.cases.ClassPrefixes.make({
				expectedGeneration: summary.generation,
				limit: 10,
				projectId: summary.projectId,
				values: ["/Script/EnhancedInput."]
			})
		);
		expect(prefixes.items).toEqual([headers[0]]);

		expect(yield* getProjectIndexCacheRoot()).toBe(cacheRoot);
	}).pipe(Effect.provide(memoryLayer))
);

effectIt.effect("rejects stale generations and pages with an enforced limit", () =>
	Effect.gen(function* () {
		const summary = yield* foldProjectIndexRefresh(
			yield* Stream.runCollect(refreshProjectIndex({ projectRoot }))
		);
		yield* foldProjectIndexRefresh(
			yield* Stream.runCollect(refreshProjectIndex({ projectRoot }))
		);

		const stale = yield* queryProjectIndex(
			ProjectIndexQuery.cases.Maps.make({
				expectedGeneration: summary.generation,
				limit: 10,
				projectId: summary.projectId
			})
		).pipe(Effect.flip);
		expect(stale._tag).toBe("ProjectIndexStaleGeneration");

		const page = yield* queryProjectIndex(
			ProjectIndexQuery.cases.ExactClasses.make({
				expectedGeneration: ProjectIndexGeneration.make(2),
				limit: 1,
				projectId: summary.projectId,
				values: ["/Script/Engine.DataTable", "/Script/Engine.Texture2D"]
			})
		);
		expect(page.items).toHaveLength(1);
		expect(page.nextCursor).toBe("1");
	}).pipe(Effect.provide(memoryLayer))
);

const dependency = (
	packageName: string,
	packagePath: string | undefined,
	properties: { hard?: boolean; game?: boolean; build?: boolean } = {}
): ProjectIndexDependency => {
	const resolved: ProjectIndexDependency = {
		package: packageName,
		hard: properties.hard ?? true,
		game: properties.game ?? true,
		build: properties.build ?? false
	};
	return packagePath === undefined ? resolved : { ...resolved, packagePath };
};

const packages: readonly ProjectIndexPackage[] = [
	{
		classes: ["/Script/Niagara.NiagaraSystem"],
		dependencies: [
			dependency("/Game/VFX/M_Spark", "Content/VFX/M_Spark.uasset"),
			dependency("/Script/Niagara", undefined)
		],
		kind: "package",
		packageName: "/Game/VFX/NS_Impact",
		packagePath: "Content/VFX/NS_Impact.uasset"
	},
	{
		classes: ["/Script/Engine.Material"],
		dependencies: [
			dependency("/game/textures/t_spark", "Content/Textures/T_Spark.uasset"),
			dependency("/Game/Editor/T_Preview", "Content/Editor/T_Preview.uasset", {
				hard: false,
				game: false,
				build: true
			})
		],
		kind: "package",
		packageName: "/Game/VFX/M_Spark",
		packagePath: "Content/VFX/M_Spark.uasset"
	},
	{
		classes: ["/Script/Engine.Texture2D"],
		dependencies: [],
		kind: "package",
		packageName: "/Game/Textures/T_Spark",
		packagePath: "Content/Textures/T_Spark.uasset"
	},
	{
		classes: ["/Script/Engine.Texture2D"],
		dependencies: [],
		kind: "package",
		packageName: "/Game/Editor/T_Preview",
		packagePath: "Content/Editor/T_Preview.uasset"
	}
];

const pathsOf = (page: ProjectIndexPage): readonly string[] =>
	page.items.map((item) => (item.kind === "package" ? item.packagePath : item.kind));

effectIt.effect("walks dependencies and dependents through the in-memory adapter", () =>
	Effect.gen(function* () {
		const summary = yield* foldProjectIndexRefresh(
			yield* Stream.runCollect(refreshProjectIndex({ projectRoot }))
		);
		const base = {
			expectedGeneration: summary.generation,
			limit: 10,
			projectId: summary.projectId
		};
		const walk = (query: ProjectIndexQuery) =>
			queryProjectIndex(query).pipe(Effect.map(pathsOf));
		expect(
			yield* walk(
				ProjectIndexQuery.cases.Dependencies.make({
					...base,
					paths: ["Content/VFX/NS_Impact.uasset"]
				})
			)
		).toEqual(["Content/VFX/NS_Impact.uasset"]);
		expect(
			yield* walk(
				ProjectIndexQuery.cases.Dependencies.make({
					...base,
					paths: ["content/vfx/ns_impact.uasset"],
					transitive: true
				})
			)
		).toEqual([
			"Content/Editor/T_Preview.uasset",
			"Content/Textures/T_Spark.uasset",
			"Content/VFX/M_Spark.uasset",
			"Content/VFX/NS_Impact.uasset"
		]);
		expect(
			yield* walk(
				ProjectIndexQuery.cases.Dependencies.make({
					...base,
					paths: ["Content/VFX/NS_Impact.uasset"],
					transitive: true,
					edges: { game: true }
				})
			)
		).toEqual([
			"Content/Textures/T_Spark.uasset",
			"Content/VFX/M_Spark.uasset",
			"Content/VFX/NS_Impact.uasset"
		]);
		// A dependents walk finds the effect through the material, but `classes` keeps only effects.
		expect(
			yield* walk(
				ProjectIndexQuery.cases.Dependents.make({
					...base,
					paths: ["Content/Textures/T_Spark.uasset"],
					transitive: true,
					classes: ["/Script/Niagara.NiagaraSystem"]
				})
			)
		).toEqual(["Content/VFX/NS_Impact.uasset"]);
		expect(
			yield* walk(
				ProjectIndexQuery.cases.Dependents.make({
					...base,
					paths: ["Content/Editor/T_Preview.uasset"],
					edges: { game: true }
				})
			)
		).toEqual([]);
		for (const paths of [[], Array(1025).fill("Content/A.uasset")]) {
			const result = yield* Effect.result(
				decodeProjectIndexQuery({ _tag: "Dependencies", ...base, paths })
			);
			expect(result._tag).toBe("Failure");
		}
	}).pipe(
		Effect.provide(
			projectIndexMemoryLayer({ cacheRoot, seed: { headers, maps, packages, projectId } })
		)
	)
);

it("splits one transitive dependency page into per-root closures", () => {
	const closures = projectIndexDependencyClosures(
		packages,
		["Content/VFX/NS_Impact.uasset", "Content/VFX/M_Spark.uasset", "Content/Missing.uasset"],
		(entry) => entry.game
	);
	expect(closures.get("Content/VFX/NS_Impact.uasset")).toEqual({
		packages: new Set([
			"Content/VFX/NS_Impact.uasset",
			"Content/VFX/M_Spark.uasset",
			"Content/Textures/T_Spark.uasset"
		]),
		unresolved: new Set(["/Script/Niagara"])
	});
	expect(closures.get("Content/VFX/M_Spark.uasset")?.packages).toEqual(
		new Set(["Content/VFX/M_Spark.uasset", "Content/Textures/T_Spark.uasset"])
	);
	// Roots match as the query does, ignoring ASCII case, and keep canonical paths.
	expect(
		projectIndexDependencyClosures(packages, ["content/vfx/m_spark.UASSET"]).get(
			"content/vfx/m_spark.UASSET"
		)?.packages
	).toEqual(
		new Set([
			"Content/VFX/M_Spark.uasset",
			"Content/Textures/T_Spark.uasset",
			"Content/Editor/T_Preview.uasset"
		])
	);
	expect(closures.get("Content/Missing.uasset")).toEqual({
		packages: new Set(),
		unresolved: new Set()
	});
	expect(
		projectIndexDependencyClosures(packages, ["Content/VFX/M_Spark.uasset"])
			.get("Content/VFX/M_Spark.uasset")
			?.packages.has("Content/Editor/T_Preview.uasset")
	).toBe(true);
});

effectIt.effect("loads cache-root policy from configuration without Electron imports", () =>
	Effect.gen(function* () {
		const root = yield* getProjectIndexCacheRoot();
		expect(root).toBe("D:/Caches/from-config");
	}).pipe(
		Effect.provide(
			Layer.provideMerge(
				Layer.merge(
					projectIndexMemoryLayer({ cacheRoot: "D:/Caches/from-config" }),
					ProjectIndexConfigLive
				),
				ConfigProvider.layer(
					ConfigProvider.fromUnknown({
						[PROJECT_INDEX_CACHE_ROOT_ENV]: "D:/Caches/from-config"
					})
				)
			)
		)
	)
);

describe("importProjectIndex", () => {
	const target = {
		projectRoot,
		snapshot: "C:/Shared/index.ueshz",
		changedPaths: ["Content/Maps/L_Fixture.umap", "content\\data\\dt_items.UEXP"],
		onlyReadOnly: true
	};
	const unused = () => Stream.die("not used");
	const layer = (imported: ProjectIndexImportTarget[]) =>
		makeProjectIndexTestLayer({
			import: (decoded) => {
				imported.push(decoded);
				return Stream.make({ _tag: "Started", operation: "import" } as const);
			},
			query: () => Effect.die("not used"),
			rebuild: unused,
			refresh: unused,
			status: () => Effect.die("not used")
		});

	effectIt.effect("hands the adapter the decoded target", () =>
		Effect.gen(function* () {
			const imported: ProjectIndexImportTarget[] = [];
			const events = yield* Stream.runCollect(importProjectIndex(target)).pipe(
				Effect.provide(layer(imported))
			);
			expect(events).toEqual([{ _tag: "Started", operation: "import" }]);
			expect(imported).toEqual([target]);
		})
	);

	effectIt.effect(
		"refuses paths with line breaks or NUL, and empty paths, before the adapter",
		() =>
			Effect.gen(function* () {
				for (const changedPaths of [
					["Content/A\nB.uasset"],
					["Content/A\r"],
					["A\u0000"],
					[""]
				]) {
					const imported: ProjectIndexImportTarget[] = [];
					const error = yield* Stream.runCollect(
						importProjectIndex({ ...target, changedPaths })
					).pipe(Effect.provide(layer(imported)), Effect.flip);
					expect(error._tag).toBe("ProjectIndexInvalidRequest");
					expect(imported).toEqual([]);
				}
			})
	);

	effectIt.effect("fails as an incompatible worker on an adapter that cannot import", () =>
		Effect.gen(function* () {
			const error = yield* Stream.runCollect(importProjectIndex(target)).pipe(
				Effect.provide(projectIndexMemoryLayer({ cacheRoot })),
				Effect.flip
			);
			expect(error._tag).toBe("ProjectIndexIncompatibleWorker");
		})
	);
});
