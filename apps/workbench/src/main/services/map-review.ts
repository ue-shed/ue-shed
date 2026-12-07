import { ErrorGuidanceFields, ErrorNextStep } from "@ue-shed/protocol/errors";
import { savedMapPathToGameMapPath } from "@ue-shed/cameras/map-tiles";
import { randomUUID } from "node:crypto";
import { readdir } from "node:fs/promises";
import type {
	MapReviewMapOpenResult,
	MapReviewEditorState
} from "@ue-shed/extension-camera-review/client";
import { WorkbenchCameraWorkspace } from "./camera-workspace.js";
import type {
	CameraWorkspaceRequest,
	CameraWorkspaceResult
} from "@ue-shed/cameras/review-contracts";
import { WorkbenchEditorHandoff } from "./editor-handoff.js";
import { WorkbenchUnrealConnection } from "./unreal-connection.js";
import {
	approveFramingCandidate,
	awaitProvisionedCameraFrame,
	CameraFeed,
	clearProvisionedCameras,
	configureCameras,
	createReviewSetFromTemplate,
	createMapReviewSet,
	makeCameraSetupHost,
	makeCameraAuthoringBridge,
	CameraBridgeError,
	ensureProvisionedCameras,
	generateFramingCandidates,
	legacyReviewRenderPolicy,
	ProvisionedCameraError,
	ReviewAuthoring,
	ReviewAuthoringSessions,
	ReviewCapture,
	ReviewRepository,
	ReviewViewId,
	VisibilityPolicyId,
	applyVisibilityPolicyToViews,
	evaluateReviewCapturePolicy,
	replaceViewVisibilityPolicy,
	subjectLocatorFromSelection,
	type ReviewAuthoringSession,
	type CaptureRunSummary,
	type ReviewSet
} from "@ue-shed/cameras";
import { EditorWorldControl, EditorWorldControlLive, EditorPlaySession } from "@ue-shed/engine";
import { recordObservatoryIpcReplacements } from "@ue-shed/observability";
import type {
	MapReviewApprovalResult,
	MapReviewApproveCandidateIntent,
	MapReviewAuthorFromSelectionIntent,
	MapReviewAuthoringPatchIntent,
	MapReviewAuthoringPreviewIntent,
	MapReviewAuthoringResult,
	MapReviewAuthoringSessionIntent,
	MapReviewCandidatePreviewResult,
	MapReviewCaptureIntent,
	MapReviewCaptureResult,
	MapReviewApplyVisibilityPolicyIntent,
	MapReviewReplaceVisibilityPolicyIntent,
	MapReviewResult,
	MapReviewRunView,
	MapReviewSetCreateIntent,
	MapReviewSetLibraryResult,
	MapReviewSetSelectIntent
} from "@ue-shed/cameras/review-contracts";
import {
	Observatory,
	StreamActorIndex,
	type ActorId,
	type WorldObservationSample,
	type WorldObservationState,
	type WorldScoutFocusResult,
	type WorldScoutRefreshRate,
	type WorldScoutResult,
	type WorldTransform
} from "@ue-shed/observatory";
import { AssetReader, type AssetReaderError } from "@ue-shed/unreal-assets";
import type { SavedWorld, SavedWorldMap, SavedWorldProgress } from "@ue-shed/protocol";
import { RemoteControlClient } from "@ue-shed/unreal-connection";
import {
	type Brand,
	Context,
	Effect,
	Fiber,
	Layer,
	Option,
	Queue,
	Ref,
	Result,
	Clock,
	Semaphore,
	Schema,
	Schedule,
	Stream
} from "effect";
import { basename, dirname, resolve } from "node:path";
import { LocalFiles } from "../adapters/local-files.js";
import { WorkbenchWindow } from "../adapters/electron-window.js";
import type { RendererWorldObservationEvent } from "../ipc-contracts.js";
import { WorkbenchConfiguration } from "../workbench-config.js";
import { WorkbenchProject } from "./project-workspace.js";
import { makeUnrealOperationCoordinator } from "./unreal-operation-coordinator.js";

const artifactReadConcurrency = 4;
/** Presentation cadence cap independent of producer sample rate (plan 019 Step 5). */
const maxWorldObservationPresentationHz = 60;
const worldObservationEventChannel = "map-review:world-observation";

function catalogKey(sample: WorldObservationSample): string {
	return `${sample.catalog.sessionId}:${sample.catalog.revision.toString()}`;
}

function sampleToWire(sample: WorldObservationSample) {
	return {
		catalog: sample.catalog,
		health: sample.health,
		lastSequence: sample.lastSequence.toString(),
		sampleWorldSeconds: sample.sampleWorldSeconds,
		transforms: [...sample.transforms.entries()].map(([streamIndex, transform]) => ({
			streamIndex,
			transform
		}))
	};
}

function stateToStatusEvent(
	state: WorldObservationState
): RendererWorldObservationEvent | undefined {
	switch (state.status) {
		case "connecting":
			return { kind: "connecting" };
		case "live":
			return { kind: "catalog", sample: sampleToWire(state.sample), status: "live" };
		case "stale":
			return {
				kind: "catalog",
				message: state.message,
				recovery: state.recovery,
				sample: sampleToWire(state.sample),
				status: "stale"
			};
		case "polling_fallback":
			return {
				kind: "polling_fallback",
				cadenceHz: state.cadenceHz,
				message: state.message,
				snapshot: state.snapshot
			};
		case "unavailable":
			return {
				kind: "unavailable",
				message: state.message,
				recovery: state.recovery,
				...(state.sample === undefined ? undefined : { sample: sampleToWire(state.sample) })
			};
	}
}

type PendingObservation =
	| { readonly tag: "status"; readonly event: RendererWorldObservationEvent }
	| {
			readonly tag: "transforms";
			readonly actorsChanged: number;
			readonly actorsSampled: number;
			readonly health: WorldObservationSample["health"];
			readonly message?: string;
			readonly producerMonotonicMs: number;
			readonly producerReplacements: number;
			readonly recovery?: string;
			readonly revision: string;
			readonly sequence: string;
			readonly sessionId: string;
			readonly status: "live" | "stale";
			readonly transforms: Map<number, WorldTransform>;
			readonly worldSeconds: number;
	  };

/**
 * Status/catalog events and transform deltas occupy independent presentation slots. A catalog
 * always includes a complete retained sample, so it invalidates obsolete deltas, but a pending
 * catalog must never be overwritten by the next sparse transform batch.
 */
interface PendingObservationSlots {
	readonly status: Option.Option<RendererWorldObservationEvent>;
	readonly transforms: Option.Option<Extract<PendingObservation, { readonly tag: "transforms" }>>;
}

const emptyPendingObservationSlots = (): PendingObservationSlots => ({
	status: Option.none(),
	transforms: Option.none()
});

function clampLivePreviewFps(fps: number): number {
	return Math.min(10, Math.max(1, Math.round(fps)));
}

function livePreviewPoseFingerprint(
	candidates: ReadonlyArray<{
		readonly approvedPose: {
			readonly fieldOfViewDegrees: number;
			readonly location: { readonly x: number; readonly y: number; readonly z: number };
			readonly rotation: { readonly pitch: number; readonly yaw: number };
		};
		readonly id: string;
	}>
): string {
	return candidates
		.map((candidate) =>
			[
				candidate.id,
				candidate.approvedPose.location.x.toFixed(2),
				candidate.approvedPose.location.y.toFixed(2),
				candidate.approvedPose.location.z.toFixed(2),
				candidate.approvedPose.rotation.pitch.toFixed(2),
				candidate.approvedPose.rotation.yaw.toFixed(2),
				candidate.approvedPose.fieldOfViewDegrees.toFixed(2)
			].join(":")
		)
		.join("|");
}

interface ReviewFailure {
	readonly error: { readonly message: string; readonly recovery: string };
	readonly status: "failed";
}

export class SavedWorldUnavailable extends Schema.TaggedError<
	SavedWorldUnavailable,
	Brand.Brand<"apps/workbench/src/main/services/map-review/SavedWorldUnavailable">
>()("SavedWorldUnavailable", {
	retrySafe: Schema.Boolean,
	nextStep: ErrorNextStep,
	code: Schema.Literal("saved_world_unavailable"),
	cause: Schema.optionalKey(Schema.Defect()),
	message: Schema.String,
	recovery: Schema.String
}) {}

export interface WorkbenchMapReviewApi {
	readonly editorWorld?: Effect.Effect<MapReviewEditorState>;
	readonly openMapInUnreal?: (mapPath: string) => Effect.Effect<MapReviewMapOpenResult>;
	readonly cameraWorkspace?: (
		request: CameraWorkspaceRequest
	) => Effect.Effect<CameraWorkspaceResult>;
	readonly resetLiveTarget?: Effect.Effect<void>;
	/** Lists configured saved maps; this deliberately never connects to Unreal. */
	readonly savedWorldMaps: Effect.Effect<readonly SavedWorldMap[], SavedWorldUnavailable>;
	/** Reads one configured saved map; this deliberately never connects to Unreal. */
	readonly savedWorld: (
		mapPath: string
	) => Effect.Effect<SavedWorld, AssetReaderError | SavedWorldUnavailable>;
	/** Latest native saved-world package progress; poll while `savedWorld` is in flight. */
	readonly savedWorldProgress: Effect.Effect<SavedWorldProgress>;
	readonly worldSnapshot: Effect.Effect<WorldScoutResult>;
	readonly subscribeWorldObservations: (cadenceHz: WorldScoutRefreshRate) => Effect.Effect<void>;
	readonly setWorldObservationRate: (
		cadenceHz: WorldScoutRefreshRate
	) => Effect.Effect<WorldScoutRefreshRate>;
	readonly unsubscribeWorldObservations: Effect.Effect<void>;
	readonly worldObservationPresentationReplacements: Effect.Effect<number>;
	readonly focusActor: (
		actorId: ActorId,
		bringToFront: boolean
	) => Effect.Effect<WorldScoutFocusResult>;
	readonly approveCandidate: (
		intent: MapReviewApproveCandidateIntent
	) => Effect.Effect<MapReviewApprovalResult>;
	readonly authorFromSelection: (
		intent: MapReviewAuthorFromSelectionIntent
	) => Effect.Effect<MapReviewAuthoringResult>;
	readonly authoringPatch: (
		intent: MapReviewAuthoringPatchIntent
	) => Effect.Effect<MapReviewAuthoringResult>;
	readonly authoringReframe: (
		intent: MapReviewAuthoringSessionIntent
	) => Effect.Effect<MapReviewAuthoringResult>;
	readonly authoringResume: (
		intent: MapReviewAuthoringSessionIntent | undefined
	) => Effect.Effect<MapReviewAuthoringResult>;
	readonly discardAuthoring: (
		intent: MapReviewAuthoringSessionIntent
	) => Effect.Effect<MapReviewAuthoringResult>;
	readonly approveAuthoring: (
		intent: MapReviewAuthoringSessionIntent
	) => Effect.Effect<MapReviewApprovalResult>;
	readonly capture: (intent: MapReviewCaptureIntent) => Effect.Effect<MapReviewCaptureResult>;
	readonly applyVisibilityPolicy: (
		intent: MapReviewApplyVisibilityPolicyIntent
	) => Effect.Effect<MapReviewResult>;
	readonly replaceVisibilityPolicy: (
		intent: MapReviewReplaceVisibilityPolicyIntent
	) => Effect.Effect<MapReviewResult>;
	readonly reviewSetLibrary: Effect.Effect<MapReviewSetLibraryResult>;
	readonly createReviewSet: (intent: MapReviewSetCreateIntent) => Effect.Effect<MapReviewResult>;
	readonly selectReviewSet: (intent: MapReviewSetSelectIntent) => Effect.Effect<MapReviewResult>;
	readonly load: Effect.Effect<MapReviewResult>;
	readonly previewCandidate: (
		candidateId: string
	) => Effect.Effect<MapReviewCandidatePreviewResult>;
	readonly previewAuthoringCandidate: (
		intent: MapReviewAuthoringPreviewIntent
	) => Effect.Effect<MapReviewCandidatePreviewResult>;
	readonly setLivePreviewFps: (fps: number) => Effect.Effect<number>;
}

export class WorkbenchMapReview extends Context.Service<
	WorkbenchMapReview,
	WorkbenchMapReviewApi
>()("@ue-shed/workbench/WorkbenchMapReview") {}

function mapReviewFailure(cause: {
	readonly message: string;
	readonly recovery?: string;
}): ReviewFailure {
	return {
		error: {
			message: cause.message,
			recovery:
				cause.recovery ??
				"Verify the Review Set, project directory, and local evidence store."
		},
		status: "failed"
	};
}

class ReviewSelectionError extends Schema.TaggedError<
	ReviewSelectionError,
	Brand.Brand<"apps/workbench/src/main/services/map-review/ReviewSelectionError">
>()("Workbench.ReviewSelectionError", ErrorGuidanceFields) {}

function mapReviewAuthoringFailure(cause: {
	readonly message: string;
	readonly recovery?: string;
}): ReviewFailure {
	return {
		error: {
			message: cause.message,
			recovery:
				cause.recovery ??
				"Verify the editor selection and Map Review authoring capability, then retry."
		},
		status: "failed"
	};
}

function authoringResult(
	session: ReviewAuthoringSession,
	recovery?: string
): MapReviewAuthoringResult {
	return {
		candidates: session.candidates.map((candidate) => {
			const realization = session.realizations.find(
				(item) => item.candidateId === candidate.id
			);
			return {
				diagnostics: [...candidate.diagnostics, ...(realization?.diagnostics ?? [])],
				displayName: candidate.displayName,
				id: candidate.id,
				pose: candidate.approvedPose,
				preset: candidate.recipe.preset,
				preview: { status: "pending" as const }
			};
		}),
		...(recovery === undefined ? undefined : { recovery }),
		selection: {
			actorPath: session.subject.actorPath,
			displayName: session.subject.displayName,
			mapPath: session.subject.mapPath
		},
		session,
		sessionId: session.id,
		status: "ready",
		viewId: session.viewId
	};
}

export const WorkbenchMapReviewLive = Layer.effect(
	WorkbenchMapReview,
	Effect.gen(function* () {
		const configuration = yield* WorkbenchConfiguration;
		const connection = yield* WorkbenchUnrealConnection;
		const editorHandoff = yield* WorkbenchEditorHandoff;
		const project = yield* WorkbenchProject;
		const assetReader = yield* AssetReader;
		const localFiles = yield* LocalFiles;
		const repository = yield* ReviewRepository;
		const capture = yield* ReviewCapture;
		const authoring = yield* ReviewAuthoring;
		const authoringSessions = yield* ReviewAuthoringSessions;
		const observatory = yield* Observatory;
		const editorSession = yield* EditorPlaySession;
		const cameraFeed = yield* CameraFeed;
		const remoteControl = yield* RemoteControlClient;
		const worldControl = yield* EditorWorldControl.pipe(
			Effect.provide(
				EditorWorldControlLive.pipe(
					Layer.provide(Layer.succeed(RemoteControlClient, remoteControl))
				)
			)
		);
		const window = yield* WorkbenchWindow;
		const layerScope = yield* Effect.scope;
		const coordinator = yield* makeUnrealOperationCoordinator;
		const cameraWorkspace = yield* WorkbenchCameraWorkspace;
		const openingMap = yield* Ref.make<string | undefined>(undefined);
		const lastWorldSnapshot = yield* Ref.make<
			Option.Option<{ endpoint: string; result: WorldScoutResult }>
		>(Option.none());
		const activeReviewSetPath = yield* Ref.make<
			Option.Option<{ readonly path: string; readonly projectRoot: string }>
		>(Option.none());
		type ProvisionedBindings = {
			readonly bindings: ReadonlyArray<{
				readonly cameraId: string;
				readonly candidateId: string;
				readonly index: number;
				readonly previewContext: "editor_live" | "play_live";
			}>;
			readonly poseFingerprint: string;
			readonly endpoint: string;
			readonly sessionId: string;
		};
		type ProvisionedSlot = { readonly revision: number } & (
			| { readonly _tag: "Empty" | "Provisioning" }
			| { readonly _tag: "Held"; readonly value: ProvisionedBindings }
		);
		const provisionedSlot = yield* Ref.make<ProvisionedSlot>({ _tag: "Empty", revision: 0 });
		const transitionProvisioned = (update: (state: ProvisionedSlot) => ProvisionedSlot) =>
			Ref.updateAndGet(provisionedSlot, update);
		const provisionedCameraBindings = Ref.get(provisionedSlot).pipe(
			Effect.map((state) =>
				state._tag === "Held"
					? Option.some(state.value)
					: Option.none<ProvisionedBindings>()
			)
		);

		const livePreviewFps = yield* Ref.make(5);
		const playActiveCache = yield* Ref.make<
			Option.Option<{
				readonly active: boolean;
				readonly checkedAtMs: number;
				readonly endpoint: string;
			}>
		>(Option.none());
		const liveEnsureGate = yield* Semaphore.make(1);

		const observationPresentationReplacements = yield* Ref.make(0);
		const lastObservationSample = yield* Ref.make<Option.Option<WorldObservationSample>>(
			Option.none()
		);
		const lastPresentedCatalogKey = yield* Ref.make<string | undefined>(undefined);
		const pendingObservation = yield* Ref.make<PendingObservationSlots>(
			emptyPendingObservationSlots()
		);
		const observationWake = yield* Queue.sliding<void>(1);
		const nextObservationPresentationAtMillis = yield* Ref.make(0);
		type ObservationSubscription = {
			readonly endpoint: string | undefined;
			readonly cadenceHz: WorldScoutRefreshRate | undefined;
			readonly subscribers: number;
		} & (
			| { readonly _tag: "Idle"; readonly fiber: undefined }
			| { readonly _tag: "Paused"; readonly fiber: Fiber.Fiber<void, never> | undefined }
			| { readonly _tag: "Streaming"; readonly fiber: Fiber.Fiber<void, never> }
		);
		const observationSubscription = yield* Ref.make<ObservationSubscription>({
			_tag: "Idle",
			endpoint: undefined,
			cadenceHz: undefined,
			fiber: undefined,
			subscribers: 0
		});
		const transitionObservation = (
			update: (state: ObservationSubscription) => ObservationSubscription
		) => Ref.update(observationSubscription, update);
		const setObservation = (state: ObservationSubscription) =>
			transitionObservation(() => state);

		yield* Effect.addFinalizer(() =>
			Effect.gen(function* () {
				const current = yield* Ref.get(observationSubscription);
				if (current.fiber !== undefined) yield* Fiber.interrupt(current.fiber);
				yield* setObservation({
					endpoint: undefined,
					cadenceHz: undefined,
					fiber: undefined,
					_tag: "Idle",
					subscribers: 0
				});
				yield* Ref.set(pendingObservation, emptyPendingObservationSlots());
				yield* Queue.shutdown(observationWake);
			})
		);

		const sendObservationEvent = Effect.fn("Workbench.WorkbenchMapReview.sendObservationEvent")(
			function* (event: RendererWorldObservationEvent) {
				yield* window.send(worldObservationEventChannel, event).pipe(
					Effect.matchEffect({
						onFailure: () => Effect.void,
						onSuccess: () => Effect.void
					})
				);
			}
		);

		const takePendingObservation = (): Effect.Effect<Option.Option<PendingObservation>> =>
			Ref.modify(pendingObservation, (current) => {
				if (Option.isSome(current.status)) {
					return [
						Option.some<PendingObservation>({
							tag: "status",
							event: current.status.value
						}),
						{ ...current, status: Option.none() }
					];
				}
				if (Option.isSome(current.transforms)) {
					return [
						Option.some<PendingObservation>(current.transforms.value),
						{ ...current, transforms: Option.none() }
					];
				}
				return [Option.none(), current];
			});

		const sendPendingObservation = Effect.fn(
			"Workbench.WorkbenchMapReview.sendPendingObservation"
		)(function* (pending: PendingObservation) {
			const now = yield* Clock.currentTimeMillis;
			const deadline = yield* Ref.get(nextObservationPresentationAtMillis);
			const scheduledAt = Math.max(now, deadline);
			const delayMs = scheduledAt - now;
			if (delayMs > 0) yield* Effect.sleep(delayMs);
			const event: RendererWorldObservationEvent =
				pending.tag === "status"
					? pending.event
					: {
							kind: "transforms",
							actorsChanged: pending.actorsChanged,
							actorsSampled: pending.actorsSampled,
							health: pending.health,
							producerMonotonicMs: pending.producerMonotonicMs,
							producerReplacements: pending.producerReplacements,
							revision: pending.revision,
							sequence: pending.sequence,
							sessionId: pending.sessionId,
							status: pending.status,
							transforms: [...pending.transforms.entries()].map(
								([streamIndex, transform]) => ({
									streamIndex: StreamActorIndex.make(streamIndex),
									transform
								})
							),
							worldSeconds: pending.worldSeconds,
							...(pending.message === undefined
								? undefined
								: { message: pending.message }),
							...(pending.recovery === undefined
								? undefined
								: { recovery: pending.recovery })
						};
			yield* sendObservationEvent(event);
			yield* Ref.set(
				nextObservationPresentationAtMillis,
				scheduledAt + 1_000 / maxWorldObservationPresentationHz
			);
		});

		const drainPendingObservations: Effect.Effect<void> = Effect.gen(function* () {
			while (true) {
				const next = yield* takePendingObservation();
				if (Option.isNone(next)) return;
				yield* sendPendingObservation(next.value);
			}
		});

		const observationDrainWorker: Effect.Effect<void> = Effect.gen(function* () {
			while (true) {
				yield* Queue.take(observationWake);
				yield* drainPendingObservations;
			}
		});

		yield* observationDrainWorker.pipe(Effect.forkScoped);

		const queueStatusEvent = (event: RendererWorldObservationEvent) =>
			Ref.set(pendingObservation, {
				status: Option.some(event),
				transforms: Option.none()
			}).pipe(Effect.andThen(Queue.offer(observationWake, undefined)), Effect.asVoid);

		const ingestObservationState = Effect.fn(
			"Workbench.WorkbenchMapReview.ingestObservationState"
		)(function* (state: WorldObservationState) {
			if (state.status === "live" || state.status === "stale") {
				yield* Ref.set(lastObservationSample, Option.some(state.sample));
				yield* Ref.set(lastPresentedCatalogKey, catalogKey(state.sample));
			} else {
				yield* Ref.set(lastPresentedCatalogKey, undefined);
				if (state.status === "unavailable" && state.sample !== undefined) {
					yield* Ref.set(lastObservationSample, Option.some(state.sample));
				}
			}
			const event = stateToStatusEvent(state);
			if (event !== undefined) yield* queueStatusEvent(event);
		});

		/**
		 * Diff consecutive live samples so IPC carries only changed transforms. Catalog
		 * metadata is never resent on ordinary transform ticks.
		 */
		const ingestObservationStateWithDiff = Effect.fn(
			"Workbench.WorkbenchMapReview.ingestObservationStateWithDiff"
		)(function* (state: WorldObservationState, previous: WorldObservationState | undefined) {
			if (state.status !== "live" && state.status !== "stale") {
				yield* ingestObservationState(state);
				return;
			}
			const key = catalogKey(state.sample);
			const presentedKey = yield* Ref.get(lastPresentedCatalogKey);
			if (presentedKey !== key) {
				yield* ingestObservationState(state);
				return;
			}
			yield* Ref.set(lastObservationSample, Option.some(state.sample));
			const priorTransforms =
				previous !== undefined &&
				(previous.status === "live" || previous.status === "stale") &&
				catalogKey(previous.sample) === key
					? previous.sample.transforms
					: undefined;
			const changed = new Map<number, WorldTransform>();
			for (const [index, transform] of state.sample.transforms) {
				const prior = priorTransforms?.get(index);
				if (
					prior === undefined ||
					prior.location.x !== transform.location.x ||
					prior.location.y !== transform.location.y ||
					prior.location.z !== transform.location.z ||
					prior.rotation.x !== transform.rotation.x ||
					prior.rotation.y !== transform.rotation.y ||
					prior.rotation.z !== transform.rotation.z
				) {
					changed.set(index, transform);
				}
			}
			const hadPending = yield* Ref.modify(pendingObservation, (current) => {
				const transforms = new Map<number, WorldTransform>();
				if (Option.isSome(current.transforms)) {
					for (const [index, transform] of current.transforms.value.transforms) {
						transforms.set(index, transform);
					}
				}
				for (const [index, transform] of changed) transforms.set(index, transform);
				const next: PendingObservation = {
					tag: "transforms",
					actorsChanged: changed.size,
					actorsSampled: state.sample.catalog.entries.length,
					health: state.sample.health,
					producerMonotonicMs: state.sample.sampleWorldSeconds,
					producerReplacements: state.sample.health.producerReplacements,
					revision: state.sample.catalog.revision.toString(),
					sequence: state.sample.lastSequence.toString(),
					sessionId: state.sample.catalog.sessionId,
					status: state.status,
					transforms,
					worldSeconds: state.sample.sampleWorldSeconds,
					...(state.status === "stale"
						? { message: state.message, recovery: state.recovery }
						: undefined)
				};
				return [
					Option.isSome(current.transforms),
					{ ...current, transforms: Option.some(next) }
				];
			});
			if (hadPending) {
				yield* Ref.update(observationPresentationReplacements, (count) => count + 1);
				yield* recordObservatoryIpcReplacements(1);
			}
			yield* Queue.offer(observationWake, undefined);
		});

		const observationGate = yield* Semaphore.make(1);
		const stopObservationFiber = Effect.fn("Workbench.WorkbenchMapReview.stopObservationFiber")(
			function* () {
				const current = yield* Ref.get(observationSubscription);
				if (current.fiber !== undefined) yield* Fiber.interrupt(current.fiber);
				yield* transitionObservation((subscription) =>
					subscription.fiber !== current.fiber
						? subscription
						: {
								...subscription,
								_tag: subscription._tag === "Paused" ? "Paused" : "Idle",
								fiber: undefined
							}
				);
			}
		);

		const startObservationFiber = Effect.fn(
			"Workbench.WorkbenchMapReview.startObservationFiber"
		)(function* (cadenceHz: WorldScoutRefreshRate, selectedEndpoint?: string) {
			const endpoint = selectedEndpoint ?? (yield* connection.endpoint);

			yield* stopObservationFiber();
			if ((yield* Ref.get(observationSubscription))._tag === "Paused") return;
			let previous: WorldObservationState | undefined;
			const fiber: Fiber.Fiber<void, never> = yield* observatory
				.observe(endpoint, { cadenceHz })
				.pipe(
					Stream.runForEach((state) =>
						Effect.gen(function* () {
							yield* ingestObservationStateWithDiff(state, previous);
							previous = state;
						})
					),
					Effect.catchTag(
						["ActorObservationSessionError", "ActorObservationRecoveryExhaustedError"],
						() =>
							Effect.gen(function* () {
								const sample = yield* Ref.get(lastObservationSample);
								yield* queueStatusEvent({
									kind: "unavailable",
									message: "World observation stopped unexpectedly.",
									recovery:
										"Unsubscribe and subscribe again, or use Connect world for a snapshot.",
									...(Option.isSome(sample)
										? { sample: sampleToWire(sample.value) }
										: undefined)
								});
							})
					),
					Effect.ensuring(
						transitionObservation((subscription) =>
							subscription.fiber === fiber
								? {
										...subscription,
										_tag: subscription._tag === "Paused" ? "Paused" : "Idle",
										fiber: undefined
									}
								: subscription
						)
					),
					Effect.forkIn(layerScope, { startImmediately: false })
				);
			yield* transitionObservation((subscription) =>
				subscription._tag === "Paused"
					? subscription
					: { ...subscription, _tag: "Streaming", cadenceHz, fiber }
			);
			if ((yield* Ref.get(observationSubscription)).fiber !== fiber)
				yield* Fiber.interrupt(fiber);
		}, observationGate.withPermits(1));

		const pauseObservationForExclusive = Effect.fn(
			"Workbench.WorkbenchMapReview.pauseObservationForExclusive"
		)(function* () {
			yield* transitionObservation((subscription) => ({
				...subscription,
				_tag: "Paused"
			}));
			yield* stopObservationFiber().pipe(observationGate.withPermits(1));
			const sample = yield* Ref.get(lastObservationSample);
			if (Option.isSome(sample)) {
				yield* Ref.set(lastPresentedCatalogKey, undefined);
				yield* queueStatusEvent({
					kind: "catalog",
					message: "Unreal is busy with a selected preview or durable capture.",
					recovery: "Live world observation will resume automatically.",
					sample: sampleToWire(sample.value),
					status: "stale"
				});
			}
		});

		const resumeObservationAfterExclusive = Effect.fn(
			"Workbench.WorkbenchMapReview.resumeObservationAfterExclusive"
		)(function* () {
			const current = yield* Ref.get(observationSubscription);
			yield* transitionObservation((subscription) => ({
				...subscription,
				_tag: "Idle",
				fiber: undefined
			}));
			if (current.subscribers <= 0 || current.cadenceHz === undefined) return;
			yield* Ref.set(lastPresentedCatalogKey, undefined);
			yield* startObservationFiber(current.cadenceHz, current.endpoint);
		});

		const withObservationPause = <A, E, R>(
			effect: Effect.Effect<A, E, R>
		): Effect.Effect<A, E, R> =>
			pauseObservationForExclusive().pipe(
				Effect.andThen(effect),
				Effect.ensuring(resumeObservationAfterExclusive())
			);

		const runExclusive = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
			coordinator.exclusive(withObservationPause(effect));

		const subscribeWorldObservations = Effect.fn(
			"Workbench.WorkbenchMapReview.subscribeWorldObservations"
		)(function* (cadenceHz: WorldScoutRefreshRate) {
			const endpoint = yield* connection.endpoint;
			const current = yield* Ref.get(observationSubscription);
			const subscribers = current.subscribers + 1;
			yield* setObservation({
				...current,
				endpoint,
				cadenceHz,
				subscribers
			});
			if (current._tag === "Paused") return;
			if (
				subscribers === 1 ||
				current.cadenceHz !== cadenceHz ||
				current.fiber === undefined
			) {
				yield* startObservationFiber(cadenceHz);
			}
		});

		const unsubscribeWorldObservations = Effect.gen(function* () {
			const current = yield* Ref.get(observationSubscription);
			const subscribers = Math.max(0, current.subscribers - 1);
			yield* setObservation({
				...current,
				subscribers
			});
			if (subscribers === 0) {
				yield* stopObservationFiber().pipe(observationGate.withPermits(1));
				yield* Ref.set(pendingObservation, emptyPendingObservationSlots());
				yield* Ref.set(lastPresentedCatalogKey, undefined);
			}
		}).pipe(Effect.withSpan("Workbench.WorkbenchMapReview.unsubscribeWorldObservations"));

		const setWorldObservationRate = Effect.fn(
			"Workbench.WorkbenchMapReview.setWorldObservationRate"
		)(function* (cadenceHz: WorldScoutRefreshRate) {
			const endpoint = yield* connection.endpoint;

			const current = yield* Ref.get(observationSubscription);
			if (current.subscribers <= 0 || current.cadenceHz === undefined) return cadenceHz;
			const updated = yield* coordinator
				.poll(observatory.setObservationCadence(endpoint, cadenceHz))
				.pipe(Effect.catchTag("ObservatoryConnectionError", () => Effect.succeedNone));
			if (Option.isNone(updated)) return current.cadenceHz;
			yield* transitionObservation((subscription) => ({
				...subscription,
				cadenceHz: updated.value
			}));
			return updated.value;
		});

		const worldObservationPresentationReplacements = Ref.get(
			observationPresentationReplacements
		).pipe(
			Effect.withSpan("Workbench.WorkbenchMapReview.worldObservationPresentationReplacements")
		);

		const invalidateProvisionedCameras = Effect.fn(
			"Workbench.WorkbenchMapReview.invalidateProvisionedCameras"
		)(function* () {
			const previous = yield* Ref.get(provisionedSlot);
			yield* transitionProvisioned((state) => ({
				_tag: "Empty",
				revision: state.revision + 1
			}));
			if (previous._tag === "Empty") return;
			const endpoint = yield* connection.endpoint;

			yield* clearProvisionedCameras(endpoint).pipe(
				Effect.provideService(RemoteControlClient, remoteControl),
				Effect.ignore
			);
		});

		const applyProvisionedCameraSchedule = Effect.fn(
			"Workbench.WorkbenchMapReview.applyProvisionedCameraSchedule"
		)(function* (cameraCount: number, fps: number) {
			const endpoint = yield* connection.endpoint;

			const clamped = clampLivePreviewFps(fps);
			yield* Ref.set(livePreviewFps, clamped);
			if (cameraCount <= 0) return clamped;
			yield* configureCameras(endpoint, {
				activeCameraCount: cameraCount,
				backgroundFps: clamped,
				captureBudgetPerTick: Math.min(8, cameraCount),
				focusedCameraIndex: 0,
				focusedFps: clamped,
				paused: false,
				pipelineMode: "full_pipeline",
				renderProfile: "observation",
				resolution: "320x180",
				viewMode: "posed"
			}).pipe(Effect.provideService(RemoteControlClient, remoteControl));
			return clamped;
		});

		const setLivePreviewFps = Effect.fn("Workbench.WorkbenchMapReview.setLivePreviewFps")(
			function* (fps: number) {
				const endpoint = yield* connection.endpoint;
				const bindings = yield* provisionedCameraBindings;
				const cameraCount =
					Option.isSome(bindings) && bindings.value.endpoint === endpoint
						? bindings.value.bindings.length
						: 0;
				return yield* applyProvisionedCameraSchedule(cameraCount, fps).pipe(
					Effect.catchTag("CameraControlError", (cause) =>
						Effect.gen(function* () {
							const clamped = clampLivePreviewFps(fps);
							yield* Ref.set(livePreviewFps, clamped);
							yield* Effect.logWarning(
								`Live preview FPS stored as ${clamped}; schedule update failed: ${String(cause)}`
							);
							return clamped;
						})
					)
				);
			}
		);

		const resolveReviewProject = Effect.fn("Workbench.WorkbenchMapReview.resolveReviewProject")(
			function* () {
				const selected = yield* project.current;
				if (selected.status === "ready") {
					return { projectRoot: selected.project.projectRoot };
				}
				return configuration.review.status === "not_configured"
					? undefined
					: { projectRoot: configuration.review.projectRoot };
			}
		);
		const selectedReviewSetPath = Effect.fn(
			"Workbench.WorkbenchMapReview.selectedReviewSetPath"
		)(function* () {
			const reviewProject = yield* resolveReviewProject();
			const active = yield* Ref.get(activeReviewSetPath);
			if (
				reviewProject !== undefined &&
				Option.isSome(active) &&
				active.value.projectRoot === reviewProject.projectRoot
			) {
				return active.value.path;
			}
			if (
				configuration.review.status === "configured" &&
				reviewProject?.projectRoot === configuration.review.projectRoot
			)
				return configuration.review.reviewSetPath;
			return undefined;
		});

		const worldSnapshot = Effect.gen(function* () {
			const endpoint = yield* connection.endpoint;

			const result = yield* coordinator.poll(
				observatory.snapshot(endpoint).pipe(
					Effect.map((snapshot) => ({ snapshot, status: "ready" as const })),
					Effect.catchTag("ObservatoryConnectionError", (cause) =>
						Effect.succeed({
							message: cause.message,
							recovery: cause.recovery,
							status: "unavailable" as const
						})
					)
				)
			);
			if (Option.isSome(result)) {
				if (result.value.status === "ready") {
					yield* Ref.set(
						lastWorldSnapshot,
						Option.some({ endpoint, result: result.value })
					);
				}
				return result.value;
			}
			return Option.getOrElse(
				(yield* Ref.get(lastWorldSnapshot)).pipe(
					Option.filter((cached) => cached.endpoint === endpoint),
					Option.map((cached) => cached.result)
				),
				() => ({
					message: "Unreal is busy with a selected preview or durable capture.",
					recovery: "Live world scouting will resume automatically.",
					status: "unavailable" as const
				})
			);
		}).pipe(Effect.withSpan("Workbench.WorkbenchMapReview.worldSnapshot"));

		const resolveSavedProject = Effect.fn("Workbench.WorkbenchMapReview.resolveSavedProject")(
			function* () {
				return yield* project.savedProject;
			},
			Effect.mapError(
				(error) =>
					new SavedWorldUnavailable({
						cause: error,
						retrySafe: false,
						nextStep: "escalate",
						code: "saved_world_unavailable",
						message: error.message,
						recovery: error.recovery
					})
			)
		);

		const matchingEditorWorld = Effect.fn("Workbench.MapReview.matchingEditorWorld")(function* (
			endpoint: string,
			projectRoot: string
		) {
			const world = yield* worldControl.snapshot(endpoint);
			const normalize = (path: string) => {
				const normalized = resolve(path);
				return process.platform === "win32" ? normalized.toLowerCase() : normalized;
			};
			if (!world.projectRoot || normalize(world.projectRoot) !== normalize(projectRoot))
				return yield* new SavedWorldUnavailable({
					retrySafe: false,
					nextStep: "escalate",
					code: "saved_world_unavailable",
					message: world.projectRoot
						? "The connected Unreal editor belongs to a different project."
						: "The editor cannot confirm its project identity.",
					recovery:
						"Connect the selected project's editor with an updated UE Shed Core plugin."
				});
			return world;
		});

		const savedWorldMaps = Effect.gen(function* () {
			const resolved = yield* resolveSavedProject();
			return resolved.maps;
		}).pipe(Effect.withSpan("Workbench.WorkbenchMapReview.savedWorldMaps"));

		const savedWorld = Effect.fn("Workbench.WorkbenchMapReview.savedWorld")(function* (
			mapPath: string
		) {
			const resolved = yield* resolveSavedProject();
			if (!resolved.maps.some((map) => map.mapPath === mapPath)) {
				return yield* new SavedWorldUnavailable({
					retrySafe: false,
					nextStep: "escalate",
					code: "saved_world_unavailable",
					message: `Saved map ${mapPath} is not configured for offline review.`,
					recovery: "Choose one of the configured maps, then retry."
				});
			}
			return yield* assetReader.readSavedWorld({
				concurrency: 8,
				mapPath,
				projectRoot: resolved.projectRoot
			});
		});

		const savedWorldProgress = Effect.suspend(() => assetReader.savedWorldProgress).pipe(
			Effect.withSpan("Workbench.WorkbenchMapReview.savedWorldProgress")
		);

		const focusActor = Effect.fn("Workbench.WorkbenchMapReview.focusActor")(function* (
			actorId: ActorId,
			bringToFront: boolean
		) {
			const endpoint = yield* connection.endpoint;

			const focused = yield* coordinator.poll(
				observatory.focus(endpoint, actorId, bringToFront).pipe(
					Effect.catchTag("ObservatoryConnectionError", (cause) =>
						Effect.succeed({
							actorId,
							message: cause.message,
							recovery: cause.recovery,
							status: "failed" as const
						})
					)
				)
			);
			return Option.getOrElse(focused, () => ({
				actorId,
				message: "Unreal is busy with an exclusive capture or authoring operation.",
				recovery: "Wait for that operation to finish, then focus the actor again.",
				status: "failed" as const
			}));
		});

		const buildRunView = Effect.fn("Workbench.WorkbenchMapReview.buildRunView")(function* (
			summary: CaptureRunSummary,
			reviewSet: ReviewSet
		) {
			const run = yield* repository.loadRun(summary.path);
			const captures = yield* Effect.forEach(
				run.results.filter((result) => result.status === "captured"),
				(captured) =>
					Effect.gen(function* () {
						const view = reviewSet.views.find(
							(candidate) => candidate.id === captured.viewId
						);
						const artifacts = yield* Effect.forEach(
							captured.artifacts,
							(artifact) =>
								localFiles
									.readFileWithin(dirname(summary.path), artifact.relativePath)
									.pipe(
										Effect.map((bytes) => ({
											bytes,
											height: artifact.height,
											variant: artifact.variant,
											width: artifact.width
										}))
									),
							{ concurrency: 2 }
						);
						return {
							artifacts,
							cause: run.invocation.cause,
							clearCompanion: captured.clearCompanion,
							viewId: captured.viewId,
							viewName: view?.displayName ?? captured.viewId,
							viewRevision: captured.viewRevision,
							visibility: captured.visibility,
							...(captured.visibilityOverrides === undefined
								? undefined
								: { visibilityOverrides: captured.visibilityOverrides }),
							...(captured.visibilityPolicy === undefined
								? undefined
								: { visibilityPolicy: captured.visibilityPolicy })
						};
					}),
				{ concurrency: 2 }
			);
			const firstCapture = captures[0];
			const pure =
				firstCapture?.artifacts.find((artifact) => artifact.variant === "authored") ??
				firstCapture?.artifacts.find((artifact) => artifact.variant === "pure");
			return {
				...summary,
				...(firstCapture === undefined ? undefined : { capture: firstCapture }),
				captures,
				failures: run.results
					.filter((result) => result.status === "failed")
					.map((result) => ({
						message: result.message,
						viewId: result.viewId,
						viewRevision: result.viewRevision
					})),
				...(pure === undefined || firstCapture === undefined
					? undefined
					: {
							preview: {
								bytes: pure.bytes,
								height: pure.height,
								viewName: firstCapture.viewName,
								width: pure.width
							}
						})
			} satisfies MapReviewRunView;
		});

		const availableReviewSets = Effect.fn("Workbench.WorkbenchMapReview.availableReviewSets")(
			function* (projectRoot: string) {
				const discovered = [...(yield* repository.listSets(projectRoot))];
				const configuredPath =
					configuration.review.status === "configured" &&
					configuration.review.projectRoot === projectRoot
						? configuration.review.reviewSetPath
						: undefined;
				if (
					configuredPath !== undefined &&
					!discovered.some((reviewSet) => reviewSet.path === configuredPath)
				) {
					const reviewSet = yield* repository.loadSet(configuredPath);
					discovered.push({
						displayName: reviewSet.displayName,
						id: reviewSet.id,
						mapPath: reviewSet.project.mapPath,
						path: configuredPath,
						viewCount: reviewSet.views.length
					});
				}
				const ids = new Set<string>();
				const duplicate = discovered.find((reviewSet) => {
					if (ids.has(reviewSet.id)) return true;
					ids.add(reviewSet.id);
					return false;
				});
				if (duplicate !== undefined) {
					return yield* new ReviewSelectionError({
						message: `Review Set ID ${duplicate.id} is used by more than one document.`,
						recovery: "Give every Review Set a unique ID, then reopen the set library.",
						retrySafe: true,
						nextStep: "fix_input"
					});
				}
				return discovered.toSorted(
					(left, right) =>
						left.mapPath.localeCompare(right.mapPath) ||
						left.displayName.localeCompare(right.displayName)
				);
			}
		);

		const reviewSetLibrary = Effect.gen(function* () {
			const reviewProject = yield* resolveReviewProject();
			if (reviewProject === undefined) return { status: "not_configured" as const };
			return yield* Effect.gen(function* () {
				const sets = yield* availableReviewSets(reviewProject.projectRoot);
				const selectedPath = yield* selectedReviewSetPath();
				const activeReviewSetId = sets.find(
					(reviewSet) => reviewSet.path === selectedPath
				)?.id;
				return {
					...(activeReviewSetId === undefined ? undefined : { activeReviewSetId }),
					sets: sets.map(({ path: _path, ...reviewSet }) => reviewSet),
					status: "ready" as const
				};
			}).pipe(
				Effect.catchTag(["Workbench.ReviewSelectionError", "ReviewStorageError"], (cause) =>
					Effect.succeed(mapReviewFailure(cause))
				)
			);
		}).pipe(Effect.withSpan("Workbench.WorkbenchMapReview.reviewSetLibrary"));

		const load = Effect.gen(function* () {
			const reviewProject = yield* resolveReviewProject();
			if (reviewProject === undefined) return { status: "not_configured" as const };
			const { projectRoot } = reviewProject;
			const reviewSetPath = yield* selectedReviewSetPath();
			if (reviewSetPath === undefined) return { status: "setup_required" as const };
			return yield* Effect.gen(function* () {
				const reviewSet = yield* repository.loadSet(reviewSetPath);
				const views = yield* Effect.forEach(reviewSet.views, (view) => {
					const profile = reviewSet.captureProfiles.find(
						(candidate) => candidate.id === view.captureProfileId
					);
					const visibilityPolicy = reviewSet.visibilityPolicies?.find(
						(candidate) => candidate.id === view.visibilityPolicyId
					);
					return profile
						? Effect.succeed({
								...(view.target.kind === "actor"
									? {
											actorPath:
												view.target.subject.kind === "actor_path"
													? view.target.subject.actorPath
													: view.target.subject.lastKnownActorPath
										}
									: undefined),
								captureProfileId: profile.id,
								renderPolicy: profile.renderPolicy ?? legacyReviewRenderPolicy,
								displayName: view.displayName,
								id: view.id,
								revision: view.revision,
								resolution: profile.resolution,
								subjectLabel:
									view.target.kind === "actor"
										? (view.target.subject.diagnosticLabel ?? view.displayName)
										: view.displayName,
								viewpoint: view.viewpoint.kind,
								...(view.visibilityOverrides === undefined
									? undefined
									: { visibilityOverrides: view.visibilityOverrides }),
								...(visibilityPolicy === undefined
									? undefined
									: { visibilityPolicy })
							})
						: Effect.fail(
								new ReviewSelectionError({
									message: `Review View ${view.id} references missing profile ${view.captureProfileId}.`,
									recovery:
										"Verify the Review Set, project directory, and local evidence store.",
									retrySafe: true,
									nextStep: "fix_input"
								})
							);
				});
				const summaries = (yield* repository.listRuns(projectRoot)).filter(
					(summary) => summary.reviewSetId === reviewSet.id
				);
				const runs = yield* Effect.forEach(
					summaries,
					(summary) => buildRunView(summary, reviewSet),
					{ concurrency: artifactReadConcurrency }
				);
				return {
					reviewSet: {
						displayName: reviewSet.displayName,
						id: reviewSet.id,
						mapPath: reviewSet.project.mapPath,
						viewCount: reviewSet.views.length,
						views
					},
					runs,
					status: "ready" as const
				};
			}).pipe(
				Effect.catchTag(
					[
						"Workbench.ReviewSelectionError",
						"ReviewStorageError",
						"Workbench.LocalFilesError"
					],
					(cause) => Effect.succeed(mapReviewFailure(cause))
				)
			);
		}).pipe(Effect.withSpan("Workbench.WorkbenchMapReview.load"));

		const selectReviewSet = Effect.fn("Workbench.WorkbenchMapReview.selectReviewSet")(
			function* (intent: MapReviewSetSelectIntent) {
				const reviewProject = yield* resolveReviewProject();
				if (reviewProject === undefined) return { status: "not_configured" as const };
				return yield* Effect.gen(function* () {
					const sets = yield* availableReviewSets(reviewProject.projectRoot);
					const selected = sets.find((reviewSet) => reviewSet.id === intent.reviewSetId);
					if (selected === undefined) {
						return mapReviewFailure({
							message: `Review Set ${intent.reviewSetId} was not found.`,
							recovery: "Reopen the Review Set library and choose an available set."
						});
					}
					yield* invalidateProvisionedCameras();
					yield* Ref.set(
						activeReviewSetPath,
						Option.some({ path: selected.path, projectRoot: reviewProject.projectRoot })
					);
					return yield* load;
				}).pipe(
					Effect.catchTag(
						["Workbench.ReviewSelectionError", "ReviewStorageError"],
						(cause) => Effect.succeed(mapReviewFailure(cause))
					)
				);
			}
		);

		const createReviewSet = Effect.fn("Workbench.WorkbenchMapReview.createReviewSet")(
			function* (intent: MapReviewSetCreateIntent) {
				const reviewProject = yield* resolveReviewProject();
				if (reviewProject === undefined) return { status: "not_configured" as const };
				const templatePath = yield* selectedReviewSetPath();
				if (templatePath === undefined) {
					return mapReviewFailure({
						message: "Open a Review Set before creating another one.",
						recovery: "Choose an existing set or keep the first View for this map."
					});
				}
				return yield* Effect.gen(function* () {
					const created = yield* createReviewSetFromTemplate({
						displayName: intent.displayName,
						projectRoot: reviewProject.projectRoot,
						templatePath
					}).pipe(Effect.provideService(ReviewRepository, repository));
					yield* invalidateProvisionedCameras();
					yield* Ref.set(
						activeReviewSetPath,
						Option.some({ path: created.path, projectRoot: reviewProject.projectRoot })
					);
					return yield* load;
				}).pipe(
					Effect.catchTag("ReviewStorageError", (cause) =>
						Effect.succeed(mapReviewFailure(cause))
					)
				);
			}
		);

		const replaceVisibilityPolicy = Effect.fn(
			"Workbench.WorkbenchMapReview.replaceVisibilityPolicy"
		)(function* (intent: MapReviewReplaceVisibilityPolicyIntent) {
			const reviewSetPath = yield* selectedReviewSetPath();
			if (reviewSetPath === undefined) return { status: "not_configured" as const };
			return yield* Effect.gen(function* () {
				const reviewSet = yield* repository.loadSet(reviewSetPath);
				const updated = yield* replaceViewVisibilityPolicy({
					policy: intent.policy,
					reviewSet,
					viewId: ReviewViewId.make(intent.viewId),
					...(intent.visibilityOverrides === undefined
						? undefined
						: { visibilityOverrides: intent.visibilityOverrides })
				});
				yield* repository.saveSet({ path: reviewSetPath, reviewSet: updated });
				return yield* load;
			}).pipe(
				Effect.catchTag(["ReviewStorageError", "ReviewVisibilityPolicyError"], (cause) =>
					Effect.succeed(mapReviewFailure(cause))
				)
			);
		});

		const applyVisibilityPolicy = Effect.fn(
			"Workbench.WorkbenchMapReview.applyVisibilityPolicy"
		)(function* (intent: MapReviewApplyVisibilityPolicyIntent) {
			const reviewSetPath = yield* selectedReviewSetPath();
			if (reviewSetPath === undefined) return { status: "not_configured" as const };
			return yield* Effect.gen(function* () {
				const reviewSet = yield* repository.loadSet(reviewSetPath);
				const updated = yield* applyVisibilityPolicyToViews({
					policyId: VisibilityPolicyId.make(intent.policyId),
					reviewSet,
					viewIds: intent.viewIds.map((viewId) => ReviewViewId.make(viewId))
				});
				yield* repository.saveSet({ path: reviewSetPath, reviewSet: updated });
				return yield* load;
			}).pipe(
				Effect.catchTag(["ReviewStorageError", "ReviewVisibilityPolicyError"], (cause) =>
					Effect.succeed(mapReviewFailure(cause))
				)
			);
		});

		const captureAndReload = Effect.fn("Workbench.WorkbenchMapReview.capture")(function* (
			intent: MapReviewCaptureIntent
		) {
			const endpoint = yield* connection.endpoint;

			const reviewProject = yield* resolveReviewProject();
			if (reviewProject === undefined) return { status: "not_configured" as const };
			const reviewSetPath = yield* selectedReviewSetPath();
			if (reviewSetPath === undefined) return { status: "not_configured" as const };
			return yield* runExclusive(
				Effect.gen(function* () {
					const session = yield* editorSession.status(endpoint).pipe(Effect.option);
					if (Option.isNone(session)) {
						return {
							policy: {
								code: "play_session_unavailable" as const,
								message:
									"Workbench could not verify the Unreal Editor play-session state.",
								recovery:
									"Confirm UEShedCoreEditor and Remote Control are available, then retry."
							},
							status: "blocked" as const
						};
					}
					const policy = evaluateReviewCapturePolicy(session.value.state);
					if (policy.status === "blocked") {
						const { status: _status, ...block } = policy;
						return { policy: block, status: "blocked" as const };
					}
					const { projectRoot } = reviewProject;
					yield* cameraWorkspace.close;
					return yield* capture
						.captureSet({
							...(intent.renderer === undefined
								? undefined
								: { renderer: intent.renderer }),
							endpoint: endpoint,
							projectRoot,
							reviewSetPath,
							viewIds: intent.viewIds.map((viewId) => ReviewViewId.make(viewId))
						})
						.pipe(
							Effect.flatMap((run) =>
								load.pipe(
									Effect.map((review): MapReviewCaptureResult => {
										if (review.status === "setup_required") {
											return { status: "not_configured" as const };
										}
										if (review.status !== "ready") return review;
										const failedViews = run.results.filter(
											(result) => result.status === "failed"
										).length;
										return {
											job: {
												completedAt: run.completedAt,
												context: "editor",
												failedViews,
												jobId: run.id,
												progress: {
													completedViews: run.results.length,
													totalViews: intent.viewIds.length
												},
												runId: run.id,
												status: "completed",
												successfulViews: run.results.length - failedViews,
												viewIds: intent.viewIds
											},
											review,
											status: "completed"
										};
									})
								)
							),
							Effect.catchTag(
								["ReviewStorageError", "ReviewCaptureRunError"],
								(cause) => Effect.succeed(mapReviewFailure(cause))
							)
						);
				})
			).pipe(
				Effect.catchTag(
					["CameraBridgeError", "ProvisionedCameraError", "CameraWorkspaceError"],
					(cause) => Effect.succeed(mapReviewFailure(cause))
				)
			);
		});

		const authorFromSelection = Effect.fn("Workbench.WorkbenchMapReview.authorFromSelection")(
			function* (intent: MapReviewAuthorFromSelectionIntent) {
				const endpoint = yield* connection.endpoint;

				const reviewProject = yield* resolveReviewProject();
				if (reviewProject === undefined) {
					return mapReviewAuthoringFailure({
						message: "No review project is configured."
					});
				}
				const { projectRoot } = reviewProject;
				return yield* runExclusive(
					Effect.gen(function* () {
						yield* invalidateProvisionedCameras();
						const selection = yield* authoring.inspectSelection(endpoint);
						if (selection.status === "failed") {
							return {
								error: { message: selection.message, recovery: selection.recovery },
								status: "failed" as const
							};
						}
						if (
							intent.reviewSetMode === "selection_map" &&
							intent.destination.kind === "revise_view"
						) {
							return mapReviewAuthoringFailure({
								message:
									"A Review View can only be revised in its existing Review Set.",
								recovery: "Open that Review Set, then revise the View again."
							});
						}
						const reviewSetPath =
							intent.reviewSetMode === "selection_map"
								? undefined
								: yield* selectedReviewSetPath();
						if (reviewSetPath !== undefined) {
							const reviewSet = yield* repository.loadSet(reviewSetPath);
							if (reviewSet.project.mapPath !== selection.mapPath) {
								const matchingSets = (yield* availableReviewSets(
									projectRoot
								)).filter((candidate) => candidate.mapPath === selection.mapPath);
								const matchingReviewSet =
									matchingSets.length === 1 ? matchingSets[0] : undefined;
								return {
									...(matchingReviewSet === undefined
										? undefined
										: {
												matchingReviewSet: {
													displayName: matchingReviewSet.displayName,
													id: matchingReviewSet.id,
													mapPath: matchingReviewSet.mapPath,
													viewCount: matchingReviewSet.viewCount
												}
											}),
									recovery:
										intent.destination.kind === "revise_view"
											? "Open the Review Set that owns this map, then choose a View to revise."
											: "Open a Review Set for the selected map, or start its first map-scoped set.",
									reviewSet: {
										displayName: reviewSet.displayName,
										id: reviewSet.id,
										mapPath: reviewSet.project.mapPath,
										viewCount: reviewSet.views.length
									},
									selection: {
										actorPath: selection.actorPath,
										displayName: selection.displayName,
										mapPath: selection.mapPath
									},
									status: "map_mismatch" as const
								};
							}
						}
						const candidates = generateFramingCandidates(selection);
						const session = yield* authoringSessions.start({
							candidates,
							destination:
								intent.destination.kind === "append_view"
									? intent.destination
									: {
											kind: "revise_view",
											viewId: ReviewViewId.make(intent.destination.viewId)
										},
							projectRoot,
							...(reviewSetPath === undefined ? undefined : { reviewSetPath }),
							selection
						});
						return authoringResult(session);
					}).pipe(
						Effect.catchTag(
							[
								"Workbench.ReviewSelectionError",
								"ReviewStorageError",
								"ReviewAuthoringConnectionError",
								"ReviewAuthoringSessionError"
							],
							(cause) => Effect.succeed(mapReviewAuthoringFailure(cause))
						)
					)
				);
			}
		);

		const authoringResume = Effect.fn("Workbench.WorkbenchMapReview.authoringResume")(
			function* (intent: MapReviewAuthoringSessionIntent | undefined) {
				const endpoint = yield* connection.endpoint;

				const reviewProject = yield* resolveReviewProject();
				if (reviewProject === undefined) {
					return mapReviewAuthoringFailure({
						message: "No review project is configured."
					});
				}
				const projectRoot = reviewProject.projectRoot;
				return yield* Effect.gen(function* () {
					const reviewSetPath = yield* selectedReviewSetPath();
					const session = intent
						? yield* authoringSessions.load({
								projectRoot,
								sessionId: intent.sessionId
							})
						: yield* authoringSessions.latest({
								projectRoot
							});
					if (!session) {
						return mapReviewAuthoringFailure({
							message: "There is no active Map Review authoring session to resume.",
							recovery: "Select an actor and use Reframe selected actor to start one."
						});
					}
					if (reviewSetPath !== undefined && session.reviewSet.path !== reviewSetPath) {
						return mapReviewAuthoringFailure({
							message: "There is no active authoring session for this Review Set.",
							recovery: "Select an actor to start authoring a View in this set."
						});
					}
					return yield* runExclusive(
						authoringSessions
							.resume({
								endpoint: endpoint,
								projectRoot,
								sessionId: session.id
							})
							.pipe(
								Effect.map((recovered): MapReviewAuthoringResult => {
									if (recovered.status === "resumable")
										return authoringResult(recovered.session);
									// The draft is kept; its subject waits for its World Partition region.
									if (
										recovered.status === "stale" ||
										recovered.status === "subject_unloaded"
									) {
										return authoringResult(
											recovered.session,
											recovered.recovery
										);
									}
									return mapReviewAuthoringFailure({
										message:
											recovered.status === "corrupt"
												? recovered.message
												: "The persisted Review Set is unavailable.",
										recovery: recovered.recovery
									});
								})
							)
					);
				}).pipe(
					Effect.catchTag("ReviewAuthoringSessionError", (cause) =>
						Effect.succeed(mapReviewAuthoringFailure(cause))
					)
				);
			}
		);

		const authoringPatch = Effect.fn("Workbench.WorkbenchMapReview.authoringPatch")(function* (
			intent: MapReviewAuthoringPatchIntent
		) {
			const reviewProject = yield* resolveReviewProject();
			if (reviewProject === undefined) {
				return mapReviewAuthoringFailure({ message: "No review project is configured." });
			}
			const projectRoot = reviewProject.projectRoot;
			return yield* authoringSessions
				.patch({
					patch: intent.patch,
					projectRoot,
					sessionId: intent.sessionId
				})
				.pipe(
					Effect.map(authoringResult),
					Effect.catchTag("ReviewAuthoringSessionError", (cause) =>
						Effect.succeed(mapReviewAuthoringFailure(cause))
					)
				);
		});

		const discardAuthoring = Effect.fn("Workbench.WorkbenchMapReview.discardAuthoring")(
			function* (intent: MapReviewAuthoringSessionIntent) {
				const reviewProject = yield* resolveReviewProject();
				if (reviewProject === undefined) {
					return mapReviewAuthoringFailure({
						message: "No review project is configured."
					});
				}
				const projectRoot = reviewProject.projectRoot;
				return yield* Effect.gen(function* () {
					yield* invalidateProvisionedCameras();
					const session = yield* authoringSessions.discard({
						projectRoot,
						sessionId: intent.sessionId
					});
					return authoringResult(session);
				}).pipe(
					Effect.catchTag("ReviewAuthoringSessionError", (cause) =>
						Effect.succeed(mapReviewAuthoringFailure(cause))
					)
				);
			}
		);

		const authoringReframe = Effect.fn("Workbench.WorkbenchMapReview.authoringReframe")(
			function* (intent: MapReviewAuthoringSessionIntent) {
				const endpoint = yield* connection.endpoint;

				const reviewProject = yield* resolveReviewProject();
				if (reviewProject === undefined) {
					return mapReviewAuthoringFailure({
						message: "No review project is configured."
					});
				}
				const { projectRoot } = reviewProject;
				return yield* runExclusive(
					Effect.gen(function* () {
						yield* invalidateProvisionedCameras();
						const selection = yield* authoring.inspectSelection(endpoint);
						if (selection.status === "failed") {
							return mapReviewAuthoringFailure({
								message: selection.message,
								recovery: selection.recovery
							});
						}
						const session = yield* authoringSessions.reframe({
							candidates: generateFramingCandidates(selection),
							projectRoot,
							selection,
							sessionId: intent.sessionId
						});
						return authoringResult(session);
					}).pipe(
						Effect.catchTag(
							["ReviewAuthoringConnectionError", "ReviewAuthoringSessionError"],
							(cause) => Effect.succeed(mapReviewAuthoringFailure(cause))
						)
					)
				);
			}
		);

		const previewAuthoringCandidate = Effect.fn(
			"Workbench.WorkbenchMapReview.previewAuthoringCandidate"
		)(function* (intent: MapReviewAuthoringPreviewIntent) {
			const endpoint = yield* connection.endpoint;

			return yield* Effect.gen(function* () {
				const reviewProject = yield* resolveReviewProject();
				if (reviewProject === undefined) {
					return mapReviewAuthoringFailure({
						message: "No review project is configured."
					});
				}
				const projectRoot = reviewProject.projectRoot;

				const session = yield* authoringSessions.load({
					projectRoot,
					sessionId: intent.sessionId
				});
				if (session.lifecycle !== "active") {
					return mapReviewAuthoringFailure({
						message:
							"Reframe before requesting previews for a stale or completed session.",
						recovery: "Use Reframe selected actor to regenerate reviewable candidates."
					});
				}
				const previewCandidates = session.candidates.map((item) =>
					item.id === session.selectedCandidateId && session.draftPose !== undefined
						? { ...item, approvedPose: session.draftPose }
						: item
				);
				const candidate = previewCandidates.find((item) => item.id === intent.candidateId);
				if (!candidate) {
					return mapReviewAuthoringFailure({
						message: `Candidate ${intent.candidateId} is no longer available.`
					});
				}
				const poseFingerprint = livePreviewPoseFingerprint(previewCandidates);

				const nowMs = yield* Clock.currentTimeMillis;
				const cachedPlay = yield* Ref.get(playActiveCache);
				const playActive = yield* Option.match(cachedPlay, {
					onNone: () =>
						editorSession.status(endpoint).pipe(
							Effect.map(
								(playState) =>
									playState.state.status === "running" ||
									playState.state.status === "paused"
							),
							Effect.tap((active) =>
								Ref.set(
									playActiveCache,
									Option.some({ active, checkedAtMs: nowMs, endpoint })
								)
							),
							Effect.catchTag("EditorPlaySessionError", () => Effect.succeed(false))
						),
					onSome: (cached) =>
						cached.endpoint === endpoint && nowMs - cached.checkedAtMs < 2_000
							? Effect.succeed(cached.active)
							: editorSession.status(endpoint).pipe(
									Effect.map(
										(playState) =>
											playState.state.status === "running" ||
											playState.state.status === "paused"
									),
									Effect.tap((active) =>
										Ref.set(
											playActiveCache,
											Option.some({ active, checkedAtMs: nowMs, endpoint })
										)
									),
									Effect.catchTag("EditorPlaySessionError", () =>
										Effect.succeed(false)
									)
								)
				});

				if (session.candidates.length <= 32) {
					let liveRevision = (yield* Ref.get(provisionedSlot)).revision;
					const liveAttempt = yield* Effect.gen(function* () {
						const bindings = yield* liveEnsureGate.withPermits(1)(
							Effect.gen(function* () {
								const cached = yield* provisionedCameraBindings;
								if (
									Option.isSome(cached) &&
									cached.value.endpoint === endpoint &&
									cached.value.sessionId === intent.sessionId &&
									cached.value.poseFingerprint === poseFingerprint
								) {
									return cached.value.bindings;
								}
								return yield* runExclusive(
									Effect.gen(function* () {
										const owner = yield* transitionProvisioned((state) => ({
											_tag: "Provisioning",
											revision: state.revision + 1
										}));
										liveRevision = owner.revision;
										const fps = yield* Ref.get(livePreviewFps);
										const next = yield* ensureProvisionedCameras(
											endpoint,
											previewCandidates.map((item) => ({
												correlation: {
													candidateId: item.id,
													type: "framing_candidate" as const
												},
												height: 180,
												location: item.approvedPose.location,
												projection: {
													fieldOfViewDegrees:
														item.approvedPose.fieldOfViewDegrees,
													type: "perspective" as const
												},
												rotation: item.approvedPose.rotation,
												width: 320
											})),
											{
												expectedMapPath: session.subject.mapPath,
												previewFps: fps
											}
										).pipe(
											Effect.provideService(
												RemoteControlClient,
												remoteControl
											)
										);

										if (
											(yield* Ref.get(provisionedSlot)).revision !==
											owner.revision
										) {
											yield* clearProvisionedCameras(endpoint).pipe(
												Effect.provideService(
													RemoteControlClient,
													remoteControl
												),
												Effect.ignore
											);
											return yield* new ProvisionedCameraError({
												message:
													"The camera session changed during provisioning.",
												operation: "ensure_cameras",
												recovery: "Reframe the selected subject.",
												retrySafe: true,
												nextStep: "reconcile"
											});
										}
										yield* transitionProvisioned((state) => ({
											_tag: "Held",
											revision: state.revision,
											value: {
												bindings: next.map((item) => ({
													cameraId: item.cameraId,
													candidateId:
														"candidateId" in item.correlation
															? item.correlation.candidateId
															: "",
													index: item.index,
													previewContext: item.previewContext
												})),
												poseFingerprint,
												endpoint,
												sessionId: intent.sessionId
											}
										}));
										return next.map((item) => ({
											cameraId: item.cameraId,
											candidateId:
												"candidateId" in item.correlation
													? item.correlation.candidateId
													: "",
											index: item.index,
											previewContext: item.previewContext
										}));
									})
								);
							})
						);
						const binding = bindings.find((item) => item.candidateId === candidate.id);
						if (!binding) {
							return yield* new ProvisionedCameraError({
								message: `Provisioned camera for ${candidate.id} was not registered.`,
								operation: "ensure_cameras",
								recovery: "Reconnect Unreal, then reframe the selected subject.",
								retrySafe: true,
								nextStep: "reconcile"
							});
						}
						const frame = yield* awaitProvisionedCameraFrame({
							cameraIndex: binding.index,
							expectedCameraId: binding.cameraId,
							latestFrames: cameraFeed.latestFrames,
							timeout: "3 seconds"
						});
						return {
							bytes: frame.pixels,
							cameraIndex: binding.index,
							diagnostics: [],
							height: frame.height,
							pixelFormat: "bgra8" as const,
							previewContext: binding.previewContext,
							status: "ready" as const,
							width: frame.width
						};
					}).pipe(Effect.result);
					if (Result.isSuccess(liveAttempt)) return liveAttempt.success;
					// A running play world is the requested authority, so surfacing its failure is
					// more truthful than silently switching the preview to the editor world.
					if (playActive || (yield* Ref.get(provisionedSlot)).revision !== liveRevision)
						return yield* liveAttempt.failure;
				}

				yield* invalidateProvisionedCameras();
				return yield* runExclusive(
					Effect.gen(function* () {
						const reviewSet =
							session.pendingReviewSet ??
							(yield* repository.loadSet(session.reviewSet.path));
						const view = reviewSet.views.find((item) => item.id === session.viewId);
						const profile =
							(view === undefined
								? undefined
								: reviewSet.captureProfiles.find(
										(item) => item.id === view.captureProfileId
									)) ?? reviewSet.captureProfiles[0];
						if (!profile) {
							return mapReviewAuthoringFailure({
								message: "The Review Set has no capture profile for previews.",
								recovery:
									"Add a capture profile to the Review Set, then reframe the subject."
							});
						}
						const subject = yield* authoring.inspectSubject({
							endpoint: endpoint,
							subject:
								session.subject.actorGuid === undefined
									? {
											actorPath: session.subject.actorPath,
											kind: "actor_path"
										}
									: {
											actorGuid: session.subject.actorGuid,
											kind: "actor_guid",
											lastKnownActorPath: session.subject.actorPath
										}
						});
						if (subject.status === "failed") {
							return mapReviewAuthoringFailure({
								message: subject.message,
								recovery: subject.recovery
							});
						}
						const preview = yield* authoring.previewCandidate({
							candidate,
							endpoint: endpoint,
							mapPath: session.subject.mapPath,
							profile: { ...profile, resolution: { height: 180, width: 320 } },
							subject: subjectLocatorFromSelection(subject)
						});
						const updated = yield* authoringSessions.recordProjection({
							candidateId: candidate.id,
							projectRoot,
							projection: preview.projection,
							...(preview.renderEvidence === undefined
								? undefined
								: { renderEvidence: preview.renderEvidence }),
							sessionId: session.id
						});
						const realization = updated.realizations.find(
							(item) => item.candidateId === candidate.id
						);
						return {
							...(preview.renderEvidence === undefined
								? undefined
								: { renderEvidence: preview.renderEvidence }),
							bytes: preview.bytes,
							diagnostics: realization?.diagnostics ?? [],
							height: preview.height,
							pixelFormat: "png" as const,
							projection: preview.projection,
							status: "ready" as const,
							width: preview.width
						};
					})
				);
			}).pipe(
				Effect.catchTag(
					[
						"ProvisionedCameraError",
						"ReviewStorageError",
						"ReviewAuthoringConnectionError",
						"ReviewAuthoringSessionError"
					],
					(cause) => Effect.succeed(mapReviewAuthoringFailure(cause))
				)
			);
		});

		const approveAuthoring = Effect.fn("Workbench.WorkbenchMapReview.approveAuthoring")(
			function* (intent: MapReviewAuthoringSessionIntent) {
				const endpoint = yield* connection.endpoint;

				const reviewProject = yield* resolveReviewProject();
				if (reviewProject === undefined) {
					return mapReviewAuthoringFailure({
						message: "No review project is configured."
					});
				}
				const projectRoot = reviewProject.projectRoot;
				return yield* runExclusive(
					authoringSessions
						.approve({
							endpoint: endpoint,
							projectRoot,
							sessionId: intent.sessionId
						})
						.pipe(
							Effect.flatMap((result) =>
								Effect.gen(function* () {
									if (
										result.status === "resumable" &&
										result.session.lifecycle === "approved"
									) {
										yield* Ref.set(
											activeReviewSetPath,
											Option.some({
												path: result.session.reviewSet.path,
												projectRoot
											})
										);
										const candidateId =
											result.session.selectedCandidateId ??
											result.session.candidates[0]?.id;
										return candidateId === undefined
											? mapReviewAuthoringFailure({
													message: "No candidate was approved."
												})
											: { candidateId, status: "approved" as const };
									}
									const recovery =
										result.status === "resumable"
											? "The authoring session was not approved. Reframe before keeping a Review View."
											: result.recovery;
									return mapReviewAuthoringFailure({
										message:
											"The authoring session became stale before approval.",
										recovery
									});
								})
							),
							Effect.catchTag("ReviewAuthoringSessionError", (cause) =>
								Effect.succeed(mapReviewAuthoringFailure(cause))
							)
						)
				);
			}
		);

		const previewCandidate = Effect.fn("Workbench.WorkbenchMapReview.previewCandidate")(
			function* (candidateId: string) {
				const endpoint = yield* connection.endpoint;

				const reviewSetPath = yield* selectedReviewSetPath();
				if (reviewSetPath === undefined) {
					return mapReviewAuthoringFailure({
						message: "No Review Set is open.",
						recovery: "Choose a Review Set before previewing a framing candidate."
					});
				}
				return yield* runExclusive(
					Effect.gen(function* () {
						const reviewSet = yield* repository.loadSet(reviewSetPath);
						const selection = yield* authoring.inspectSelection(endpoint);
						if (selection.status === "failed") {
							return {
								error: { message: selection.message, recovery: selection.recovery },
								status: "failed" as const
							};
						}
						const candidate = generateFramingCandidates(selection).find(
							(candidate) => candidate.id === candidateId
						);
						if (!candidate) {
							return mapReviewAuthoringFailure({
								message: `Candidate ${candidateId} is no longer available.`
							});
						}
						const view = reviewSet.views[0];
						const profile =
							(view === undefined
								? undefined
								: reviewSet.captureProfiles.find(
										(candidate) => candidate.id === view.captureProfileId
									)) ?? reviewSet.captureProfiles[0];
						if (!profile) {
							return mapReviewAuthoringFailure({
								message: "The Review Set has no capture profile for previews.",
								recovery:
									"Add a capture profile to the Review Set, then reframe the subject."
							});
						}
						const preview = yield* authoring.previewCandidate({
							candidate,
							endpoint: endpoint,
							mapPath: selection.mapPath,
							profile: { ...profile, resolution: { height: 180, width: 320 } },
							subject: subjectLocatorFromSelection(selection)
						});
						return { ...preview, status: "ready" as const };
					}).pipe(
						Effect.catchTag(
							["ReviewStorageError", "ReviewAuthoringConnectionError"],
							(cause) => Effect.succeed(mapReviewAuthoringFailure(cause))
						)
					)
				);
			}
		);

		const approveCandidate = Effect.fn("Workbench.WorkbenchMapReview.approveCandidate")(
			function* (intent: MapReviewApproveCandidateIntent) {
				const endpoint = yield* connection.endpoint;

				const reviewSetPath = yield* selectedReviewSetPath();
				if (reviewSetPath === undefined) {
					return mapReviewAuthoringFailure({
						message: "No Review Set is open.",
						recovery: "Choose a Review Set before keeping a framing candidate."
					});
				}
				return yield* Effect.gen(function* () {
					const reviewSet = yield* repository.loadSet(reviewSetPath);
					const selection = yield* authoring.inspectSelection(endpoint);
					if (selection.status === "failed") {
						return {
							error: { message: selection.message, recovery: selection.recovery },
							status: "failed" as const
						};
					}
					if (selection.actorPath !== intent.sourceActorPath) {
						return mapReviewAuthoringFailure({
							message:
								"The selected actor changed after these framing candidates were generated. Reframe the selected actor before keeping a view."
						});
					}
					const candidate = generateFramingCandidates(selection).find(
						(candidate) => candidate.id === intent.candidateId
					);
					if (!candidate) {
						return mapReviewAuthoringFailure({
							message: `Candidate ${intent.candidateId} is no longer available.`
						});
					}
					if (
						JSON.stringify(candidate.approvedPose) !==
						JSON.stringify(intent.candidatePose)
					) {
						return mapReviewAuthoringFailure({
							message:
								"The selected actor bounds or framing inputs changed after this preview was generated. Reframe before keeping the view so the saved pose matches what you reviewed."
						});
					}
					const approved = approveFramingCandidate({
						candidate,
						...(intent.manualPose ? { manualPose: intent.manualPose } : undefined),
						...(intent.manualReason
							? { manualReason: intent.manualReason }
							: undefined),
						reviewSet,
						subject: {
							actorPath: selection.actorPath,
							diagnosticLabel: selection.displayName,
							kind: "actor_path"
						},
						viewId: ReviewViewId.make(intent.viewId)
					});
					if (approved.status === "view_not_found") {
						return mapReviewAuthoringFailure({
							message: `Review View ${approved.viewId} was not found.`
						});
					}
					yield* repository.saveSet({
						path: reviewSetPath,
						reviewSet: approved.reviewSet
					});
					return { candidateId: candidate.id, status: "approved" as const };
				}).pipe(
					Effect.catchTag(
						["ReviewStorageError", "ReviewAuthoringConnectionError"],
						(cause) => Effect.succeed(mapReviewAuthoringFailure(cause))
					)
				);
			}
		);

		const service = WorkbenchMapReview.of({
			editorWorld: Effect.gen(function* () {
				const pending = yield* Ref.get(openingMap);
				if (pending) return { status: "opening" as const, targetMapPath: pending };
				const endpoint = yield* connection.endpoint;
				const result = yield* project.selectedProject.pipe(
					Effect.flatMap((selected) =>
						matchingEditorWorld(endpoint, selected.projectRoot)
					),
					Effect.match({
						onSuccess: (world) => ({ status: "ready" as const, world }),
						onFailure: (error) => ({
							status: "unavailable" as const,
							message: error.message,
							recovery: error.recovery
						})
					})
				);
				const startedWhileReading = yield* Ref.get(openingMap);
				if (startedWhileReading)
					return { status: "opening" as const, targetMapPath: startedWhileReading };
				if ((yield* connection.endpoint) !== endpoint)
					return {
						status: "unavailable" as const,
						message: "The editor connection changed while reading its map.",
						recovery: "Waiting for the selected editor's next state update."
					};
				return result;
			}).pipe(Effect.withSpan("Workbench.MapReview.editorWorld")),
			openMapInUnreal: Effect.fn("Workbench.MapReview.openMapInUnreal")(function* (
				mapPath: string
			) {
				const acquired = yield* Ref.modify(openingMap, (pending) => [
					!pending,
					pending ?? mapPath
				]);
				if (!acquired)
					return {
						outcome: "failed" as const,
						message: "Unreal is already opening a map.",
						recovery: "Wait for the current load to finish before switching again."
					};
				return yield* runExclusive(
					Effect.gen(function* () {
						const savedProject = yield* resolveSavedProject();
						const targetMapPath = mapPath.startsWith("/Game/")
							? mapPath
							: savedMapPathToGameMapPath(mapPath);
						if (
							!targetMapPath ||
							!savedProject.maps.some(
								(map) => savedMapPathToGameMapPath(map.mapPath) === targetMapPath
							)
						) {
							return {
								outcome: "failed" as const,
								message: "The selected map is not available in this project.",
								recovery: "Refresh the map inventory and select a project map."
							};
						}
						const endpoint = yield* connection.endpoint;
						yield* matchingEditorWorld(endpoint, savedProject.projectRoot);
						if ((yield* connection.endpoint) !== endpoint)
							return {
								outcome: "failed" as const,
								message: "The editor connection changed.",
								recovery: "Check the selected editor and retry."
							};
						yield* Ref.set(openingMap, targetMapPath);
						yield* cameraWorkspace.close;
						const response = yield* worldControl.open({
							endpoint,
							operationId: randomUUID(),
							targetMapPath
						});
						if (response.outcome !== "rejected") {
							yield* invalidateProvisionedCameras();
							yield* editorHandoff.activate(endpoint);
							yield* Ref.set(lastWorldSnapshot, Option.none());
							yield* Ref.set(lastObservationSample, Option.none());
							yield* Ref.set(lastPresentedCatalogKey, undefined);
						}
						return response;
					})
				).pipe(
					Effect.catchTag(
						[
							"CameraBridgeError",
							"ProvisionedCameraError",
							"CameraWorkspaceError",
							"EditorWorldControlError",
							"SavedWorldUnavailable"
						],
						(cause) =>
							Effect.succeed({
								outcome: "failed" as const,
								message: String(cause),
								recovery:
									"recovery" in cause
										? String(cause.recovery)
										: "Check the editor connection and enable UE Shed Core world control."
							})
					),
					Effect.ensuring(Ref.set(openingMap, undefined))
				);
			}),
			cameraWorkspace: Effect.fn("Workbench.MapReview.cameraWorkspace")((intent) =>
				Effect.gen(function* () {
					const selected = yield* resolveReviewProject();
					if (!selected)
						return {
							panel: null,
							sets: [],
							error: "Choose a project before creating cameras."
						};
					let reviewSetPath = yield* selectedReviewSetPath();
					if (!reviewSetPath && intent.kind === "open" && !intent.id) {
						const endpoint = yield* connection.endpoint;
						const selection = intent.actorPath
							? yield* authoring.inspectSubject({
									endpoint,
									subject: { kind: "actor_path", actorPath: intent.actorPath }
								})
							: yield* authoring.inspectSelection(endpoint);
						if (selection.status !== "selected")
							return {
								panel: null,
								sets: [],
								error: "Select one actor in Unreal or on the actor map, then create a camera set."
							};
						const created = yield* createMapReviewSet({
							projectRoot: selected.projectRoot,
							selection
						}).pipe(Effect.provideService(ReviewRepository, repository));
						reviewSetPath = created.reviewSetPath;
						yield* Ref.set(
							activeReviewSetPath,
							Option.some({ path: reviewSetPath, projectRoot: selected.projectRoot })
						);
					}
					if (!reviewSetPath)
						return {
							panel: null,
							sets: [],
							error:
								intent.kind === "list" ||
								intent.kind === "state" ||
								intent.kind === "close"
									? null
									: "Open the Review Set containing this saved camera set."
						};
					return yield* cameraWorkspace.request(
						{
							projectRoot: selected.projectRoot,
							reviewSetPath,
							endpoint: yield* connection.endpoint
						},
						intent
					);
				}).pipe(
					Effect.catchTag(
						["ReviewStorageError", "ReviewAuthoringConnectionError"],
						(cause) => Effect.succeed({ panel: null, sets: [], error: String(cause) })
					)
				)
			),
			resetLiveTarget: Effect.gen(function* () {
				yield* cameraWorkspace.close.pipe(
					Effect.catchTag(
						["CameraBridgeError", "ProvisionedCameraError", "CameraWorkspaceError"],
						(cause) => Effect.logWarning("Camera workspace close failed", cause)
					)
				);
				yield* stopObservationFiber().pipe(observationGate.withPermits(1));
				yield* transitionObservation((current) => ({
					...current,
					subscribers: 0
				}));
				const bindings = yield* provisionedCameraBindings;
				if (Option.isSome(bindings)) yield* invalidateProvisionedCameras();
				yield* Ref.set(playActiveCache, Option.none());
				yield* Ref.set(lastWorldSnapshot, Option.none());
				yield* Ref.set(lastObservationSample, Option.none());
				yield* Ref.set(lastPresentedCatalogKey, undefined);
				yield* Ref.set(pendingObservation, emptyPendingObservationSlots());
			}).pipe(Effect.withSpan("Workbench.MapReview.resetLiveTarget")),
			applyVisibilityPolicy,
			approveAuthoring,
			approveCandidate,
			authoringPatch,
			authoringReframe,
			authoringResume,
			authorFromSelection,
			capture: captureAndReload,
			createReviewSet,
			discardAuthoring,
			focusActor,
			load,
			previewAuthoringCandidate,
			previewCandidate,
			replaceVisibilityPolicy,
			reviewSetLibrary,
			savedWorldMaps,
			savedWorld,
			savedWorldProgress,
			selectReviewSet,
			setLivePreviewFps,
			setWorldObservationRate,
			subscribeWorldObservations,
			unsubscribeWorldObservations,
			worldObservationPresentationReplacements,
			worldSnapshot
		});
		const setupHost = yield* makeCameraSetupHost({
			create: Effect.fn("Workbench.MapReview.createFromNativePreset")(function* (intent) {
				const endpoint = yield* connection.endpoint;
				const subject = yield* authoring.inspectSubject({
					endpoint,
					subject: { kind: "actor_path", actorPath: intent.actorPath }
				});
				if (subject.status !== "selected" || subject.mapPath !== intent.mapPath)
					return yield* new CameraBridgeError({
						code: "stale",
						message: "The selected actor or map changed. Choose the subject again.",
						recovery: "Retry from the current editor selection.",
						retrySafe: true,
						nextStep: "reconcile"
					});
				if (!service.cameraWorkspace)
					return yield* new CameraBridgeError({
						code: "unavailable",
						message: "Camera authoring is unavailable.",
						recovery: "Enable the camera workspace.",
						retrySafe: true,
						nextStep: "fix_input"
					});
				const result = yield* service.cameraWorkspace({
					kind: "open",
					actorPath: intent.actorPath,
					name: intent.name,
					layout: intent.layout,
					livePreview: false
				});
				if (result.error || !result.panel)
					return yield* new CameraBridgeError({
						code: "unavailable",
						message: result.error ?? "The camera set could not be opened.",
						recovery: "Correct the error and retry.",
						retrySafe: false,
						nextStep: "fix_input"
					});
			}),
			// The native panel offers the active collection's sets for its selected subject.
			open: Effect.fn("Workbench.MapReview.openFromNativePanel")(function* (intent) {
				if (!service.cameraWorkspace)
					return yield* new CameraBridgeError({
						code: "unavailable",
						message: "Camera authoring is unavailable.",
						recovery: "Enable the camera workspace.",
						retrySafe: true,
						nextStep: "fix_input"
					});
				const result = yield* service.cameraWorkspace({
					kind: "open",
					id: intent.arrangementId,
					livePreview: false
				});
				if (result.error || !result.panel)
					return yield* new CameraBridgeError({
						code: "unavailable",
						message: result.error ?? "The camera set could not be opened.",
						recovery: "Choose the set again, or open it from Workbench.",
						retrySafe: true,
						nextStep: "reconcile"
					});
			}),
			sets: Effect.fn("Workbench.MapReview.savedCameraSets")(function* () {
				const selected = yield* resolveReviewProject();
				const reviewSetPath = yield* selectedReviewSetPath();
				if (!selected || !reviewSetPath) return [];
				return yield* cameraWorkspace.setupSets({
					projectRoot: selected.projectRoot,
					reviewSetPath
				});
			})
		});
		yield* Effect.addFinalizer(() =>
			setupHost
				.close()
				.pipe(
					Effect.catchTag("CameraBridgeError", (cause) =>
						Effect.logDebug("Native camera setup release failed", cause)
					)
				)
		);
		yield* Effect.gen(function* () {
			const selected = yield* resolveReviewProject();
			if (!selected) return;
			const files = yield* Effect.tryPromise({
				try: () => readdir(selected.projectRoot),
				catch: (cause) =>
					new CameraBridgeError({
						code: "unavailable",
						message: `Could not list the selected project folder ${selected.projectRoot}.`,
						recovery: "Choose a readable Unreal project.",
						retrySafe: true,
						nextStep: "fix_input",
						cause
					})
			});
			const descriptor = files.find((name) => name.endsWith(".uproject"));
			if (!descriptor) return;
			const endpoint = yield* connection.endpoint;
			yield* setupHost.poll(
				makeCameraAuthoringBridge(remoteControl, endpoint),
				basename(descriptor, ".uproject"),
				{ projectRoot: selected.projectRoot, endpoint }
			);
		}).pipe(
			Effect.withSpan("Workbench.MapReview.nativeSetupPoll"),
			Effect.catchTag("CameraBridgeError", (cause) =>
				Effect.logDebug("Native camera setup host unavailable", cause)
			),
			Effect.repeat(Schedule.spaced("1 second")),
			Effect.forkScoped
		);
		return service;
	})
);

/** A test layer over a complete fake: every operation answers as the fake's own state allows. */
export function makeWorkbenchMapReviewTestLayer(
	service: WorkbenchMapReviewApi
): Layer.Layer<WorkbenchMapReview> {
	return Layer.succeed(WorkbenchMapReview, WorkbenchMapReview.of(service));
}
