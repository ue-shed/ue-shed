import { chmod, copyFile, mkdir, mkdtemp, readdir, rm, utimes, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { it as effectIt } from "@effect/vitest";
import { Effect, Exit, Stream } from "effect";
import { describe, expect } from "vitest";
import {
	countProjectIndex,
	foldProjectIndexRefresh,
	getProjectIndexStatus,
	importProjectIndex,
	type ProjectIndexCursor,
	ProjectIndexFilter,
	ProjectIndexGeneration,
	type ProjectIndexHeader,
	ProjectIndexQuery,
	projectIndexDependencyClosures,
	queryProjectIndex,
	rebuildProjectIndex,
	refreshProjectIndex
} from "./project-index.js";
import { exportProjectIndexSnapshot } from "./project-index-diagnostics.js";
import { projectIndexProcessLayerWithConfig } from "./project-index-process.js";

const executable = process.env.UE_SHED_UASSET_EXECUTABLE;
const fixtureRoot = fileURLToPath(new URL("../../../fixtures/unreal-project", import.meta.url));

describe.skipIf(!executable)("Project Index process adapter", () => {
	effectIt.effect("refreshes and queries the fixture without inventory frames", () =>
		Effect.gen(function* () {
			const cacheRoot = yield* Effect.promise(() =>
				mkdtemp(join(tmpdir(), "ue-shed-project-index-ts-"))
			);
			const queryWorkerPids: number[] = [];
			const refreshWorkerPids: number[] = [];
			let observeQueryWorkers = false;
			let observeRefreshWorkers = false;
			yield* Effect.addFinalizer(() =>
				Effect.promise(() => rm(cacheRoot, { recursive: true, force: true }))
			);

			const layer = projectIndexProcessLayerWithConfig({
				cacheRoot,
				executable: executable!,
				protocolObserver: (event) => {
					if (observeQueryWorkers && event.kind === "worker_started") {
						queryWorkerPids.push(event.pid);
					}
					if (observeRefreshWorkers && event.kind === "worker_started") {
						refreshWorkerPids.push(event.pid);
					}
				},
				timeoutMs: 120_000
			});

			yield* Effect.gen(function* () {
				expect(yield* getProjectIndexStatus({ projectRoot: fixtureRoot })).toEqual({
					status: "absent"
				});

				const cold = yield* foldProjectIndexRefresh(
					yield* Stream.runCollect(refreshProjectIndex({ projectRoot: fixtureRoot }))
				);
				expect(cold.generation).toBeGreaterThanOrEqual(1);
				expect(cold.packageCount).toBeGreaterThan(0);

				const warm = yield* foldProjectIndexRefresh(
					yield* Stream.runCollect(refreshProjectIndex({ projectRoot: fixtureRoot }))
				);
				expect(warm.changedPackages).toBe(0);
				expect(warm.packageCount).toBe(cold.packageCount);
				observeQueryWorkers = true;
				const queryMaps = (limit: number) =>
					queryProjectIndex(
						ProjectIndexQuery.cases.Maps.make({
							expectedGeneration: warm.generation,
							limit,
							projectId: warm.projectId
						})
					);

				const [maps, repeatedMaps] = yield* Effect.all([queryMaps(16), queryMaps(8)], {
					concurrency: "unbounded"
				});
				expect(maps.items.length).toBeLessThanOrEqual(16);
				expect(maps.generation).toBe(warm.generation);
				expect(repeatedMaps.generation).toBe(warm.generation);
				const counted = yield* countProjectIndex({
					projectId: warm.projectId,
					expectedGeneration: warm.generation,
					filters: [
						{ _tag: "ExactClasses", values: ["/Script/Engine.DataTable"] },
						{ _tag: "ClassNameSuffixes", values: ["Table"] }
					]
				});
				expect(counted.count).toBeGreaterThan(0);
				expect(counted.generation).toBe(warm.generation);
				const count = yield* countProjectIndex({
					projectId: warm.projectId,
					expectedGeneration: warm.generation,
					filters: [{ _tag: "Maps" }, { _tag: "Maps" }]
				});
				expect(count.count).toBe(warm.mapCount);
				// Status reads through the same reader session instead of starting a process.
				expect((yield* getProjectIndexStatus({ projectRoot: fixtureRoot })).status).toBe(
					"ready"
				);
				const staleCount = yield* Effect.exit(
					countProjectIndex({
						projectId: warm.projectId,
						expectedGeneration: ProjectIndexGeneration.make(99999),
						filters: [{ _tag: "Maps" }]
					})
				);
				expect(Exit.isFailure(staleCount)).toBe(true);

				const stale = yield* Effect.exit(
					queryProjectIndex(
						ProjectIndexQuery.cases.Maps.make({
							expectedGeneration: ProjectIndexGeneration.make(1),
							limit: 8,
							projectId: warm.projectId
						})
					)
				);
				expect(Exit.isFailure(stale)).toBe(true);

				const recovered = yield* queryProjectIndex(
					ProjectIndexQuery.cases.Maps.make({
						expectedGeneration: warm.generation,
						limit: 4,
						projectId: warm.projectId
					})
				);
				expect(recovered.generation).toBe(warm.generation);

				// v1.23: an unchanged refresh reports no changed paths, then dependency walks.
				observeQueryWorkers = false;
				const reported = yield* foldProjectIndexRefresh(
					yield* Stream.runCollect(
						refreshProjectIndex({ projectRoot: fixtureRoot, changes: true })
					)
				);
				expect(reported.changes).toEqual({
					baseGeneration: warm.generation,
					changed: [],
					removed: [],
					complete: true
				});
				expect(reported.mounts).toEqual([{ name: "/Game/", path: "Content/" }]);
				const context = "Content/Fixture/Input/IMC_Fixture.uasset";
				const reached = yield* queryProjectIndex(
					ProjectIndexQuery.cases.Dependencies.make({
						expectedGeneration: reported.generation,
						limit: 64,
						paths: [context],
						projectId: reported.projectId,
						transitive: true
					})
				);
				const closure = projectIndexDependencyClosures(reached.items, [context]).get(
					context
				);
				expect(closure?.packages.has("Content/Fixture/Input/IA_Jump.uasset")).toBe(true);
				expect(closure?.unresolved.has("/Script/EnhancedInput")).toBe(true);
				const dependents = yield* queryProjectIndex(
					ProjectIndexQuery.cases.Dependents.make({
						expectedGeneration: reported.generation,
						limit: 64,
						paths: ["Content/Fixture/Input/IA_Jump.uasset"],
						projectId: reported.projectId
					})
				);
				expect(
					dependents.items.map((item) =>
						item.kind === "package" ? item.packagePath : ""
					)
				).toContain(context);

				// v1.25: past `maximumChanges` the report lists no paths and counts them; a
				// rebuild reports every entry as changed.
				const limited = yield* foldProjectIndexRefresh(
					yield* Stream.runCollect(
						rebuildProjectIndex({
							projectRoot: fixtureRoot,
							changes: true,
							maximumChanges: 1
						})
					)
				);
				expect(limited.changes).toMatchObject({
					changed: [],
					removed: [],
					complete: false
				});
				expect(limited.changes?.total).toBeGreaterThan(1);
				expect(limited.inventoryDigest).toMatch(/^[0-9a-f]{64}$/u);

				// v1.26: refreshes reuse one warm worker, and a refresh told which paths changed
				// looks only at them. The inventory digest depends only on the inventory.
				observeRefreshWorkers = true;
				const hinted = yield* foldProjectIndexRefresh(
					yield* Stream.runCollect(
						refreshProjectIndex({
							projectRoot: fixtureRoot,
							changes: true,
							changedPaths: [context, "Saved/Logs/Fixture.log"]
						})
					)
				);
				const walked = yield* foldProjectIndexRefresh(
					yield* Stream.runCollect(refreshProjectIndex({ projectRoot: fixtureRoot }))
				);
				observeRefreshWorkers = false;
				expect(hinted.changes).toEqual({
					baseGeneration: limited.generation,
					changed: [],
					removed: [],
					complete: true
				});
				expect(hinted.inventoryDigest).toBe(limited.inventoryDigest);
				expect(walked.inventoryDigest).toBe(limited.inventoryDigest);
				expect(refreshWorkerPids.length).toBe(2);
				expect(new Set(refreshWorkerPids).size).toBe(1);

				// A refresh abandoned part way ends its worker; the next refresh starts another and
				// commits normally.
				const abandoned = yield* Stream.runCollect(
					refreshProjectIndex({ projectRoot: fixtureRoot }).pipe(Stream.take(2))
				);
				expect(abandoned.length).toBe(2);
				const resumed = yield* foldProjectIndexRefresh(
					yield* Stream.runCollect(refreshProjectIndex({ projectRoot: fixtureRoot }))
				);
				expect(resumed.inventoryDigest).toBe(limited.inventoryDigest);
				expect(resumed.packageCount).toBe(limited.packageCount);
			}).pipe(Effect.provide(layer));

			expect(new Set(queryWorkerPids).size).toBe(1);
			expect(queryWorkerPids.length).toBe(8);
			const sessionPid = queryWorkerPids[0];
			if (sessionPid !== undefined) {
				expect(() => process.kill(sessionPid, 0)).toThrow();
			}
		}).pipe(Effect.scoped)
	);

	effectIt.effect(
		"pages a union with only the fields it asks for, as its filters' pages give",
		() =>
			Effect.gen(function* () {
				const cacheRoot = yield* Effect.promise(() =>
					mkdtemp(join(tmpdir(), "ue-shed-project-index-union-"))
				);
				yield* Effect.addFinalizer(() =>
					Effect.promise(() => rm(cacheRoot, { recursive: true, force: true }))
				);
				const layer = projectIndexProcessLayerWithConfig({
					cacheRoot,
					executable: executable!,
					timeoutMs: 120_000
				});
				yield* Effect.gen(function* () {
					const summary = yield* foldProjectIndexRefresh(
						yield* Stream.runCollect(refreshProjectIndex({ projectRoot: fixtureRoot }))
					);
					const base = {
						expectedGeneration: summary.generation,
						limit: 3,
						projectId: summary.projectId
					};
					// Every page of a query, three items at a time so cursors are crossed.
					const headers = Effect.fn(function* (
						make: (cursor: ProjectIndexCursor | undefined) => ProjectIndexQuery
					) {
						const items: ProjectIndexHeader[] = [];
						let cursor: ProjectIndexCursor | undefined;
						do {
							const page = yield* queryProjectIndex(make(cursor));
							for (const item of page.items)
								if (item.kind === "header") items.push(item);
							cursor = page.nextCursor;
						} while (cursor !== undefined);
						return items;
					});
					const at = (cursor: ProjectIndexCursor | undefined) =>
						cursor === undefined ? base : { ...base, cursor };
					const exact = ProjectIndexFilter.cases.ExactClasses.make({
						values: ["/Script/Engine.DataTable"]
					});
					const suffixes = ProjectIndexFilter.cases.ClassNameSuffixes.make({
						values: ["Table"]
					});
					const names = ProjectIndexFilter.cases.SerializedNames.make({
						values: ["None"]
					});
					const separate = new Map<string, ProjectIndexHeader>();
					for (const filter of [exact, suffixes, names])
						for (const item of yield* headers((cursor) => ({
							...filter,
							...at(cursor)
						})))
							separate.set(item.packagePath, item);
					expect(separate.size).toBeGreaterThan(1);
					const union = yield* headers((cursor) =>
						ProjectIndexQuery.cases.Union.make({
							...at(cursor),
							filters: [exact, suffixes, names],
							fields: ["classes", "matchedSerializedNames"]
						})
					);
					expect(union.map((item) => item.packagePath)).toEqual(
						[...separate.keys()].sort((left, right) => (left < right ? -1 : 1))
					);
					for (const item of union) {
						const whole = separate.get(item.packagePath);
						expect(item).toEqual({
							classes: whole?.classes,
							kind: "header",
							packageName: whole?.packageName,
							packagePath: item.packagePath,
							serializedNames: whole?.serializedNames.filter(
								(name) => name === "None"
							)
						});
					}
					const bare = yield* headers((cursor) =>
						ProjectIndexQuery.cases.ExactClasses.make({
							...at(cursor),
							values: exact.values,
							fields: []
						})
					);
					expect(bare.length).toBeGreaterThan(0);
					for (const item of bare) {
						expect(item.classes).toEqual([]);
						expect(item.serializedNames).toEqual([]);
						expect(item.headerData).toBeUndefined();
					}
				}).pipe(Effect.provide(layer));
			}).pipe(Effect.scoped)
	);

	effectIt.effect(
		"imports a snapshot another workspace exported, reading only what it cannot carry",
		() =>
			Effect.gen(function* () {
				const root = yield* Effect.promise(() =>
					mkdtemp(join(tmpdir(), "ue-shed-project-index-import-ts-"))
				);
				const assets = [
					"A_Motion.uasset",
					"SK_Mesh.uasset",
					"L_World.umap",
					"SK_Mesh.uexp"
				];
				const makeProject = async (name: string) => {
					const content = join(root, name, "Content", "Assets");
					await mkdir(content, { recursive: true });
					const fixtures = join(fixtureRoot, "Content", "Fixture");
					await copyFile(
						join(fixtures, "Animation", "A_FixtureMotion.uasset"),
						join(content, "A_Motion.uasset")
					);
					await copyFile(
						join(fixtures, "Animation", "SK_Fixture.uasset"),
						join(content, "SK_Mesh.uasset")
					);
					await copyFile(
						join(fixtures, "Offline", "L_OfflineWorld.umap"),
						join(content, "L_World.umap")
					);
					await writeFile(join(content, "SK_Mesh.uexp"), Buffer.from([1, 2, 3]));
					return { content, project: join(root, name) };
				};
				const exporter = yield* Effect.promise(() => makeProject("Exporter"));
				// The importer synced the same revision later: every file is newer and read-only,
				// and it edited the mesh's sidecar since without changing its size.
				const importer = yield* Effect.promise(async () => {
					const made = await makeProject("Importer");
					await writeFile(join(made.content, "SK_Mesh.uexp"), Buffer.from([4, 5, 6]));
					const synced = new Date(Date.now() + 3_600_000);
					for (const asset of assets) {
						await utimes(join(made.content, asset), synced, synced);
						await chmod(join(made.content, asset), 0o444);
					}
					return made;
				});
				yield* Effect.addFinalizer(() =>
					Effect.promise(async () => {
						for (const asset of assets)
							await chmod(join(importer.content, asset), 0o666).catch(
								() => undefined
							);
						await rm(root, { recursive: true, force: true });
					})
				);
				const layer = (cacheRoot: string) =>
					projectIndexProcessLayerWithConfig({
						cacheRoot: join(root, cacheRoot),
						executable: executable!,
						timeoutMs: 120_000
					});
				yield* foldProjectIndexRefresh(
					yield* Stream.runCollect(
						refreshProjectIndex({ projectRoot: exporter.project })
					).pipe(Effect.provide(layer("exporter-cache")))
				);
				const snapshot = join(root, "exported.ueshz");
				const exported = yield* exportProjectIndexSnapshot(exporter.project, snapshot, {
					cacheRoot: join(root, "exporter-cache"),
					compact: true,
					reader: executable!
				});
				expect(exported.compact_level).toBe(9);

				const temporaryLists = async () =>
					(await readdir(tmpdir())).filter((name) => name.startsWith("ue-shed-import-"))
						.length;
				const listsBefore = yield* Effect.promise(temporaryLists);
				const target = {
					projectRoot: importer.project,
					snapshot,
					changedPaths: ["content\\assets\\SK_MESH.UEXP", "Content/Assets/Gone.uasset"],
					onlyReadOnly: true,
					changes: true
				};
				const events = yield* Stream.runCollect(importProjectIndex(target)).pipe(
					Effect.provide(layer("importer-cache"))
				);
				expect(events[0]).toMatchObject({ _tag: "Started", operation: "import" });
				const imported = yield* foldProjectIndexRefresh(events);
				expect(imported.changedPackages).toBe(1);
				expect(imported.changes?.changed).toEqual([
					"Content/Assets/SK_Mesh.uasset",
					"Content/Assets/SK_Mesh.uexp"
				]);
				expect(yield* Effect.promise(temporaryLists)).toBe(listsBefore);

				const local = yield* foldProjectIndexRefresh(
					yield* Stream.runCollect(
						refreshProjectIndex({ projectRoot: importer.project })
					).pipe(Effect.provide(layer("local-cache")))
				);
				expect(imported.inventoryDigest).toBeDefined();
				expect(imported.inventoryDigest).toBe(local.inventoryDigest);
				expect(imported.packageCount).toBe(local.packageCount);

				const exists = yield* Stream.runCollect(importProjectIndex(target)).pipe(
					Effect.provide(layer("importer-cache")),
					Effect.flip
				);
				expect(exists._tag).toBe("ProjectIndexAlreadyExists");
				const forced = yield* foldProjectIndexRefresh(
					yield* Stream.runCollect(importProjectIndex({ ...target, force: true })).pipe(
						Effect.provide(layer("importer-cache"))
					)
				);
				expect(forced.generation).toBeGreaterThan(imported.generation);
				expect(forced.inventoryDigest).toBe(local.inventoryDigest);

				for (const changedPaths of [["Content/A\nB.uasset"], ["C:/Elsewhere/A.uasset"]]) {
					const invalid = yield* Stream.runCollect(
						importProjectIndex({ ...target, changedPaths })
					).pipe(Effect.provide(layer("invalid-cache")), Effect.flip);
					expect(invalid._tag).toBe("ProjectIndexInvalidRequest");
				}
				expect(
					yield* getProjectIndexStatus({ projectRoot: importer.project }).pipe(
						Effect.provide(layer("invalid-cache"))
					)
				).toEqual({ status: "absent" });
				expect(yield* Effect.promise(temporaryLists)).toBe(listsBefore);
			}).pipe(Effect.scoped)
	);
});
