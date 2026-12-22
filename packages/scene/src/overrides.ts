import { randomUUID } from "node:crypto";
import {
	Array,
	type Brand,
	Cause,
	Context,
	Deferred,
	type Duration,
	Effect,
	Exit,
	Layer,
	Metric,
	Option,
	PubSub,
	Schedule,
	Schema,
	Scope,
	Semaphore,
	Stream,
	SynchronizedRef
} from "effect";
import {
	type CompanionCapabilityManifest,
	decodeCompanionCapabilityManifest,
	ErrorCauseFields,
	ErrorGuidanceFields
} from "@ue-shed/protocol";
import { RemoteControlClient, type RemoteControlClientApi } from "@ue-shed/unreal-connection";
import {
	SceneDescribedResponse,
	SceneFlushSpec,
	SceneFlushedResponse,
	SceneLeaseId,
	SceneOverridesSpec,
	SceneRequest,
	SceneResponse,
	SceneSnapshot,
	type SceneTargetWorld,
	sceneOverridesContract
} from "./schema.js";

const SceneOverrideErrorCode = Schema.Literals([
	"connection_failed",
	"active_lease_limit",
	"global_conflict",
	"lease_conflict",
	"correlation_mismatch",
	"lease_released",
	"lease_unknown",
	"revision_conflict",
	"world_changed",
	"world_unavailable",
	"capability_unavailable",
	"editor_capability_unavailable",
	"editor_viewport_unavailable",
	"unsupported_in_world_type",
	"unknown_show_flag",
	"unknown_cvar",
	"readonly_cvar",
	"invalid_request",
	"retention_budget_exceeded",
	"game_thread_required",
	"invalid_contract",
	"restoration_failed",
	"restoration_conflict"
]);

const sceneOverridesRecovery = {
	connection_failed:
		"Check the Unreal connection and reconnect before repeating the scene override request.",
	active_lease_limit: "Wait for an active scene override lease to finish, then try again.",
	global_conflict:
		"Wait for the existing global scene override owner to release its lease, then retry.",
	lease_conflict:
		"Inspect the retained scene lease in Unreal and choose a new acquisition identity.",
	correlation_mismatch:
		"Describe the current scene world and inspect lease evidence before retrying.",
	lease_released: "Acquire a new scene override lease before inspecting or replacing overrides.",
	lease_unknown: "Describe the active scene leases and acquire a new lease for the target world.",
	revision_conflict: "Read the current scene lease revision before replacing its overrides.",
	world_changed:
		"Describe the active scene world to refresh its worldId before applying overrides.",
	world_unavailable:
		"Open or start the requested editor, game, or PIE world before requesting scene overrides.",
	capability_unavailable:
		"Enable a matching UEShedScene plugin in the connected Unreal process and restart it.",
	editor_capability_unavailable:
		"Connect to an Unreal Editor session with UEShedSceneEditor enabled for editor-only overrides or asset compilation flushes.",
	editor_viewport_unavailable:
		"Open a Level Editor viewport for the target world before applying editor viewport overrides.",
	unsupported_in_world_type:
		"Use a runtime Game or PIE world for worldRendering overrides, or remove that field for editor worlds.",
	unknown_show_flag:
		"Describe the scene to inspect availableShowFlags on this Unreal version and remove unsupported flag names.",
	unknown_cvar:
		"Check the console variable name against this Unreal Engine build and remove unknown entries.",
	readonly_cvar:
		"Remove read-only console variables from runtime scene overrides or set them via startup command-line flags.",
	invalid_request:
		"Correct the scene override request fields and use the supported contract version.",
	retention_budget_exceeded:
		"Wait for retained scene lease evidence to expire before acquiring another lease.",
	game_thread_required:
		"Dispatch scene overrides on the Unreal game thread and report this threading failure.",
	invalid_contract:
		"Update the host and UEShedScene plugin to matching versions and report the contract mismatch.",
	restoration_failed:
		"Inspect the Unreal world and restore modified scene overrides manually, then report the restoration failure.",
	restoration_conflict:
		"Inspect scene state changed outside the lease and report the restoration conflict before acquiring again."
} satisfies Record<typeof SceneOverrideErrorCode.Type, string>;

export class SceneOverrideError extends Schema.TaggedError<
	SceneOverrideError,
	Brand.Brand<"packages/scene/src/overrides/SceneOverrideError">
>()("SceneOverrideError", {
	code: SceneOverrideErrorCode,
	operation: Schema.String,
	...ErrorGuidanceFields,
	...ErrorCauseFields,
	snapshot: Schema.optionalKey(SceneSnapshot)
}) {}

class SceneRestorationFailure extends Error {
	constructor(error: SceneOverrideError, original: Exit.Exit<unknown, unknown>) {
		super("The owned scene override lease could not restore Unreal state.", {
			cause: { error, original }
		});
		this.name = "SceneRestorationFailure";
	}
}

/** Guidance for scene override client and native failure codes. */
export function sceneOverridesGuidance(
	code: SceneOverrideError["code"]
): Pick<SceneOverrideError, "retrySafe" | "nextStep" | "recovery"> {
	switch (code) {
		case "connection_failed":
		case "active_lease_limit":
		case "global_conflict":
			return { recovery: sceneOverridesRecovery[code], retrySafe: true, nextStep: "retry" };
		case "lease_conflict":
		case "correlation_mismatch":
		case "lease_released":
		case "lease_unknown":
		case "revision_conflict":
		case "world_changed":
		case "world_unavailable":
			return {
				recovery: sceneOverridesRecovery[code],
				retrySafe: false,
				nextStep: "reconcile"
			};
		case "capability_unavailable":
		case "editor_capability_unavailable":
		case "editor_viewport_unavailable":
		case "unsupported_in_world_type":
		case "unknown_show_flag":
		case "unknown_cvar":
		case "readonly_cvar":
		case "invalid_request":
		case "retention_budget_exceeded":
			return {
				recovery: sceneOverridesRecovery[code],
				retrySafe: false,
				nextStep: "fix_input"
			};
		case "game_thread_required":
		case "invalid_contract":
		case "restoration_failed":
		case "restoration_conflict":
			return {
				recovery: sceneOverridesRecovery[code],
				retrySafe: false,
				nextStep: "escalate"
			};
	}
}

const failure = (
	code: SceneOverrideError["code"],
	operation: string,
	message: string,
	snapshot?: SceneSnapshot,
	cause?: unknown
) =>
	new SceneOverrideError({
		code,
		operation,
		message,
		...(cause === undefined ? undefined : { cause }),
		...sceneOverridesGuidance(code),
		...(snapshot === undefined ? undefined : { snapshot })
	});

const decode = <S extends Schema.Top, Input>(schema: S, value: Input, operation: string) =>
	Schema.decodeUnknownEffect(schema)(value, { onExcessProperty: "error" }).pipe(
		Effect.mapError((cause) =>
			failure(
				"invalid_contract",
				operation,
				`The scene overrides ${operation} value does not match its contract.`,
				undefined,
				cause
			)
		)
	);

const operations = Metric.frequency("ue_shed_scene_overrides_operations", {
	description: "Scene override requests by action"
});
const outcomes = Metric.frequency("ue_shed_scene_overrides_outcomes", {
	description: "Native scene override response states"
});

function requiresEditorCapability(request: SceneRequest): boolean {
	if (request.action === "flush") return request.flush.assetCompilation !== undefined;
	if (request.action === "acquire" || request.action === "replace")
		return (
			request.overrides.editorPreviews !== undefined ||
			request.overrides.editorViewport !== undefined
		);
	return false;
}

interface NegotiatedManifest {
	readonly manifest: CompanionCapabilityManifest;
	/** Whether the manifest came from an earlier negotiation rather than this request. */
	readonly cached: boolean;
}

/** The scene overrides object path the manifest offers for this request, or why it cannot. */
function sceneOverridesObjectPath(
	manifest: CompanionCapabilityManifest,
	request: SceneRequest
): Effect.Effect<string, SceneOverrideError> {
	if (!manifest.capabilities.includes("scene.overrides.v1") || !manifest.sceneOverridesObjectPath)
		return Effect.fail(
			failure(
				"capability_unavailable",
				request.action,
				"Enable a matching UEShedScene plugin in the connected Unreal process."
			)
		);
	if (
		requiresEditorCapability(request) &&
		!manifest.capabilities.includes("scene.overrides.editor.v1")
	)
		return Effect.fail(
			failure(
				"editor_capability_unavailable",
				request.action,
				"This request requires an Unreal Editor session with UEShedSceneEditor enabled."
			)
		);
	return Effect.succeed(manifest.sceneOverridesObjectPath);
}

export interface SceneAcquireOptions {
	readonly leaseId?: SceneLeaseId;
	readonly leaseMs?: number;
}

export interface SceneLease {
	readonly id: SceneLeaseId;
	readonly progress: Stream.Stream<SceneSnapshot>;
	readonly inspect: Effect.Effect<SceneSnapshot, SceneOverrideError>;
	readonly replace: (
		overrides: SceneOverridesSpec
	) => Effect.Effect<SceneSnapshot, SceneOverrideError>;
	/** Interrupt work promptly if lease renewal fails. */
	readonly guard: <A, E, R>(
		work: Effect.Effect<A, E, R>
	) => Effect.Effect<A, E | SceneOverrideError, R>;
}

export interface SceneOverridesApi {
	readonly describe: (
		targetWorld?: SceneTargetWorld
	) => Effect.Effect<SceneDescribedResponse, SceneOverrideError>;
	readonly flush: (
		spec: SceneFlushSpec
	) => Effect.Effect<SceneFlushedResponse, SceneOverrideError>;
	readonly acquire: (
		overrides: SceneOverridesSpec,
		options?: SceneAcquireOptions
	) => Effect.Effect<SceneLease, SceneOverrideError, Scope.Scope>;
	/** Validated wire operations for non-scoped clients and recovery tools. Poll renews a lease. */
	readonly execute: (request: SceneRequest) => Effect.Effect<SceneResponse, SceneOverrideError>;
}

export class SceneOverrides extends Context.Service<SceneOverrides, SceneOverridesApi>()(
	"@ue-shed/scene/SceneOverrides"
) {}

/** Host options for scene overrides. `requestTimeout` bounds each Remote Control call (default 30s). */
export interface SceneOverridesOptions {
	readonly requestTimeout?: Duration.Input;
}

export const sceneOverridesLayer = (
	endpoint: string,
	options: SceneOverridesOptions = {}
): Layer.Layer<SceneOverrides, never, RemoteControlClient> =>
	Layer.effect(
		SceneOverrides,
		Effect.gen(function* () {
			return makeSceneOverrides(yield* RemoteControlClient, endpoint, options);
		})
	);

export const sceneOverridesTestLayer = (api: SceneOverridesApi): Layer.Layer<SceneOverrides> =>
	Layer.succeed(SceneOverrides, SceneOverrides.of(api));

export function makeSceneOverrides(
	client: RemoteControlClientApi,
	endpoint: string,
	options: SceneOverridesOptions = {}
): SceneOverridesApi {
	const requestTimeout = options.requestTimeout ?? "30 seconds";
	// One negotiation serves every request until a call fails or a capability looks missing:
	// either can mean Unreal restarted with a different plugin set.
	const manifestCache = SynchronizedRef.makeUnsafe(Option.none<CompanionCapabilityManifest>());
	const fetchManifest = (action: string) =>
		client
			.request({
				endpoint,
				objectPath: "/Script/UEShedCore.Default__UEShedCoreLibrary",
				functionName: "GetCapabilityManifest",
				idempotent: true,
				parameters: {},
				operation: "scene.negotiate"
			})
			.pipe(
				Effect.flatMap(decodeCompanionCapabilityManifest),
				Effect.mapError((cause) =>
					failure(
						"connection_failed",
						action,
						"The scene overrides capability could not be negotiated.",
						undefined,
						cause
					)
				)
			);
	const negotiate = (action: string) =>
		SynchronizedRef.modifyEffect(
			manifestCache,
			(
				current
			): Effect.Effect<
				readonly [NegotiatedManifest, Option.Option<CompanionCapabilityManifest>],
				SceneOverrideError
			> =>
				Option.isSome(current)
					? Effect.succeed([{ manifest: current.value, cached: true }, current])
					: fetchManifest(action).pipe(
							Effect.map((manifest) => [
								{ manifest, cached: false },
								Option.some(manifest)
							])
						)
		);
	const invalidateManifest = SynchronizedRef.set(
		manifestCache,
		Option.none<CompanionCapabilityManifest>()
	);
	const renegotiatedObjectPath = Effect.fn("SceneOverrides.renegotiate")(function* (
		request: SceneRequest
	) {
		yield* invalidateManifest;
		const fresh = yield* negotiate(request.action);
		return yield* sceneOverridesObjectPath(fresh.manifest, request);
	});
	// A cached manifest that lacks a capability is renegotiated once before the request fails.
	const resolveObjectPath = Effect.fn("SceneOverrides.negotiate")(function* (
		request: SceneRequest
	) {
		const { manifest, cached } = yield* negotiate(request.action);
		const offered = sceneOverridesObjectPath(manifest, request);
		return yield* cached
			? offered.pipe(
					Effect.catchTag("SceneOverrideError", () => renegotiatedObjectPath(request))
				)
			: offered;
	});
	const execute = Effect.fn("SceneOverrides.execute")(function* (input: SceneRequest) {
		const request = yield* decode(SceneRequest, input, input.action);
		yield* Metric.update(operations, request.action);
		yield* Effect.annotateCurrentSpan({
			"scene.action": request.action,
			"unreal.endpoint": endpoint
		});
		const objectPath = yield* resolveObjectPath(request);
		const response = yield* client
			.request({
				endpoint,
				objectPath,
				functionName: "ExecuteSceneOverrides",
				parameters: { RequestJson: JSON.stringify(request) },
				operation: `scene.${request.action}`,
				timeout: requestTimeout
			})
			.pipe(
				Effect.tapError(() => invalidateManifest),
				Effect.mapError((cause) =>
					failure(
						"connection_failed",
						request.action,
						`The scene overrides ${request.action} call failed.`,
						undefined,
						cause
					)
				),
				Effect.flatMap((value) => decode(SceneResponse, value, request.action))
			);
		yield* Metric.update(outcomes, response.status);
		if (response.status === "failed") {
			const code = yield* decode(SceneOverrideErrorCode, response.code, request.action);
			return yield* new SceneOverrideError({
				...response,
				operation: request.action,
				code,
				...sceneOverridesGuidance(code)
			});
		}
		return response;
	});

	const snapshot = (request: SceneRequest) =>
		execute(request).pipe(
			Effect.filterOrFail(
				(response): response is SceneSnapshot =>
					response.status === "active" || response.status === "released",
				() =>
					failure(
						"invalid_contract",
						request.action,
						"Expected scene override lease snapshot."
					)
			)
		);

	const describe = Effect.fn("SceneOverrides.describe")(function* (
		targetWorld?: SceneTargetWorld
	) {
		const result = yield* execute({
			contract: sceneOverridesContract,
			action: "describe",
			...(targetWorld === undefined ? undefined : { targetWorld })
		});
		if (result.status !== "described")
			return yield* failure(
				"invalid_contract",
				"describe",
				"Expected scene world description."
			);
		return result;
	});

	const flush = Effect.fn("SceneOverrides.flush")(function* (input: SceneFlushSpec) {
		const spec = yield* decode(SceneFlushSpec, input, "flush");
		const result = yield* execute({
			contract: sceneOverridesContract,
			action: "flush",
			flush: spec
		});
		if (result.status !== "flushed")
			return yield* failure("invalid_contract", "flush", "Expected scene flush result.");
		if (
			result.world.worldId !== spec.world.worldId ||
			result.world.mapPath !== spec.world.mapPath
		)
			return yield* failure(
				"correlation_mismatch",
				"flush",
				"The flush result does not describe the requested scene world."
			);
		return result;
	});

	const acquire = Effect.fn("SceneOverrides.acquire")(function* (
		input: SceneOverridesSpec,
		acquireOptions: SceneAcquireOptions = {}
	) {
		const overrides = yield* decode(SceneOverridesSpec, input, "acquire");
		const id = acquireOptions.leaseId ?? SceneLeaseId.make(randomUUID());
		const leaseMs = acquireOptions.leaseMs ?? 120000;
		const begin = yield* decode(
			SceneRequest,
			{
				contract: sceneOverridesContract,
				action: "acquire",
				leaseId: id,
				leaseMs,
				overrides
			},
			"acquire"
		);
		const identity = {
			contract: sceneOverridesContract,
			leaseId: id,
			worldId: overrides.world.worldId
		};
		const mutex = yield* Semaphore.make(1);
		const lost = yield* Deferred.make<never, SceneOverrideError>();
		const events = yield* PubSub.sliding<SceneSnapshot>(16);
		let revision = 0;
		let closed = false;
		let ownsOrUncertain = true;
		yield* Effect.addFinalizer(() => PubSub.shutdown(events));
		// Register release before sending acquire: its response can be lost after native application.
		yield* Effect.addFinalizer((exit) => {
			closed = true;
			if (!ownsOrUncertain) return Effect.void;
			return snapshot({ ...identity, action: "release" }).pipe(
				Effect.flatMap((result) =>
					result.status === "released" &&
					result.leaseId === id &&
					result.world.worldId === identity.worldId &&
					result.issues.length === 0
						? Effect.void
						: Effect.fail(
								failure(
									"restoration_failed",
									"release",
									"Unreal did not cleanly release the scene override lease.",
									result
								)
							)
				),
				// oxlint-disable-next-line anti-slop/no-effect-catch-all -- Scope finalizers cannot fail in the typed channel; preserve original defects/interrupts alongside typed release failures.
				Effect.catchCause((cleanup) => {
					const original = Exit.isFailure(exit)
						? exit.cause.reasons.filter((reason) => !Cause.isFailReason(reason))
						: [];
					const restored = cleanup.reasons.flatMap((reason) =>
						Cause.isFailReason(reason)
							? Cause.die(new SceneRestorationFailure(reason.error, exit)).reasons
							: [reason]
					);
					return Effect.failCause(Cause.fromReasons([...original, ...restored]));
				}),
				mutex.withPermits(1)
			);
		});
		const check = (result: SceneSnapshot, expectedRevision: number) => {
			if (
				result.leaseId !== id ||
				result.world.worldId !== identity.worldId ||
				result.revision !== expectedRevision
			)
				return Effect.fail(
					failure(
						"correlation_mismatch",
						"inspect",
						"Scene override snapshot belongs to another lease or revision."
					)
				);
			if (result.status === "released")
				return Effect.fail(
					failure(
						"lease_released",
						"inspect",
						"The native scene override lease is no longer active.",
						result
					)
				);
			return PubSub.publish(events, result).pipe(Effect.as(result));
		};
		yield* snapshot(begin).pipe(
			Effect.catchIf(
				(error) => error.code === "connection_failed",
				() => snapshot(begin)
			),
			Effect.tapError((error) =>
				Effect.sync(() => {
					if (error.code !== "connection_failed" && error.code !== "invalid_contract")
						ownsOrUncertain = false;
				})
			),
			Effect.flatMap((result) => check(result, 0))
		);
		const inspect = Effect.gen(function* () {
			if (closed)
				return yield* failure(
					"lease_released",
					"inspect",
					"The scene override lease scope has ended."
				);
			return yield* snapshot({ ...identity, action: "poll" }).pipe(
				Effect.flatMap((value) => check(value, revision))
			);
		}).pipe(mutex.withPermits(1), Effect.withSpan("SceneLease.inspect"));
		const replace = Effect.fn("SceneLease.replace")(function* (
			nextOverridesInput: SceneOverridesSpec
		) {
			if (closed)
				return yield* failure(
					"lease_released",
					"replace",
					"The scene override lease scope has ended."
				);
			const nextOverrides = yield* decode(SceneOverridesSpec, nextOverridesInput, "replace");
			const next = revision + 1;
			const request: SceneRequest = {
				...identity,
				action: "replace",
				revision: next,
				overrides: nextOverrides
			};
			const result = yield* snapshot(request).pipe(
				Effect.catchIf(
					(error) => error.code === "connection_failed",
					() => snapshot(request)
				),
				Effect.flatMap((value) => check(value, next))
			);
			revision = next;
			return result;
		}, mutex.withPermits(1));
		const guard = <A, E, R>(work: Effect.Effect<A, E, R>) =>
			Effect.raceFirst(work, Deferred.await(lost));
		yield* inspect.pipe(
			Effect.repeat(Schedule.spaced(leaseMs / 3)),
			Effect.catchTag("SceneOverrideError", (error) => Deferred.fail(lost, error)),
			Effect.forkScoped
		);
		return {
			id,
			inspect,
			replace,
			guard,
			progress: Stream.fromPubSub(events)
		} satisfies SceneLease;
	});

	return SceneOverrides.of({ execute, describe, flush, acquire });
}

/** Describe the connected Unreal scene world, capabilities, scalability, display, and readiness. */
export const describeScene = (targetWorld?: SceneTargetWorld) =>
	Effect.flatMap(SceneOverrides, (service) => service.describe(targetWorld));

/** Flush streaming, PSO precompilation, editor asset compilation, or sky capture on demand. */
export const flushScene = (spec: SceneFlushSpec) =>
	Effect.flatMap(SceneOverrides, (service) => service.flush(spec));

/**
 * Run guarded work under scoped scene overrides and report expected restoration failures without
 * hiding caller defects, cleanup defects, or interruption.
 */
export const withSceneOverrides = Effect.fn("SceneOverrides.withSceneOverrides")(function* <
	A,
	E,
	R
>(
	overrides: SceneOverridesSpec,
	use: (lease: SceneLease) => Effect.Effect<A, E, R>,
	leaseOptions: SceneAcquireOptions = {}
) {
	return yield* Effect.uninterruptibleMask((restore) =>
		Effect.gen(function* () {
			const scope = yield* Scope.make();
			const work = yield* Effect.exit(
				restore(
					Effect.gen(function* () {
						const service = yield* SceneOverrides;
						const lease = yield* service.acquire(overrides, leaseOptions);
						return yield* lease.guard(use(lease));
					})
				).pipe(Scope.provide(scope))
			);
			const cleanup = yield* Effect.exit(Scope.close(scope, work));
			const pending = yield* Effect.exit(restore(Effect.void));
			if (Exit.isFailure(pending)) {
				const workReasons = Exit.isFailure(work) ? work.cause.reasons : [];
				const workFailReasons = Array.dedupe(workReasons.filter(Cause.isFailReason));
				const workDefectReasons = Array.dedupe(
					workReasons.filter((reason) => !Cause.isFailReason(reason))
				);
				const cleanupReasons = Exit.isFailure(cleanup) ? cleanup.cause.reasons : [];
				const missingWorkDefects = workDefectReasons.filter(
					(reason) => !cleanupReasons.includes(reason)
				);
				return yield* Effect.failCause(
					Cause.fromReasons([
						...missingWorkDefects,
						...workFailReasons,
						...cleanupReasons,
						...pending.cause.reasons
					])
				);
			}
			if (Exit.isSuccess(cleanup)) return yield* work;
			const workReasons = Exit.isFailure(work) ? work.cause.reasons : [];
			const workFailReasons = Array.dedupe(workReasons.filter(Cause.isFailReason));
			const workDefectReasons = Array.dedupe(
				workReasons.filter((reason) => !Cause.isFailReason(reason))
			);
			const carriers = cleanup.cause.reasons.filter(
				(reason): reason is Cause.Die & { readonly defect: SceneRestorationFailure } =>
					Cause.isDieReason(reason) && reason.defect instanceof SceneRestorationFailure
			);
			const carrierSet = new Set<unknown>(carriers);
			const workDefectSet = new Set<unknown>(workDefectReasons);
			const otherReasons = cleanup.cause.reasons.filter((reason) => !carrierSet.has(reason));
			if (
				!Cause.hasInterrupts(cleanup.cause) &&
				carriers.length > 0 &&
				otherReasons.every((reason) => workDefectSet.has(reason)) &&
				workDefectReasons.length === 0
			)
				return yield* failure(
					"restoration_failed",
					"scope",
					"The owned scene override lease could not restore Unreal state.",
					undefined,
					Cause.fromReasons([...workFailReasons, ...carriers])
				);
			const missingWorkDefects = workDefectReasons.filter(
				(reason) => !cleanup.cause.reasons.includes(reason)
			);
			return yield* Effect.failCause(
				Cause.fromReasons([...missingWorkDefects, ...cleanup.cause.reasons])
			);
		})
	);
});
