import { it, expect } from "@effect/vitest";
import { Cause, Deferred, Effect, Exit, Fiber, Schema } from "effect";
import { TestClock } from "effect/testing";
import { RemoteControlClientError, type RemoteControlClientApi } from "@ue-shed/unreal-connection";
import {
	describeScene,
	flushScene,
	makeSceneOverrides,
	SceneOverrides,
	SceneOverrideError,
	sceneOverridesGuidance,
	withSceneOverrides
} from "./overrides.js";
import {
	SceneLeaseId,
	SceneRequest,
	SceneScalabilityOverride,
	SceneWorldId,
	type SceneAppliedSummary,
	type SceneDescribedResponse,
	type SceneFlushSpec,
	type SceneOverridesSpec,
	type SceneSnapshot
} from "./schema.js";

const decodeJsonEffect = Schema.decodeUnknownEffect(Schema.Json);
const SceneRequestJson = Schema.fromJsonString(SceneRequest);
const decodeSceneRequestJson = Schema.decodeUnknownEffect(SceneRequestJson);
const decodeScalabilityOverride = Schema.decodeUnknownResult(SceneScalabilityOverride);

const world = {
	worldId: SceneWorldId.make("world"),
	worldType: "editor" as const,
	mapPath: "/Game/Test",
	projectName: "Test",
	mapPackageDirty: false
};

const describedResponse: SceneDescribedResponse = {
	status: "described",
	world,
	runtime: {
		producerKind: "unreal_editor",
		engineVersion: "5.7.0",
		rhiName: "D3D12",
		featureLevel: "SM6"
	},
	capabilities: {
		editorModule: true,
		availableShowFlags: ["Fog", "Cloud", "Atmosphere", "VolumetricFog", "Bloom"],
		supportsWorldRenderingToggle: false,
		supportsPsoCache: true,
		supportsAssetCompilation: true
	},
	scalability: {
		levels: {
			resolutionQuality: 100,
			viewDistanceQuality: 3,
			antiAliasingQuality: 3,
			shadowQuality: 3,
			globalIlluminationQuality: 3,
			reflectionQuality: 3,
			postProcessQuality: 3,
			textureQuality: 3,
			effectsQuality: 3,
			foliageQuality: 3,
			shadingQuality: 3,
			landscapeQuality: 3
		},
		hash: 123456
	},
	display: {
		resolution: { width: 1920, height: 1080 },
		windowMode: "windowed",
		vsync: false,
		frameRateLimit: 0,
		dynamicResolution: false,
		screenPercentage: 100
	},
	readiness: {
		wantingStreamingResources: 0,
		psoPrecompilesRemaining: 0,
		psoBatchingPaused: false,
		remainingCompiledAssets: 0,
		remainingShaderJobs: 0,
		remainingDistanceFieldTasks: 0
	},
	contributors: {
		directionalLights: 1,
		skyLights: 1,
		realTimeSkyLights: 0,
		skyAtmospheres: 1,
		volumetricClouds: 0,
		exponentialHeightFogs: 1,
		localFogVolumes: 0,
		postProcessVolumes: 1
	},
	activeLeases: {
		total: 0,
		viewOnly: 0,
		globalOwner: null
	}
};

const appliedSummary: SceneAppliedSummary = {
	showFlags: 1,
	postProcessFields: 1,
	hiddenPrimitives: 0,
	showOnlyPrimitives: null,
	timeMode: "live",
	worldRendering: null,
	screenMessages: null,
	scalabilityHash: null,
	cvars: 0,
	psoBatching: null,
	editorPreviews: 0,
	editorViewportApplied: false
};

const id = SceneLeaseId.make("scene-lease");
const visualSpec: SceneOverridesSpec = {
	world,
	showFlags: [{ name: "Fog", enabled: false }],
	postProcess: { fixedEV100: 0 }
};

const snap = (status: SceneSnapshot["status"], revision = 0): SceneSnapshot => ({
	status,
	world,
	leaseId: id,
	revision,
	applied: appliedSummary,
	issues: []
});

const connectionLost = new RemoteControlClientError({
	code: "transport_failed",
	endpoint: "http://fixture",
	functionName: "ExecuteSceneOverrides",
	operation: "scene",
	retrySafe: false,
	message: "Response lost after dispatch",
	recovery: "Test double: retry the Remote Control call.",
	nextStep: "escalate"
});

function harness(
	override: (
		request: SceneRequest
	) => Effect.Effect<unknown, RemoteControlClientError> | undefined = () => undefined,
	capabilities: ReadonlyArray<string> = ["scene.overrides.v1", "scene.overrides.editor.v1"]
) {
	const calls: SceneRequest[] = [];
	const negotiation = { calls: 0, capabilities };
	let revision = 0;
	const client: RemoteControlClientApi = {
		request: (call) =>
			Effect.gen(function* () {
				if (call.functionName === "GetCapabilityManifest") {
					negotiation.calls += 1;
					return {
						schemaVersion: 1,
						producerKind: "unreal_editor",
						capabilities: negotiation.capabilities,
						sceneOverridesObjectPath: "/Script/UEShedScene.Default__UEShedSceneLibrary"
					};
				}
				const request = yield* decodeSceneRequestJson(call.parameters.RequestJson).pipe(
					Effect.orDie
				);
				calls.push(request);
				if (request.action === "replace") revision = request.revision;
				const custom = override(request);
				return yield* decodeJsonEffect(
					custom
						? yield* custom
						: request.action === "describe"
							? describedResponse
							: request.action === "flush"
								? {
										status: "flushed",
										world,
										completed: true,
										elapsedMs: 12.5,
										timedOutSteps: [],
										readiness: describedResponse.readiness
									}
								: snap(
										request.action === "release" ? "released" : "active",
										revision
									)
				).pipe(Effect.orDie);
			})
	};
	return { api: makeSceneOverrides(client, "http://fixture"), calls, negotiation };
}

it("decodes only known scene override error codes and has unique recovery messages", () => {
	const decodeCode = Schema.decodeUnknownSync(SceneOverrideError.fields.code);
	expect(decodeCode("unknown_show_flag")).toBe("unknown_show_flag");
	expect(decodeCode("global_conflict")).toBe("global_conflict");
	expect(() => decodeCode("unknown_failure")).toThrow();
	const recoveries = SceneOverrideError.fields.code.literals.map(
		(code) => sceneOverridesGuidance(code).recovery
	);
	expect(new Set(recoveries).size).toBe(recoveries.length);
	expect(sceneOverridesGuidance("global_conflict")).toMatchObject({
		retrySafe: true,
		nextStep: "retry"
	});
	expect(sceneOverridesGuidance("unknown_cvar")).toMatchObject({
		retrySafe: false,
		nextStep: "fix_input"
	});
	expect(sceneOverridesGuidance("restoration_conflict")).toMatchObject({
		retrySafe: false,
		nextStep: "escalate"
	});
});

it.effect("reports unknown producer failure codes as invalid_contract", () =>
	Effect.gen(function* () {
		const h = harness((request) =>
			request.action === "describe"
				? Effect.succeed({
						status: "failed",
						code: "made_up_error",
						message: "Boom",
						recovery: "Inspect"
					})
				: undefined
		);
		const error = yield* Effect.flip(h.api.describe());
		expect(error.code).toBe("invalid_contract");
		expect(error.nextStep).toBe("escalate");
	})
);

it.effect("gates editor-only requests on scene.overrides.editor.v1 capability", () =>
	Effect.gen(function* () {
		const h = harness(() => undefined, ["scene.overrides.v1"]);
		const desc = yield* h.api.describe("active_game");
		expect(desc.world.worldId).toBe(world.worldId);
		const previewErr = yield* Effect.flip(
			Effect.scoped(h.api.acquire({ ...visualSpec, editorPreviews: true }, { leaseId: id }))
		);
		expect(previewErr.code).toBe("editor_capability_unavailable");
		const flushSpec: SceneFlushSpec = {
			world,
			assetCompilation: { finishAll: true, timeLimitMs: 1000 }
		};
		const flushErr = yield* Effect.flip(h.api.flush(flushSpec));
		expect(flushErr.code).toBe("editor_capability_unavailable");
		expect(h.calls).toHaveLength(1);
	})
);

it.effect("describes and flushes through context helpers and checks flush world correlation", () =>
	Effect.gen(function* () {
		const h = harness();
		const desc = yield* describeScene().pipe(Effect.provideService(SceneOverrides, h.api));
		expect(desc.scalability.hash).toBe(123456);
		const flushed = yield* flushScene({
			world,
			streaming: { mode: "stream_all", timeLimitMs: 1000 }
		}).pipe(Effect.provideService(SceneOverrides, h.api));
		expect(flushed.completed).toBe(true);

		const mismatchHarness = harness((request) =>
			request.action === "flush"
				? Effect.succeed({
						status: "flushed",
						world: { ...world, worldId: SceneWorldId.make("other-world") },
						completed: true,
						elapsedMs: 1,
						timedOutSteps: [],
						readiness: describedResponse.readiness
					})
				: undefined
		);
		const err = yield* Effect.flip(
			mismatchHarness.api.flush({
				world,
				recaptureSky: true
			})
		);
		expect(err.code).toBe("correlation_mismatch");
	})
);

it.effect("retries lost acquire and replace responses with identical leaseId and revision", () =>
	Effect.gen(function* () {
		let acquires = 0;
		let replaces = 0;
		const h = harness((request) => {
			if (request.action === "acquire" && ++acquires === 1)
				return Effect.fail(connectionLost);
			if (request.action === "replace" && ++replaces === 1)
				return Effect.fail(connectionLost);
			return undefined;
		});
		yield* Effect.scoped(
			Effect.gen(function* () {
				const lease = yield* h.api.acquire(visualSpec, { leaseId: id });
				expect((yield* lease.replace({ ...visualSpec, showFlags: [] })).revision).toBe(1);
				expect((yield* lease.inspect).revision).toBe(1);
			})
		);
		const acquireCalls = h.calls.filter((call) => call.action === "acquire");
		const replaceCalls = h.calls.filter((call) => call.action === "replace");
		expect(acquireCalls).toHaveLength(2);
		expect(acquireCalls[0]).toEqual(acquireCalls[1]);
		expect(replaceCalls).toHaveLength(2);
		expect(replaceCalls[0]).toEqual(replaceCalls[1]);
		expect(h.calls.at(-1)?.action).toBe("release");
	})
);

it.effect("renews active leases on TestClock and guards work when renewal loses ownership", () =>
	Effect.gen(function* () {
		let polls = 0;
		const h = harness((request) => {
			if (request.action === "poll") {
				polls += 1;
				return Effect.succeed(snap(polls >= 2 ? "released" : "active"));
			}
			return undefined;
		});
		const fiber = yield* Effect.scoped(
			Effect.gen(function* () {
				const lease = yield* h.api.acquire(visualSpec, { leaseId: id, leaseMs: 3000 });
				return yield* lease.guard(Effect.never);
			})
		).pipe(Effect.result, Effect.forkChild);
		yield* TestClock.adjust("1 second");
		yield* TestClock.adjust("1 second");
		const result = yield* Fiber.join(fiber);
		if (result._tag !== "Failure") throw new Error("Expected lease_released failure");
		expect(result.failure.code).toBe("lease_released");
		expect(h.calls.at(-1)?.action).toBe("release");
	})
);

it.effect(
	"reports restoration failure through withSceneOverrides while preserving caller defects and interruption",
	() =>
		Effect.gen(function* () {
			const failedRelease = harness((request) =>
				request.action === "release" ? Effect.fail(connectionLost) : undefined
			);
			const service = SceneOverrides.of({
				...failedRelease.api,
				acquire: (spec) => failedRelease.api.acquire(spec, { leaseId: id })
			});
			const restoredResult = yield* withSceneOverrides(visualSpec, () =>
				Effect.succeed("ok")
			).pipe(Effect.provideService(SceneOverrides, service), Effect.result);
			if (restoredResult._tag !== "Failure") throw new Error("Expected restoration failure");
			expect(restoredResult.failure.code).toBe("restoration_failed");

			const callerDefect = new Error("Caller bug");
			const defectExit = yield* withSceneOverrides(visualSpec, () =>
				Effect.die(callerDefect)
			).pipe(Effect.provideService(SceneOverrides, service), Effect.exit);
			if (Exit.isSuccess(defectExit)) throw new Error("Expected caller defect");
			expect(
				defectExit.cause.reasons.some(
					(reason) => Cause.isDieReason(reason) && reason.defect === callerDefect
				)
			).toBe(true);

			const entered = yield* Deferred.make<void>();
			const interruptFiber = yield* withSceneOverrides(visualSpec, () =>
				Deferred.succeed(entered, undefined).pipe(Effect.andThen(Effect.never))
			).pipe(Effect.provideService(SceneOverrides, service), Effect.forkChild);
			yield* Deferred.await(entered);
			yield* Fiber.interrupt(interruptFiber);
			const interruptExit = yield* Fiber.await(interruptFiber);
			if (Exit.isSuccess(interruptExit)) throw new Error("Expected interruption");
			expect(Cause.hasInterrupts(interruptExit.cause)).toBe(true);
			expect(failedRelease.calls.at(-1)?.action).toBe("release");
		})
);

it.effect("negotiates the capability manifest once across describe, flush and a lease", () =>
	Effect.gen(function* () {
		const h = harness();
		yield* h.api.describe();
		yield* h.api.flush({ world, recaptureSky: true });
		yield* Effect.scoped(
			Effect.gen(function* () {
				const lease = yield* h.api.acquire(visualSpec, { leaseId: id });
				yield* lease.inspect;
				yield* lease.replace({ ...visualSpec, showFlags: [] });
			})
		);
		expect(h.calls.map((request) => request.action)).toEqual([
			"describe",
			"flush",
			"acquire",
			"poll",
			"replace",
			"release"
		]);
		expect(h.negotiation.calls).toBe(1);
	})
);

it.effect("renegotiates the capability manifest after a lost response before retrying", () =>
	Effect.gen(function* () {
		let replaces = 0;
		const h = harness((request) =>
			request.action === "replace" && ++replaces === 1
				? Effect.fail(connectionLost)
				: undefined
		);
		yield* Effect.scoped(
			Effect.gen(function* () {
				const lease = yield* h.api.acquire(visualSpec, { leaseId: id });
				expect(h.negotiation.calls).toBe(1);
				expect((yield* lease.replace({ ...visualSpec, showFlags: [] })).revision).toBe(1);
				expect(h.negotiation.calls).toBe(2);
				yield* lease.inspect;
			})
		);
		expect(h.negotiation.calls).toBe(2);
		expect(h.calls.at(-1)?.action).toBe("release");
	})
);

it.effect("renegotiates a cached manifest once before reporting a missing editor capability", () =>
	Effect.gen(function* () {
		const h = harness(() => undefined, ["scene.overrides.v1"]);
		const flushSpec: SceneFlushSpec = {
			world,
			assetCompilation: { finishAll: true, timeLimitMs: 1000 }
		};
		yield* h.api.describe();
		expect((yield* Effect.flip(h.api.flush(flushSpec))).code).toBe(
			"editor_capability_unavailable"
		);
		expect(h.negotiation.calls).toBe(2);
		h.negotiation.capabilities = ["scene.overrides.v1", "scene.overrides.editor.v1"];
		expect((yield* h.api.flush(flushSpec)).completed).toBe(true);
		expect(h.negotiation.calls).toBe(3);
		yield* h.api.flush(flushSpec);
		expect(h.negotiation.calls).toBe(3);
	})
);

it.effect(
	"accepts read-side resolutionQuality 0 from stock Unreal editors while keeping write-side bounds",
	() =>
		Effect.gen(function* () {
			const stockDescribe: SceneDescribedResponse = {
				...describedResponse,
				scalability: {
					...describedResponse.scalability,
					levels: { ...describedResponse.scalability.levels, resolutionQuality: 0 }
				},
				display: {
					...describedResponse.display,
					frameRateLimit: 0,
					screenPercentage: 1
				}
			};
			const h = harness((request) =>
				request.action === "describe" ? Effect.succeed(stockDescribe) : undefined
			);
			const described = yield* h.api.describe("active_editor");
			expect(described.scalability.levels.resolutionQuality).toBe(0);
			expect(decodeScalabilityOverride({ resolutionQuality: 0 })._tag).toBe("Failure");
		})
);
