import { Schema } from "effect";

const text = Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(1024));
const longText = Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(4096));
const id = Schema.String.check(Schema.isPattern(/^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/u));
const integer = (minimum: number, maximum: number) =>
	Schema.Int.check(Schema.isBetween({ minimum, maximum }));
const finite = (minimum: number, maximum: number) =>
	Schema.Finite.check(Schema.isBetween({ minimum, maximum }));

export const SceneLeaseId = id.pipe(Schema.brand("SceneLeaseId"));
export type SceneLeaseId = typeof SceneLeaseId.Type;
export const SceneWorldId = id.pipe(Schema.brand("SceneWorldId"));
export type SceneWorldId = typeof SceneWorldId.Type;

export const SceneTargetWorld = Schema.Literals(["active_editor", "active_game", "active_pie"]);
export type SceneTargetWorld = typeof SceneTargetWorld.Type;
export const SceneWorldType = Schema.Literals(["editor", "game", "pie"]);
export type SceneWorldType = typeof SceneWorldType.Type;
export const SceneProducerKind = Schema.Literals(["unreal_editor", "unreal_runtime"]);
export type SceneProducerKind = typeof SceneProducerKind.Type;
export const SceneWindowMode = Schema.Literals(["fullscreen", "windowed_fullscreen", "windowed"]);
export type SceneWindowMode = typeof SceneWindowMode.Type;
export const ScenePsoBatchMode = Schema.Literals(["unchanged", "fast", "paused"]);
export type ScenePsoBatchMode = typeof ScenePsoBatchMode.Type;
export const SceneEditorViewMode = Schema.Literals([
	"lit",
	"unlit",
	"lighting_only",
	"detail_lighting",
	"wireframe"
]);
export type SceneEditorViewMode = typeof SceneEditorViewMode.Type;

export const SceneWorldIdentity = Schema.Struct({
	worldId: SceneWorldId,
	worldType: SceneWorldType,
	mapPath: text,
	projectName: text,
	mapPackageDirty: Schema.Boolean
});
export type SceneWorldIdentity = typeof SceneWorldIdentity.Type;

export const SceneRuntimeIdentity = Schema.Struct({
	producerKind: SceneProducerKind,
	engineVersion: text,
	rhiName: text,
	featureLevel: text
});
export type SceneRuntimeIdentity = typeof SceneRuntimeIdentity.Type;

export const SceneCapabilities = Schema.Struct({
	editorModule: Schema.Boolean,
	availableShowFlags: Schema.Array(text).check(Schema.isMaxLength(512)),
	supportsWorldRenderingToggle: Schema.Boolean,
	supportsPsoCache: Schema.Boolean,
	supportsAssetCompilation: Schema.Boolean
});
export type SceneCapabilities = typeof SceneCapabilities.Type;

export const SceneScalabilityLevels = Schema.Struct({
	resolutionQuality: finite(10, 200),
	viewDistanceQuality: integer(0, 4),
	antiAliasingQuality: integer(0, 4),
	shadowQuality: integer(0, 4),
	globalIlluminationQuality: integer(0, 4),
	reflectionQuality: integer(0, 4),
	postProcessQuality: integer(0, 4),
	textureQuality: integer(0, 4),
	effectsQuality: integer(0, 4),
	foliageQuality: integer(0, 4),
	shadingQuality: integer(0, 4),
	landscapeQuality: integer(0, 4)
});
export type SceneScalabilityLevels = typeof SceneScalabilityLevels.Type;

export const SceneScalabilityOverride = Schema.Struct({
	overall: Schema.optionalKey(integer(0, 4)),
	resolutionQuality: Schema.optionalKey(finite(10, 200)),
	viewDistanceQuality: Schema.optionalKey(integer(0, 4)),
	antiAliasingQuality: Schema.optionalKey(integer(0, 4)),
	shadowQuality: Schema.optionalKey(integer(0, 4)),
	globalIlluminationQuality: Schema.optionalKey(integer(0, 4)),
	reflectionQuality: Schema.optionalKey(integer(0, 4)),
	postProcessQuality: Schema.optionalKey(integer(0, 4)),
	textureQuality: Schema.optionalKey(integer(0, 4)),
	effectsQuality: Schema.optionalKey(integer(0, 4)),
	foliageQuality: Schema.optionalKey(integer(0, 4)),
	shadingQuality: Schema.optionalKey(integer(0, 4)),
	landscapeQuality: Schema.optionalKey(integer(0, 4))
});
export type SceneScalabilityOverride = typeof SceneScalabilityOverride.Type;

export const SceneResolution = Schema.Struct({
	width: integer(64, 16384),
	height: integer(64, 16384)
});
export type SceneResolution = typeof SceneResolution.Type;

export const SceneDisplayState = Schema.Struct({
	resolution: SceneResolution,
	windowMode: SceneWindowMode,
	vsync: Schema.Boolean,
	frameRateLimit: finite(0, 10000),
	dynamicResolution: Schema.Boolean,
	screenPercentage: finite(1, 400)
});
export type SceneDisplayState = typeof SceneDisplayState.Type;

export const SceneDisplayOverride = Schema.Struct({
	resolution: Schema.optionalKey(SceneResolution),
	windowMode: Schema.optionalKey(SceneWindowMode),
	vsync: Schema.optionalKey(Schema.Boolean),
	frameRateLimit: Schema.optionalKey(finite(0, 10000)),
	dynamicResolution: Schema.optionalKey(Schema.Boolean),
	screenPercentage: Schema.optionalKey(finite(1, 400))
});
export type SceneDisplayOverride = typeof SceneDisplayOverride.Type;

export const SceneReadiness = Schema.Struct({
	wantingStreamingResources: integer(0, 10000000),
	psoPrecompilesRemaining: integer(0, 10000000),
	psoBatchingPaused: Schema.Boolean,
	remainingCompiledAssets: Schema.optionalKey(integer(0, 10000000)),
	remainingShaderJobs: Schema.optionalKey(integer(0, 10000000)),
	remainingDistanceFieldTasks: Schema.optionalKey(integer(0, 10000000))
});
export type SceneReadiness = typeof SceneReadiness.Type;

export const SceneContributors = Schema.Struct({
	directionalLights: integer(0, 100000),
	skyLights: integer(0, 100000),
	realTimeSkyLights: integer(0, 100000),
	skyAtmospheres: integer(0, 100000),
	volumetricClouds: integer(0, 100000),
	exponentialHeightFogs: integer(0, 100000),
	localFogVolumes: integer(0, 100000),
	postProcessVolumes: integer(0, 100000)
});
export type SceneContributors = typeof SceneContributors.Type;

export const SceneShowFlagOverride = Schema.Struct({
	name: text,
	enabled: Schema.Boolean
});
export type SceneShowFlagOverride = typeof SceneShowFlagOverride.Type;

export const ScenePostProcessOverride = Schema.Struct({
	fixedEV100: Schema.optionalKey(finite(-20, 20)),
	autoExposureBias: Schema.optionalKey(finite(-20, 20)),
	bloomIntensity: Schema.optionalKey(finite(0, 8)),
	vignetteIntensity: Schema.optionalKey(finite(0, 1)),
	ambientOcclusionIntensity: Schema.optionalKey(finite(0, 1)),
	motionBlurAmount: Schema.optionalKey(finite(0, 1)),
	depthOfFieldFstop: Schema.optionalKey(finite(0.5, 64)),
	localExposureContrastScale: Schema.optionalKey(finite(0, 2))
});
export type ScenePostProcessOverride = typeof ScenePostProcessOverride.Type;

export const SceneVisibilityRule = Schema.Union([
	Schema.Struct({
		kind: Schema.Literal("actor_guid"),
		actorGuid: Schema.String.check(
			Schema.isPattern(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u)
		)
	}),
	Schema.Struct({
		kind: Schema.Literal("actor_path"),
		actorPath: longText
	}),
	Schema.Struct({
		kind: Schema.Literal("class_path"),
		classPath: longText
	}),
	Schema.Struct({
		kind: Schema.Literal("actor_tag"),
		tag: text
	})
]);
export type SceneVisibilityRule = typeof SceneVisibilityRule.Type;

export const SceneVisibilityOverride = Schema.Struct({
	mode: Schema.Literals(["hide", "show_only"]),
	rules: Schema.Array(SceneVisibilityRule).check(Schema.isMaxLength(256)),
	protect: Schema.optionalKey(Schema.Array(SceneVisibilityRule).check(Schema.isMaxLength(256)))
});
export type SceneVisibilityOverride = typeof SceneVisibilityOverride.Type;

export const SceneTimeOverride = Schema.Struct({
	mode: Schema.Literals(["live", "freeze_materials", "freeze_materials_and_ticks", "fixed"]),
	fixedWorldTimeSeconds: Schema.optionalKey(finite(0, 1e9))
});
export type SceneTimeOverride = typeof SceneTimeOverride.Type;

export const SceneCvarOverride = Schema.Struct({
	name: text,
	value: Schema.Union([
		Schema.String.check(Schema.isMaxLength(1024)),
		Schema.Finite,
		Schema.Boolean
	])
});
export type SceneCvarOverride = typeof SceneCvarOverride.Type;

export const SceneEditorViewportOverride = Schema.Struct({
	viewMode: Schema.optionalKey(SceneEditorViewMode),
	fixedEV100: Schema.optionalKey(finite(-20, 20)),
	gameView: Schema.optionalKey(Schema.Boolean)
});
export type SceneEditorViewportOverride = typeof SceneEditorViewportOverride.Type;

export const SceneOverridesSpec = Schema.Struct({
	world: SceneWorldIdentity,
	showFlags: Schema.optionalKey(
		Schema.Array(SceneShowFlagOverride).check(Schema.isMaxLength(128))
	),
	postProcess: Schema.optionalKey(ScenePostProcessOverride),
	visibility: Schema.optionalKey(SceneVisibilityOverride),
	lodDistanceFactor: Schema.optionalKey(finite(0.01, 100)),
	time: Schema.optionalKey(SceneTimeOverride),
	worldRendering: Schema.optionalKey(Schema.Boolean),
	screenMessages: Schema.optionalKey(Schema.Boolean),
	scalability: Schema.optionalKey(SceneScalabilityOverride),
	display: Schema.optionalKey(SceneDisplayOverride),
	cvars: Schema.optionalKey(Schema.Array(SceneCvarOverride).check(Schema.isMaxLength(128))),
	psoBatching: Schema.optionalKey(ScenePsoBatchMode),
	editorPreviews: Schema.optionalKey(Schema.Boolean),
	editorViewport: Schema.optionalKey(SceneEditorViewportOverride)
});
export type SceneOverridesSpec = typeof SceneOverridesSpec.Type;

export const SceneFlushSpec = Schema.Struct({
	world: SceneWorldIdentity,
	streaming: Schema.optionalKey(
		Schema.Struct({
			mode: Schema.Literals(["stream_all", "block_pending"]),
			timeLimitMs: integer(0, 120000)
		})
	),
	pso: Schema.optionalKey(
		Schema.Struct({
			mode: Schema.Literals(["drain", "drain_then_pause", "pause", "resume"]),
			timeLimitMs: Schema.optionalKey(integer(0, 120000))
		})
	),
	assetCompilation: Schema.optionalKey(
		Schema.Struct({
			finishAll: Schema.Boolean,
			timeLimitMs: Schema.optionalKey(integer(0, 120000))
		})
	),
	recaptureSky: Schema.optionalKey(Schema.Boolean)
});
export type SceneFlushSpec = typeof SceneFlushSpec.Type;

export const SceneIssue = Schema.Struct({
	code: text,
	subject: text,
	message: text
});
export type SceneIssue = typeof SceneIssue.Type;

export const SceneAppliedSummary = Schema.Struct({
	showFlags: integer(0, 128),
	postProcessFields: integer(0, 32),
	hiddenPrimitives: integer(0, 4000000),
	showOnlyPrimitives: Schema.NullOr(integer(0, 4000000)),
	timeMode: Schema.Literals(["live", "freeze_materials", "freeze_materials_and_ticks", "fixed"]),
	worldRendering: Schema.NullOr(Schema.Boolean),
	screenMessages: Schema.NullOr(Schema.Boolean),
	scalabilityHash: Schema.NullOr(integer(0, 4294967295)),
	cvars: integer(0, 128),
	psoBatching: Schema.NullOr(ScenePsoBatchMode),
	editorPreviews: integer(0, 1000000),
	editorViewportApplied: Schema.Boolean
});
export type SceneAppliedSummary = typeof SceneAppliedSummary.Type;

export const SceneContract = Schema.Struct({
	name: Schema.Literal("ue-shed-scene-overrides"),
	version: Schema.Struct({ major: Schema.Literal(1), minor: Schema.Literal(0) })
});
export type SceneContract = typeof SceneContract.Type;

export const sceneOverridesContract = {
	name: "ue-shed-scene-overrides",
	version: { major: 1, minor: 0 }
} as const;

const base = { contract: SceneContract };
const owned = { ...base, leaseId: SceneLeaseId, worldId: SceneWorldId };

export const SceneRequest = Schema.Union([
	Schema.Struct({
		...base,
		action: Schema.Literal("describe"),
		targetWorld: Schema.optionalKey(SceneTargetWorld)
	}),
	Schema.Struct({
		...base,
		action: Schema.Literal("flush"),
		flush: SceneFlushSpec
	}),
	Schema.Struct({
		...base,
		action: Schema.Literal("acquire"),
		leaseId: SceneLeaseId,
		leaseMs: integer(1000, 120000),
		overrides: SceneOverridesSpec
	}),
	Schema.Struct({
		...owned,
		action: Schema.Literal("replace"),
		revision: integer(1, 1000000),
		overrides: SceneOverridesSpec
	}),
	Schema.Struct({
		...owned,
		action: Schema.Literals(["poll", "release"])
	})
]);
export type SceneRequest = typeof SceneRequest.Type;

export const SceneDescribedResponse = Schema.Struct({
	status: Schema.Literal("described"),
	world: SceneWorldIdentity,
	runtime: SceneRuntimeIdentity,
	capabilities: SceneCapabilities,
	scalability: Schema.Struct({
		levels: SceneScalabilityLevels,
		hash: integer(0, 4294967295)
	}),
	display: SceneDisplayState,
	readiness: SceneReadiness,
	contributors: SceneContributors,
	activeLeases: Schema.Struct({
		total: integer(0, 1024),
		viewOnly: integer(0, 1024),
		globalOwner: Schema.NullOr(SceneLeaseId)
	})
});
export type SceneDescribedResponse = typeof SceneDescribedResponse.Type;

export const SceneFlushedResponse = Schema.Struct({
	status: Schema.Literal("flushed"),
	world: SceneWorldIdentity,
	completed: Schema.Boolean,
	elapsedMs: finite(0, 600000),
	timedOutSteps: Schema.Array(text).check(Schema.isMaxLength(16)),
	readiness: SceneReadiness
});
export type SceneFlushedResponse = typeof SceneFlushedResponse.Type;

export const SceneSnapshot = Schema.Struct({
	status: Schema.Literals(["active", "released"]),
	world: SceneWorldIdentity,
	leaseId: SceneLeaseId,
	revision: integer(0, 1000000),
	applied: SceneAppliedSummary,
	issues: Schema.Array(SceneIssue).check(Schema.isMaxLength(128))
});
export type SceneSnapshot = typeof SceneSnapshot.Type;

export const SceneFailure = Schema.Struct({
	status: Schema.Literal("failed"),
	code: text,
	message: text,
	recovery: text
});
export type SceneFailure = typeof SceneFailure.Type;

export const SceneResponse = Schema.Union([
	SceneDescribedResponse,
	SceneFlushedResponse,
	SceneSnapshot,
	SceneFailure
]);
export type SceneResponse = typeof SceneResponse.Type;
