import {
	decodeCompanionCapabilityManifest,
	ErrorCauseFields,
	ErrorGuidanceFields,
	type CompanionCapabilityManifest
} from "@ue-shed/protocol";
import { RemoteControlClient, type RemoteControlClientError } from "@ue-shed/unreal-connection";
import { type Brand, Clock, Context, Duration, Effect, Layer, Ref, Schedule, Schema } from "effect";
import {
	bootPhaseRecovery,
	editorBootPhaseOf,
	EditorBootProgress,
	processIsRunning,
	readAppendedLogLines
} from "./editor-boot-progress.js";

const coreObjectPath = "/Script/UEShedCore.Default__UEShedCoreLibrary";

/**
 * Connection transport, manifest-contract, project-identity, readiness-deadline or process-exit
 * failure. Cause retains the underlying transport/parser error; retrySafe alone does not authorize
 * a readiness retry. `bootProgress` is the last boot phase seen, when readiness watched the boot.
 */
export class EditorConnectionError extends Schema.TaggedError<
	EditorConnectionError,
	Brand.Brand<"packages/engine/src/editor-connection/EditorConnectionError">
>()("EditorConnectionError", {
	code: Schema.Literals([
		"transport_failure",
		"contract_failure",
		"project_mismatch",
		"readiness_timeout",
		"process_exited"
	]),
	endpoint: Schema.String,
	bootProgress: Schema.optionalKey(EditorBootProgress),
	...ErrorGuidanceFields,
	...ErrorCauseFields
}) {}

/**
 * Remote Control endpoint to inspect, optionally bound to an expected project name. A name
 * mismatch fails before the manifest is accepted; this request never changes host selection.
 * `requestTimeout` bounds each manifest request; omitted, the Remote Control client's default
 * applies.
 */
export interface EditorConnectionRequest {
	readonly endpoint: string;
	readonly expectedProjectName?: string;
	readonly requestTimeout?: Duration.Input;
}

/**
 * Polls every `pollInterval` (500 ms) until `timeout` (3 min), retrying only transient transport
 * failures. `logPath` reports each boot phase from that log to `onProgress` every
 * `progressInterval` (1 s) and names it in a timeout; `processId` fails with `process_exited`
 * once that process is gone. Without them readiness behaves as before.
 */
export interface EditorReadinessRequest extends EditorConnectionRequest {
	readonly pollInterval?: Duration.Input;
	readonly timeout?: Duration.Input;
	readonly logPath?: string;
	readonly processId?: number;
	readonly progressInterval?: Duration.Input;
	readonly onProgress?: (progress: EditorBootProgress) => Effect.Effect<void>;
}

/**
 * Reads the companion capability manifest once or waits for readiness. Permanent
 * contract/project failures return immediately rather than being hidden behind the polling
 * deadline.
 */
export interface EditorConnectionApi {
	readonly connect: (
		request: EditorConnectionRequest
	) => Effect.Effect<CompanionCapabilityManifest, EditorConnectionError>;
	readonly waitUntilReady: (
		request: EditorReadinessRequest
	) => Effect.Effect<CompanionCapabilityManifest, EditorConnectionError>;
}

/**
 * Capability-manifest connection port for an explicitly selected editor endpoint. Obtaining
 * the service does not start an editor.
 */
export class EditorConnection extends Context.Service<EditorConnection, EditorConnectionApi>()(
	"@ue-shed/engine/EditorConnection"
) {}

function normalizedEndpoint(endpoint: string): string {
	return endpoint.replace(/\/+$/u, "");
}

function transportError(endpoint: string, cause: RemoteControlClientError): EditorConnectionError {
	return new EditorConnectionError({
		code: "transport_failure",
		endpoint,
		message: cause.message,
		recovery: cause.recovery,
		retrySafe: cause.retrySafe,
		nextStep: cause.nextStep,
		cause
	});
}

/**
 * RemoteControlClient-backed companion discovery and readiness polling. Retries require both
 * retrySafe and nextStep=retry; project mismatches and malformed replies fail immediately.
 */
export const EditorConnectionLive = Layer.effect(
	EditorConnection,
	Effect.gen(function* () {
		const remote = yield* RemoteControlClient;
		const connect = Effect.fn("EditorConnection.connect")(function* (
			request: EditorConnectionRequest
		) {
			const endpoint = normalizedEndpoint(request.endpoint);
			const value = yield* remote
				.request({
					endpoint,
					functionName: "GetCapabilityManifest",
					idempotent: true,
					objectPath: coreObjectPath,
					operation: "editor.connection.connect",
					parameters: {},
					...(request.requestTimeout === undefined
						? undefined
						: { timeout: request.requestTimeout })
				})
				.pipe(Effect.mapError((cause) => transportError(endpoint, cause)));
			const manifest = yield* decodeCompanionCapabilityManifest(value).pipe(
				Effect.mapError(
					(cause) =>
						new EditorConnectionError({
							code: "contract_failure",
							endpoint,
							message: `The editor at ${endpoint} returned a capability manifest that does not match the companion contract.`,
							recovery:
								"Update UE Shed so the client and Unreal companion use compatible contracts.",
							retrySafe: true,
							nextStep: "escalate",
							cause
						})
				)
			);
			if (
				request.expectedProjectName !== undefined &&
				manifest.projectName !== request.expectedProjectName
			) {
				return yield* new EditorConnectionError({
					code: "project_mismatch",
					endpoint,
					message: `The editor identifies project ${manifest.projectName ?? "unknown"}, not ${request.expectedProjectName}.`,
					recovery: "Connect to the selected project's Remote Control endpoint.",
					retrySafe: true,
					nextStep: "fix_input"
				});
			}
			return manifest;
		});

		const waitUntilReady = Effect.fn("EditorConnection.waitUntilReady")(function* (
			request: EditorReadinessRequest
		) {
			const endpoint = normalizedEndpoint(request.endpoint);
			const ready = connect(request).pipe(
				Effect.retry({
					schedule: Schedule.spaced(request.pollInterval ?? "500 millis"),
					while: (error) =>
						error.code === "transport_failure" &&
						error.retrySafe &&
						error.nextStep === "retry"
				})
			);
			const watched =
				request.logPath !== undefined ||
				request.processId !== undefined ||
				request.onProgress !== undefined;
			const progress = yield* Ref.make<EditorBootProgress | undefined>(undefined);
			const started = yield* Clock.currentTimeMillis;
			const report = Effect.fn("EditorConnection.reportBootPhase")(function* (
				phase: EditorBootProgress["phase"],
				line?: string
			) {
				const now = yield* Clock.currentTimeMillis;
				const candidate = EditorBootProgress.make({
					phase,
					elapsedMs: Math.max(0, now - started),
					...(line === undefined ? undefined : { logLine: line.slice(0, 512) })
				});
				const next = yield* Ref.modify(progress, (current) =>
					current?.phase === phase ? [undefined, current] : [candidate, candidate]
				);
				if (next === undefined) return;
				yield* Effect.annotateCurrentSpan("editor.boot.phase", phase);
				if (request.onProgress) yield* request.onProgress(next);
			});
			const interval = request.progressInterval ?? "1 second";
			const logPath = request.logPath;
			const tail =
				logPath === undefined
					? Effect.never
					: Effect.gen(function* () {
							const state = { offset: 0, pending: Buffer.alloc(0) };
							return yield* Effect.gen(function* () {
								let latest:
									| { phase: EditorBootProgress["phase"]; line: string }
									| undefined;
								for (const line of yield* readAppendedLogLines(logPath, state)) {
									const phase = editorBootPhaseOf(line);
									if (phase !== undefined) latest = { phase, line };
								}
								if (latest !== undefined) yield* report(latest.phase, latest.line);
								yield* Effect.sleep(interval);
							}).pipe(Effect.forever);
						});
			const processId = request.processId;
			const liveness =
				processId === undefined
					? Effect.never
					: Effect.gen(function* () {
							while (processIsRunning(processId)) yield* Effect.sleep(interval);
							const last = yield* Ref.get(progress);
							return yield* new EditorConnectionError({
								code: "process_exited",
								endpoint,
								message: `Unreal Editor (process ${processId}) exited before it became ready${last === undefined ? "" : `, while ${last.phase.replaceAll("_", " ")}`}.`,
								recovery:
									logPath === undefined
										? "Inspect the editor log in the project's Saved/Logs folder and the launch arguments before retrying."
										: `Inspect the editor log at ${logPath} and the launch arguments before retrying.`,
								retrySafe: true,
								nextStep: "escalate",
								...(last === undefined ? undefined : { bootProgress: last })
							});
						});
			const observed = watched
				? Effect.gen(function* () {
						yield* report("booting_engine");
						return yield* Effect.raceFirst(ready, Effect.raceFirst(tail, liveness));
					})
				: ready;
			return yield* observed.pipe(
				Effect.timeoutOrElse({
					duration: request.timeout ?? "3 minutes",
					orElse: () =>
						Effect.flatMap(Ref.get(progress), (last) =>
							Effect.fail(
								new EditorConnectionError({
									code: "readiness_timeout",
									endpoint,
									message:
										last === undefined
											? "Unreal Editor did not become ready before the deadline."
											: `Unreal Editor did not become ready before the deadline; it was last ${last.phase.replaceAll("_", " ")}.`,
									recovery: bootPhaseRecovery(last),
									retrySafe: true,
									nextStep: "retry",
									...(last === undefined ? undefined : { bootProgress: last })
								})
							)
						)
				})
			);
		});

		return EditorConnection.of({ connect, waitUntilReady });
	})
);

/**
 * Provides a complete explicit EditorConnection test port. The supplied implementation owns
 * outcomes and synchronization; no missing operation falls back to the production service.
 */
export function makeEditorConnectionTestLayer(
	service: EditorConnectionApi
): Layer.Layer<EditorConnection> {
	return Layer.succeed(EditorConnection, EditorConnection.of(service));
}
