import { ErrorNextStep } from "@ue-shed/protocol/errors";
import {
	scanEnhancedInputFromProjectIndex,
	type EnhancedInputRunResult as EnhancedInputRunResultValue
} from "@ue-shed/enhanced-input";
import type { SavedWorldMap as SavedWorldMapValue } from "@ue-shed/protocol";
import {
	AssetReader,
	ProjectIndex,
	ProjectIndexSummary,
	SAVED_TABLE_SCAN_CLASSES,
	getProjectIndexStatus,
	refreshProjectIndex,
	rebuildProjectIndex,
	savedTableCatalogFromScan,
	type ProjectIndexError,
	type SavedAssetScan,
	type SavedTableCatalog as SavedTableCatalogValue
} from "@ue-shed/unreal-assets";
import {
	type Brand,
	Cache,
	Context,
	Duration,
	Effect,
	Exit,
	Layer,
	Option,
	Ref,
	Schema,
	Semaphore,
	Stream,
	SubscriptionRef
} from "effect";
import { join } from "node:path";
import {
	WorkbenchProjectSummary,
	type WorkbenchRecentProject,
	type WorkbenchProjectFailure,
	type WorkbenchProjectState,
	type WorkbenchTaskProgress
} from "../project-workspace-contract.js";
import { ElectronDialog } from "../adapters/electron-dialog.js";
import { savedMapLabel, WorkbenchConfiguration } from "../workbench-config.js";
import { WorkbenchProjectHistory } from "./project-history.js";
import {
	countCandidates,
	projectCandidateScan,
	projectMapPaths,
	type WorkbenchProjectCandidateKind
} from "./project-index-queries.js";

export type { WorkbenchProjectCandidateKind } from "./project-index-queries.js";

interface ProjectSummaryInventory {
	readonly indexSummary: ProjectIndexSummary;
	readonly maps: readonly SavedWorldMapValue[];
	readonly project: WorkbenchProjectSummary;
}

export class WorkbenchProjectUnavailable extends Schema.TaggedError<
	WorkbenchProjectUnavailable,
	Brand.Brand<"apps/workbench/src/main/services/project-workspace/WorkbenchProjectUnavailable">
>()("WorkbenchProjectUnavailable", {
	retrySafe: Schema.Boolean,
	nextStep: ErrorNextStep,
	code: Schema.Literal("workbench_project_unavailable"),
	cause: Schema.optionalKey(Schema.Defect()),
	message: Schema.String,
	recovery: Schema.String
}) {}

export type WorkbenchProjectCandidates = SavedAssetScan & { readonly generation: number };

function indexFailure(error: ProjectIndexError | WorkbenchProjectUnavailable) {
	if (error._tag === "WorkbenchProjectUnavailable") return error;
	return new WorkbenchProjectUnavailable({
		cause: error,
		retrySafe: false,
		nextStep: "escalate",
		code: "workbench_project_unavailable",
		message: error.message,
		recovery: error.recovery
	});
}

export interface WorkbenchProjectApi {
	/** Check the committed generation and count without materializing package headers. */
	readonly candidateSummary: (kind: WorkbenchProjectCandidateKind) => Effect.Effect<
		{
			readonly projectRoot: string;
			readonly generation: number;
			readonly count: number;
		},
		WorkbenchProjectUnavailable
	>;
	/** Candidate membership and generation come from the same committed index snapshot. */
	readonly candidates: (
		kind: WorkbenchProjectCandidateKind
	) => Effect.Effect<WorkbenchProjectCandidates, WorkbenchProjectUnavailable>;
	readonly choose: Effect.Effect<WorkbenchProjectState>;
	readonly sample: Effect.Effect<WorkbenchProjectState>;
	readonly current: Effect.Effect<WorkbenchProjectState>;
	/** Re-enumerate disk and publish a committed inventory before feature scans begin. */
	readonly refresh: (mode?: "refresh" | "rebuild") => Effect.Effect<WorkbenchProjectState>;
	readonly inputAtlas: Effect.Effect<EnhancedInputRunResultValue>;
	readonly openRecent: (projectRoot: string) => Effect.Effect<WorkbenchProjectState>;
	readonly progress: Effect.Effect<WorkbenchTaskProgress>;
	/** The project's progress, then each change to it. */
	readonly progressChanges: Stream.Stream<WorkbenchTaskProgress>;
	readonly recent: Effect.Effect<readonly WorkbenchRecentProject[]>;
	/** Selected identity only; config queries must not require a package-index refresh. */
	readonly selectedProject: Effect.Effect<
		{ readonly projectName: string; readonly projectRoot: string },
		WorkbenchProjectUnavailable
	>;
	readonly savedProject: Effect.Effect<
		{ readonly maps: readonly SavedWorldMapValue[]; readonly projectRoot: string },
		WorkbenchProjectUnavailable
	>;
	/**
	 * Refresh membership, then decode only saved DataTable candidates from the committed index.
	 */
	readonly savedTables: Effect.Effect<SavedTableCatalogValue, WorkbenchProjectUnavailable>;
}

export class WorkbenchProject extends Context.Service<WorkbenchProject, WorkbenchProjectApi>()(
	"@ue-shed/workbench/WorkbenchProject"
) {}

function projectName(projectRoot: string): string {
	const trimmed = projectRoot.replace(/[/\\]+$/, "");
	return trimmed.split(/[/\\]/).at(-1) || projectRoot;
}

function mapProjectFailure(
	message: string,
	recovery = "Choose a valid Unreal project directory, then let its package inventory finish."
): WorkbenchProjectFailure {
	return {
		message,
		recovery
	};
}

export const WorkbenchProjectLive = Layer.effect(
	WorkbenchProject,
	Effect.gen(function* () {
		const configuration = yield* WorkbenchConfiguration;
		const dialog = yield* ElectronDialog;
		const history = yield* WorkbenchProjectHistory;
		const assetReader = yield* AssetReader;
		const projectIndexImplementation = yield* ProjectIndex;
		const layerScope = yield* Effect.scope;
		const rememberedProjects =
			configuration.rememberProjects === false ? [] : yield* history.recent;
		const initialRoot =
			configuration.project.status === "configured"
				? configuration.project.projectRoot
				: rememberedProjects[0]?.projectRoot;
		type CommittedSelection =
			| { readonly _tag: "None" }
			| {
					readonly _tag: "Ready";
					readonly root: string;
					readonly summary: Option.Option<ProjectSummaryInventory>;
			  };
		type Selection = { readonly requestId: number } & (
			| CommittedSelection
			| {
					readonly _tag: "Opening";
					readonly previous: CommittedSelection;
			  }
		);
		const selection = yield* Ref.make<Selection>(
			initialRoot === undefined
				? { _tag: "None", requestId: 0 }
				: { _tag: "Ready", root: initialRoot, summary: Option.none(), requestId: 0 }
		);
		const committed = (state: Selection): CommittedSelection =>
			state._tag === "Opening" ? state.previous : state;
		const selectedRoot = Ref.get(selection).pipe(
			Effect.map((state) => {
				const current = committed(state);
				return current._tag === "Ready" ? Option.some(current.root) : Option.none<string>();
			})
		);
		const selectedSummary = Ref.get(selection).pipe(
			Effect.map((state) => {
				const current = committed(state);
				return current._tag === "Ready"
					? current.summary
					: Option.none<ProjectSummaryInventory>();
			})
		);
		type SelectionEvent =
			| { readonly _tag: "Open" }
			| {
					readonly _tag: "Loaded";
					readonly requestId: number;
					readonly inventory: ProjectSummaryInventory;
			  }
			| { readonly _tag: "OpenFailed"; readonly requestId: number }
			| { readonly _tag: "Inventory"; readonly inventory: ProjectSummaryInventory }
			| { readonly _tag: "CurrentFailed"; readonly requestId: number };
		const transitionSelection = (event: SelectionEvent) =>
			Ref.updateAndGet(selection, (state): Selection => {
				switch (event._tag) {
					case "Open":
						return {
							_tag: "Opening",
							requestId: state.requestId + 1,
							previous: committed(state)
						};
					case "Loaded":
						return state._tag === "Opening" && state.requestId === event.requestId
							? {
									_tag: "Ready",
									requestId: state.requestId,
									root: event.inventory.project.projectRoot,
									summary: Option.some(event.inventory)
								}
							: state;
					case "OpenFailed":
						return state._tag === "Opening" && state.requestId === event.requestId
							? { ...state.previous, requestId: state.requestId }
							: state;
					case "Inventory": {
						const selected = committed(state);
						if (
							selected._tag !== "Ready" ||
							selected.root !== event.inventory.project.projectRoot
						)
							return state;
						if (
							Option.isSome(selected.summary) &&
							selected.summary.value.indexSummary.generation >
								event.inventory.indexSummary.generation
						)
							return state;
						const updated = { ...selected, summary: Option.some(event.inventory) };
						return state._tag === "Opening"
							? { ...state, previous: updated }
							: { ...updated, requestId: state.requestId };
					}
					case "CurrentFailed":
						return state._tag === "Ready" && state.requestId === event.requestId
							? { ...state, summary: Option.none() }
							: state;
				}
			});
		const projectIndexProgress = yield* SubscriptionRef.make<WorkbenchTaskProgress>({
			completed: 0,
			phase: "idle",
			stage: "project_index",
			total: 0
		});

		const mapsFromProjectIndex = Effect.fn("Workbench.WorkbenchProject.mapsFromProjectIndex")(
			function* (summary: ProjectIndexSummary) {
				const paths = yield* projectMapPaths(summary).pipe(
					Effect.provideService(ProjectIndex, projectIndexImplementation)
				);
				paths.sort((left, right) => left.localeCompare(right));
				if (paths.length !== summary.mapCount) {
					return yield* new WorkbenchProjectUnavailable({
						retrySafe: false,
						nextStep: "escalate",
						code: "workbench_project_unavailable",
						message: "Project Index returned an incomplete map page set.",
						recovery: "Refresh the Project Index, then retry the project summary."
					});
				}
				return paths.map((mapPath) => ({ label: savedMapLabel(mapPath), mapPath }));
			}
		);

		const refreshSummaryNow = Effect.fn("Workbench.WorkbenchProject.refreshSummary")(function* (
			projectRoot: string,
			mode: "refresh" | "rebuild" = "refresh"
		) {
			const summary = yield* (mode === "rebuild" ? rebuildProjectIndex : refreshProjectIndex)(
				{ projectRoot }
			).pipe(
				Stream.provideService(ProjectIndex, projectIndexImplementation),
				Stream.tap((event) =>
					SubscriptionRef.update(
						projectIndexProgress,
						(previous): WorkbenchTaskProgress => {
							if (event._tag === "Started") {
								return {
									completed: 0,
									phase: "enumerating",
									stage: "project_index",
									total: 0
								};
							}
							if (event._tag === "Progress") {
								return {
									completed: event.completedPackages,
									phase:
										event.phase === "enumerating" ? "enumerating" : "scanning",
									stage: "project_index",
									total: event.totalPackages ?? previous.total
								};
							}
							return {
								completed: event.summary.packageCount,
								phase: "ready",
								stage: "project_index",
								total: event.summary.packageCount
							};
						}
					)
				),
				Stream.runFold(
					() => Option.none<ProjectIndexSummary>(),
					(current, event) =>
						event._tag === "Completed" ? Option.some(event.summary) : current
				),
				Effect.onExit((exit) =>
					SubscriptionRef.update(
						projectIndexProgress,
						(previous): WorkbenchTaskProgress => ({
							...previous,
							phase: Exit.isSuccess(exit) ? "ready" : "failed"
						})
					)
				),
				Effect.mapError(indexFailure)
			);
			if (Option.isNone(summary)) {
				return yield* new WorkbenchProjectUnavailable({
					retrySafe: false,
					nextStep: "escalate",
					code: "workbench_project_unavailable",
					message: "Project Index refresh ended without a summary.",
					recovery: "Retry the refresh. If it keeps failing, rebuild the Project Index."
				});
			}
			if (summary.value.completeness !== "complete") {
				return yield* new WorkbenchProjectUnavailable({
					retrySafe: false,
					nextStep: "escalate",
					code: "workbench_project_unavailable",
					message: "Project Index refresh completed with incomplete package coverage.",
					recovery:
						"Retry after resolving the Project Index diagnostics, then refresh again."
				});
			}
			return summary.value;
		});
		// A project's Catalog allows one writer and fails a second at once instead of waiting. A
		// refresh can start while another runs, for example a Game Text scan during the
		// background refresh of a warm open, so this service runs one per project at a time.
		// Other projects have their own Catalogs and do not wait.
		const refreshGates = new Map<string, Semaphore.Semaphore>();
		const refreshSummary = (projectRoot: string, mode: "refresh" | "rebuild" = "refresh") =>
			Effect.suspend(() => {
				let gate = refreshGates.get(projectRoot);
				if (gate === undefined) {
					gate = Semaphore.makeUnsafe(1);
					refreshGates.set(projectRoot, gate);
				}
				return gate.withPermits(1)(refreshSummaryNow(projectRoot, mode));
			});

		const inventoryFromSummary = Effect.fn("Workbench.WorkbenchProject.inventoryFromSummary")(
			function* (projectRoot: string, summary: ProjectIndexSummary) {
				const maps = yield* mapsFromProjectIndex(summary);
				const project = {
					generation: summary.generation,
					inputAtlas: "deferred" as const,
					mapCount: summary.mapCount,
					packageCount: summary.packageCount,
					projectName: projectName(projectRoot),
					projectRoot
				} satisfies WorkbenchProjectSummary;
				const result = {
					indexSummary: summary,
					maps,
					project
				} satisfies ProjectSummaryInventory;
				yield* transitionSelection({ _tag: "Inventory", inventory: result });
				return result;
			}
		);

		const indexStatus = (projectRoot: string) =>
			getProjectIndexStatus({ projectRoot }).pipe(
				Effect.provideService(ProjectIndex, projectIndexImplementation),
				Effect.mapError(indexFailure)
			);

		const latestSummary = Effect.fn("Workbench.WorkbenchProject.latestSummary")(function* (
			projectRoot: string
		) {
			const status = yield* indexStatus(projectRoot);
			return status.status === "ready" ? status.summary : yield* refreshSummary(projectRoot);
		});

		const recoverInventory = Effect.fn("Workbench.WorkbenchProject.recoverInventory")(
			(projectRoot: string, summary: ProjectIndexSummary) =>
				inventoryFromSummary(projectRoot, summary).pipe(
					Effect.catchTag("ProjectIndexStaleGeneration", () =>
						latestSummary(projectRoot).pipe(
							Effect.flatMap((latest) => inventoryFromSummary(projectRoot, latest))
						)
					),
					Effect.mapError(indexFailure)
				)
		);

		const loadSummaryUncached = Effect.fn("Workbench.WorkbenchProject.loadSummaryUncached")(
			function* (projectRoot: string) {
				const status = yield* indexStatus(projectRoot);
				if (status.status === "absent") {
					return yield* recoverInventory(projectRoot, yield* refreshSummary(projectRoot));
				}

				const committed = yield* recoverInventory(projectRoot, status.summary);
				yield* SubscriptionRef.set(projectIndexProgress, {
					completed: committed.project.packageCount,
					phase: "ready",
					stage: "project_index",
					total: committed.project.packageCount
				});
				yield* refreshSummary(projectRoot).pipe(
					Effect.flatMap((summary) => recoverInventory(projectRoot, summary)),
					Effect.catchTag("WorkbenchProjectUnavailable", () => Effect.void),
					Effect.forkIn(layerScope)
				);
				return committed;
			}
		);

		const summaryLoads = yield* Cache.makeWith(loadSummaryUncached, {
			capacity: 4,
			timeToLive: (exit) => (Exit.isSuccess(exit) ? Duration.seconds(30) : Duration.zero)
		});

		const loadSummary = Effect.fn("Workbench.WorkbenchProject.loadSummary")(function* (
			projectRoot: string
		) {
			return yield* Cache.get(summaryLoads, projectRoot);
		});

		const currentInventory = Effect.fn("Workbench.WorkbenchProject.currentInventory")(
			function* (projectRoot: string) {
				const cached = yield* selectedSummary;
				if (Option.isSome(cached) && cached.value.project.projectRoot === projectRoot) {
					return cached.value;
				}
				return yield* loadSummary(projectRoot);
			}
		);

		const selectedProject = Effect.gen(function* () {
			const root = yield* selectedRoot;
			if (Option.isNone(root)) {
				return yield* new WorkbenchProjectUnavailable({
					retrySafe: false,
					nextStep: "escalate",
					code: "workbench_project_unavailable",
					message: "No Workbench project is selected.",
					recovery: "Choose a project from the Workbench header, then retry."
				});
			}
			return { projectName: projectName(root.value), projectRoot: root.value };
		}).pipe(Effect.withSpan("Workbench.WorkbenchProject.selectedProject"));

		// Keep the root fixed across the read. A stale cursor discards every partial result
		// and retries once against the committed generation of that same project.
		const withCurrentIndex = Effect.fn("Workbench.WorkbenchProject.withCurrentIndex")(
			function* <A>(
				projectRoot: string,
				read: (
					summary: ProjectIndexSummary
				) => Effect.Effect<A, ProjectIndexError, ProjectIndex>
			) {
				const current = yield* currentInventory(projectRoot);
				return yield* read(current.indexSummary).pipe(
					Effect.catchTag("ProjectIndexStaleGeneration", () =>
						Effect.gen(function* () {
							const summary = yield* latestSummary(projectRoot);
							const latest = yield* recoverInventory(projectRoot, summary);
							return yield* read(latest.indexSummary);
						})
					),
					Effect.provideService(ProjectIndex, projectIndexImplementation),
					Effect.mapError(indexFailure)
				);
			}
		);

		const candidatesFor = (projectRoot: string, kind: WorkbenchProjectCandidateKind) =>
			withCurrentIndex(projectRoot, (summary) =>
				projectCandidateScan(projectRoot, summary, kind).pipe(
					Effect.map((index) => ({ ...index, generation: summary.generation }))
				)
			);

		const candidates = Effect.fn("Workbench.WorkbenchProject.candidates")(
			(kind: WorkbenchProjectCandidateKind) =>
				selectedProject.pipe(
					Effect.flatMap(({ projectRoot }) => candidatesFor(projectRoot, kind))
				)
		);

		const candidateSummary = Effect.fn("Workbench.WorkbenchProject.candidateSummary")(
			function* (kind: WorkbenchProjectCandidateKind) {
				const { projectRoot } = yield* selectedProject;
				const { generation, count } = yield* withCurrentIndex(projectRoot, (summary) =>
					countCandidates(summary, kind)
				);
				return { projectRoot, generation, count };
			}
		);

		const inputAtlasFromProjectIndex = Effect.fn(
			"Workbench.WorkbenchProject.inputAtlasFromProjectIndex"
		)(function* (projectRoot: string) {
			const index = yield* candidatesFor(projectRoot, "enhanced_input");
			const report = yield* scanEnhancedInputFromProjectIndex(index, { projectRoot }).pipe(
				Effect.provideService(AssetReader, assetReader),
				Effect.mapError(
					(error) =>
						new WorkbenchProjectUnavailable({
							cause: error,
							retrySafe: false,
							nextStep: "escalate",
							code: "workbench_project_unavailable",
							message: error.message,
							recovery: error.recovery
						})
				)
			);
			return { projectRoot, report, status: "completed" as const };
		});

		const inputAtlasLoads = yield* Cache.makeWith(inputAtlasFromProjectIndex, {
			capacity: 4,
			timeToLive: (exit) => (Exit.isSuccess(exit) ? Duration.seconds(30) : Duration.zero)
		});
		const remember = Effect.fn("Workbench.WorkbenchProject.remember")(function* (
			projectRoot: string
		) {
			if (configuration.rememberProjects === false) return;
			yield* history.record(projectRoot).pipe(Effect.ignore);
		});

		const current = Effect.gen(function* () {
			const { requestId } = yield* Ref.get(selection);
			const root = yield* selectedRoot;
			if (Option.isNone(root)) return { status: "not_configured" as const };
			return yield* currentInventory(root.value).pipe(
				Effect.tap((inventory) => remember(inventory.project.projectRoot)),
				Effect.map((inventory) => ({
					project: inventory.project,
					status: "ready" as const
				})),
				Effect.catchTag("WorkbenchProjectUnavailable", (error) =>
					transitionSelection({ _tag: "CurrentFailed", requestId }).pipe(
						Effect.as({
							error: mapProjectFailure(error.message, error.recovery),
							status: "failed" as const
						})
					)
				)
			);
		}).pipe(Effect.withSpan("Workbench.WorkbenchProject.current"));
		const refreshLoads = yield* Cache.makeWith(
			(root: string) =>
				refreshSummary(root).pipe(
					Effect.flatMap((summary) => recoverInventory(root, summary)),
					Effect.tap(() => Cache.invalidate(summaryLoads, root)),
					Effect.tap(() => Cache.invalidate(inputAtlasLoads, root))
				),
			{ capacity: 4, timeToLive: () => Duration.zero }
		);
		const refresh = Effect.fn("Workbench.WorkbenchProject.refresh")(function* (
			mode: "refresh" | "rebuild" = "refresh"
		) {
			const root = yield* selectedRoot;
			if (Option.isNone(root)) return { status: "not_configured" as const };
			const load =
				mode === "rebuild"
					? refreshSummary(root.value, mode).pipe(
							Effect.flatMap((summary) => recoverInventory(root.value, summary)),
							Effect.tap(() => Cache.invalidate(summaryLoads, root.value)),
							Effect.tap(() => Cache.invalidate(inputAtlasLoads, root.value))
						)
					: Cache.get(refreshLoads, root.value);
			return yield* load.pipe(
				Effect.map((inventory) => ({
					status: "ready" as const,
					project: inventory.project
				})),
				Effect.catchTag("WorkbenchProjectUnavailable", (error) =>
					Effect.succeed({
						status: "failed" as const,
						error: mapProjectFailure(error.message, error.recovery)
					})
				)
			);
		});
		const progress = SubscriptionRef.get(projectIndexProgress).pipe(
			Effect.withSpan("Workbench.WorkbenchProject.progress")
		);
		const progressChanges = Stream.suspend(() => SubscriptionRef.changes(projectIndexProgress));
		const open = Effect.fn("Workbench.WorkbenchProject.open")(function* (
			projectRoot: string,
			forceRefresh: boolean
		) {
			const { requestId } = yield* transitionSelection({ _tag: "Open" });
			if (forceRefresh) yield* Cache.invalidate(summaryLoads, projectRoot);
			const inventory = yield* (
				forceRefresh ? Cache.get(refreshLoads, projectRoot) : loadSummary(projectRoot)
			).pipe(
				Effect.onExit((exit) =>
					Exit.isFailure(exit)
						? transitionSelection({ _tag: "OpenFailed", requestId }).pipe(Effect.asVoid)
						: Effect.void
				)
			);
			yield* transitionSelection({ _tag: "Loaded", requestId, inventory });
			yield* remember(projectRoot);
			return { project: inventory.project, status: "ready" as const };
		});

		const choose: WorkbenchProjectApi["choose"] = Effect.suspend(() =>
			Effect.gen(function* () {
				const choice = yield* dialog.chooseDirectory({
					title: "Choose an Unreal project for Workbench"
				});
				if (choice.status === "cancelled") return { status: "cancelled" as const };
				// Choosing a project is an explicit operator request to index it, so it always
				// revalidates against disk rather than answering from the reuse window.
				return yield* open(choice.path, true);
			}).pipe(
				Effect.catchTag(
					["Workbench.WorkbenchWindowError", "WorkbenchProjectUnavailable"],
					(error) =>
						Effect.succeed({
							error: mapProjectFailure(error.message),
							status: "failed" as const
						})
				)
			)
		);
		const sample = Effect.gen(function* () {
			if (configuration.sourceCheckout.status !== "configured")
				return {
					status: "failed" as const,
					error: mapProjectFailure(
						"The sample project is not installed with this host.",
						"Open your project, or run the showcase from a source checkout."
					)
				};
			return yield* open(
				join(configuration.sourceCheckout.path, "fixtures", "unreal-project"),
				true
			).pipe(
				Effect.catchTag("WorkbenchProjectUnavailable", (error) =>
					Effect.succeed({
						status: "failed" as const,
						error: mapProjectFailure(error.message, error.recovery)
					})
				)
			);
		}).pipe(Effect.withSpan("Workbench.WorkbenchProject.sample"));
		const recent: WorkbenchProjectApi["recent"] = Effect.suspend(() =>
			configuration.rememberProjects === false ? Effect.succeed([]) : history.recent
		);
		const openRecent = Effect.fn("Workbench.WorkbenchProject.openRecent")(function* (
			projectRoot: string
		): Effect.fn.Return<WorkbenchProjectState> {
			const projects = yield* recent;
			if (!projects.some((project) => project.projectRoot === projectRoot)) {
				return {
					error: mapProjectFailure(
						"That project is no longer in Workbench's recent list.",
						"Choose it from disk to add it again."
					),
					status: "failed" as const
				};
			}
			return yield* open(projectRoot, false).pipe(
				Effect.catchTag("WorkbenchProjectUnavailable", (error) =>
					Effect.succeed({
						error: mapProjectFailure(error.message, error.recovery),
						status: "failed" as const
					})
				)
			);
		});

		const inputAtlas = Effect.gen(function* () {
			const root = yield* selectedRoot;
			if (Option.isNone(root)) {
				return {
					error: {
						code: "invalid_project" as const,
						message: "No Workbench project is selected.",
						recovery: "Choose a project from the Workbench header, then retry.",
						retrySafe: true,
						nextStep: "fix_input" as const
					},
					status: "failed" as const
				};
			}
			return yield* Cache.get(inputAtlasLoads, root.value).pipe(
				Effect.catchTag("WorkbenchProjectUnavailable", (error) =>
					Effect.succeed({
						error: {
							code: "invalid_project" as const,
							message: error.message,
							recovery: error.recovery,
							retrySafe: error.retrySafe,
							nextStep: error.nextStep
						},
						status: "failed" as const
					})
				)
			);
		}).pipe(Effect.withSpan("Workbench.WorkbenchProject.inputAtlas"));

		const savedProject = Effect.gen(function* () {
			const { projectRoot } = yield* selectedProject;
			const { maps } = yield* currentInventory(projectRoot);
			return { maps, projectRoot };
		}).pipe(Effect.withSpan("Workbench.WorkbenchProject.savedProject"));

		const savedTables = Effect.gen(function* () {
			const refreshed = yield* refresh();
			if (refreshed.status === "failed")
				return yield* new WorkbenchProjectUnavailable({
					retrySafe: false,
					nextStep: "escalate",
					code: "workbench_project_unavailable",
					...refreshed.error
				});
			const index = yield* candidates("saved_tables");
			const paths = index.assets.map((entry) => entry.header.path);
			const headers = yield* assetReader
				.scanProject({
					classes: [...SAVED_TABLE_SCAN_CLASSES],
					depth: "header",
					paths,
					projectRoot: index.summary.projectRoot
				})
				.pipe(
					Effect.mapError(
						(error) =>
							new WorkbenchProjectUnavailable({
								cause: error,
								retrySafe: false,
								nextStep: "escalate",
								code: "workbench_project_unavailable",
								message: error.message,
								recovery:
									"Retry after checking that the saved-asset worker can read the candidate tables."
							})
					)
				);
			return savedTableCatalogFromScan(headers);
		}).pipe(Effect.withSpan("Workbench.WorkbenchProject.savedTables"));

		return WorkbenchProject.of({
			candidateSummary,
			candidates,
			choose,
			sample,
			current,
			refresh,
			inputAtlas,
			openRecent,
			progress,
			progressChanges,
			recent,
			selectedProject,
			savedProject,
			savedTables
		});
	})
);

export type WorkbenchProjectTestApi = Omit<
	WorkbenchProjectApi,
	| "candidates"
	| "openRecent"
	| "progress"
	| "progressChanges"
	| "recent"
	| "selectedProject"
	| "refresh"
	| "candidateSummary"
	| "sample"
> &
	Partial<
		Pick<
			WorkbenchProjectApi,
			| "candidates"
			| "progress"
			| "progressChanges"
			| "selectedProject"
			| "refresh"
			| "candidateSummary"
			| "sample"
		>
	> &
	(
		| { readonly recent?: undefined; readonly openRecent?: WorkbenchProjectApi["openRecent"] }
		| Pick<WorkbenchProjectApi, "recent" | "openRecent">
	);

/**
 * A project workspace over the test's `current` state, with no Project Index unless the test
 * supplies one: counts and candidates fail as an unindexed project does. A supplied recent list
 * requires an explicit openRecent transition; current alone cannot open another root.
 */
export function makeWorkbenchProjectTestLayer(
	service: WorkbenchProjectTestApi
): Layer.Layer<WorkbenchProject> {
	const unindexed = () =>
		Effect.fail(
			new WorkbenchProjectUnavailable({
				retrySafe: false,
				nextStep: "escalate",
				code: "workbench_project_unavailable",
				message: "This project has no Project Index.",
				recovery: "Refresh the project to build its Project Index."
			})
		);
	const recent = service.recent ?? Effect.sync(() => []);
	return Layer.succeed(
		WorkbenchProject,
		WorkbenchProject.of({
			...service,
			sample: service.sample ?? Effect.sync(() => ({ status: "not_configured" })),
			refresh: service.refresh ?? (() => service.current),
			candidateSummary:
				service.candidateSummary ??
				((kind) =>
					(service.candidates ?? unindexed)(kind).pipe(
						Effect.map(({ generation, summary }) => ({
							projectRoot: summary.projectRoot,
							generation,
							count: summary.emittedAssets
						}))
					)),
			candidates: service.candidates ?? unindexed,
			progressChanges: service.progressChanges ?? Stream.empty,
			progress:
				service.progress ??
				Effect.sync(() => ({
					completed: 0,
					phase: "idle",
					stage: "project_index",
					total: 0
				})),
			openRecent:
				service.openRecent ??
				(() =>
					Effect.succeed({
						status: "failed" as const,
						error: mapProjectFailure(
							"Recent project opening is not configured.",
							"Provide openRecent when the test supplies recent projects."
						)
					})),
			recent,
			selectedProject:
				service.selectedProject ??
				Effect.gen(function* () {
					const state = yield* service.current;
					if (state.status === "ready")
						return {
							projectName: state.project.projectName,
							projectRoot: state.project.projectRoot
						};
					return yield* new WorkbenchProjectUnavailable({
						retrySafe: false,
						nextStep: "escalate",
						code: "workbench_project_unavailable",
						message: "No Workbench project is selected.",
						recovery: "Choose a project from the Workbench header, then retry."
					});
				})
		})
	);
}
