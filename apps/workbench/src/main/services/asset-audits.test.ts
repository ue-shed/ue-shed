import { makeWorkbenchTestConfigurationLayer as makeWorkbenchConfigurationLayer } from "../test-configuration.js";
import { it } from "@effect/vitest";
import {
	AuditRuleId,
	makeTextureAuditTestLayer,
	TextureAuditScanError,
	TextureObjectPath
} from "@ue-shed/asset-audits";
import {
	makeRemoteControlClientTestLayer,
	RemoteControlClientError
} from "@ue-shed/unreal-connection";
import type { SavedAssetScan } from "@ue-shed/unreal-assets";
import { Deferred, Effect, Fiber, Layer, Ref } from "effect";
import { expect } from "vitest";
import { makeElectronDialogTestLayer } from "../adapters/electron-dialog.js";
import { makeWorkbenchWindowTestLayer } from "../adapters/electron-window.js";
import { WorkbenchAssetAudits, WorkbenchAssetAuditsLive } from "./asset-audits.js";
import { makeOfflineTexturePreviewTestLayer } from "./offline-texture-preview.js";
import { makeWorkbenchProjectTestLayer } from "./project-workspace.js";

const emptyReport = {
	coverage: {
		discoveredPackages: 0,
		failedPackages: 0,
		inspectedPackages: 0,
		partialPackages: 0,
		textureAssets: 0
	},
	diagnostics: [],
	distributions: { compression: [], maximumDimension: [], sRGB: [], textureGroup: [] },
	findings: [],
	records: [],
	ruleSetName: "test",
	schemaVersion: 1 as const,
	status: "complete" as const
};

const textureObjectPath = TextureObjectPath.make("/Game/Texture.Texture");
const warningTextureObjectPath = TextureObjectPath.make("/Game/Warning.Warning");
const textureRecord = {
	compression: { reason: "not_serialized" as const, status: "unavailable" as const },
	dimensions: {
		source: "serialized" as const,
		status: "available" as const,
		value: { height: 64, width: 64 }
	},
	filePath: "Content/Texture.uasset",
	mipGeneration: { reason: "not_serialized" as const, status: "unavailable" as const },
	objectPath: textureObjectPath,
	packageFileBytes: { source: "file" as const, status: "available" as const, value: 128 },
	sourceFormat: { reason: "not_serialized" as const, status: "unavailable" as const },
	sourceMips: { reason: "not_serialized" as const, status: "unavailable" as const },
	sRGB: { reason: "not_serialized" as const, status: "unavailable" as const },
	textureGroup: { reason: "not_serialized" as const, status: "unavailable" as const }
};
const warningTextureRecord = {
	...textureRecord,
	filePath: "Content/Warning.uasset",
	objectPath: warningTextureObjectPath
};

const configuration = makeWorkbenchConfigurationLayer({
	authoringAsset: { status: "not_configured" },
	expectedProject: { status: "not_configured" },
	project: { status: "configured", projectRoot: "C:/FixtureProject" },
	remoteControlEndpoint: "http://127.0.0.1:30001",
	review: { status: "not_configured" },
	sourceCheckout: { status: "not_configured" },
	textureAuditRules: { status: "configured", path: "C:/rules.json" }
});

const dialogLayer = (openDialog: Parameters<typeof makeWorkbenchWindowTestLayer>[0]) =>
	makeElectronDialogTestLayer.pipe(Layer.provide(makeWorkbenchWindowTestLayer(openDialog)));
const offlinePreviewLayer = makeOfflineTexturePreviewTestLayer({
	preview: () => Effect.die("offline preview is not used")
});

const projectSummary = {
	inputAtlas: "ready" as const,
	mapCount: 0,
	packageCount: 0,
	projectName: "FixtureProject",
	projectRoot: "C:/FixtureProject"
};
const projectIndex: SavedAssetScan & { readonly generation: number } = {
	generation: 0,
	assets: [],
	failures: [],
	summary: {
		cacheHits: 0,
		depth: "header",
		diagnostics: [],
		emittedAssets: 0,
		failedAssets: 0,
		partialAssets: 0,
		projectRoot: "C:/FixtureProject",
		roots: ["C:/FixtureProject/Content"],
		scannedAssets: 0,
		schema_version: 8,
		skippedAssets: 0
	}
};
const selectedProject = makeWorkbenchProjectTestLayer({
	choose: Effect.sync(() => ({ project: projectSummary, status: "ready" as const })),
	current: Effect.sync(() => ({ project: projectSummary, status: "ready" as const })),
	inputAtlas: Effect.suspend(() => Effect.die("not used")),
	candidates: (kind) => {
		expect(kind).toBe("texture");
		return Effect.succeed(projectIndex);
	},
	savedTables: Effect.suspend(() => Effect.die("savedTables is not used")),
	savedProject: Effect.sync(() => ({ maps: [], projectRoot: "C:/FixtureProject" }))
});
const unselectedProject = makeWorkbenchProjectTestLayer({
	choose: Effect.sync(() => ({ status: "cancelled" as const })),
	current: Effect.sync(() => ({ status: "not_configured" as const })),
	inputAtlas: Effect.suspend(() => Effect.die("not used")),
	savedTables: Effect.suspend(() => Effect.die("savedTables is not used")),
	savedProject: Effect.suspend(() => Effect.die("not used"))
});

for (const phase of ["candidates", "scan"] as const) {
	it.effect(
		`rejects a same-project generation change during ${phase} and retries with fresh membership`,
		() =>
			Effect.gen(function* () {
				const generation = yield* Ref.make(1);
				const started = yield* Deferred.make<void>();
				const release = yield* Deferred.make<void>();
				const pause = Deferred.succeed(started, undefined).pipe(
					Effect.andThen(Deferred.await(release))
				);
				const current = Effect.suspend(() =>
					Ref.get(generation).pipe(
						Effect.map((generation) => ({
							status: "ready" as const,
							project: { ...projectSummary, generation }
						}))
					)
				);
				const project = makeWorkbenchProjectTestLayer({
					current,
					choose: current,
					candidates: () =>
						Effect.gen(function* () {
							const captured = yield* Ref.get(generation);
							if (phase === "candidates" && captured === 1) yield* pause;
							return { ...projectIndex, generation: captured };
						}),
					inputAtlas: Effect.suspend(() => Effect.die("unused")),
					savedProject: Effect.suspend(() => Effect.die("unused")),
					savedTables: Effect.suspend(() => Effect.die("unused"))
				});
				const scanner = makeTextureAuditTestLayer({
					scan: () => Effect.die("unused"),
					scanFromProjectIndex: () =>
						Effect.gen(function* () {
							if (phase === "scan" && (yield* Ref.get(generation)) === 1)
								yield* pause;
							return emptyReport;
						})
				});
				yield* Effect.gen(function* () {
					const service = yield* WorkbenchAssetAudits;
					const first = yield* Effect.forkChild(service.configuredRefresh(false));
					yield* Deferred.await(started);
					yield* Ref.set(generation, 2);
					yield* Deferred.succeed(release, undefined);
					expect((yield* Fiber.join(first)).status).toBe("failed");
					expect(
						(yield* service.search({ query: "", pageSize: 50, findingsOnly: false }))
							.status
					).not.toBe("ready");
					expect(
						(yield* service.investigationExport(
							{ query: "", findingsOnly: false },
							"json"
						)).status
					).toBe("failed");
					expect((yield* service.configuredRefresh(false)).status).toBe("completed");
					expect(
						(yield* service.search({ query: "", pageSize: 50, findingsOnly: false }))
							.status
					).toBe("ready");
					yield* Ref.set(generation, 3);
					expect((yield* service.record(textureObjectPath)).status).toBe("not_ready");
					expect(
						(yield* service.investigationSave({ query: "", findingsOnly: false }))
							.status
					).toBe("failed");
					expect((yield* service.previewOffline(textureObjectPath)).status).toBe(
						"unavailable"
					);
				}).pipe(
					Effect.provide(
						WorkbenchAssetAuditsLive.pipe(
							Layer.provide(
								Layer.mergeAll(
									project,
									scanner,
									configuration,
									dialogLayer({}),
									offlinePreviewLayer,
									makeRemoteControlClientTestLayer(() => Effect.die("unused"))
								)
							)
						)
					)
				);
			})
	);
}

it.effect("returns not_configured when project or rules are absent", () =>
	Effect.gen(function* () {
		const service = yield* WorkbenchAssetAudits;
		const result = yield* service.configuredScan;
		expect(result).toEqual({ status: "not_configured" });
	}).pipe(
		Effect.provide(
			WorkbenchAssetAuditsLive.pipe(
				Layer.provide(
					Layer.mergeAll(
						makeWorkbenchConfigurationLayer({
							authoringAsset: { status: "not_configured" },
							expectedProject: { status: "not_configured" },
							project: { status: "not_configured" },
							remoteControlEndpoint: "http://127.0.0.1:30001",
							review: { status: "not_configured" },
							sourceCheckout: { status: "not_configured" },
							textureAuditRules: { status: "not_configured" }
						}),
						makeTextureAuditTestLayer({ scan: () => Effect.die("not used") }),
						dialogLayer({}),
						offlinePreviewLayer,
						unselectedProject,
						makeRemoteControlClientTestLayer(() => Effect.die("not used"))
					)
				)
			)
		)
	)
);

it.effect("keeps refreshed audit data in main and serves bounded query results", () =>
	Effect.gen(function* () {
		const service = yield* WorkbenchAssetAudits;
		const refreshed = yield* service.configuredRefresh();
		expect(refreshed).toEqual({
			status: "completed",
			summary: {
				coverage: emptyReport.coverage,
				diagnosticCount: 0,
				distributions: emptyReport.distributions,
				findingCount: 0,
				ruleSetName: "test",
				schemaVersion: 1,
				status: "complete"
			}
		});
		expect(yield* service.search({ findingsOnly: false, pageSize: 100, query: "" })).toEqual({
			page: { findings: [], records: [], total: 0 },
			status: "ready"
		});
		expect(yield* service.record("/Game/Textures/Missing.Missing")).toEqual({
			status: "not_found"
		});
	}).pipe(
		Effect.provide(
			WorkbenchAssetAuditsLive.pipe(
				Layer.provide(
					Layer.mergeAll(
						configuration,
						makeTextureAuditTestLayer({
							scan: () => Effect.die("full project scan is not used"),
							scanFromProjectIndex: () => Effect.succeed(emptyReport)
						}),
						dialogLayer({}),
						offlinePreviewLayer,
						selectedProject,
						makeRemoteControlClientTestLayer(() => Effect.die("not used"))
					)
				)
			)
		)
	)
);

it.effect("translates a typed scan failure into the failed result variant", () =>
	Effect.gen(function* () {
		const service = yield* WorkbenchAssetAudits;
		const result = yield* service.configuredScan;
		expect(result).toEqual({
			error: {
				code: "scan_failed",
				message: "boom",
				recovery: "retry",
				retrySafe: false
			},
			status: "failed"
		});
	}).pipe(
		Effect.provide(
			WorkbenchAssetAuditsLive.pipe(
				Layer.provide(
					Layer.mergeAll(
						configuration,
						makeTextureAuditTestLayer({
							scan: () => Effect.die("full project scan is not used"),
							scanFromProjectIndex: () =>
								Effect.fail(
									new TextureAuditScanError({
										code: "scan_failed",
										message: "boom",
										recovery: "retry",
										retrySafe: false,
										nextStep: "escalate"
									})
								)
						}),
						dialogLayer({}),
						offlinePreviewLayer,
						selectedProject,
						makeRemoteControlClientTestLayer(() => Effect.die("not used"))
					)
				)
			)
		)
	)
);

it.effect("reports live preview unavailable when Remote Control fails", () =>
	Effect.gen(function* () {
		const service = yield* WorkbenchAssetAudits;
		const result = yield* service.preview("/Game/Texture.Texture");
		expect(result.status).toBe("unavailable");
		if (result.status === "unavailable") {
			expect(result.reason).toBe("not_connected");
			expect(result.objectPath).toBe("/Game/Texture.Texture");
		}
	}).pipe(
		Effect.provide(
			WorkbenchAssetAuditsLive.pipe(
				Layer.provide(
					Layer.mergeAll(
						configuration,
						makeTextureAuditTestLayer({ scan: () => Effect.die("not used") }),
						dialogLayer({}),
						offlinePreviewLayer,
						selectedProject,
						makeRemoteControlClientTestLayer(() =>
							Effect.fail(
								new RemoteControlClientError({
									code: "transport_failed",
									endpoint: "http://127.0.0.1:30001",
									functionName: "GetCapabilityManifest",
									message: "Remote Control unreachable",
									operation: "asset_audits.live_manifest",
									retrySafe: true,
									recovery: "Test double: retry the Remote Control call.",
									nextStep: "retry"
								})
							)
						)
					)
				)
			)
		)
	)
);

it.effect("does not dispatch saved previews when the shell switches during project lookup", () =>
	Effect.gen(function* () {
		const started = yield* Deferred.make<void>();
		const release = yield* Deferred.make<void>();
		let selected = projectSummary;
		let pause = false;
		const current = Effect.gen(function* () {
			const project = selected;
			if (pause) {
				yield* Deferred.succeed(started, undefined);
				yield* Deferred.await(release);
			}
			return { status: "ready" as const, project };
		});
		const project = makeWorkbenchProjectTestLayer({
			current,
			choose: current,
			candidates: () => Effect.succeed(projectIndex),
			inputAtlas: Effect.die("unused"),
			savedProject: Effect.die("unused"),
			savedTables: Effect.die("unused")
		});
		const scanner = makeTextureAuditTestLayer({
			scan: () => Effect.die("unused"),
			scanFromProjectIndex: () => Effect.succeed({ ...emptyReport, records: [textureRecord] })
		});
		yield* Effect.gen(function* () {
			const service = yield* WorkbenchAssetAudits;
			expect((yield* service.configuredRefresh(false)).status).toBe("completed");
			pause = true;
			const preview = yield* Effect.forkChild(service.previewOffline(textureObjectPath));
			yield* Deferred.await(started);
			selected = { ...projectSummary, projectRoot: "C:/OtherProject" };
			pause = false;
			yield* Deferred.succeed(release, undefined);
			expect(yield* Fiber.join(preview)).toMatchObject({
				status: "unavailable",
				reason: "offline_unavailable"
			});
		}).pipe(
			Effect.provide(
				WorkbenchAssetAuditsLive.pipe(
					Layer.provide(
						Layer.mergeAll(
							project,
							scanner,
							configuration,
							dialogLayer({}),
							offlinePreviewLayer,
							makeRemoteControlClientTestLayer(() => Effect.die("unused"))
						)
					)
				)
			)
		);
	})
);

it.effect("prioritizes the selected texture and audit findings in one saved-preview batch", () => {
	const requests: Array<string> = [];
	return Effect.gen(function* () {
		const service = yield* WorkbenchAssetAudits;
		yield* service.configuredRefresh();
		const result = yield* service.previewOffline(textureObjectPath);
		expect(result.status).toBe("available");
		if (result.status === "available") expect(result.authority).toBe("saved_asset");
		expect(requests).toEqual([
			"C:/FixtureProject|Content/Texture.uasset|/Game/Texture.Texture",
			"C:/FixtureProject|Content/Warning.uasset|/Game/Warning.Warning"
		]);
	}).pipe(
		Effect.provide(
			WorkbenchAssetAuditsLive.pipe(
				Layer.provide(
					Layer.mergeAll(
						configuration,
						makeTextureAuditTestLayer({
							scan: () => Effect.die("full project scan is not used"),
							scanFromProjectIndex: () =>
								Effect.succeed({
									...emptyReport,
									coverage: { ...emptyReport.coverage, textureAssets: 2 },
									findings: [
										{
											actual: [],
											expected: [],
											explanation: "Warning texture should be prefetched.",
											objectPath: warningTextureObjectPath,
											ruleId: AuditRuleId.make("warning-texture"),
											severity: "warning" as const
										}
									],
									records: [textureRecord, warningTextureRecord].map(
										(record) => ({
											...record,
											get dimensions(): typeof record.dimensions {
												throw new Error(
													"Preview planning must only read compact texture facts"
												);
											}
										})
									)
								})
						}),
						dialogLayer({}),
						makeOfflineTexturePreviewTestLayer({
							preview: (input) =>
								Effect.sync(() => {
									requests.push(
										`${input.projectRoot}|${input.packageFile}|${input.objectPath}`
									);
									return {
										authority: "saved_asset" as const,
										contract: {
											name: "texture-preview" as const,
											version: { major: 1 as const, minor: 0 as const }
										},
										dataBase64: "iVBORw0KGgo=",
										height: 1,
										mimeType: "image/png" as const,
										objectPath: TextureObjectPath.make(input.objectPath),
										status: "available" as const,
										width: 1
									};
								})
						}),
						selectedProject,
						makeRemoteControlClientTestLayer(() =>
							Effect.die("live preview is not used")
						)
					)
				)
			)
		)
	);
});

it.effect("A7.2 a refused stale refresh preserves a valid scan owner", () =>
	Effect.gen(function* () {
		const started = yield* Deferred.make<void>();
		const release = yield* Deferred.make<void>();
		let stale = false;
		const current = Effect.sync(() => {
			const generation = stale ? 0 : 1;
			stale = false;
			return { status: "ready" as const, project: { ...projectSummary, generation } };
		});
		let candidates = 0;
		const project = makeWorkbenchProjectTestLayer({
			current,
			choose: current,
			candidates: () =>
				Effect.sync(() => ({ ...projectIndex, generation: ++candidates === 1 ? 1 : 0 })),
			inputAtlas: Effect.die("unused"),
			savedProject: Effect.die("unused"),
			savedTables: Effect.die("unused")
		});
		const scanner = makeTextureAuditTestLayer({
			scan: () => Effect.die("unused"),
			scanFromProjectIndex: () =>
				Deferred.succeed(started, undefined).pipe(
					Effect.andThen(Deferred.await(release)),
					Effect.as(emptyReport)
				)
		});
		yield* Effect.gen(function* () {
			const service = yield* WorkbenchAssetAudits;
			const valid = yield* service.configuredRefresh(false).pipe(Effect.forkChild);
			yield* Deferred.await(started);
			stale = true;
			expect((yield* service.configuredRefresh(false)).status).toBe("failed");
			yield* Deferred.succeed(release, undefined);
			expect((yield* Fiber.join(valid)).status).toBe("completed");
			expect(
				(yield* service.search({ query: "", pageSize: 50, findingsOnly: false })).status
			).toBe("ready");
		}).pipe(
			Effect.provide(
				WorkbenchAssetAuditsLive.pipe(
					Layer.provide(
						Layer.mergeAll(
							project,
							scanner,
							configuration,
							dialogLayer({}),
							offlinePreviewLayer,
							makeRemoteControlClientTestLayer(() => Effect.die("unused"))
						)
					)
				)
			)
		);
	})
);
