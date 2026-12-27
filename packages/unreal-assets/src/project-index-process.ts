import type {
	UAssetIoOperation,
	UAssetIoProjectIndexDependencyQuery,
	UAssetIoProjectIndexEdges,
	UAssetIoProjectIndexHeaderFilter,
	UAssetIoProjectIndexProjectedQuery,
	UAssetIoProjectIndexQuery,
	UAssetIoProjectIndexFilter
} from "@ue-shed/protocol";
import { Effect, Exit, Layer, Metric, Scope, Semaphore, Stream, Schema } from "effect";
import { mkdtemp, open, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { AssetReaderConfiguration, AssetReaderProtocolObservation } from "./asset-reader.js";
import { DEFAULT_CATALOG_TIMEOUT_MS, MAX_PROTOCOL_OUTPUT_BYTES } from "./asset-reader.js";
import {
	type ProjectIndexCount,
	type ProjectIndexFilter,
	type ProjectIndexHeaderFilter,
	ProjectIndexCountResult,
	decodeProjectIndexCount,
	type ProjectIndexCacheRoot,
	type ProjectIndexError,
	type ProjectIndexPage,
	type ProjectIndexEdges,
	type ProjectIndexQuery,
	type ProjectIndexApi,
	type ProjectIndexImportTarget,
	type ProjectIndexRefreshTarget,
	type ProjectIndexStatus,
	type ProjectIndexSummary,
	type ProjectIndexTarget,
	ProjectIndex,
	ProjectIndexAlreadyExists,
	ProjectIndexCacheRoot as CacheRootSchema,
	ProjectIndexConfig,
	ProjectIndexRefreshEvent,
	ProjectIndexIncompatibleWorker,
	ProjectIndexRefreshFailed,
	ProjectIndexUnavailable,
	decodeProjectIndexPage,
	projectProjectIndexHeader,
	projectIndexConfigLayer,
	isProjectIndexAlreadyExists,
	isProjectIndexError
} from "./project-index.js";
import {
	decodeProjectIndexWirePage,
	decodeProjectIndexDictionaryPage,
	decodeProjectIndexWireSummary,
	mapProjectIndexProgress,
	mapProjectIndexProtocolFailure
} from "./project-index-protocol.js";
import {
	ProtocolStreamFailure,
	type ProtocolEvent,
	refreshProtocolSessionFactory,
	UassetProtocolSession,
	makeProtocolRequest,
	runUassetProtocolEvents
} from "./protocol-transport.js";

/**
 * Effect histogram of native refresh/rebuild wall time in milliseconds. Export with the
 * host's metrics layer to observe catalog update latency.
 */
export const projectIndexRefreshDuration = Metric.histogram(
	"ue_shed_project_index_refresh_duration_ms",
	{
		boundaries: [10, 50, 100, 250, 1_000, 5_000, 15_000, 60_000, 300_000],
		description: "Wall time for a Project Index refresh or rebuild worker"
	}
);
/**
 * Effect histogram of bounded native catalog query wall time in milliseconds. This measures
 * the adapter operation rather than renderer presentation latency.
 */
export const projectIndexQueryDuration = Metric.histogram(
	"ue_shed_project_index_query_duration_ms",
	{
		boundaries: [1, 5, 10, 25, 50, 100, 250, 1_000, 5_000],
		description: "Wall time for a bounded Project Index query"
	}
);
/**
 * Cumulative count of packages whose header evidence was rebuilt during refresh. It does not
 * count unchanged packages reused from the catalog.
 */
export const projectIndexChangedPackages = Metric.counter(
	"ue_shed_project_index_changed_packages_total",
	{
		description: "Packages whose header evidence was rebuilt during refresh",
		incremental: true
	}
);
/**
 * Cumulative packages removed by committed refreshes. A refresh that never commits does not
 * establish a new inventory.
 */
export const projectIndexRemovedPackages = Metric.counter(
	"ue_shed_project_index_removed_packages_total",
	{
		description: "Packages removed when a refresh committed",
		incremental: true
	}
);
/**
 * Gauge of the latest committed catalog generation observed by this process. Query
 * correctness still requires the explicit generation carried by each request/result.
 */
export const projectIndexGeneration = Metric.gauge("ue_shed_project_index_generation", {
	description: "Latest committed Project Index generation observed by this process"
});
/**
 * Gauge of catalog storage bytes reported after successful refresh. It measures persistent
 * cache size rather than JS heap or process RSS.
 */
export const projectIndexCacheBytes = Metric.gauge("ue_shed_project_index_cache_bytes", {
	description: "Catalog storage bytes reported after a successful refresh"
});
/**
 * Cumulative native catalog evidence-row writes reported after refresh. This is
 * worker-reported work rather than an estimate based on package count.
 */
export const projectIndexEvidenceWrites = Metric.counter(
	"ue_shed_project_index_evidence_writes_total",
	{
		description: "Committed Catalog evidence-row writes reported after refresh",
		incremental: true
	}
);
/**
 * Cumulative corrupt/incompatible catalog quarantines observed before refresh. Hosts can
 * surface recurring corruption without parsing diagnostic prose.
 */
export const projectIndexQuarantines = Metric.counter("ue_shed_project_index_quarantine_total", {
	description: "Corrupt or incompatible Catalog quarantines observed before refresh",
	incremental: true
});
/**
 * Effect frequency metric for native catalog protocol terminal states. A partial result
 * remains distinct from complete success or cancellation.
 */
export const projectIndexTerminalState = Metric.frequency("ue_shed_project_index_terminal_total", {
	description: "Project Index protocol terminal states"
});

/**
 * Named collection of Project Index timing, storage, generation and outcome metrics. Hosts
 * choose their own Effect metrics exporter.
 */
export const projectIndexMetrics = {
	cacheBytes: projectIndexCacheBytes,
	changedPackages: projectIndexChangedPackages,
	evidenceWrites: projectIndexEvidenceWrites,
	generation: projectIndexGeneration,
	queryDuration: projectIndexQueryDuration,
	quarantines: projectIndexQuarantines,
	refreshDuration: projectIndexRefreshDuration,
	removedPackages: projectIndexRemovedPackages,
	terminalState: projectIndexTerminalState
};

/**
 * Native executable, request timeout in milliseconds and optional path-free observer hooks.
 * The host owns configuration; benchmark hooks must not be mistaken for product evidence.
 */
export interface ProjectIndexProcessConfiguration {
	readonly executable: string;
	/** Path-free native diagnostics used by benchmark and host attribution hooks. */
	readonly projectIndexDiagnosticObserver?: (event: {
		readonly code: string;
		readonly message: string;
	}) => void;
	readonly protocolObserver?: (event: AssetReaderProtocolObservation) => void;
	readonly timeoutMs: number;
}

const toWireEdges = (edges: ProjectIndexEdges): UAssetIoProjectIndexEdges => ({
	...(edges.hard === undefined ? undefined : { hard: edges.hard }),
	...(edges.game === undefined ? undefined : { game: edges.game }),
	...(edges.build === undefined ? undefined : { build: edges.build })
});

type WireQuery =
	| UAssetIoProjectIndexQuery
	| UAssetIoProjectIndexDependencyQuery
	| UAssetIoProjectIndexProjectedQuery;

const toWireHeaderFilter = (filter: ProjectIndexHeaderFilter): UAssetIoProjectIndexHeaderFilter => {
	switch (filter._tag) {
		case "ExactClasses":
			return { kind: "exact_classes", values: [...filter.values] };
		case "ClassPrefixes":
			return { kind: "class_prefixes", values: [...filter.values] };
		case "ClassNameSuffixes":
			return { kind: "class_name_suffixes", values: [...filter.values] };
		case "SerializedNames":
			return { kind: "serialized_names", values: [...filter.values] };
	}
};

const toWireQuery = (request: ProjectIndexQuery): WireQuery => {
	const base = {
		expectedGeneration: request.expectedGeneration,
		limit: request.limit,
		projectId: request.projectId,
		...(request.cursor === undefined ? undefined : { cursor: request.cursor })
	};
	switch (request._tag) {
		case "Inventory":
			return { kind: "inventory", ...base };
		case "Maps":
			return { kind: "maps", ...base };
		case "ExactClasses": {
			const query = { kind: "exact_classes" as const, ...base, values: [...request.values] };
			return request.fields === undefined ? query : { ...query, fields: [...request.fields] };
		}
		case "ClassPrefixes": {
			const query = { kind: "class_prefixes" as const, ...base, values: [...request.values] };
			return request.fields === undefined ? query : { ...query, fields: [...request.fields] };
		}
		case "ClassNameSuffixes": {
			const query = {
				kind: "class_name_suffixes" as const,
				...base,
				values: [...request.values]
			};
			return request.fields === undefined ? query : { ...query, fields: [...request.fields] };
		}
		case "SerializedNames": {
			const query = {
				kind: "serialized_names" as const,
				...base,
				values: [...request.values]
			};
			return request.fields === undefined ? query : { ...query, fields: [...request.fields] };
		}
		case "Union":
			return {
				kind: "union",
				...base,
				filters: request.filters.map(toWireHeaderFilter),
				...(request.fields === undefined ? undefined : { fields: [...request.fields] })
			};
		case "Dependencies":
		case "Dependents": {
			const walk = {
				...base,
				paths: [...request.paths],
				...(request.transitive === undefined
					? undefined
					: { transitive: request.transitive }),
				...(request.edges === undefined ? undefined : { edges: toWireEdges(request.edges) })
			};
			if (request._tag === "Dependencies") return { kind: "dependencies", ...walk };
			return {
				kind: "dependents",
				...walk,
				...(request.classes === undefined ? undefined : { classes: [...request.classes] })
			};
		}
	}
};

const isDependencyQuery = (query: WireQuery): query is UAssetIoProjectIndexDependencyQuery =>
	query.kind === "dependencies" || query.kind === "dependents";

/** A v1.27 query: a union, or a header query that names its fields. */
const isProjectedQuery = (query: WireQuery): query is UAssetIoProjectIndexProjectedQuery =>
	query.kind === "union" || ("fields" in query && query.fields !== undefined);

/** The query operation for a domain query, in the request shape its contract minor allows. */
const toQueryOperation = (
	cacheRoot: ProjectIndexCacheRoot,
	request: ProjectIndexQuery
): UAssetIoOperation => {
	const query = toWireQuery(request);
	if (isProjectedQuery(query))
		return { cacheRoot, kind: "project_index_query", pageEncoding: "dictionary", query };
	return isDependencyQuery(query)
		? { cacheRoot, kind: "project_index_query", pageEncoding: "dictionary", query }
		: { cacheRoot, kind: "project_index_query", pageEncoding: "dictionary", query };
};

/**
 * The refresh or rebuild operation for a target. Scope, change and path fields are present only
 * when set, so older workers still serve plain requests; a rebuild walks the project regardless
 * of changed paths.
 */
const refreshOperation = (
	cacheRoot: ProjectIndexCacheRoot,
	target: ProjectIndexRefreshTarget,
	operation: "refresh" | "rebuild"
): UAssetIoOperation => {
	const fields = {
		cacheRoot,
		projectRoot: target.projectRoot,
		...(target.plugins === undefined ? undefined : { plugins: target.plugins }),
		...(target.changes === undefined ? undefined : { changes: target.changes })
	};
	const { maximumChanges } = target;
	const changedPaths = operation === "refresh" ? (target.changedPaths ?? []) : [];
	if (changedPaths.length > 0)
		return {
			...fields,
			kind: "project_index_refresh",
			...(maximumChanges === undefined ? undefined : { maximumChanges }),
			changedPaths: [...changedPaths]
		};
	if (operation === "rebuild")
		return maximumChanges === undefined
			? { ...fields, kind: "project_index_rebuild" }
			: { ...fields, kind: "project_index_rebuild", maximumChanges };
	return maximumChanges === undefined
		? { ...fields, kind: "project_index_refresh" }
		: { ...fields, kind: "project_index_refresh", maximumChanges };
};

/** The import operation for a target whose changed paths are in `changedPathsFile`. */
const importOperation = (
	cacheRoot: ProjectIndexCacheRoot,
	target: ProjectIndexImportTarget,
	changedPathsFile: string
): UAssetIoOperation => ({
	cacheRoot,
	kind: "project_index_import",
	projectRoot: target.projectRoot,
	snapshotPath: target.snapshot,
	changedPathsFile,
	...(target.plugins === undefined ? undefined : { plugins: target.plugins }),
	...(target.changes === undefined ? undefined : { changes: target.changes }),
	...(target.maximumChanges === undefined
		? undefined
		: { maximumChanges: target.maximumChanges }),
	...(target.onlyReadOnly === undefined ? undefined : { onlyReadOnly: target.onlyReadOnly }),
	...(target.force === undefined ? undefined : { force: target.force })
});

/** Paths written to the changed-path file per write. */
const CHANGED_PATHS_PER_WRITE = 4_096;

/**
 * Writes `paths` one per line to `changed-paths.txt` in a new private directory, a batch at a time,
 * and returns the directory. The caller removes it.
 */
async function writeChangedPaths(paths: ReadonlyArray<string>): Promise<string> {
	const directory = await mkdtemp(join(tmpdir(), "ue-shed-import-"));
	try {
		const file = await open(join(directory, "changed-paths.txt"), "wx", 0o600);
		try {
			for (let start = 0; start < paths.length; start += CHANGED_PATHS_PER_WRITE) {
				const batch = paths.slice(start, start + CHANGED_PATHS_PER_WRITE);
				// Unlike `write`, `writeFile` appends the whole batch or fails: a lost path would
				// silently vouch for its file.
				await file.writeFile(batch.join("\n") + "\n", "utf8");
			}
		} finally {
			await file.close();
		}
		return directory;
	} catch (cause) {
		await rm(directory, { force: true, recursive: true });
		throw cause;
	}
}

const toWireFilter = (filter: ProjectIndexFilter): UAssetIoProjectIndexFilter => {
	switch (filter._tag) {
		case "Maps":
			return { kind: "maps" };
		case "ExactClasses":
			return { kind: "exact_classes", values: filter.values };
		case "ClassPrefixes":
			return { kind: "class_prefixes", values: filter.values };
		case "ClassNameSuffixes":
			return { kind: "class_name_suffixes", values: filter.values };
		case "SerializedNames":
			return { kind: "serialized_names", values: filter.values };
	}
};

const makeRequest = (
	operation: UAssetIoOperation,
	timeoutMs: number
): ReturnType<typeof makeProtocolRequest> =>
	makeProtocolRequest(
		operation,
		{
			maximumOutputBytes: MAX_PROTOCOL_OUTPUT_BYTES,
			timeoutMs
		},
		{
			contractMinor: contractMinorFor(operation)
		}
	);

/**
 * The contract minor an operation's request names: the oldest that carries it (v1.23 for
 * dependency walks, v1.27 for unions and header fields), and v1.26 for status, refresh and
 * rebuild, whose summaries carry the inventory digest from v1.26 on. A worker that predates a
 * minor still serves a request that uses none of that minor's fields.
 */
const contractMinorFor = (operation: UAssetIoOperation): number => {
	switch (operation.kind) {
		case "project_index_count":
			return 4;
		case "project_index_query":
			return isProjectedQuery(operation.query)
				? 27
				: isDependencyQuery(operation.query)
					? 23
					: 9;
		case "project_index_status":
		case "project_index_refresh":
		case "project_index_rebuild":
			return 26;
		case "project_index_import":
			return 29;
		default:
			return 1;
	}
};

const mapStreamFailure = (cause: unknown, sawAccepted: boolean): ProjectIndexError => {
	if (cause instanceof ProtocolStreamFailure) {
		return mapProjectIndexProtocolFailure({
			sawAccepted,
			stderr: cause.stderr ?? cause.message,
			...(cause.exitCode === undefined ? undefined : { exitCode: cause.exitCode })
		});
	}
	if (isProjectIndexError(cause)) return cause;
	return new ProjectIndexRefreshFailed({
		message: "The Project Index operation failed outside its protocol contract.",
		cause,
		recovery: "Retry the Project Index operation, or rebuild the Catalog if it persists.",
		retrySafe: true,
		nextStep: "retry"
	});
};

const parseMetricsDiagnostic = (
	message: string
): {
	readonly committedRows: number;
	readonly durationMs: number;
	readonly storageBytes: number;
} | null => {
	const match = /committed_rows=(\d+).*storage_bytes=(\d+).*duration_ms=(\d+)/.exec(message);
	if (match === null) return null;
	return {
		committedRows: Number(match[1]),
		storageBytes: Number(match[2]),
		durationMs: Number(match[3])
	};
};

const recordRefreshMetrics = (
	summary: ProjectIndexSummary,
	extras: {
		readonly committedRows?: number;
		readonly durationMs?: number;
		readonly quarantined: boolean;
		readonly storageBytes?: number;
		readonly terminal: string;
	}
): Effect.Effect<void> =>
	Effect.all([
		Metric.update(projectIndexChangedPackages, summary.changedPackages),
		Metric.update(projectIndexRemovedPackages, summary.removedPackages),
		Metric.update(projectIndexGeneration, summary.generation),
		Metric.update(projectIndexTerminalState, extras.terminal),
		...(extras.durationMs === undefined
			? []
			: [Metric.update(projectIndexRefreshDuration, extras.durationMs)]),
		...(extras.storageBytes === undefined
			? []
			: [Metric.update(projectIndexCacheBytes, extras.storageBytes)]),
		...(extras.committedRows === undefined
			? []
			: [Metric.update(projectIndexEvidenceWrites, extras.committedRows)]),
		...(extras.quarantined ? [Metric.update(projectIndexQuarantines, 1)] : [])
	]).pipe(Effect.asVoid);

/**
 * Lets refreshes through one at a time, in order. A caller that aborts while it waits leaves at
 * once; the next caller still waits for the refresh ahead of it.
 */
class RefreshQueue {
	private tail: Promise<void> = Promise.resolve();

	async enter(signal: AbortSignal | undefined): Promise<() => void> {
		const ahead = this.tail;
		let leave!: () => void;
		const left = new Promise<void>((resolve) => {
			leave = resolve;
		});
		this.tail = ahead.then(() => left);
		try {
			await untilAborted(ahead, signal);
		} catch (cause) {
			leave();
			throw cause;
		}
		return leave;
	}
}

/** `promise`, or a rejection as soon as `signal` aborts. */
function untilAborted(promise: Promise<void>, signal: AbortSignal | undefined): Promise<void> {
	if (signal === undefined) return promise;
	if (signal.aborted)
		return Promise.reject(new ProtocolStreamFailure("process", "Protocol aborted"));
	return new Promise<void>((resolvePromise, rejectPromise) => {
		const onAbort = () =>
			rejectPromise(new ProtocolStreamFailure("process", "Protocol aborted"));
		signal.addEventListener("abort", onAbort, { once: true });
		promise.then(
			() => {
				signal.removeEventListener("abort", onAbort);
				resolvePromise();
			},
			(cause: unknown) => {
				signal.removeEventListener("abort", onAbort);
				rejectPromise(cause);
			}
		);
	});
}

/** The refresh worker: a long-lived session that only refreshes, so queries never wait on one. */
interface RefreshWorker {
	readonly queue: RefreshQueue;
	readonly session: UassetProtocolSession;
}

/**
 * The events of one refresh from the refresh session. A worker that predates session refreshes
 * rejects the request before doing any work; it is asked again through a one-off process.
 */
async function* refreshProtocolEvents(
	configuration: ProjectIndexProcessConfiguration,
	worker: RefreshWorker,
	request: ReturnType<typeof makeRequest>,
	signal: AbortSignal | undefined
): AsyncGenerator<ProtocolEvent> {
	const leave = await worker.queue.enter(signal);
	try {
		let unsupported = false;
		for await (const event of worker.session.events({
			request,
			signal,
			telemetryOperation: "project_index",
			timeoutMs: configuration.timeoutMs
		})) {
			if (event.kind === "failed" && event.code === "unsupported_session_operation") {
				unsupported = true;
				continue;
			}
			if (!unsupported) yield event;
		}
		if (unsupported)
			yield* runUassetProtocolEvents({
				configuration,
				request,
				signal,
				timeoutMs: configuration.timeoutMs
			});
	} finally {
		leave();
	}
}

async function* refreshEventStream(
	configuration: ProjectIndexProcessConfiguration,
	worker: RefreshWorker,
	wire: UAssetIoOperation,
	operation: "refresh" | "rebuild" | "import",
	signal: AbortSignal | undefined
): AsyncGenerator<ProjectIndexRefreshEvent, void, void> {
	yield ProjectIndexRefreshEvent.cases.Started.make({ operation });
	const request = makeRequest(wire, configuration.timeoutMs);
	let sawAccepted = false;
	let quarantined = false;
	let metrics: ReturnType<typeof parseMetricsDiagnostic> = null;
	let summary: ProjectIndexSummary | undefined;
	try {
		for await (const event of refreshProtocolEvents(configuration, worker, request, signal)) {
			if (event.kind === "accepted") {
				sawAccepted = true;
				continue;
			}
			if (event.kind === "progress") {
				const progress = mapProjectIndexProgress(event);
				if (progress !== undefined) yield progress;
				continue;
			}
			if (event.kind === "diagnostic") {
				if (event.code === "catalog_quarantined") quarantined = true;
				if (
					event.code === "catalog_quarantined" ||
					event.code === "project_index_metrics"
				) {
					try {
						configuration.projectIndexDiagnosticObserver?.({
							code: event.code,
							message: event.message
						});
					} catch {
						// Optional measurement hooks must never change Project Index behavior.
					}
				}
				if (event.code === "project_index_metrics") {
					metrics = parseMetricsDiagnostic(event.message);
				}
				continue;
			}
			if (event.kind === "result" && event.result.kind === "project_index_summary") {
				summary = decodeProjectIndexWireSummary(event.result.summary);
				yield ProjectIndexRefreshEvent.cases.Completed.make({ summary });
				continue;
			}
			if (event.kind === "failed" && event.code === "project_index_exists") {
				throw new ProjectIndexAlreadyExists({
					message: event.message,
					recovery:
						"Refresh the existing Project Index instead, or import with force: true to replace it with the snapshot.",
					retrySafe: false,
					nextStep: "fix_input"
				});
			}
			if (event.kind === "failed" || event.kind === "rejected") {
				throw mapProjectIndexProtocolFailure({ event, sawAccepted });
			}
			if (event.kind === "result") {
				throw new ProjectIndexUnavailable({
					message: `Unexpected Project Index result kind ${event.result.kind}.`,
					recovery: "Upgrade to a paired uasset-io worker, then retry.",
					retrySafe: false,
					nextStep: "escalate"
				});
			}
		}
	} catch (cause) {
		throw isProjectIndexAlreadyExists(cause) ? cause : mapStreamFailure(cause, sawAccepted);
	}
	if (summary === undefined) {
		throw new ProjectIndexRefreshFailed({
			message: "Project Index refresh completed without a summary.",
			recovery: "Retry the refresh, or rebuild the Catalog if it persists.",
			retrySafe: true,
			nextStep: "retry"
		});
	}
	await Effect.runPromise(
		recordRefreshMetrics(summary, {
			quarantined,
			terminal: "complete",
			...(metrics === null
				? undefined
				: {
						committedRows: metrics.committedRows,
						durationMs: metrics.durationMs,
						storageBytes: metrics.storageBytes
					})
		})
	);
}

/**
 * Reads status through the model's long-lived reader session, so a status check does not start a
 * process. A reader that predates session status rejects it before doing any work; that reader is
 * asked again through a one-off process.
 */
async function collectStatus(
	configuration: ProjectIndexProcessConfiguration,
	session: UassetProtocolSession,
	cacheRoot: ProjectIndexCacheRoot,
	target: ProjectIndexTarget,
	signal: AbortSignal | undefined
): Promise<ProjectIndexStatus> {
	const request = makeRequest(
		{
			cacheRoot,
			kind: "project_index_status",
			projectRoot: target.projectRoot,
			...(target.plugins === undefined ? undefined : { plugins: target.plugins })
		},
		configuration.timeoutMs
	);
	const inSession = await readStatus(
		session.events({
			request,
			signal,
			telemetryOperation: "project_index",
			timeoutMs: configuration.timeoutMs
		})
	);
	if (inSession !== "unsupported_in_session") return inSession;
	const spawned = await readStatus(
		runUassetProtocolEvents({
			configuration,
			request,
			signal,
			timeoutMs: configuration.timeoutMs
		})
	);
	if (spawned === "unsupported_in_session")
		throw new ProjectIndexUnavailable({
			message: "The uasset worker refused Project Index status outside a session.",
			recovery: "Upgrade to a paired uasset-io worker, then retry.",
			retrySafe: false,
			nextStep: "fix_input"
		});
	return spawned;
}

async function readStatus(
	events: AsyncIterable<ProtocolEvent>
): Promise<ProjectIndexStatus | "unsupported_in_session"> {
	let sawAccepted = false;
	let status: ProjectIndexStatus | undefined;
	try {
		for await (const event of events) {
			if (event.kind === "accepted") {
				sawAccepted = true;
				continue;
			}
			if (event.kind === "result" && event.result.kind === "project_index_status") {
				status =
					event.result.status.status === "absent"
						? { status: "absent" }
						: {
								status: "ready",
								summary: decodeProjectIndexWireSummary(event.result.status.summary)
							};
				continue;
			}
			if (event.kind === "failed" && event.code === "unsupported_session_operation")
				return "unsupported_in_session";
			if (event.kind === "failed" || event.kind === "rejected") {
				throw mapProjectIndexProtocolFailure({ event, sawAccepted });
			}
		}
	} catch (cause) {
		throw mapStreamFailure(cause, sawAccepted);
	}
	if (status === undefined) {
		throw new ProjectIndexUnavailable({
			message: "Project Index status completed without a status frame.",
			recovery: "Retry status, or refresh the Catalog first.",
			retrySafe: true,
			nextStep: "retry"
		});
	}
	return status;
}

async function collectQuery(
	configuration: ProjectIndexProcessConfiguration,
	session: UassetProtocolSession,
	cacheRoot: ProjectIndexCacheRoot,
	request: ProjectIndexQuery,
	signal: AbortSignal | undefined
): Promise<ProjectIndexPage> {
	const started = Date.now();
	const protocolRequest = makeRequest(
		toQueryOperation(cacheRoot, request),
		configuration.timeoutMs
	);
	let sawAccepted = false;
	let page: ProjectIndexPage | undefined;
	try {
		for await (const event of session.events({
			request: protocolRequest,
			signal,
			telemetryOperation: "project_index",
			timeoutMs: configuration.timeoutMs
		})) {
			if (event.kind === "accepted") {
				sawAccepted = true;
				continue;
			}
			if (event.kind === "result" && event.result.kind === "project_index_page") {
				page = decodeProjectIndexWirePage(event.result.page);
				continue;
			}
			if (event.kind === "result" && event.result.kind === "project_index_dictionary_page") {
				page = decodeProjectIndexDictionaryPage(event.result.page);
				continue;
			}
			if (event.kind === "failed" || event.kind === "rejected") {
				throw mapProjectIndexProtocolFailure({ event, sawAccepted });
			}
		}
	} catch (cause) {
		throw mapStreamFailure(cause, sawAccepted);
	}
	if (page === undefined) {
		throw new ProjectIndexUnavailable({
			message: "Project Index query completed without a page frame.",
			recovery: "Retry the query against the current generation.",
			retrySafe: true,
			nextStep: "retry"
		});
	}
	await Effect.runPromise(
		Effect.all([
			Metric.update(projectIndexQueryDuration, Math.max(0, Date.now() - started)),
			Metric.update(projectIndexGeneration, page.generation),
			Metric.update(projectIndexTerminalState, "complete")
		]).pipe(Effect.asVoid)
	);
	return page;
}

/**
 * A worker older than v1.27 rejects a header query's `fields`. The same query without them reads
 * every field, and the host leaves out what the query did not ask for, so the page is the one a
 * v1.27 worker gives. A union needs v1.27 itself: it fails with the worker's incompatibility.
 */
const withoutFields = (
	request: ProjectIndexQuery,
	incompatible: ProjectIndexIncompatibleWorker,
	collect: (request: ProjectIndexQuery) => Effect.Effect<ProjectIndexPage, ProjectIndexError>
): Effect.Effect<ProjectIndexPage, ProjectIndexError> => {
	if (
		(request._tag !== "ExactClasses" &&
			request._tag !== "ClassPrefixes" &&
			request._tag !== "ClassNameSuffixes" &&
			request._tag !== "SerializedNames") ||
		request.fields === undefined
	)
		return Effect.fail(incompatible);
	const { fields: _fields, ...whole } = request;
	return collect(whole).pipe(
		Effect.map((page): ProjectIndexPage => ({
			generation: page.generation,
			items: page.items.map((item) =>
				item.kind === "header" ? projectProjectIndexHeader(item, request) : item
			),
			projectId: page.projectId,
			...(page.nextCursor === undefined ? undefined : { nextCursor: page.nextCursor })
		}))
	);
};

const decodeCountResult = Schema.decodeUnknownExit(ProjectIndexCountResult);

async function collectCount(
	configuration: ProjectIndexProcessConfiguration,
	session: UassetProtocolSession,
	cacheRoot: ProjectIndexCacheRoot,
	request: ProjectIndexCount,
	signal: AbortSignal | undefined
): Promise<ProjectIndexCountResult> {
	const started = Date.now();
	let sawAccepted = false;
	let result: ProjectIndexCountResult | undefined;
	try {
		for await (const event of session.events({
			request: makeRequest(
				{
					kind: "project_index_count",
					cacheRoot,
					request: {
						projectId: request.projectId,
						expectedGeneration: request.expectedGeneration,
						filters: request.filters.map(toWireFilter)
					}
				},
				configuration.timeoutMs
			),
			signal,
			telemetryOperation: "project_index",
			timeoutMs: configuration.timeoutMs
		})) {
			if (event.kind === "accepted") sawAccepted = true;
			if (event.kind === "result" && event.result.kind === "project_index_count") {
				const decoded = decodeCountResult(event.result.result);
				if (Exit.isFailure(decoded))
					throw new ProjectIndexUnavailable({
						message: "Project Index returned an invalid count result.",
						recovery: "Refresh the Catalog, then retry the count.",
						retrySafe: true,
						nextStep: "retry"
					});
				result = decoded.value;
			}
			if (event.kind === "failed" || event.kind === "rejected")
				throw mapProjectIndexProtocolFailure({ event, sawAccepted });
		}
	} catch (cause) {
		throw mapStreamFailure(cause, sawAccepted);
	}
	if (
		result === undefined ||
		result.projectId !== request.projectId ||
		result.generation !== request.expectedGeneration
	)
		throw new ProjectIndexUnavailable({
			message: "Project Index count completed without a matching result.",
			recovery: "Retry the count against the current generation.",
			retrySafe: true,
			nextStep: "retry"
		});
	await Effect.runPromise(
		Effect.all([
			Metric.update(projectIndexQueryDuration, Math.max(0, Date.now() - started)),
			Metric.update(projectIndexGeneration, result.generation),
			Metric.update(projectIndexTerminalState, "complete")
		]).pipe(Effect.asVoid)
	);
	return result;
}

function refreshStream(
	configuration: ProjectIndexProcessConfiguration,
	worker: RefreshWorker,
	cacheRoot: ProjectIndexCacheRoot,
	target: ProjectIndexRefreshTarget,
	operation: "refresh" | "rebuild"
): Stream.Stream<ProjectIndexRefreshEvent, ProjectIndexError> {
	const controller = new AbortController();
	const events = refreshEventStream(
		configuration,
		worker,
		refreshOperation(cacheRoot, target, operation),
		operation,
		controller.signal
	);
	return Stream.fromAsyncIterable(events, (cause) => mapStreamFailure(cause, true)).pipe(
		Stream.ensuring(Effect.sync(() => controller.abort())),
		Stream.withSpan(
			operation === "rebuild"
				? "unreal_assets.project_index_rebuild"
				: "unreal_assets.project_index_refresh"
		)
	);
}

/**
 * An import's events. The changed paths go to the worker in a file of their own, in a private
 * temporary directory that is removed however the stream ends, so a list of any size never passes
 * through a size-limited protocol message.
 */
function importStream(
	configuration: ProjectIndexProcessConfiguration,
	worker: RefreshWorker,
	cacheRoot: ProjectIndexCacheRoot,
	target: ProjectIndexImportTarget
): Stream.Stream<ProjectIndexRefreshEvent, ProjectIndexError | ProjectIndexAlreadyExists> {
	const controller = new AbortController();
	let directory: string | undefined;
	const removeDirectory = Effect.promise(async () => {
		const owned = directory;
		directory = undefined;
		if (owned === undefined) return;
		// Best effort: a worker still holding the file must not turn cleanup into a defect.
		await rm(owned, { force: true, recursive: true, maxRetries: 3 }).catch(() => undefined);
	});
	async function* events(): AsyncGenerator<ProjectIndexRefreshEvent, void, void> {
		try {
			directory = await writeChangedPaths(target.changedPaths);
		} catch (cause) {
			throw new ProjectIndexUnavailable({
				message: "Could not write the import's changed-path list to a temporary file.",
				cause,
				recovery: "Check that the temporary directory is writable, then retry.",
				retrySafe: true,
				nextStep: "retry"
			});
		}
		yield* refreshEventStream(
			configuration,
			worker,
			importOperation(cacheRoot, target, join(directory, "changed-paths.txt")),
			"import",
			controller.signal
		);
	}
	return Stream.fromAsyncIterable(events(), (cause) =>
		isProjectIndexAlreadyExists(cause) ? cause : mapStreamFailure(cause, true)
	).pipe(
		Stream.ensuring(
			Effect.sync(() => controller.abort()).pipe(Effect.andThen(removeDirectory))
		),
		Stream.withSpan("unreal_assets.project_index_import")
	);
}

const makeProcessService = Effect.fn("ProjectIndexProcess.make")(function* (
	configuration: ProjectIndexProcessConfiguration,
	cacheRoot: ProjectIndexCacheRoot
): Effect.fn.Return<ProjectIndexApi, never, Scope.Scope> {
	const mutex = yield* Semaphore.make(1);
	const session = yield* Effect.acquireRelease(
		Effect.sync(() => new UassetProtocolSession(configuration)),
		(session) => Effect.promise(() => session.close())
	);
	// Refreshes run in a session of their own: the worker stays warm between edits, and a long
	// refresh never holds up a query. Refreshes take turns; an aborted one ends its worker, and
	// the next refresh starts another.
	const worker: RefreshWorker = {
		queue: new RefreshQueue(),
		session: yield* Effect.acquireRelease(
			Effect.sync(
				() =>
					new UassetProtocolSession(
						configuration,
						refreshProtocolSessionFactory(configuration.executable)
					)
			),
			(session) => Effect.promise(() => session.close())
		)
	};
	const refresh = (target: ProjectIndexRefreshTarget) =>
		refreshStream(configuration, worker, cacheRoot, target, "refresh");
	const rebuild = (target: ProjectIndexRefreshTarget) =>
		refreshStream(configuration, worker, cacheRoot, target, "rebuild");
	const importIndex = (target: ProjectIndexImportTarget) =>
		importStream(configuration, worker, cacheRoot, target);

	const collect = (request: ProjectIndexQuery) =>
		mutex.withPermits(1)(
			Effect.tryPromise({
				try: (signal) => collectQuery(configuration, session, cacheRoot, request, signal),
				catch: (cause) => mapStreamFailure(cause, true)
			}).pipe(Effect.withSpan("unreal_assets.project_index_query"))
		);
	const query = Effect.fn("ProjectIndexProcess.query")(function* (request: ProjectIndexQuery) {
		const page = yield* collect(request).pipe(
			Effect.catchTag("ProjectIndexIncompatibleWorker", (incompatible) =>
				withoutFields(request, incompatible, collect)
			)
		);
		return yield* decodeProjectIndexPage(page);
	});

	const count = Effect.fn("ProjectIndexProcess.count")(function* (request: ProjectIndexCount) {
		const decoded = yield* decodeProjectIndexCount(request);
		return yield* mutex.withPermits(1)(
			Effect.tryPromise({
				try: (signal) => collectCount(configuration, session, cacheRoot, decoded, signal),
				catch: (cause) => mapStreamFailure(cause, true)
			}).pipe(Effect.withSpan("unreal_assets.project_index_count"))
		);
	});

	const status = Effect.fn("ProjectIndexProcess.status")(function* (target: ProjectIndexTarget) {
		return yield* mutex.withPermits(1)(
			Effect.tryPromise({
				try: (signal) => collectStatus(configuration, session, cacheRoot, target, signal),
				catch: (cause) => mapStreamFailure(cause, true)
			})
		);
	}, Effect.withSpan("unreal_assets.project_index_status"));

	return { count, import: importIndex, query, rebuild, refresh, status };
});

/**
 * Production Project Index adapter. TypeScript supplies only the cache root and worker policy;
 * the native worker owns Catalog files and never exposes SQL.
 */
export function projectIndexProcessLayer(
	configuration: ProjectIndexProcessConfiguration & { readonly cacheRoot: string }
): Layer.Layer<ProjectIndex> {
	const cacheRoot = CacheRootSchema.make(configuration.cacheRoot);
	return Layer.effect(
		ProjectIndex,
		makeProcessService(configuration, cacheRoot).pipe(Effect.map(ProjectIndex.of))
	);
}

/** Same adapter, reading the disposable cache root from `ProjectIndexConfig`. */
export function projectIndexProcessLayerFromConfig(
	configuration: ProjectIndexProcessConfiguration
): Layer.Layer<ProjectIndex, never, ProjectIndexConfig> {
	return Layer.effect(
		ProjectIndex,
		Effect.gen(function* () {
			const { cacheRoot } = yield* ProjectIndexConfig;
			return ProjectIndex.of(yield* makeProcessService(configuration, cacheRoot));
		})
	);
}

/**
 * Provides native process-backed catalog operations with explicit worker/cache configuration.
 * Owns protocol sessions and validates committed generations; requires a compatible installed
 * worker.
 */
export function projectIndexProcessLayerWithConfig(
	configuration: ProjectIndexProcessConfiguration & { readonly cacheRoot: string }
): Layer.Layer<ProjectIndex | ProjectIndexConfig> {
	const cacheRoot = CacheRootSchema.make(configuration.cacheRoot);
	return Layer.merge(
		projectIndexProcessLayer(configuration),
		projectIndexConfigLayer({ cacheRoot })
	);
}

/** Build from the same worker settings AssetReader uses, still requiring an explicit cache root. */
export function projectIndexProcessLayerFromReader(
	configuration: Pick<
		AssetReaderConfiguration,
		"executable" | "protocolObserver" | "catalogTimeoutMs"
	> & { readonly cacheRoot: string }
): Layer.Layer<ProjectIndex | ProjectIndexConfig> {
	return projectIndexProcessLayerWithConfig({
		cacheRoot: configuration.cacheRoot,
		executable: configuration.executable,
		timeoutMs: configuration.catalogTimeoutMs ?? DEFAULT_CATALOG_TIMEOUT_MS,
		...(configuration.protocolObserver === undefined
			? undefined
			: { protocolObserver: configuration.protocolObserver })
	});
}
