import { makeWorkbenchTestConfigurationLayer as makeWorkbenchConfigurationLayer } from "../test-configuration.js";
import { it } from "@effect/vitest";
import { makeAssetReaderTestLayer, type AssetReaderTestApi } from "@ue-shed/unreal-assets";
import { aggregateHealth, defaultHealthInput, runtimeHealthLayer } from "@ue-shed/observability";
import { Stream, Effect, Layer } from "effect";
import { expect } from "vitest";
import { makeLocalFilesTestLayer } from "../adapters/local-files.js";
import { makeWorkbenchProjectTestLayer } from "./project-workspace.js";
import { Showcase, ShowcaseLive } from "./showcase.js";

const stubReader = (source: "configured" | "path"): AssetReaderTestApi => ({
	configuration: Effect.sync(() => ({
		executable: "uasset",
		timeoutMs: 30_000,
		catalogTimeoutMs: 50 * 60_000
	})),
	catalogProgress: Effect.sync(() => ({
		phase: "idle",
		cacheHits: 0,
		processedAssets: 0,
		tablesFound: 0,
		totalAssets: 0
	})),
	scanProgress: Effect.sync(() => ({
		phase: "idle",
		cacheHits: 0,
		emittedAssets: 0,
		processedAssets: 0,
		totalAssets: 0
	})),
	savedWorldProgress: Effect.sync(() => ({
		phase: "idle",
		actorsFound: 0,
		processedPackages: 0,
		totalPackages: 0
	})),
	readBlueprint: () => Effect.die(new Error("Unexpected readBlueprint in this reader fixture")),
	readLevelSequence: () =>
		Effect.die(new Error("Unexpected readLevelSequence in this reader fixture")),
	readSavedWorld: () => Effect.die(new Error("Unexpected readSavedWorld in this reader fixture")),
	scanProject: () => Effect.die(new Error("Unexpected scanProject in this reader fixture")),
	extractProjectText: () =>
		Stream.die(new Error("Unexpected extractProjectText in this reader fixture")),
	extractProjectTextPackages: () =>
		Stream.die(new Error("Unexpected extractProjectTextPackages in this reader fixture")),
	extractProjectTextures: () =>
		Stream.die(new Error("Unexpected extractProjectTextures in this reader fixture")),
	discoverAssets: () => Effect.succeed([]),
	discoverTables: () =>
		Effect.succeed({ diagnostics: [], projectRoot: "", scannedAssets: 0, tables: [] }),
	readAsset: () => Effect.die("not used"),
	readTable: () => Effect.die("not used"),
	source: Effect.sync(() => source)
});

const readyProject = makeWorkbenchProjectTestLayer({
	choose: Effect.suspend(() => Effect.die("not used")),
	current: Effect.sync(() => ({
		project: {
			inputAtlas: "deferred" as const,
			mapCount: 3,
			packageCount: 12,
			projectName: "FixtureProject",
			projectRoot: "C:/FixtureProject"
		},
		status: "ready" as const
	})),
	inputAtlas: Effect.suspend(() => Effect.die("not used")),
	savedProject: Effect.suspend(() => Effect.die("not used")),
	savedTables: Effect.suspend(() => Effect.die("not used")),
	candidates: () => Effect.die("Home must not hydrate candidates"),
	candidateSummary: () =>
		Effect.succeed({ projectRoot: "C:/FixtureProject", generation: 0, count: 0 })
});

const unconfiguredProject = makeWorkbenchProjectTestLayer({
	choose: Effect.suspend(() => Effect.die("not used")),
	current: Effect.sync(() => ({ status: "not_configured" as const })),
	inputAtlas: Effect.suspend(() => Effect.die("not used")),
	savedProject: Effect.suspend(() => Effect.die("not used")),
	savedTables: Effect.suspend(() => Effect.die("not used"))
});

it.effect("reports fixture configured when project and rules exist", () =>
	Effect.gen(function* () {
		const showcase = yield* Showcase;
		const context = yield* showcase.context;
		expect(context).toEqual({
			configSampleAvailable: false,
			fixtureConfigured: true,
			health: aggregateHealth(defaultHealthInput),
			project: {
				candidates: {
					dataTablePackages: 0,
					enhancedInputPackages: 0,
					gameTextPackages: 0,
					status: "ready",
					texturePackages: 0
				},
				mapCount: 3,
				packageCount: 12,
				projectName: "FixtureProject",
				projectRoot: "C:/FixtureProject",
				status: "ready"
			},
			projectRoot: "C:/FixtureProject",
			reader: "configured",
			ruleFile: "C:/rules.json"
		});
	}).pipe(
		Effect.provide(
			ShowcaseLive.pipe(
				Layer.provide(
					Layer.mergeAll(
						makeWorkbenchConfigurationLayer({
							authoringAsset: { status: "not_configured" },
							expectedProject: { status: "not_configured" },
							project: { status: "configured", projectRoot: "C:/FixtureProject" },
							remoteControlEndpoint: "http://127.0.0.1:30001",
							review: { status: "not_configured" },
							sourceCheckout: { status: "not_configured" },
							textureAuditRules: { status: "configured", path: "C:/rules.json" }
						}),
						makeAssetReaderTestLayer(stubReader("configured")),
						readyProject,
						runtimeHealthLayer(),
						makeLocalFilesTestLayer(
							new Map([
								["C:/FixtureProject", new Uint8Array()],
								["C:/rules.json", new Uint8Array()]
							])
						)
					)
				)
			)
		)
	)
);

it.effect("reports fixture not configured when nothing is set", () =>
	Effect.gen(function* () {
		const showcase = yield* Showcase;
		const context = yield* showcase.context;
		expect(context).toEqual({
			configSampleAvailable: false,
			fixtureConfigured: false,
			health: aggregateHealth(defaultHealthInput),
			project: { status: "not_configured" },
			reader: "path"
		});
	}).pipe(
		Effect.provide(
			ShowcaseLive.pipe(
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
						makeAssetReaderTestLayer(stubReader("path")),
						unconfiguredProject,
						runtimeHealthLayer(),
						makeLocalFilesTestLayer()
					)
				)
			)
		)
	)
);

it.effect("reports fixture not configured when configured paths are missing on disk", () =>
	Effect.gen(function* () {
		const showcase = yield* Showcase;
		const context = yield* showcase.context;
		expect(context.fixtureConfigured).toBe(false);
	}).pipe(
		Effect.provide(
			ShowcaseLive.pipe(
				Layer.provide(
					Layer.mergeAll(
						makeWorkbenchConfigurationLayer({
							authoringAsset: { status: "not_configured" },
							expectedProject: { status: "not_configured" },
							project: { status: "configured", projectRoot: "C:/FixtureProject" },
							remoteControlEndpoint: "http://127.0.0.1:30001",
							review: { status: "not_configured" },
							sourceCheckout: { status: "not_configured" },
							textureAuditRules: { status: "configured", path: "C:/rules.json" }
						}),
						makeAssetReaderTestLayer(stubReader("configured")),
						readyProject,
						runtimeHealthLayer(),
						makeLocalFilesTestLayer()
					)
				)
			)
		)
	)
);
