import { Schema } from "effect";

const text = Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(1024));
const id = Schema.String.check(Schema.isPattern(/^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/u));
const integer = (minimum: number, maximum: number) =>
	Schema.Int.check(Schema.isBetween({ minimum, maximum }));
export const WorldLeaseId = id.pipe(Schema.brand("WorldLeaseId"));
export type WorldLeaseId = typeof WorldLeaseId.Type;
export const WorldId = id.pipe(Schema.brand("WorldId"));
export type WorldId = typeof WorldId.Type;
export const WorldVector = Schema.Struct({ x: Schema.Finite, y: Schema.Finite, z: Schema.Finite });
export type WorldVector = typeof WorldVector.Type;
export const WorldExtent = Schema.Struct({
	x: Schema.Finite.check(Schema.isBetween({ minimum: 0, maximum: 1e7 })),
	y: Schema.Finite.check(Schema.isBetween({ minimum: 0, maximum: 1e7 })),
	z: Schema.Finite.check(Schema.isBetween({ minimum: 0, maximum: 1e7 }))
});
export type WorldExtent = typeof WorldExtent.Type;
export const WorldRegion = Schema.Struct({ center: WorldVector, extent: WorldExtent });
export type WorldRegion = typeof WorldRegion.Type;
export const WorldBoundsRegion = Schema.Struct({
	center: WorldVector,
	extent: Schema.Struct({
		x: Schema.Finite.check(Schema.isGreaterThanOrEqualTo(0)),
		y: Schema.Finite.check(Schema.isGreaterThanOrEqualTo(0)),
		z: Schema.Finite.check(Schema.isGreaterThanOrEqualTo(0))
	})
});
export type WorldBoundsRegion = typeof WorldBoundsRegion.Type;
export const WorldActorIdentity = Schema.Struct({
	actorGuid: Schema.String.check(
		Schema.isPattern(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u)
	),
	containerId: text
});
export type WorldActorIdentity = typeof WorldActorIdentity.Type;
export const WorldTarget = Schema.Union([
	Schema.Struct({ kind: Schema.Literal("region"), region: WorldRegion }),
	Schema.Struct({
		kind: Schema.Literal("actor"),
		actor: WorldActorIdentity,
		contextExtent: WorldExtent
	})
]);
export type WorldTarget = typeof WorldTarget.Type;
export const WorldTarget11 = Schema.Union([
	WorldTarget,
	Schema.Struct({ kind: Schema.Literal("world_bounds") })
]);
export type WorldTarget11 = typeof WorldTarget11.Type;
export const WorldLayerRequirement = Schema.Struct({
	assetPath: text,
	loaded: Schema.Boolean,
	visible: Schema.Boolean
});
export type WorldLayerRequirement = typeof WorldLayerRequirement.Type;
export const WorldDataLayerInfo = Schema.Struct({
	assetPath: text,
	parentAssetPath: Schema.NullOr(text),
	loaded: Schema.Boolean,
	visible: Schema.Boolean,
	effectiveLoaded: Schema.Boolean,
	effectiveVisible: Schema.Boolean
});
export type WorldDataLayerInfo = typeof WorldDataLayerInfo.Type;
export const WorldIdentity = Schema.Struct({
	worldId: WorldId,
	mapPath: text,
	projectName: text,
	partitioned: Schema.Boolean,
	streamingEnabled: Schema.Boolean
});
export type WorldIdentity = typeof WorldIdentity.Type;
export const WorldLoaderMode = Schema.Literals(["actor_list", "spatial"]);
export type WorldLoaderMode = typeof WorldLoaderMode.Type;
export const WorldSnapshotDetail = Schema.Literals(["actors", "summary"]);
export type WorldSnapshotDetail = typeof WorldSnapshotDetail.Type;
export const WorldPersistenceMode = Schema.Literals(["lease", "editor_region"]);
export type WorldPersistenceMode = typeof WorldPersistenceMode.Type;
export const WorldExecutionMode = Schema.Literals(["sync", "async"]);
export type WorldExecutionMode = typeof WorldExecutionMode.Type;
export const WorldRequirements = Schema.Struct({
	world: WorldIdentity,
	targets: Schema.Array(WorldTarget).check(Schema.isMaxLength(64)),
	dataLayers: Schema.Array(WorldLayerRequirement).check(Schema.isMaxLength(64)),
	maximumActors: integer(1, 100000)
});
export type WorldRequirements = typeof WorldRequirements.Type;
export const WorldRequirements11 = Schema.Struct({
	world: WorldIdentity,
	targets: Schema.Array(WorldTarget11).check(Schema.isMaxLength(64)),
	dataLayers: Schema.Array(WorldLayerRequirement).check(Schema.isMaxLength(64)),
	maximumActors: integer(1, 4000000),
	loaderMode: Schema.optionalKey(WorldLoaderMode),
	includeNestedContainers: Schema.optionalKey(Schema.Boolean),
	detail: Schema.optionalKey(WorldSnapshotDetail),
	persistence: Schema.optionalKey(WorldPersistenceMode)
});
export type WorldRequirements11 = typeof WorldRequirements11.Type;
export const WorldActorEvidence = Schema.Struct({
	...WorldActorIdentity.fields,
	label: Schema.String,
	classPath: text,
	region: Schema.NullOr(WorldBoundsRegion),
	spatiallyLoaded: Schema.Boolean,
	loaded: Schema.Boolean,
	registered: Schema.Boolean,
	visible: Schema.Boolean,
	dependency: Schema.Boolean
});
export type WorldActorEvidence = typeof WorldActorEvidence.Type;
export const WorldIssue = Schema.Struct({ code: text, subject: text, message: text });
export type WorldIssue = typeof WorldIssue.Type;
export const WorldSnapshotSummary = Schema.Struct({
	totalDescriptors: integer(0, 4000000),
	loaded: integer(0, 4000000),
	registered: integer(0, 4000000),
	unloaded: integer(0, 4000000),
	nestedContainers: integer(0, 4000000),
	dataLayerBlocked: integer(0, 4000000)
});
export type WorldSnapshotSummary = typeof WorldSnapshotSummary.Type;
export const WorldLoadProgress = Schema.Struct({
	completedChunks: integer(0, 1000000),
	totalChunks: integer(1, 1000000),
	loadedActors: integer(0, 4000000)
});
export type WorldLoadProgress = typeof WorldLoadProgress.Type;
export const WorldSnapshot = Schema.Struct({
	status: Schema.Literals(["planned", "loading", "ready", "blocked", "released"]),
	world: WorldIdentity,
	leaseId: WorldLeaseId,
	revision: integer(0, 1000000),
	regions: Schema.Array(WorldBoundsRegion).check(Schema.isMaxLength(64)),
	actors: Schema.Array(WorldActorEvidence).check(Schema.isMaxLength(100000)),
	issues: Schema.Array(WorldIssue).check(Schema.isMaxLength(128)),
	renderReadiness: Schema.Literal("not_assessed"),
	summary: Schema.optionalKey(WorldSnapshotSummary),
	progress: Schema.optionalKey(WorldLoadProgress)
});
export type WorldSnapshot = typeof WorldSnapshot.Type;
export const WorldDescribedResponse = Schema.Struct({
	status: Schema.Literal("described"),
	world: WorldIdentity,
	editorWorldBounds: Schema.optionalKey(Schema.NullOr(WorldBoundsRegion)),
	dataLayers: Schema.optionalKey(Schema.Array(WorldDataLayerInfo).check(Schema.isMaxLength(512))),
	dataLayersTruncated: Schema.optionalKey(Schema.Boolean)
});
export type WorldDescribedResponse = typeof WorldDescribedResponse.Type;
export const WorldFailure = Schema.Struct({
	status: Schema.Literal("failed"),
	code: text,
	message: text,
	recovery: text
});
export type WorldFailure = typeof WorldFailure.Type;
export const WorldContract = Schema.Struct({
	name: Schema.Literal("ue-shed-world-preparation"),
	version: Schema.Struct({ major: Schema.Literal(1), minor: Schema.Literal(0) })
});
export type WorldContract = typeof WorldContract.Type;
export const WorldContract11 = Schema.Struct({
	name: Schema.Literal("ue-shed-world-preparation"),
	version: Schema.Struct({ major: Schema.Literal(1), minor: Schema.Literal(1) })
});
export type WorldContract11 = typeof WorldContract11.Type;
export const worldPreparationContract = {
	name: "ue-shed-world-preparation",
	version: { major: 1, minor: 0 }
} as const;
export const worldPreparationContract11 = {
	name: "ue-shed-world-preparation",
	version: { major: 1, minor: 1 }
} as const;
const base10 = { contract: WorldContract };
const owned10 = { ...base10, leaseId: WorldLeaseId, worldId: WorldId };
const base11 = { contract: WorldContract11 };
const owned11 = { ...base11, leaseId: WorldLeaseId, worldId: WorldId };
export const WorldRequest10 = Schema.Union([
	Schema.Struct({ ...base10, action: Schema.Literal("describe") }),
	Schema.Struct({ ...base10, action: Schema.Literal("plan"), requirements: WorldRequirements }),
	Schema.Struct({
		...base10,
		action: Schema.Literal("acquire"),
		leaseId: WorldLeaseId,
		leaseMs: integer(1000, 120000),
		requirements: WorldRequirements
	}),
	Schema.Struct({
		...owned10,
		action: Schema.Literal("replace"),
		revision: integer(1, 1000000),
		targets: WorldRequirements.fields.targets
	}),
	Schema.Struct({ ...owned10, action: Schema.Literals(["poll", "release"]) })
]);
export type WorldRequest10 = typeof WorldRequest10.Type;
export const WorldRequest11 = Schema.Union([
	Schema.Struct({ ...base11, action: Schema.Literal("describe") }),
	Schema.Struct({ ...base11, action: Schema.Literal("plan"), requirements: WorldRequirements11 }),
	Schema.Struct({
		...base11,
		action: Schema.Literal("acquire"),
		leaseId: WorldLeaseId,
		leaseMs: integer(1000, 120000),
		requirements: WorldRequirements11,
		execution: Schema.optionalKey(WorldExecutionMode)
	}),
	Schema.Struct({
		...owned11,
		action: Schema.Literal("replace"),
		revision: integer(1, 1000000),
		targets: WorldRequirements11.fields.targets,
		execution: Schema.optionalKey(WorldExecutionMode)
	}),
	Schema.Struct({ ...owned11, action: Schema.Literals(["poll", "release"]) })
]);
export type WorldRequest11 = typeof WorldRequest11.Type;
export const WorldRequest = Schema.Union([WorldRequest10, WorldRequest11]);
export type WorldRequest = typeof WorldRequest.Type;
export const WorldResponse = Schema.Union([WorldDescribedResponse, WorldSnapshot, WorldFailure]);
export type WorldResponse = typeof WorldResponse.Type;
