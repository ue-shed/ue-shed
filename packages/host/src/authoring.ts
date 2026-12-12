import {
	AuthoringIdGeneratorLive,
	authoringSessionLivePortLayer,
	authoringSessionServiceLayer,
	makeAuthoringSessionService,
	AuthoringSessionLiveError,
	type AuthoringSessionStorageError,
	type AuthoringSessionTransitionError,
	type DraftIntentError,
	type InvalidSessionIdError,
	type SessionCorruptError,
	type SessionNotFoundError,
	fingerprintTable,
	reviewAuthoringSession,
	type AuthoringSessionDocument
} from "@ue-shed/authoring";
import { AuthoringCatalog, AuthoringLiveConnection } from "@ue-shed/authoring-catalog";
import {
	AuthoringClient,
	AuthoringClientError,
	type AuthoringClientApi,
	type AuthoringAuthority,
	type AuthoringCatalogResult,
	type AuthoringCatalogProgress,
	type AuthoringLoadResult,
	type AuthoringSessionResult,
	type AuthoringSessionFailure,
	type AuthoringSessionListResult,
	type AuthoringSessionReviewResult,
	type AuthoringSessionView,
	type AuthoringSessionIntent
} from "@ue-shed/authoring-sdk";
import type { AuthoringTableSnapshot } from "@ue-shed/protocol";
import { AssetReader } from "@ue-shed/unreal-assets";
import {
	connectUnrealAuthoring,
	RemoteControlClient,
	type UnrealAuthoringConnection,
	type UnrealCapabilityError,
	type UnrealConnectionError
} from "@ue-shed/unreal-connection";
import {
	Cache,
	Context,
	Data,
	Duration,
	Effect,
	Exit,
	Layer,
	Option,
	Predicate,
	Ref,
	Result
} from "effect";
import { ShedHostConfiguration, type ConfiguredProject } from "./configuration.js";
import { AuthoringFilePicker } from "./file-picker.js";
import { SavedTableIndex } from "./saved-table-index.js";

interface CatalogIndex {
	readonly assetPaths: ReadonlyMap<string, string>;
	readonly liveObjectPaths: ReadonlySet<string>;
}

const emptyCatalogIndex: CatalogIndex = { assetPaths: new Map(), liveObjectPaths: new Set() };

class ProjectSelection extends Data.Class<Extract<ConfiguredProject, { status: "configured" }>> {}
class NoProjectSelection extends Data.Class<
	Extract<ConfiguredProject, { status: "not_configured" }>
> {}

class AuthoringTarget extends Data.Class<{
	readonly project: ProjectSelection | NoProjectSelection;
	readonly endpoint: string;
}> {}

/**
 * Host authoring operations for saved-table discovery and persisted edit sessions. Applying
 * edits and saving the Unreal package are separate actions; uncertain applies must be
 * reconciled before replay.
 */
export interface ShedAuthoringApi {
	readonly catalogProgress?: Effect.Effect<AuthoringCatalogProgress>;
	readonly applySession: (sessionId: string) => Effect.Effect<AuthoringSessionResult>;
	readonly beginSession: (objectPath: string) => Effect.Effect<AuthoringSessionResult>;
	readonly discardSession: (sessionId: string) => Effect.Effect<AuthoringSessionListResult>;
	readonly listSessions: Effect.Effect<AuthoringSessionListResult>;
	readonly openSession: (sessionId: string) => Effect.Effect<AuthoringSessionResult>;
	readonly chooseTable: Effect.Effect<AuthoringLoadResult, AuthoringClientError>;
	readonly configuredCatalog: Effect.Effect<AuthoringCatalogResult>;
	readonly configuredTable: Effect.Effect<AuthoringLoadResult>;
	readonly editSession: (intent: AuthoringSessionIntent) => Effect.Effect<AuthoringSessionResult>;
	readonly openCatalogTable: (
		objectPath: string,
		authority: AuthoringAuthority
	) => Effect.Effect<AuthoringLoadResult>;
	readonly reconcileSession: (sessionId: string) => Effect.Effect<AuthoringSessionResult>;
	readonly redoSession: (sessionId: string) => Effect.Effect<AuthoringSessionResult>;
	readonly reviewSession: (sessionId: string) => Effect.Effect<AuthoringSessionReviewResult>;
	readonly saveSession: (sessionId: string) => Effect.Effect<AuthoringSessionResult>;
	readonly undoSession: (sessionId: string) => Effect.Effect<AuthoringSessionResult>;
}

/**
 * Project-aware authoring service. The host supplies its selected project and connection
 * through ShedHostConfiguration; callers must not maintain a second active project in a
 * feature route.
 */
export class ShedAuthoring extends Context.Service<ShedAuthoring, ShedAuthoringApi>()(
	"@ue-shed/host/ShedAuthoring"
) {}

/** @deprecated ShedAuthoringLive now acquires project-scoped repositories on demand. */
export const ShedAuthoringSessionsLive = Layer.unwrap(
	Effect.flatMap(ShedHostConfiguration, (configuration) =>
		Effect.map(configuration.project, (project) =>
			project.status === "configured"
				? authoringSessionServiceLayer({
						projectRoot: project.projectRoot,
						...(project.sessionStorageRoot === undefined
							? undefined
							: { storageRoot: project.sessionStorageRoot })
					}).pipe(Layer.provide(AuthoringIdGeneratorLive))
				: Layer.empty
		)
	)
);

/** Pure host projection of a session document; exhaustively covers every pipeline variant. */
export function sessionView(
	document: AuthoringSessionDocument,
	objectPath: string
): AuthoringSessionView {
	const review = reviewAuthoringSession(document);
	const table = review.tables.find((candidate) => candidate.objectPath === objectPath);
	if (!table) throw new Error(`Session has no base snapshot for ${objectPath}`);
	const lastApply = document.draft.applyReceipts.at(-1);
	return {
		canRedo: review.canRedo,
		canUndo: review.canUndo,
		commandCount: review.activeCommandCount,
		dirty: review.activeCommandCount > 0,
		lifecycle: document.lifecycle,
		...(lastApply === undefined
			? undefined
			: {
					lastApply: {
						errors: lastApply.errors ?? [],
						operationId: lastApply.operationId,
						status: lastApply.status
					}
				}),
		pipeline: review.pipeline,
		review,
		sessionId: document.draft.id,
		snapshot: table.working,
		updatedAt: document.updatedAt
	};
}

function documentView(document: AuthoringSessionDocument): AuthoringSessionResult {
	const objectPath = Object.keys(document.draft.base)[0];
	if (!objectPath) {
		return sessionFailure({ message: `Session ${document.draft.id} has no table` });
	}
	return { status: "ready", view: sessionView(document, objectPath) };
}

/** Every expected session failure. A new failure type in a session pipe is a compile error. */
type SessionFailureCause =
	| AuthoringSessionLiveError
	| AuthoringSessionStorageError
	| AuthoringSessionTransitionError
	| DraftIntentError
	| InvalidSessionIdError
	| SessionCorruptError
	| SessionNotFoundError
	| UnrealCapabilityError
	| UnrealConnectionError;

/**
 * Public session failure codes. Internal error tags are translated here on purpose, so renaming an
 * error class never changes what hosts receive.
 */
function sessionFailureCode(cause: SessionFailureCause): string {
	switch (cause._tag) {
		case "AuthoringSessionLiveError":
			return "session_live_failed";
		case "AuthoringSessionStorageError":
			return "session_storage_failed";
		case "AuthoringSessionTransitionError":
			return "session_transition_refused";
		case "DraftIntentError":
			return "draft_intent_rejected";
		case "InvalidSessionIdError":
			return "invalid_session_id";
		case "SessionCorruptError":
			return "session_corrupt";
		case "SessionNotFoundError":
			return "session_not_found";
		case "UnrealCapabilityError":
			return "editor_capability_missing";
		case "UnrealConnectionError":
			return "editor_connection_failed";
	}
}

function sessionFailure(
	cause: SessionFailureCause | { readonly message: string }
): AuthoringSessionFailure {
	const tagged = "_tag" in cause ? cause : undefined;
	return {
		error: {
			code: tagged === undefined ? "authoring_session_failure" : sessionFailureCode(tagged),
			message: cause.message,
			recovery:
				tagged !== undefined && "recovery" in tagged
					? tagged.recovery
					: "Retry the operation or create a new draft session.",
			retrySafe:
				tagged?._tag === "AuthoringSessionStorageError" ||
				((tagged?._tag === "AuthoringSessionLiveError" ||
					tagged?._tag === "UnrealConnectionError") &&
					tagged.retrySafe)
		},
		status: "failed"
	};
}

/** Translate an expected session failure into the public result. */
const toSessionFailure = (cause: SessionFailureCause) => Effect.succeed(sessionFailure(cause));

function readerFailure(message: string, recovery: string, retrySafe = true): AuthoringLoadResult {
	return {
		error: { code: "reader_failure", message, recovery, retrySafe },
		status: "failed"
	};
}

function catalogReaderFailure(message: string): AuthoringCatalogResult {
	return {
		error: {
			code: "reader_failure",
			message,
			recovery: "Verify the configured Unreal project and saved-asset reader.",
			retrySafe: true
		},
		status: "failed"
	};
}

const makeShedAuthoring = Effect.gen(function* () {
	const configurationService = yield* ShedHostConfiguration;
	const filePicker = yield* AuthoringFilePicker;
	const assetReader = yield* AssetReader;
	const catalog = yield* AuthoringCatalog;
	const savedTableIndex = yield* SavedTableIndex;
	const remoteControl = yield* RemoteControlClient;

	const catalogIndex = yield* Ref.make<CatalogIndex>(emptyCatalogIndex);
	const snapshots = yield* Ref.make<ReadonlyMap<string, AuthoringTableSnapshot>>(new Map());

	const connectionCache = yield* Cache.makeWith(
		(endpoint: string) =>
			connectUnrealAuthoring(endpoint).pipe(
				Effect.provideService(RemoteControlClient, remoteControl)
			),
		{
			capacity: 4,
			timeToLive: (exit) => (Exit.isSuccess(exit) ? Duration.seconds(30) : Duration.zero)
		}
	);

	const project = yield* configurationService.project;
	const sessions =
		project.status === "configured"
			? Option.some(
					yield* makeAuthoringSessionService({
						projectRoot: project.projectRoot,
						...(project.sessionStorageRoot === undefined
							? undefined
							: { storageRoot: project.sessionStorageRoot })
					}).pipe(Effect.provide(AuthoringIdGeneratorLive))
				)
			: Option.none();

	const getConnectionResult = Effect.fn("ShedAuthoring.getConnectionResult")(function* () {
		const endpoint = yield* configurationService.remoteControlEndpoint;
		return yield* Cache.get(connectionCache, endpoint).pipe(Effect.result);
	});

	const invalidateConnectionOnLiveFailure = (cause: unknown) =>
		Predicate.isTagged(cause, "AuthoringSessionLiveError")
			? configurationService.remoteControlEndpoint.pipe(
					Effect.flatMap((endpoint) => Cache.invalidate(connectionCache, endpoint))
				)
			: Effect.void;

	const loadSavedTable = Effect.fn("ShedAuthoring.loadSavedTable")(
		function* (assetPath: string) {
			const snapshot = yield* assetReader.readTable(assetPath);
			yield* Ref.update(snapshots, (current) =>
				new Map(current).set(snapshot.table.objectPath, snapshot)
			);
			return { snapshot, status: "ready" as const };
		},
		Effect.catchTag("AssetReaderError", (error) =>
			Effect.succeed(
				readerFailure(
					`Could not read the saved DataTable: ${error.message}`,
					"Choose a DataTable .uasset from a supported Unreal project and verify the saved-asset reader is available."
				)
			)
		)
	);

	const loadLiveTable = Effect.fn("ShedAuthoring.loadLiveTable")(function* (objectPath: string) {
		const connectionResult = yield* getConnectionResult();
		if (Result.isFailure(connectionResult)) {
			return readerFailure(
				"The live authoring connection is unavailable",
				"Verify Unreal is connected, then refresh the project catalog."
			);
		}
		return yield* connectionResult.success.getTableSnapshot(objectPath).pipe(
			Effect.flatMap((snapshot) =>
				Ref.update(snapshots, (current) => new Map(current).set(objectPath, snapshot)).pipe(
					Effect.as({ snapshot, status: "ready" as const })
				)
			),
			Effect.catchTag("UnrealConnectionError", (error) =>
				configurationService.remoteControlEndpoint.pipe(
					Effect.flatMap((endpoint) => Cache.invalidate(connectionCache, endpoint)),
					Effect.as(
						readerFailure(
							`Could not read the live DataTable: ${error.message}`,
							"Verify Unreal is connected, then refresh the project catalog."
						)
					)
				)
			)
		);
	});

	const refreshCatalog = Effect.fn("ShedAuthoring.refreshCatalog")(function* (
		project: Extract<ConfiguredProject, { readonly status: "configured" }>
	) {
		// Answered by the host's project index. In Workbench that is the one inventory the
		// workspace already built, so opening this route no longer re-enumerates the project.
		const savedCatalogResult = yield* savedTableIndex.savedTables.pipe(Effect.result);
		if (Result.isFailure(savedCatalogResult)) {
			return catalogReaderFailure(
				`Could not discover saved DataTables: ${savedCatalogResult.failure.message}`
			);
		}
		const savedCatalog = savedCatalogResult.success;
		if (savedCatalog.projectRoot !== project.projectRoot) {
			return catalogReaderFailure(
				"The selected project changed while discovering tables. Refresh the catalog."
			);
		}
		const connectionResult = yield* getConnectionResult();
		const liveConnection = Result.isSuccess(connectionResult)
			? Option.some(connectionResult.success)
			: Option.none<UnrealAuthoringConnection>();

		const discovered = yield* Option.match(liveConnection, {
			onNone: () => catalog.discover({ projectRoot: project.projectRoot, savedCatalog }),
			onSome: (connection) =>
				catalog
					.discover({ projectRoot: project.projectRoot, savedCatalog })
					.pipe(Effect.provideService(AuthoringLiveConnection, connection))
		});
		if (discovered.diagnostics.some((diagnostic) => diagnostic.authority === "live")) {
			const endpoint = yield* configurationService.remoteControlEndpoint;
			yield* Cache.invalidate(connectionCache, endpoint);
		}

		const assetPaths = new Map<string, string>();
		for (const table of savedCatalog.tables) assetPaths.set(table.objectPath, table.assetPath);
		const liveObjectPaths = new Set<string>();
		for (const table of discovered.tables) {
			if (table.authorities.some((authority) => authority.authority === "live")) {
				liveObjectPaths.add(table.objectPath);
			}
		}
		yield* Ref.set(catalogIndex, { assetPaths, liveObjectPaths });

		return {
			diagnostics: [
				...(Result.isFailure(connectionResult)
					? [
							{
								code: "live_connection_unavailable",
								message: connectionResult.failure.message
							}
						]
					: []),
				...discovered.diagnostics.map(({ code, message, path }) => ({
					code,
					message,
					...(path ? { path } : undefined)
				}))
			],
			status: "ready" as const,
			tables: discovered.tables.map(
				({ authorities, divergence, kind, objectPath, parentTables, rowStruct }) => ({
					authorities: authorities.map((authority) => authority.authority),
					completeness:
						(
							authorities.find((authority) => authority.authority === "live") ??
							authorities[0]
						)?.completeness ?? "partial",
					divergence: divergence.status === "detected" ? divergence.fields : [],
					kind,
					objectPath,
					parentTables,
					rowStruct
				})
			)
		};
	});

	const configuredTable = Effect.gen(function* () {
		const authoringAsset = yield* configurationService.authoringAsset;
		if (authoringAsset.status !== "configured") {
			return { status: "not_configured" as const };
		}
		return yield* loadSavedTable(authoringAsset.path);
	}).pipe(Effect.withSpan("ShedAuthoring.configuredTable"));

	const configuredCatalog = Effect.gen(function* () {
		const project = yield* configurationService.project;
		if (project.status !== "configured") {
			return { status: "not_configured" as const };
		}
		return yield* refreshCatalog(project);
	}).pipe(Effect.withSpan("ShedAuthoring.configuredCatalog"));

	const catalogProgress = Effect.suspend(() =>
		assetReader.catalogProgress === undefined
			? Effect.succeed({
					cacheHits: 0,
					phase: "idle" as const,
					processedAssets: 0,
					tablesFound: 0,
					totalAssets: 0
				})
			: assetReader.catalogProgress
	).pipe(Effect.withSpan("ShedAuthoring.catalogProgress"));

	const chooseTable = Effect.gen(function* () {
		const choice = yield* filePicker
			.chooseFile({
				extensions: ["uasset"],
				title: "Open a saved Unreal DataTable"
			})
			.pipe(
				Effect.mapError(
					(error) =>
						new AuthoringClientError({
							cause: error,
							message: error.message,
							operation: "authoring.chooseTable",
							recovery: error.recovery,
							retrySafe: error.retrySafe,
							nextStep: error.nextStep
						})
				)
			);
		if (choice.status === "cancelled") return { status: "cancelled" as const };
		return yield* loadSavedTable(choice.path);
	}).pipe(Effect.withSpan("ShedAuthoring.chooseTable"));

	const openCatalogTable = Effect.fn("ShedAuthoring.openCatalogTable")(function* (
		objectPath: string,
		authority: AuthoringAuthority
	) {
		let index = yield* Ref.get(catalogIndex);
		let assetPath = index.assetPaths.get(objectPath);
		// Resolving the configured project can cost a project-wide index, so it is deferred
		// to the miss path. A table the catalog already indexed opens without touching it.
		if (!assetPath && !index.liveObjectPaths.has(objectPath)) {
			const project = yield* configurationService.project;
			if (project.status === "configured") {
				yield* refreshCatalog(project);
				index = yield* Ref.get(catalogIndex);
				assetPath = index.assetPaths.get(objectPath);
			}
		}
		if (authority === "live") {
			return index.liveObjectPaths.has(objectPath)
				? yield* loadLiveTable(objectPath)
				: readerFailure(
						`The live editor does not expose ${objectPath}.`,
						"Refresh the catalog, reconnect Unreal, or select Saved package."
					);
		}
		if (assetPath) return yield* loadSavedTable(assetPath);
		return readerFailure(
			`The saved project no longer contains ${objectPath}.`,
			"Refresh the catalog or choose another saved DataTable."
		);
	});

	const beginSession = Effect.fn("ShedAuthoring.beginSession")(function* (objectPath: string) {
		if (Option.isNone(sessions)) {
			return sessionFailure({ message: "UE_SHED_PROJECT_ROOT is not configured" });
		}
		const service = sessions.value;
		return yield* Effect.gen(function* () {
			const loaded = yield* Ref.get(snapshots);
			const snapshot = loaded.get(objectPath);
			if (!snapshot) {
				return sessionFailure({
					message: `No loaded snapshot exists for ${objectPath}`
				});
			}
			const listed = yield* service.list;
			const existingSessions = listed.sessions.filter((candidate) =>
				candidate.tableObjectPaths.includes(objectPath)
			);
			for (const existing of existingSessions) {
				const existingDocument = yield* service.open(existing.id);
				const isInert =
					existingDocument.draft.undoPointer === 0 &&
					existingDocument.draft.awaitingSave.length === 0 &&
					existingDocument.pendingOperation.kind === "none";
				if (isInert) {
					yield* service.discard(existing.id);
					continue;
				}
				const existingSnapshot = existingDocument.draft.base[objectPath];
				if (
					existingSnapshot?.authority.kind !== snapshot.authority.kind ||
					fingerprintTable(existingSnapshot) !== fingerprintTable(snapshot)
				)
					continue;
				const document =
					existing.lifecycle === "closed"
						? yield* service.resume(existing.id)
						: existingDocument;
				return { status: "ready" as const, view: sessionView(document, objectPath) };
			}
			const document = yield* service.create([snapshot]);
			return { status: "ready" as const, view: sessionView(document, objectPath) };
		}).pipe(
			Effect.catchTag(
				[
					"InvalidSessionIdError",
					"SessionNotFoundError",
					"AuthoringSessionStorageError",
					"SessionCorruptError",
					"AuthoringSessionTransitionError",
					"DraftIntentError"
				],
				toSessionFailure
			)
		);
	});

	const listSessions = Effect.gen(function* () {
		if (Option.isNone(sessions)) {
			return sessionFailure({ message: "UE_SHED_PROJECT_ROOT is not configured" });
		}
		return yield* sessions.value.list.pipe(
			Effect.map((result) => ({
				diagnostics: result.diagnostics.map(({ code, message }) => ({ code, message })),
				sessions: result.sessions.filter(
					(session) => session.commandCount > 0 || session.needsSave
				),
				status: "ready" as const
			})),
			Effect.catchTag("AuthoringSessionStorageError", toSessionFailure)
		);
	}).pipe(Effect.withSpan("ShedAuthoring.listSessions"));

	const openSession = Effect.fn("ShedAuthoring.openSession")(function* (sessionId: string) {
		if (Option.isNone(sessions)) {
			return sessionFailure({ message: "UE_SHED_PROJECT_ROOT is not configured" });
		}
		const service = sessions.value;
		return yield* service.open(sessionId).pipe(
			Effect.filterOrElse(
				(document) => !(document.lifecycle === "closed"),
				() => service.resume(sessionId)
			),
			Effect.map(documentView),
			Effect.catchTag(
				[
					"InvalidSessionIdError",
					"SessionNotFoundError",
					"AuthoringSessionStorageError",
					"SessionCorruptError",
					"AuthoringSessionTransitionError",
					"DraftIntentError"
				],
				toSessionFailure
			)
		);
	});

	const discardSession = Effect.fn("ShedAuthoring.discardSession")(function* (sessionId: string) {
		if (Option.isNone(sessions)) {
			return sessionFailure({ message: "UE_SHED_PROJECT_ROOT is not configured" });
		}
		return yield* sessions.value
			.discard(sessionId)
			.pipe(
				Effect.andThen(listSessions),
				Effect.catchTag(
					[
						"InvalidSessionIdError",
						"SessionNotFoundError",
						"AuthoringSessionStorageError",
						"SessionCorruptError",
						"AuthoringSessionTransitionError",
						"DraftIntentError"
					],
					toSessionFailure
				)
			);
	});

	const editSession = Effect.fn("ShedAuthoring.editSession")(function* (
		intent: AuthoringSessionIntent
	) {
		if (Option.isNone(sessions)) {
			return sessionFailure({ message: "UE_SHED_PROJECT_ROOT is not configured" });
		}
		const service = sessions.value;
		const transition =
			intent.kind === "set_cells"
				? service.setCells({
						edits: intent.edits,
						sessionId: intent.sessionId,
						tableObjectPath: intent.tableObjectPath
					})
				: intent.kind === "add_row"
					? service.addRow({
							sessionId: intent.sessionId,
							tableObjectPath: intent.tableObjectPath,
							rowName: intent.rowName,
							...(intent.atIndex === undefined
								? undefined
								: { atIndex: intent.atIndex })
						})
					: intent.kind === "duplicate_row"
						? service.duplicateRow({
								sessionId: intent.sessionId,
								tableObjectPath: intent.tableObjectPath,
								rowName: intent.rowName,
								sourceRowId: intent.sourceRowId,
								...(intent.atIndex === undefined
									? undefined
									: { atIndex: intent.atIndex })
							})
						: intent.kind === "remove_row"
							? service.removeRow({
									sessionId: intent.sessionId,
									tableObjectPath: intent.tableObjectPath,
									rowId: intent.rowId
								})
							: intent.kind === "rename_row"
								? service.renameRow({
										sessionId: intent.sessionId,
										tableObjectPath: intent.tableObjectPath,
										rowId: intent.rowId,
										rowName: intent.rowName
									})
								: service.reorderRows({
										sessionId: intent.sessionId,
										tableObjectPath: intent.tableObjectPath,
										rowIds: intent.rowIds
									});
		return yield* transition.pipe(
			Effect.map((document) => ({
				status: "ready" as const,
				view: sessionView(document, intent.tableObjectPath)
			})),
			Effect.catchTag(
				[
					"InvalidSessionIdError",
					"SessionNotFoundError",
					"AuthoringSessionStorageError",
					"SessionCorruptError",
					"AuthoringSessionTransitionError",
					"DraftIntentError"
				],
				toSessionFailure
			)
		);
	});

	const reviewSession = Effect.fn("ShedAuthoring.reviewSession")(function* (sessionId: string) {
		if (Option.isNone(sessions)) {
			return { ...sessionFailure({ message: "UE_SHED_PROJECT_ROOT is not configured" }) };
		}
		return yield* sessions.value.review(sessionId).pipe(
			Effect.map((review) => ({ review, status: "ready" as const })),
			Effect.catchTag(
				[
					"InvalidSessionIdError",
					"SessionNotFoundError",
					"AuthoringSessionStorageError",
					"SessionCorruptError",
					"AuthoringSessionTransitionError",
					"DraftIntentError"
				],
				toSessionFailure
			)
		);
	});

	const undoSession = Effect.fn("ShedAuthoring.undoSession")(function* (sessionId: string) {
		if (Option.isNone(sessions)) {
			return sessionFailure({ message: "UE_SHED_PROJECT_ROOT is not configured" });
		}
		return yield* sessions.value
			.undo(sessionId)
			.pipe(
				Effect.map(documentView),
				Effect.catchTag(
					[
						"InvalidSessionIdError",
						"SessionNotFoundError",
						"AuthoringSessionStorageError",
						"SessionCorruptError",
						"AuthoringSessionTransitionError",
						"DraftIntentError"
					],
					toSessionFailure
				)
			);
	});

	const redoSession = Effect.fn("ShedAuthoring.redoSession")(function* (sessionId: string) {
		if (Option.isNone(sessions)) {
			return sessionFailure({ message: "UE_SHED_PROJECT_ROOT is not configured" });
		}
		return yield* sessions.value
			.redo(sessionId)
			.pipe(
				Effect.map(documentView),
				Effect.catchTag(
					[
						"InvalidSessionIdError",
						"SessionNotFoundError",
						"AuthoringSessionStorageError",
						"SessionCorruptError",
						"AuthoringSessionTransitionError",
						"DraftIntentError"
					],
					toSessionFailure
				)
			);
	});

	const requireLiveConnection = (): Effect.Effect<
		UnrealAuthoringConnection,
		UnrealConnectionError | UnrealCapabilityError
	> =>
		configurationService.remoteControlEndpoint.pipe(
			Effect.flatMap((endpoint) => Cache.get(connectionCache, endpoint))
		);

	const applySession = Effect.fn("ShedAuthoring.applySession")(function* (sessionId: string) {
		if (Option.isNone(sessions)) {
			return sessionFailure({ message: "UE_SHED_PROJECT_ROOT is not configured" });
		}
		const service = sessions.value;
		return yield* Effect.gen(function* () {
			const connection = yield* requireLiveConnection();
			const limits = connection.manifest.authoringLimits;
			if (!limits) {
				return sessionFailure({
					message: "The editor did not negotiate authoring mutation limits"
				});
			}
			return yield* service
				.apply(sessionId, limits)
				.pipe(
					Effect.provide(authoringSessionLivePortLayer(connection)),
					Effect.map(documentView)
				);
		}).pipe(
			Effect.catchTag(
				[
					"UnrealConnectionError",
					"UnrealCapabilityError",
					"InvalidSessionIdError",
					"SessionNotFoundError",
					"AuthoringSessionStorageError",
					"SessionCorruptError",
					"AuthoringSessionTransitionError",
					"DraftIntentError",
					"AuthoringSessionLiveError"
				],
				(cause: SessionFailureCause) =>
					invalidateConnectionOnLiveFailure(cause).pipe(Effect.as(sessionFailure(cause)))
			)
		);
	});

	const reconcileSession = Effect.fn("ShedAuthoring.reconcileSession")(function* (
		sessionId: string
	) {
		if (Option.isNone(sessions)) {
			return sessionFailure({ message: "UE_SHED_PROJECT_ROOT is not configured" });
		}
		const service = sessions.value;
		return yield* Effect.gen(function* () {
			const connection = yield* requireLiveConnection();
			return yield* service
				.reconcileApply(sessionId)
				.pipe(
					Effect.provide(authoringSessionLivePortLayer(connection)),
					Effect.map(documentView)
				);
		}).pipe(
			Effect.catchTag(
				[
					"UnrealConnectionError",
					"UnrealCapabilityError",
					"InvalidSessionIdError",
					"SessionNotFoundError",
					"AuthoringSessionStorageError",
					"SessionCorruptError",
					"AuthoringSessionTransitionError",
					"DraftIntentError",
					"AuthoringSessionLiveError"
				],
				(cause: SessionFailureCause) =>
					invalidateConnectionOnLiveFailure(cause).pipe(Effect.as(sessionFailure(cause)))
			)
		);
	});

	const saveSession = Effect.fn("ShedAuthoring.saveSession")(function* (sessionId: string) {
		if (Option.isNone(sessions)) {
			return sessionFailure({ message: "UE_SHED_PROJECT_ROOT is not configured" });
		}
		const service = sessions.value;
		return yield* Effect.gen(function* () {
			const connection = yield* requireLiveConnection();
			return yield* service
				.save(sessionId)
				.pipe(
					Effect.provide(authoringSessionLivePortLayer(connection)),
					Effect.map(documentView)
				);
		}).pipe(
			Effect.catchTag(
				[
					"UnrealConnectionError",
					"UnrealCapabilityError",
					"InvalidSessionIdError",
					"SessionNotFoundError",
					"AuthoringSessionStorageError",
					"SessionCorruptError",
					"AuthoringSessionTransitionError",
					"DraftIntentError",
					"AuthoringSessionLiveError"
				],
				(cause: SessionFailureCause) =>
					invalidateConnectionOnLiveFailure(cause).pipe(Effect.as(sessionFailure(cause)))
			)
		);
	});

	return ShedAuthoring.of({
		applySession,
		beginSession,
		catalogProgress,
		chooseTable,
		configuredCatalog,
		configuredTable,
		discardSession,
		editSession,
		listSessions,
		openCatalogTable,
		openSession,
		reconcileSession,
		redoSession,
		reviewSession,
		saveSession,
		undoSession
	});
});

/** Capture project and endpoint together so live snapshots never cross editor targets. */
export const ShedAuthoringLive = Layer.effect(
	ShedAuthoring,
	Effect.gen(function* () {
		const configuration = yield* ShedHostConfiguration;
		const hosts = yield* Cache.makeWith(
			({ project, endpoint }: AuthoringTarget) =>
				makeShedAuthoring.pipe(
					Effect.provideService(ShedHostConfiguration, {
						...configuration,
						project: Effect.sync(() => project),
						remoteControlEndpoint: Effect.sync(() => endpoint)
					})
				),
			{ capacity: 16, timeToLive: () => Duration.infinity }
		);
		const selected = Effect.fn("ShedAuthoring.selected")(function* () {
			const project = yield* configuration.project;
			const endpoint = yield* configuration.remoteControlEndpoint;
			return yield* Cache.get(
				hosts,
				new AuthoringTarget({
					endpoint,
					project:
						project.status === "configured"
							? new ProjectSelection(project)
							: new NoProjectSelection(project)
				})
			);
		});
		return ShedAuthoring.of({
			applySession: (...args) =>
				selected().pipe(Effect.flatMap((host) => host.applySession(...args))),
			beginSession: (...args) =>
				selected().pipe(Effect.flatMap((host) => host.beginSession(...args))),
			catalogProgress: Effect.suspend(() =>
				selected().pipe(
					Effect.flatMap(
						(host) =>
							host.catalogProgress ??
							Effect.succeed({
								cacheHits: 0,
								phase: "idle" as const,
								processedAssets: 0,
								tablesFound: 0,
								totalAssets: 0
							})
					)
				)
			),
			chooseTable: Effect.suspend(() =>
				selected().pipe(Effect.flatMap((host) => host.chooseTable))
			),
			configuredCatalog: Effect.suspend(() =>
				selected().pipe(Effect.flatMap((host) => host.configuredCatalog))
			),
			configuredTable: Effect.suspend(() =>
				selected().pipe(Effect.flatMap((host) => host.configuredTable))
			),
			discardSession: (...args) =>
				selected().pipe(Effect.flatMap((host) => host.discardSession(...args))),
			editSession: (...args) =>
				selected().pipe(Effect.flatMap((host) => host.editSession(...args))),
			listSessions: Effect.suspend(() =>
				selected().pipe(Effect.flatMap((host) => host.listSessions))
			),
			openCatalogTable: (...args) =>
				selected().pipe(Effect.flatMap((host) => host.openCatalogTable(...args))),
			openSession: (...args) =>
				selected().pipe(Effect.flatMap((host) => host.openSession(...args))),
			reconcileSession: (...args) =>
				selected().pipe(Effect.flatMap((host) => host.reconcileSession(...args))),
			redoSession: (...args) =>
				selected().pipe(Effect.flatMap((host) => host.redoSession(...args))),
			reviewSession: (...args) =>
				selected().pipe(Effect.flatMap((host) => host.reviewSession(...args))),
			saveSession: (...args) =>
				selected().pipe(Effect.flatMap((host) => host.saveSession(...args))),
			undoSession: (...args) =>
				selected().pipe(Effect.flatMap((host) => host.undoSession(...args)))
		});
	})
);

/**
 * Provides all authoring operations from an explicit test implementation. Only optional
 * catalog progress defaults to idle; session and mutation behavior must be supplied by the
 * test.
 */
export function makeShedAuthoringTestLayer(
	service: Omit<ShedAuthoringApi, "catalogProgress"> &
		Partial<Pick<ShedAuthoringApi, "catalogProgress">>
): Layer.Layer<ShedAuthoring> {
	return Layer.succeed(
		ShedAuthoring,
		ShedAuthoring.of({
			catalogProgress:
				service.catalogProgress ??
				Effect.sync(() => ({
					cacheHits: 0,
					phase: "idle",
					processedAssets: 0,
					tablesFound: 0,
					totalAssets: 0
				})),
			...service
		})
	);
}

/**
 * Adapts ShedAuthoring to the UI-neutral AuthoringClient port. It delegates session
 * operations and catalog progress to the host; it does not own project selection or open a
 * file picker during construction.
 */
export const AuthoringClientLive = Layer.effect(
	AuthoringClient,
	Effect.map(ShedAuthoring, (authoring): AuthoringClientApi =>
		AuthoringClient.of({
			applySession: authoring.applySession,
			beginSession: authoring.beginSession,
			chooseTable: authoring.chooseTable,
			discardSession: authoring.discardSession,
			editSession: authoring.editSession,
			getCatalogProgress:
				authoring.catalogProgress ??
				Effect.sync(() => ({
					cacheHits: 0,
					phase: "idle" as const,
					processedAssets: 0,
					tablesFound: 0,
					totalAssets: 0
				})),
			listSessions: authoring.listSessions,
			loadConfiguredCatalog: authoring.configuredCatalog,
			loadConfiguredTable: authoring.configuredTable,
			openCatalogTable: authoring.openCatalogTable,
			openSession: authoring.openSession,
			reconcileSession: authoring.reconcileSession,
			redoSession: authoring.redoSession,
			reviewSession: authoring.reviewSession,
			saveSession: authoring.saveSession,
			undoSession: authoring.undoSession
		})
	)
);
