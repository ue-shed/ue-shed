import { makeWorkbenchTestConfigurationLayer as makeWorkbenchConfigurationLayer } from "../test-configuration.js";
import { it } from "@effect/vitest";
import {
	makeAssetReaderTestLayer,
	makeProjectIndexTestLayer,
	ProjectIndexCursor,
	ProjectIndexMap,
	ProjectIndexPage,
	PROJECT_INDEX_MAX_PAGE_SIZE,
	ProjectIndexRefreshEvent,
	ProjectIndexRefreshFailed,
	ProjectIndexUnavailable,
	ProjectIndexStaleGeneration,
	ProjectIdentity,
	ProjectIndexGeneration,
	ProjectIndexSummary,
	type AssetReaderTestApi,
	type SavedAssetScan
} from "@ue-shed/unreal-assets";
import { Deferred, Effect, Fiber, Layer, Ref, Stream } from "effect";
import { expect } from "vitest";
import { ElectronDialog } from "../adapters/electron-dialog.js";
import { makeWorkbenchProjectHistoryTestLayer } from "./project-history.js";
import {
	WorkbenchProject,
	WorkbenchProjectLive,
	makeWorkbenchProjectTestLayer
} from "./project-workspace.js";

const projectRoot = "C:/Projects/Selected";

it.effect(
	"recent-project test hosts require an explicit transition and never report the old root",
	() =>
		Effect.gen(function* () {
			const a = {
				projectRoot: "C:/Projects/A",
				projectName: "A",
				inputAtlas: "deferred" as const,
				mapCount: 0,
				packageCount: 0
			};
			const b = { ...a, projectRoot: "C:/Projects/B", projectName: "B" };
			const selected = yield* Ref.make(a);
			const current = Ref.get(selected).pipe(
				Effect.map((project) => ({ status: "ready" as const, project }))
			);
			const service = {
				choose: current,
				current,
				recent: Effect.sync(() => [b]),
				savedProject: Ref.get(selected).pipe(
					Effect.map(({ projectRoot }) => ({ projectRoot, maps: [] }))
				),
				inputAtlas: Effect.die("Selection-only tests must not scan input assets."),
				savedTables: Effect.die("Selection-only tests must not scan tables.")
			};
			// @ts-expect-error A recent list requires its own openRecent transition.
			const missingTransition = makeWorkbenchProjectTestLayer(service);
			yield* Effect.gen(function* () {
				const project = yield* WorkbenchProject;
				expect((yield* project.openRecent(b.projectRoot)).status).toBe("failed");
				expect((yield* project.selectedProject).projectRoot).toBe(a.projectRoot);
			}).pipe(Effect.provide(missingTransition));
			const complete = makeWorkbenchProjectTestLayer({
				...service,
				openRecent: (root) =>
					Effect.gen(function* () {
						expect(root).toBe(b.projectRoot);
						yield* Ref.set(selected, b);
						return yield* current;
					})
			});
			yield* Effect.gen(function* () {
				const project = yield* WorkbenchProject;
				expect(yield* project.openRecent(b.projectRoot)).toEqual({
					status: "ready",
					project: b
				});
				expect((yield* project.selectedProject).projectRoot).toBe(b.projectRoot);
				expect(yield* project.current).toEqual({ status: "ready", project: b });
			}).pipe(Effect.provide(complete));
		})
);

const configuredProject = makeWorkbenchConfigurationLayer({
	authoringAsset: { status: "not_configured" },
	expectedProject: { status: "not_configured" },
	project: { status: "configured", projectRoot },
	remoteControlEndpoint: "http://127.0.0.1:30001",
	review: { status: "not_configured" },
	sourceCheckout: { status: "not_configured" },
	textureAuditRules: { status: "not_configured" }
});

function projectReader(
	scanProject: AssetReaderTestApi["scanProject"] = () => Effect.die("Unexpected package scan")
) {
	return makeAssetReaderTestLayer({
		configuration: Effect.sync(() => ({
			executable: "uasset",
			timeoutMs: 30_000,
			catalogTimeoutMs: 50 * 60_000
		})),
		catalogProgress: Effect.suspend(() => Effect.die("not used")),
		scanProgress: Effect.suspend(() => Effect.die("not used")),
		savedWorldProgress: Effect.suspend(() => Effect.die("not used")),
		readBlueprint: () => Effect.die("not used"),
		readLevelSequence: () => Effect.die("not used"),
		readSavedWorld: () => Effect.die("not used"),
		extractProjectText: () => Stream.die("not used"),
		extractProjectTextPackages: () => Stream.die("not used"),
		extractProjectTextures: () => Stream.die("not used"),
		discoverAssets: () => Effect.die("not used"),
		discoverTables: () => Effect.die("not used"),
		readAsset: () => Effect.die("not used"),
		readTable: () => Effect.die("not used"),
		scanProject,
		source: Effect.sync(() => "configured" as const)
	});
}

function legacyProjectIndex(mapSize = 256): SavedAssetScan {
	return {
		assets: [
			{
				depth: "header",
				fileBytes: 128,
				header: {
					exports: [
						{
							class_name: "DataTable",
							class_path: "/Script/Engine.DataTable",
							object_path: "/Game/Tables/DT_Test.DT_Test"
						}
					],
					matched_names: [],
					package: { name: "/Game/Tables/DT_Test" },
					path: `${projectRoot}/Content/Tables/DT_Test.uasset`,
					schema_version: 8
				}
			}
		],
		failures: [],
		inventory: [
			{
				kind: "package",
				modifiedMs: 1_735_689_600_000,
				path: `${projectRoot}/Content/Maps/L_Playground.umap`,
				size: mapSize
			},
			{
				kind: "package",
				modifiedMs: 1_735_689_600_000,
				path: `${projectRoot}/Content/Tables/DT_Test.uasset`,
				size: 128
			}
		],
		summary: {
			cacheHits: 0,
			depth: "header",
			diagnostics: [],
			emittedAssets: 1,
			failedAssets: 0,
			inventoryComplete: true,
			inventoryFiles: 2,
			partialAssets: 0,
			projectRoot,
			roots: [`${projectRoot}/Content`],
			scannedAssets: 2,
			schema_version: 8,
			skippedAssets: 1
		}
	};
}

const dialog = Layer.succeed(
	ElectronDialog,
	ElectronDialog.of({
		chooseDirectory: () => Effect.succeed({ path: projectRoot, status: "selected" as const }),
		chooseFile: () => Effect.die("not used"),
		chooseFiles: () => Effect.die("not used"),
		chooseSaveFile: () => Effect.die("not used")
	})
);
const history = makeWorkbenchProjectHistoryTestLayer(["D:/Projects/Previous"]);

it.effect(
	"refreshes membership, retains committed data on failure, and fences late project results",
	() =>
		Effect.gen(function* () {
			const started = yield* Deferred.make<void>();
			const release = yield* Deferred.make<void>();
			const openStarted = yield* Deferred.make<void>();
			const openRelease = yield* Deferred.make<void>();
			let blockOther = false;
			let block = false;
			let fail = false;
			let packages = 1;
			let generation = 0;
			let picked = projectRoot;
			let rebuilds = 0;
			const refresh = (root: string) =>
				Stream.fromEffect(
					Effect.gen(function* () {
						const count = packages;
						if (blockOther && root !== projectRoot) {
							yield* Deferred.succeed(openStarted, undefined);
							yield* Deferred.await(openRelease);
							return yield* new ProjectIndexRefreshFailed({
								message: "Open failed",
								recovery: "Retry",
								retrySafe: true,
								nextStep: "retry"
							});
						}

						if (block && root === projectRoot) {
							yield* Deferred.succeed(started, undefined);
							yield* Deferred.await(release);
						}
						if (fail)
							return yield* new ProjectIndexRefreshFailed({
								message: "Disk temporarily unavailable",
								recovery: "Retry refresh",
								retrySafe: true,
								nextStep: "retry"
							});
						return ProjectIndexRefreshEvent.cases.Completed.make({
							summary: {
								projectId: ProjectIdentity.make(root),
								generation: ProjectIndexGeneration.make(++generation),
								packageCount: count,
								mapCount: 0,
								changedPackages: count,
								removedPackages: 0,
								completeness: "complete",
								diagnostics: []
							}
						});
					})
				);
			const index = makeProjectIndexTestLayer({
				status: () => Effect.succeed({ status: "absent" }),
				refresh: ({ projectRoot }) => refresh(projectRoot),
				rebuild: ({ projectRoot }) => {
					rebuilds++;
					return refresh(projectRoot);
				},
				query: (request) =>
					Effect.succeed({
						projectId: request.projectId,
						generation: request.expectedGeneration,
						items: []
					})
			});
			const reader = projectReader();
			const picker = Layer.succeed(ElectronDialog, {
				chooseDirectory: () =>
					Effect.succeed({ status: "selected" as const, path: picked }),
				chooseFile: () => Effect.die("unused"),
				chooseFiles: () => Effect.die("unused"),
				chooseSaveFile: () => Effect.die("unused")
			});
			yield* Effect.gen(function* () {
				const service = yield* WorkbenchProject;
				expect(yield* service.current).toMatchObject({
					status: "ready",
					project: { packageCount: 1 }
				});
				packages = 2;
				expect(yield* service.refresh()).toMatchObject({
					status: "ready",
					project: { packageCount: 2 }
				});
				packages = 0;
				expect(yield* service.refresh()).toMatchObject({
					status: "ready",
					project: { packageCount: 0 }
				});
				fail = true;
				expect((yield* service.refresh()).status).toBe("failed");
				expect(yield* service.current).toMatchObject({
					status: "ready",
					project: { packageCount: 0 }
				});
				fail = false;
				packages = 3;
				expect(yield* service.refresh("rebuild")).toMatchObject({
					status: "ready",
					project: { packageCount: 3 }
				});
				expect(rebuilds).toBe(1);
				blockOther = true;
				picked = "C:/Projects/Other";
				const opening = yield* service.choose.pipe(Effect.forkChild);
				yield* Deferred.await(openStarted);
				packages = 5;
				yield* service.refresh();
				expect(yield* service.current).toMatchObject({ project: { packageCount: 5 } });
				yield* Deferred.succeed(openRelease, undefined);
				yield* Fiber.join(opening);
				expect(yield* service.current).toMatchObject({ project: { packageCount: 5 } });
				blockOther = false;
				block = true;
				const oldRefresh = yield* service.refresh().pipe(Effect.forkChild);
				yield* Deferred.await(started);
				picked = "C:/Projects/Other";
				packages = 7;
				expect((yield* service.choose).status).toBe("ready");
				yield* Deferred.succeed(release, undefined);
				yield* Fiber.join(oldRefresh);
				expect(yield* service.current).toMatchObject({
					status: "ready",
					project: {
						projectRoot: picked,
						packageCount: 7
					}
				});
				expect((yield* service.savedProject).projectRoot).toBe(picked);
			}).pipe(
				Effect.provide(
					Layer.provideMerge(
						WorkbenchProjectLive,
						Layer.mergeAll(configuredProject, picker, history, reader, index)
					)
				)
			);
		})
);

it.effect("restores recent selection only when no explicit project is configured", () => {
	const unconfiguredProject = makeWorkbenchConfigurationLayer({
		authoringAsset: { status: "not_configured" },
		expectedProject: { status: "not_configured" },
		project: { status: "not_configured" },
		remoteControlEndpoint: "http://127.0.0.1:30001",
		review: { status: "not_configured" },
		sourceCheckout: { status: "not_configured" },
		textureAuditRules: { status: "not_configured" }
	});
	const disabledProject = makeWorkbenchConfigurationLayer({
		authoringAsset: { status: "not_configured" },
		expectedProject: { status: "not_configured" },
		project: { status: "not_configured" },
		rememberProjects: false,
		remoteControlEndpoint: "http://127.0.0.1:30001",
		review: { status: "not_configured" },
		sourceCheckout: { status: "not_configured" },
		textureAuditRules: { status: "not_configured" }
	});
	const unusedReader = projectReader();
	const unusedIndex = makeProjectIndexTestLayer({
		query: () => Effect.die("not used"),
		rebuild: () => Stream.die("not used"),
		refresh: () => Stream.die("not used"),
		status: () => Effect.die("not used")
	});
	const remembered = makeWorkbenchProjectHistoryTestLayer(["D:/Projects/Remembered"]);
	const dependencies = (configuration: typeof unconfiguredProject) =>
		Layer.mergeAll(configuration, dialog, remembered, unusedReader, unusedIndex);

	return Effect.gen(function* () {
		const restored = yield* Effect.gen(function* () {
			const service = yield* WorkbenchProject;
			return yield* service.selectedProject;
		}).pipe(
			Effect.provide(
				Layer.provideMerge(WorkbenchProjectLive, dependencies(unconfiguredProject))
			)
		);
		expect(restored).toEqual({
			projectName: "Remembered",
			projectRoot: "D:/Projects/Remembered"
		});

		const disabled = yield* Effect.gen(function* () {
			const service = yield* WorkbenchProject;
			return yield* service.selectedProject.pipe(Effect.flip);
		}).pipe(
			Effect.provide(Layer.provideMerge(WorkbenchProjectLive, dependencies(disabledProject)))
		);
		expect(disabled.message).toBe("No Workbench project is selected.");
	});
});

it.effect("uses bounded Project Index pages without loading a legacy inventory", () =>
	Effect.gen(function* () {
		const projectId = ProjectIdentity.make(projectRoot);
		const generation = ProjectIndexGeneration.make(1);
		const summary = ProjectIndexSummary.make({
			changedPackages: 2,
			completeness: "complete",
			diagnostics: [],
			generation,
			mapCount: 1,
			packageCount: 2,
			projectId,
			removedPackages: 0
		});
		const page = ProjectIndexPage.make({
			generation: summary.generation,
			items: [
				ProjectIndexMap.make({
					kind: "map",
					mapPath: "Content/Maps/L_Playground.umap",
					packageName: "/Game/Maps/L_Playground"
				})
			],
			projectId: summary.projectId
		});
		const headerPage = ProjectIndexPage.make({
			generation: summary.generation,
			items: [
				{
					classes: ["/Script/EnhancedInput.InputAction"],
					kind: "header",
					packageName: "/Game/Input/IA_Test",
					packagePath: "Content/Input/IA_Test.uasset",
					serializedNames: []
				}
			],
			projectId: summary.projectId
		});
		const tablePage = ProjectIndexPage.make({
			generation: summary.generation,
			items: [
				{
					classes: ["/Script/Engine.DataTable"],
					kind: "header",
					packageName: "/Game/Tables/DT_Test",
					packagePath: "Content/Tables/DT_Test.uasset",
					serializedNames: []
				}
			],
			projectId: summary.projectId
		});
		const blueprintPage = ProjectIndexPage.make({
			generation: summary.generation,
			items: [
				{
					classes: ["/Script/Engine.Blueprint"],
					kind: "header",
					packageName: "/Game/Blueprints/BP_Test",
					packagePath: "Content/Blueprints/BP_Test.uasset",
					serializedNames: []
				}
			],
			projectId: summary.projectId
		});
		const refresh = Stream.fromIterable([
			ProjectIndexRefreshEvent.cases.Started.make({ operation: "refresh" }),
			ProjectIndexRefreshEvent.cases.Progress.make({
				completedPackages: summary.packageCount,
				phase: "committing",
				totalPackages: summary.packageCount
			}),
			ProjectIndexRefreshEvent.cases.Completed.make({ summary })
		]);
		const assetReader = projectReader((options) => {
			expect(options.inventory).toBeUndefined();
			expect(options.paths).toEqual(
				options.classes?.includes("/Script/Engine.DataTable")
					? ["Content/Tables/DT_Test.uasset"]
					: ["Content/Input/IA_Test.uasset"]
			);
			return Effect.succeed(legacyProjectIndex());
		});
		const projectIndex = makeProjectIndexTestLayer({
			rebuild: () => refresh,
			refresh: () => refresh,
			count: (request) => {
				expect(request).toMatchObject({
					projectId,
					expectedGeneration: generation,
					filters: [{ _tag: "ExactClasses" }, { _tag: "SerializedNames" }]
				});
				return Effect.succeed({ projectId, generation, count: 2 });
			},
			query: (request) => {
				expect(request.limit).toBe(PROJECT_INDEX_MAX_PAGE_SIZE);
				if (request._tag === "Maps") return Effect.succeed(page);
				if (request._tag === "ClassNameSuffixes" && request.values.includes("Blueprint")) {
					expect(request.fields).toEqual(["classes"]);
					return Effect.succeed(blueprintPage);
				}
				if (
					request._tag === "ExactClasses" &&
					request.values.includes("/Script/Engine.DataTable")
				) {
					expect(request.fields).toEqual([]);
					return Effect.succeed(tablePage);
				}
				expect(request).toMatchObject({
					_tag: "Union",
					filters: [{ _tag: "ClassPrefixes" }, { _tag: "ClassNameSuffixes" }],
					fields: ["classes"]
				});
				return Effect.succeed(headerPage);
			},
			status: () => Effect.succeed({ status: "ready", summary })
		});

		yield* Effect.gen(function* () {
			const service = yield* WorkbenchProject;
			expect(yield* service.current).toMatchObject({
				project: { inputAtlas: "deferred", mapCount: 1, packageCount: 2, projectRoot },
				status: "ready"
			});
			expect(yield* service.savedProject).toEqual({
				maps: [{ label: "Playground", mapPath: "Content/Maps/L_Playground.umap" }],
				projectRoot
			});
			expect(yield* service.candidateSummary("game_text")).toEqual({
				projectRoot,
				generation,
				count: 2
			});
			const index = yield* service.candidates("enhanced_input");
			expect(index.summary.scannedAssets).toBe(2);
			expect(index.assets).toHaveLength(1);
			expect(index.assets[0]).toMatchObject({
				depth: "header",
				header: { path: "Content/Input/IA_Test.uasset" }
			});
			const blueprints = yield* service.candidates("blueprint");
			expect(blueprints.assets).toEqual([
				expect.objectContaining({
					header: expect.objectContaining({
						package: { name: "/Game/Blueprints/BP_Test" },
						path: "Content/Blueprints/BP_Test.uasset"
					})
				})
			]);
			expect((yield* service.inputAtlas).status).toBe("completed");
			expect((yield* service.savedTables).tables).toEqual([
				expect.objectContaining({ objectPath: "/Game/Tables/DT_Test.DT_Test" })
			]);
			expect((yield* service.progress).phase).toBe("ready");
			expect(yield* service.recent).toEqual([
				{ projectName: "Selected", projectRoot },
				{ projectName: "Previous", projectRoot: "D:/Projects/Previous" }
			]);
		}).pipe(
			Effect.provide(
				Layer.provideMerge(
					WorkbenchProjectLive,
					Layer.mergeAll(configuredProject, dialog, history, assetReader, projectIndex)
				)
			)
		);
	})
);

// A second writer commits while the reader still has a cursor or count for generation 1.
function changingProjectIndex(reader = projectReader()) {
	const projectId = ProjectIdentity.make(projectRoot);
	const first = ProjectIndexGeneration.make(1);
	const latest = ProjectIndexGeneration.make(2);
	const stale = new ProjectIndexStaleGeneration({
		actualGeneration: latest,
		expectedGeneration: first,
		message: "The Project Index generation changed since this query started.",
		recovery: "Retry against the current generation.",
		retrySafe: true,
		nextStep: "reconcile"
	});
	const action = (name: string) => ({
		classes: ["/Script/EnhancedInput.InputAction"],
		kind: "header" as const,
		packageName: `/Game/Input/${name}`,
		packagePath: `Content/Input/${name}.uasset`,
		serializedNames: []
	});
	let committed = first;
	const generations: number[] = [];
	const projectIndex = makeProjectIndexTestLayer({
		rebuild: () => Stream.empty,
		refresh: () => Stream.empty,
		status: () =>
			Effect.succeed({
				status: "ready",
				summary: ProjectIndexSummary.make({
					changedPackages: 0,
					completeness: "complete",
					diagnostics: [],
					generation: committed,
					mapCount: 0,
					packageCount: 2,
					projectId,
					removedPackages: 0
				})
			}),
		count: ({ expectedGeneration }) => {
			generations.push(expectedGeneration);
			committed = latest;
			return expectedGeneration === first
				? Effect.fail(stale)
				: Effect.succeed({ projectId, generation: latest, count: 1 });
		},
		query: (request) => {
			const generation = request.expectedGeneration;
			if (request._tag === "Maps") {
				return Effect.succeed(ProjectIndexPage.make({ generation, projectId, items: [] }));
			}
			generations.push(generation);
			expect(request._tag).toBe("Union");
			if (generation === latest) {
				expect(request.cursor).toBeUndefined();
				return Effect.succeed(
					ProjectIndexPage.make({ generation, projectId, items: [action("IA_Current")] })
				);
			}
			if (request.cursor === undefined) {
				committed = latest;
				return Effect.succeed(
					ProjectIndexPage.make({
						generation,
						projectId,
						items: [action("IA_Obsolete")],
						nextCursor: ProjectIndexCursor.make("first-generation-only")
					})
				);
			}
			expect(request.cursor).toBe("first-generation-only");
			return Effect.fail(stale);
		}
	});
	return {
		generations,
		layer: Layer.provide(
			WorkbenchProjectLive,
			Layer.mergeAll(configuredProject, dialog, history, reader, projectIndex)
		)
	};
}

it.effect("discards partial results and restarts at page one after a generation change", () => {
	const { layer, generations } = changingProjectIndex();
	return Effect.gen(function* () {
		const project = yield* WorkbenchProject;
		const candidates = yield* project.candidates("enhanced_input");
		expect(candidates.assets).toMatchObject([
			{ depth: "header", header: { path: "Content/Input/IA_Current.uasset" } }
		]);
		expect(candidates.generation).toBe(2);
		expect(generations).toEqual([1, 1, 2]);
	}).pipe(Effect.provide(layer));
});

it.effect("Input Atlas decodes only the replacement generation after a stale cursor", () => {
	const scans: (readonly string[])[] = [];
	const reader = projectReader(({ paths }) => {
		scans.push(paths ?? []);
		return Effect.succeed(legacyProjectIndex());
	});
	const { layer, generations } = changingProjectIndex(reader);
	return Effect.gen(function* () {
		const project = yield* WorkbenchProject;
		expect((yield* project.inputAtlas).status).toBe("completed");
		expect(scans).toEqual([["Content/Input/IA_Current.uasset"]]);
		expect(generations).toEqual([1, 1, 2]);
	}).pipe(Effect.provide(layer));
});

it.effect("returns the generation that supplied a retried count without reading headers", () => {
	const { layer, generations } = changingProjectIndex();
	return Effect.gen(function* () {
		const project = yield* WorkbenchProject;
		expect(yield* project.candidateSummary("game_text")).toEqual({
			projectRoot,
			generation: 2,
			count: 1
		});
		expect(generations).toEqual([1, 2]);
		expect(yield* project.current).toMatchObject({ project: { generation: 2, projectRoot } });
	}).pipe(Effect.provide(layer));
});

it.effect("a refresh during a warm open's background refresh waits for it instead of failing", () =>
	Effect.gen(function* () {
		const projectId = ProjectIdentity.make(projectRoot);
		const summary = (generation: number) =>
			ProjectIndexSummary.make({
				changedPackages: 0,
				completeness: "complete",
				diagnostics: [],
				generation: ProjectIndexGeneration.make(generation),
				mapCount: 0,
				packageCount: 1,
				projectId,
				removedPackages: 0
			});
		const backgroundStarted = yield* Deferred.make<void>();
		const releaseBackground = yield* Deferred.make<void>();
		let active = 0;
		let calls = 0;
		let generation = 1;
		const refresh = () =>
			Stream.fromEffect(
				Effect.gen(function* () {
					calls++;
					// Like the native Catalog, a second writer fails at once instead of waiting.
					if (active > 0)
						return yield* new ProjectIndexRefreshFailed({
							message: "cannot acquire Catalog writer lock",
							recovery: "Retry after the Catalog coordinator is available.",
							retrySafe: true,
							nextStep: "retry"
						});
					active++;
					if (calls === 1) {
						yield* Deferred.succeed(backgroundStarted, undefined);
						yield* Deferred.await(releaseBackground);
					}
					active--;
					return ProjectIndexRefreshEvent.cases.Completed.make({
						summary: summary(++generation)
					});
				})
			);
		const projectIndex = makeProjectIndexTestLayer({
			rebuild: refresh,
			refresh,
			query: (request) =>
				Effect.succeed(
					ProjectIndexPage.make({
						generation: request.expectedGeneration,
						items: [],
						projectId
					})
				),
			status: () => Effect.succeed({ status: "ready" as const, summary: summary(1) })
		});
		const assetReader = projectReader();

		yield* Effect.gen(function* () {
			const service = yield* WorkbenchProject;
			// A committed index opens at once and refreshes in the background.
			expect((yield* service.current).status).toBe("ready");
			yield* Deferred.await(backgroundStarted);
			const scan = yield* service.refresh().pipe(Effect.forkChild);
			for (let index = 0; index < 25; index += 1) yield* Effect.yieldNow;
			yield* Deferred.succeed(releaseBackground, undefined);
			expect(yield* Fiber.join(scan)).toMatchObject({
				status: "ready",
				project: { generation: 3 }
			});
			expect(calls).toBe(2);
		}).pipe(
			Effect.provide(
				Layer.provideMerge(
					WorkbenchProjectLive,
					Layer.mergeAll(configuredProject, dialog, history, assetReader, projectIndex)
				)
			)
		);
	})
);

for (const failingCurrent of [false, true]) {
	it.effect(
		failingCurrent
			? "W1.3 old current failure preserves the new selected summary"
			: "W1.1 last requested project survives late open completion",
		() =>
			Effect.gen(function* () {
				const started = yield* Deferred.make<void>();
				const release = yield* Deferred.make<void>();
				const other = "C:/Projects/Other";
				let picked = projectRoot;
				let otherStatusReads = 0;
				const summary = (root: string) =>
					ProjectIndexSummary.make({
						projectId: ProjectIdentity.make(root),
						generation: ProjectIndexGeneration.make(1),
						packageCount: 1,
						mapCount: 0,
						changedPackages: 1,
						removedPackages: 0,
						completeness: "complete",
						diagnostics: []
					});
				const index = makeProjectIndexTestLayer({
					rebuild: () => Stream.die("unused"),
					status: ({ projectRoot: root }) =>
						Effect.gen(function* () {
							if (root === other) otherStatusReads++;
							if (root === projectRoot) {
								yield* Deferred.succeed(started, undefined);
								yield* Deferred.await(release);
								if (failingCurrent)
									return yield* new ProjectIndexUnavailable({
										message: "old status failed",
										recovery: "Retry",
										retrySafe: true,
										nextStep: "retry"
									});
							}
							return { status: "ready" as const, summary: summary(root) };
						}),
					refresh: ({ projectRoot: root }) =>
						Stream.succeed(
							ProjectIndexRefreshEvent.cases.Completed.make({
								summary: summary(root)
							})
						),
					query: (request) =>
						Effect.succeed({
							projectId: request.projectId,
							generation: request.expectedGeneration,
							items: []
						})
				});
				const picker = Layer.succeed(
					ElectronDialog,
					ElectronDialog.of({
						chooseDirectory: () =>
							Effect.sync(() => ({ status: "selected" as const, path: picked })),
						chooseFile: () => Effect.die("unused"),
						chooseFiles: () => Effect.die("unused"),
						chooseSaveFile: () => Effect.die("unused")
					})
				);
				const assetReader = projectReader();
				yield* Effect.gen(function* () {
					const service = yield* WorkbenchProject;
					const old = yield* (
						failingCurrent ? service.current : service.openRecent(projectRoot)
					).pipe(Effect.forkChild);
					yield* Deferred.await(started);
					picked = other;
					expect((yield* service.choose).status).toBe("ready");
					yield* Deferred.succeed(release, undefined);
					yield* Fiber.join(old);
					expect((yield* service.selectedProject).projectRoot).toBe(other);
					expect(yield* service.current).toMatchObject({
						status: "ready",
						project: { projectRoot: other }
					});
					expect(otherStatusReads).toBe(0);
				}).pipe(
					Effect.provide(
						Layer.provideMerge(
							WorkbenchProjectLive,
							Layer.mergeAll(
								configuredProject,
								picker,
								makeWorkbenchProjectHistoryTestLayer([projectRoot]),
								assetReader,
								index
							)
						)
					)
				);
			})
	);
}
