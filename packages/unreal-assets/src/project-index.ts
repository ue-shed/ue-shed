import { type Brand, Config, Context, Effect, Layer, Option, Schema, Stream } from "effect";
import { ErrorCauseFields, ErrorGuidanceFields, PackageHeaderData } from "@ue-shed/protocol";
import { findValidatedPage, retainValidatedPage } from "./project-index-page-validation.js";

/**
 * Maximum accepted Project Index page size: 1,024 items. Use the returned opaque cursor for
 * subsequent pages rather than requesting an unbounded inventory.
 */
export const PROJECT_INDEX_MAX_PAGE_SIZE = 1024;
/**
 * Maximum diagnostics retained in one Project Index summary: 64. Completeness remains
 * explicit even when diagnostic output is bounded, and `omittedDiagnostics` counts the rest.
 */
export const PROJECT_INDEX_MAX_DIAGNOSTICS = 64;
/**
 * Changed and removed paths a refresh's change report lists when the target sets no
 * `maximumChanges`: 65,536.
 */
export const PROJECT_INDEX_DEFAULT_MAXIMUM_CHANGES = 65_536;
/** The most changed and removed paths a target's `maximumChanges` may ask for: 1,048,576. */
export const PROJECT_INDEX_MAX_CHANGES = 1_048_576;
/** The most paths a refresh target's `changedPaths` may list: 65,536. */
export const PROJECT_INDEX_MAX_CHANGED_PATHS = 65_536;
/** The most paths an import's `changedPaths` may list: 8,388,608. */
export const PROJECT_INDEX_MAX_IMPORT_CHANGED_PATHS = 8_388_608;
/**
 * Environment setting UE_SHED_PROJECT_INDEX_CACHE_ROOT used by ProjectIndexConfigLive. A host
 * may instead provide an explicit cache-root layer.
 */
export const PROJECT_INDEX_CACHE_ROOT_ENV = "UE_SHED_PROJECT_INDEX_CACHE_ROOT";
/** Package paths one dependency or dependents query starts from: 1 to 1,024. */
export const PROJECT_INDEX_MAX_DEPENDENCY_PATHS = 1024;
/** Filters one `Union` query takes: 1 to 16. */
export const PROJECT_INDEX_MAX_UNION_FILTERS = 16;

const NonNegativeInt = Schema.Int.check(Schema.isGreaterThanOrEqualTo(0));
const PositiveInt = Schema.Int.check(Schema.isGreaterThan(0));
const BoundedIdentifier = Schema.NonEmptyString.check(Schema.isMaxLength(256));
const BoundedPath = Schema.NonEmptyString.check(Schema.isMaxLength(32_767));
const BoundedMessage = Schema.NonEmptyString.check(Schema.isMaxLength(4_096));
const QueryValue = Schema.NonEmptyString.check(Schema.isMaxLength(1_024));
const QueryValues = Schema.Array(QueryValue).check(Schema.isMinLength(1), Schema.isMaxLength(64));

/**
 * Bounded branded Project Index identity carried in summaries and queries. Use the identity
 * returned by the index; branding alone does not resolve physical paths or prove project
 * ownership.
 */
export const ProjectIdentity = BoundedPath.pipe(Schema.brand("ProjectIdentity"));
export type ProjectIdentity = typeof ProjectIdentity.Type;

/**
 * Positive committed catalog generation. Bind paginated queries and counts to this value so
 * concurrent refreshes fail as stale instead of mixing snapshots.
 */
export const ProjectIndexGeneration = PositiveInt.pipe(Schema.brand("ProjectIndexGeneration"));
export type ProjectIndexGeneration = typeof ProjectIndexGeneration.Type;

/**
 * Bounded opaque pagination token. Pass it back with the same query identity/generation; do
 * not parse it or reuse it after refreshing the catalog.
 */
export const ProjectIndexCursor = Schema.NonEmptyString.check(Schema.isMaxLength(4_096)).pipe(
	Schema.brand("ProjectIndexCursor")
);
export type ProjectIndexCursor = typeof ProjectIndexCursor.Type;

/**
 * Bounded explicit persistent catalog directory. Validation establishes a non-empty path
 * value; the IO implementation remains responsible for filesystem access and cache ownership.
 */
export const ProjectIndexCacheRoot = BoundedPath.pipe(Schema.brand("ProjectIndexCacheRoot"));
export type ProjectIndexCacheRoot = typeof ProjectIndexCacheRoot.Type;

/**
 * Explicit project root to refresh, rebuild or inspect. It does not select a project for a
 * host or infer one from ambient process state.
 */
export const ProjectIndexTarget = Schema.Struct({
	projectRoot: BoundedPath,
	/**
	 * Index the content of every project plugin that can contain content too, mounted as Unreal
	 * mounts it (`/<descriptor stem>/`). This is a separate index with its own `projectId`, so
	 * callers that index only `Content` never see plugin packages. Needs uasset-io v1.23.
	 */
	plugins: Schema.optionalKey(Schema.Boolean)
});
/**
 * Explicit project root to refresh, rebuild or inspect. It does not select a project for a
 * host or infer one from ambient process state.
 */
export interface ProjectIndexTarget extends Schema.Schema.Type<typeof ProjectIndexTarget> {}

/**
 * A refresh or rebuild target. `changes` asks for the paths that changed on disk since the
 * previous generation in the completed summary. Needs uasset-io v1.23.
 */
export const ProjectIndexRefreshTarget = Schema.Struct({
	...ProjectIndexTarget.fields,
	changes: Schema.optionalKey(Schema.Boolean),
	/**
	 * The most changed and removed paths `changes` lists, 1 to 1,048,576; 65,536 when absent. Past
	 * it `changes` says `complete: false`, lists none and counts them in `total`; raise it to get
	 * the paths after a branch switch or mass resave. Needs uasset-io v1.25.
	 */
	maximumChanges: Schema.optionalKey(
		Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: PROJECT_INDEX_MAX_CHANGES }))
	),
	/**
	 * Files a watcher saw change since the last refresh: the refresh reads only their bundles, and
	 * walks anyway when they could miss a change (a directory, a descriptor, over 4,096 paths). A
	 * rebuild ignores them. Needs uasset-io v1.26.
	 */
	changedPaths: Schema.optionalKey(
		Schema.Array(BoundedPath).check(Schema.isMaxLength(PROJECT_INDEX_MAX_CHANGED_PATHS))
	)
});
/** A refresh or rebuild target, optionally asking for the paths that changed on disk. */
export interface ProjectIndexRefreshTarget extends Schema.Schema.Type<
	typeof ProjectIndexRefreshTarget
> {}

/** One line of an import's changed-path list: no line break or NUL. */
const ChangedPath = BoundedPath.check(Schema.isPattern(/^[^\r\n\0]+$/u));

/**
 * An import: a snapshot another workspace exported (`exportProjectIndexSnapshot`, compact or
 * not), seeded into this project's index and refreshed in one step. Needs uasset-io v1.29.
 */
export const ProjectIndexImportTarget = Schema.Struct({
	...ProjectIndexTarget.fields,
	/** The exported snapshot file. A compact export is recognised by its header. */
	snapshot: BoundedPath,
	/**
	 * Project-relative paths of every file that differs from the snapshot; any slash, case, order
	 * or duplicates, `[]` for none. Unknown paths are ignored; absolute or `..` paths are refused.
	 */
	changedPaths: Schema.Array(ChangedPath).check(
		Schema.isMaxLength(PROJECT_INDEX_MAX_IMPORT_CHANGED_PATHS)
	),
	/** Keep entries only for read-only files; a writable file is read again. */
	onlyReadOnly: Schema.optionalKey(Schema.Boolean),
	/**
	 * Replace an index this project already has. Without it an existing index fails the import
	 * with `ProjectIndexAlreadyExists`; with it the index is replaced only if the import commits.
	 */
	force: Schema.optionalKey(Schema.Boolean),
	/** As on a refresh target: report the files not kept from the snapshot, and those gone. */
	changes: Schema.optionalKey(Schema.Boolean),
	/** As on a refresh target. */
	maximumChanges: Schema.optionalKey(
		Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: PROJECT_INDEX_MAX_CHANGES }))
	)
});
/** An import target: the snapshot, and what differs from it. */
export interface ProjectIndexImportTarget extends Schema.Schema.Type<
	typeof ProjectIndexImportTarget
> {}

/**
 * Bounded catalog diagnostic with stable code, message and replay-safety hint. Summary
 * completeness still determines whether the inventory can be treated as complete.
 */
export const ProjectIndexDiagnostic = Schema.Struct({
	code: BoundedIdentifier,
	message: BoundedMessage,
	retrySafe: Schema.Boolean
});
/**
 * Bounded catalog diagnostic with stable code, message and replay-safety hint. Summary
 * completeness still determines whether the inventory can be treated as complete.
 */
export interface ProjectIndexDiagnostic extends Schema.Schema.Type<typeof ProjectIndexDiagnostic> {}

/**
 * Where Unreal mounts an indexed content root: package names below `name` (`/Game/`) are files
 * below the project-relative `path` (`Content/`).
 */
export const ProjectIndexMount = Schema.Struct({
	name: BoundedPath,
	path: BoundedPath
});
/** Where Unreal mounts an indexed content root. */
export interface ProjectIndexMount extends Schema.Schema.Type<typeof ProjectIndexMount> {}

/**
 * Packages and sidecars new, changed (size or modified time) or gone since `baseGeneration`.
 * `complete: false`: more than the target's `maximumChanges` (65,536 when absent), both lists
 * empty and `total` counting them (v1.25). Treat everything as changed, or raise the limit.
 */
export const ProjectIndexChanges = Schema.Struct({
	baseGeneration: Schema.optionalKey(ProjectIndexGeneration),
	changed: Schema.Array(BoundedPath),
	removed: Schema.Array(BoundedPath),
	complete: Schema.Boolean,
	total: Schema.optionalKey(NonNegativeInt)
});
/** What a refresh saw change on disk since its base generation. */
export interface ProjectIndexChanges extends Schema.Schema.Type<typeof ProjectIndexChanges> {}

/**
 * Committed catalog identity/generation, counts and bounded diagnostics; partial completeness
 * stays visible. v1.23 adds `mounts` and requested `changes`, v1.25 `omittedDiagnostics`, and
 * v1.26 `inventoryDigest` on a complete summary.
 */
export const ProjectIndexSummary = Schema.Struct({
	changedPackages: NonNegativeInt,
	completeness: Schema.Literals(["complete", "partial"]),
	diagnostics: Schema.Array(ProjectIndexDiagnostic).check(
		Schema.isMaxLength(PROJECT_INDEX_MAX_DIAGNOSTICS)
	),
	/** Diagnostics the refresh recorded past the first 64 and left out; absent when none were. */
	omittedDiagnostics: Schema.optionalKey(NonNegativeInt),
	generation: ProjectIndexGeneration,
	mapCount: NonNegativeInt,
	packageCount: NonNegativeInt,
	projectId: ProjectIdentity,
	removedPackages: NonNegativeInt,
	mounts: Schema.optionalKey(Schema.Array(ProjectIndexMount)),
	changes: Schema.optionalKey(ProjectIndexChanges),
	/**
	 * SHA-256 of every inventory fact (paths, bundle stamps, header data) when complete: equal
	 * digests mean equal inventories, so compare it instead of paging. Needs uasset-io v1.26.
	 */
	inventoryDigest: Schema.optionalKey(Schema.String.check(Schema.isPattern(/^[0-9a-f]{64}$/u)))
});
/**
 * Committed catalog identity/generation, package/map counts, changed/removed counts and
 * bounded diagnostics. Partial completeness must remain visible to callers.
 */
export interface ProjectIndexSummary extends Schema.Schema.Type<typeof ProjectIndexSummary> {}

/**
 * Absent catalog or ready catalog with its committed summary. A ready partial summary is
 * distinguishable from both absence and a complete inventory.
 */
export const ProjectIndexStatus = Schema.Union([
	Schema.Struct({ status: Schema.Literal("absent") }),
	Schema.Struct({ status: Schema.Literal("ready"), summary: ProjectIndexSummary })
]);
export type ProjectIndexStatus = typeof ProjectIndexStatus.Type;

/**
 * Started, bounded progress and completed-summary events for refresh/rebuild. Only Completed
 * establishes the resulting committed generation.
 */
export const ProjectIndexRefreshEvent = Schema.TaggedUnion({
	Started: {
		operation: Schema.Literals(["refresh", "rebuild", "import"])
	},
	Progress: {
		completedPackages: NonNegativeInt,
		phase: Schema.Literals(["enumerating", "comparing", "reading_headers", "committing"]),
		totalPackages: Schema.optionalKey(NonNegativeInt)
	},
	Completed: {
		summary: ProjectIndexSummary
	}
});
export type ProjectIndexRefreshEvent = typeof ProjectIndexRefreshEvent.Type;

const QueryBase = {
	cursor: Schema.optionalKey(ProjectIndexCursor),
	expectedGeneration: ProjectIndexGeneration,
	limit: Schema.Int.check(
		Schema.isGreaterThan(0),
		Schema.isLessThanOrEqualTo(PROJECT_INDEX_MAX_PAGE_SIZE)
	),
	projectId: ProjectIdentity
};

/**
 * Which dependencies a walk follows, by Unreal's `EDependencyProperty` bits. A present field
 * requires that value; an absent one accepts either. `{}` follows every dependency,
 * `{ game: true }` only what the game uses, `{ hard: true }` only import-map dependencies.
 */
export const ProjectIndexEdges = Schema.Struct({
	hard: Schema.optionalKey(Schema.Boolean),
	game: Schema.optionalKey(Schema.Boolean),
	build: Schema.optionalKey(Schema.Boolean)
});
/** Which dependencies a walk follows, by Unreal's `EDependencyProperty` bits. */
export interface ProjectIndexEdges extends Schema.Schema.Type<typeof ProjectIndexEdges> {}

const DependencyQueryFields = {
	...QueryBase,
	/** Project-relative package paths, for example `Content/VFX/NS_Impact.uasset`. */
	paths: Schema.Array(BoundedPath).check(
		Schema.isMinLength(1),
		Schema.isMaxLength(PROJECT_INDEX_MAX_DEPENDENCY_PATHS)
	),
	transitive: Schema.optionalKey(Schema.Boolean),
	edges: Schema.optionalKey(ProjectIndexEdges)
};

/**
 * Map/class/serialized-name filter used by distinct-package counts. Values describe header
 * evidence, not a resolved Unreal inheritance graph.
 */
export const ProjectIndexFilter = Schema.TaggedUnion({
	Maps: {},
	ExactClasses: { values: QueryValues },
	ClassPrefixes: { values: QueryValues },
	ClassNameSuffixes: { values: QueryValues },
	SerializedNames: { values: QueryValues }
});
export type ProjectIndexFilter = typeof ProjectIndexFilter.Type;

/** A filter that matches header evidence: any `ProjectIndexFilter` except `Maps`. */
export const ProjectIndexHeaderFilter = Schema.Union([
	ProjectIndexFilter.cases.ExactClasses,
	ProjectIndexFilter.cases.ClassPrefixes,
	ProjectIndexFilter.cases.ClassNameSuffixes,
	ProjectIndexFilter.cases.SerializedNames
]);
export type ProjectIndexHeaderFilter = typeof ProjectIndexHeaderFilter.Type;

/**
 * A header field a header query asks for. `matchedSerializedNames` fills `serializedNames` with
 * only the names the query's serialized-name filters ask for.
 */
export const ProjectIndexHeaderField = Schema.Literals([
	"classes",
	"serializedNames",
	"matchedSerializedNames",
	"headerData"
]);
export type ProjectIndexHeaderField = typeof ProjectIndexHeaderField.Type;

/**
 * The header fields a header query's items carry, each at most once and not both
 * `serializedNames` and `matchedSerializedNames`. Absent carries every field. A field left out
 * is an empty `classes` or `serializedNames`, or no `headerData`: ask only for what you read.
 * Needs uasset-io v1.27; on an older worker the adapter reads every field and leaves out the rest.
 */
export const ProjectIndexHeaderFields = Schema.Array(ProjectIndexHeaderField).check(
	Schema.isMaxLength(3),
	Schema.isUnique(),
	Schema.makeFilter(
		(fields: readonly ProjectIndexHeaderField[]) =>
			!(fields.includes("serializedNames") && fields.includes("matchedSerializedNames")) ||
			"Ask for serializedNames or matchedSerializedNames, not both."
	)
);
export type ProjectIndexHeaderFields = typeof ProjectIndexHeaderFields.Type;

const HeaderQueryFields = {
	...QueryBase,
	values: QueryValues,
	fields: Schema.optionalKey(ProjectIndexHeaderFields)
};

/**
 * Bounded generation-bound page query; cursors are opaque. `Dependencies` and `Dependents`
 * (v1.23) return `package` items; `Dependents`' `classes` filter results, not the walk. `Union`
 * (v1.27) pages the packages any header filter matches, each once, in path order.
 */
export const ProjectIndexQuery = Schema.TaggedUnion({
	Inventory: QueryBase,
	Maps: QueryBase,
	ExactClasses: HeaderQueryFields,
	ClassPrefixes: HeaderQueryFields,
	ClassNameSuffixes: HeaderQueryFields,
	SerializedNames: HeaderQueryFields,
	Union: {
		...QueryBase,
		filters: Schema.Array(ProjectIndexHeaderFilter).check(
			Schema.isMinLength(1),
			Schema.isMaxLength(PROJECT_INDEX_MAX_UNION_FILTERS)
		),
		fields: Schema.optionalKey(ProjectIndexHeaderFields)
	},
	Dependencies: DependencyQueryFields,
	Dependents: { ...DependencyQueryFields, classes: Schema.optionalKey(QueryValues) }
});
export type ProjectIndexQuery = typeof ProjectIndexQuery.Type;

/** Count distinct packages matching any filter in one generation. */
export const ProjectIndexCount = Schema.Struct({
	projectId: ProjectIdentity,
	expectedGeneration: ProjectIndexGeneration,
	filters: Schema.Array(ProjectIndexFilter).check(Schema.isMinLength(1), Schema.isMaxLength(16))
});
export interface ProjectIndexCount extends Schema.Schema.Type<typeof ProjectIndexCount> {}

/**
 * Distinct matching package count bound to one project identity and committed generation. It
 * counts packages rather than exports or matching filter occurrences.
 */
export const ProjectIndexCountResult = Schema.Struct({
	projectId: ProjectIdentity,
	generation: ProjectIndexGeneration,
	count: NonNegativeInt
});
const decodeProjectIndexCountResult = Schema.decodeEffect(ProjectIndexCountResult);
/**
 * Distinct matching package count bound to one project identity and committed generation. It
 * counts packages rather than exports or matching filter occurrences.
 */
export interface ProjectIndexCountResult extends Schema.Schema.Type<
	typeof ProjectIndexCountResult
> {}

/**
 * Saved map entry with Unreal package name and indexed map path. It is catalog evidence, not
 * a live editor-world handle.
 */
export const ProjectIndexMap = Schema.Struct({
	kind: Schema.Literal("map"),
	mapPath: BoundedPath,
	packageName: BoundedPath
});
/**
 * Saved map entry with Unreal package name and indexed map path. It is catalog evidence, not
 * a live editor-world handle.
 */
export interface ProjectIndexMap extends Schema.Schema.Type<typeof ProjectIndexMap> {}

/**
 * Saved package header projection with bounded class/name evidence and optional package
 * summary data. It does not imply that full property streams were decoded.
 */
export const ProjectIndexHeader = Schema.Struct({
	headerData: Schema.optionalKey(PackageHeaderData),
	classes: Schema.Array(QueryValue).check(Schema.isMaxLength(64)),
	kind: Schema.Literal("header"),
	packageName: BoundedPath,
	packagePath: BoundedPath,
	serializedNames: Schema.Array(QueryValue).check(Schema.isMaxLength(64))
});
/**
 * Saved package header projection with bounded class/name evidence and optional package
 * summary data. It does not imply that full property streams were decoded.
 */
export interface ProjectIndexHeader extends Schema.Schema.Type<typeof ProjectIndexHeader> {}

/**
 * Package path/signature from enumeration, optionally carrying header evidence. The signature
 * supports refresh comparison; it is not a cryptographic content guarantee.
 */
export const ProjectIndexInventory = Schema.Struct({
	kind: Schema.Literal("inventory"),
	packagePath: BoundedPath,
	signature: Schema.String.check(Schema.isMaxLength(8192)),
	headerData: Schema.optionalKey(PackageHeaderData)
});
/**
 * Package path/signature from enumeration, optionally carrying header evidence. The signature
 * supports refresh comparison; it is not a cryptographic content guarantee.
 */
export interface ProjectIndexInventory extends Schema.Schema.Type<typeof ProjectIndexInventory> {}
/**
 * One package dependency as Unreal's Asset Registry records it: `hard` for import-map
 * dependencies, `game` when the game uses it, `build` for extra build dependencies.
 * `packagePath` is the indexed package the name resolves to; it is absent for script packages,
 * engine and unindexed plugin content, and packages that are not on disk.
 */
export const ProjectIndexDependency = Schema.Struct({
	package: BoundedPath,
	packagePath: Schema.optionalKey(BoundedPath),
	hard: Schema.Boolean,
	game: Schema.Boolean,
	build: Schema.Boolean
});
/** One package dependency as Unreal's Asset Registry records it. */
export interface ProjectIndexDependency extends Schema.Schema.Type<typeof ProjectIndexDependency> {}

/**
 * A package from a dependency or dependents query, named as Unreal mounts it. `failure` is set
 * when its header could not be read, so its dependencies are unknown rather than empty.
 */
export const ProjectIndexPackage = Schema.Struct({
	classes: Schema.Array(QueryValue).check(Schema.isMaxLength(64)),
	dependencies: Schema.Array(ProjectIndexDependency),
	failure: Schema.optionalKey(BoundedIdentifier),
	kind: Schema.Literal("package"),
	packageName: BoundedPath,
	packagePath: BoundedPath
});
/** A package from a dependency or dependents query, named as Unreal mounts it. */
export interface ProjectIndexPackage extends Schema.Schema.Type<typeof ProjectIndexPackage> {}

/**
 * Discriminated map, header, inventory or package page item. Consumers must narrow by kind
 * before using fields specific to a projection.
 */
export const ProjectIndexItem = Schema.Union([
	ProjectIndexMap,
	ProjectIndexHeader,
	ProjectIndexInventory,
	ProjectIndexPackage
]);
export type ProjectIndexItem = typeof ProjectIndexItem.Type;

/**
 * Bounded items from one catalog generation and optional next cursor. Keep project/generation
 * fixed for the full page sequence; refresh invalidates old cursors.
 */
export const ProjectIndexPage = Schema.Struct({
	generation: ProjectIndexGeneration,
	items: Schema.Array(ProjectIndexItem).check(Schema.isMaxLength(PROJECT_INDEX_MAX_PAGE_SIZE)),
	nextCursor: Schema.optionalKey(ProjectIndexCursor),
	projectId: ProjectIdentity
});
/**
 * Bounded items from one catalog generation and optional next cursor. Keep project/generation
 * fixed for the full page sequence; refresh invalidates old cursors.
 */
export interface ProjectIndexPage extends Schema.Schema.Type<typeof ProjectIndexPage> {}

/** @internal The serialized names a header query's filters ask for. */
export function projectIndexQueryNames(request: ProjectIndexQuery): readonly string[] {
	if (request._tag === "SerializedNames") return request.values;
	if (request._tag !== "Union") return [];
	return request.filters.flatMap((filter) =>
		filter._tag === "SerializedNames" ? filter.values : []
	);
}

/**
 * @internal A header as a query's `fields` carry it, as the native index projects it: a field left
 * out is empty, or absent for `headerData`. A query without `fields` keeps the header whole.
 */
export function projectProjectIndexHeader(
	header: ProjectIndexHeader,
	request: ProjectIndexQuery
): ProjectIndexHeader {
	if (
		request._tag !== "ExactClasses" &&
		request._tag !== "ClassPrefixes" &&
		request._tag !== "ClassNameSuffixes" &&
		request._tag !== "SerializedNames" &&
		request._tag !== "Union"
	)
		return header;
	const fields = request.fields;
	if (fields === undefined) return header;
	const names = projectIndexQueryNames(request);
	const projected: ProjectIndexHeader = {
		classes: fields.includes("classes") ? header.classes : [],
		kind: "header",
		packageName: header.packageName,
		packagePath: header.packagePath,
		serializedNames: fields.includes("serializedNames")
			? header.serializedNames
			: fields.includes("matchedSerializedNames")
				? header.serializedNames.filter((name) => names.includes(name))
				: []
	};
	return fields.includes("headerData") && header.headerData !== undefined
		? Object.assign(projected, { headerData: header.headerData })
		: projected;
}

const ErrorFields = {
	...ErrorGuidanceFields,
	...ErrorCauseFields,
	message: BoundedMessage,
	recovery: BoundedMessage
};

/**
 * The catalog service or returned evidence is unavailable. Recovery guidance identifies
 * whether refreshing/rebuilding or repairing the host is appropriate; the underlying cause is
 * retained when available.
 */
export class ProjectIndexUnavailable extends Schema.TaggedError<
	ProjectIndexUnavailable,
	Brand.Brand<"packages/unreal-assets/src/project-index/ProjectIndexUnavailable">
>()("ProjectIndexUnavailable", ErrorFields) {}

/**
 * Invalid catalog target, query, filter or configuration. Correct the request rather than
 * retrying unchanged input.
 */
export class ProjectIndexInvalidRequest extends Schema.TaggedError<
	ProjectIndexInvalidRequest,
	Brand.Brand<"packages/unreal-assets/src/project-index/ProjectIndexInvalidRequest">
>()("ProjectIndexInvalidRequest", ErrorFields) {}

/**
 * A query references an older committed generation. Read current status and restart
 * pagination/counting against the new generation instead of combining old and new pages.
 */
export class ProjectIndexStaleGeneration extends Schema.TaggedError<
	ProjectIndexStaleGeneration,
	Brand.Brand<"packages/unreal-assets/src/project-index/ProjectIndexStaleGeneration">
>()("ProjectIndexStaleGeneration", {
	...ErrorFields,
	actualGeneration: ProjectIndexGeneration,
	expectedGeneration: ProjectIndexGeneration
}) {}

/**
 * The native worker cannot satisfy the requested catalog contract/encoding. Install a paired
 * worker rather than treating its response as an empty inventory.
 */
export class ProjectIndexIncompatibleWorker extends Schema.TaggedError<
	ProjectIndexIncompatibleWorker,
	Brand.Brand<"packages/unreal-assets/src/project-index/ProjectIndexIncompatibleWorker">
>()("ProjectIndexIncompatibleWorker", ErrorFields) {}

/**
 * Stored catalog evidence is invalid or incompatible. Follow rebuild/quarantine guidance; do
 * not continue serving partially trusted cached rows.
 */
export class ProjectIndexCorruptCatalog extends Schema.TaggedError<
	ProjectIndexCorruptCatalog,
	Brand.Brand<"packages/unreal-assets/src/project-index/ProjectIndexCorruptCatalog">
>()("ProjectIndexCorruptCatalog", ErrorFields) {}

/**
 * Refresh/rebuild failed or ended without a completed summary. The previous committed
 * generation remains separate from uncommitted work; inspect guidance before retrying.
 */
export class ProjectIndexRefreshFailed extends Schema.TaggedError<
	ProjectIndexRefreshFailed,
	Brand.Brand<"packages/unreal-assets/src/project-index/ProjectIndexRefreshFailed">
>()("ProjectIndexRefreshFailed", ErrorFields) {}

/**
 * An import found an index this project already has. Refresh that index instead, or import with
 * `force: true` to replace it with the snapshot (the replacement happens only if the import
 * commits).
 */
export class ProjectIndexAlreadyExists extends Schema.TaggedError<
	ProjectIndexAlreadyExists,
	Brand.Brand<"packages/unreal-assets/src/project-index/ProjectIndexAlreadyExists">
>()("ProjectIndexAlreadyExists", ErrorFields) {}

/** Tag guard for `ProjectIndexAlreadyExists`. */
export const isProjectIndexAlreadyExists = Schema.is(ProjectIndexAlreadyExists);

/** Tag guard for every Project Index failure; match by tag, not `instanceof`. */
export const isProjectIndexError = Schema.is(
	Schema.Union([
		ProjectIndexUnavailable,
		ProjectIndexInvalidRequest,
		ProjectIndexStaleGeneration,
		ProjectIndexIncompatibleWorker,
		ProjectIndexCorruptCatalog,
		ProjectIndexRefreshFailed
	])
);

/**
 * Expected catalog failures distinguished by tag: availability, invalid request, stale
 * generation, incompatible worker, corruption and refresh failure. Match tags rather than
 * human-readable messages.
 */
export type ProjectIndexError =
	| ProjectIndexUnavailable
	| ProjectIndexInvalidRequest
	| ProjectIndexStaleGeneration
	| ProjectIndexIncompatibleWorker
	| ProjectIndexCorruptCatalog
	| ProjectIndexRefreshFailed;

/**
 * Explicit persistent cache root for a Project Index layer. Hosts own cache placement rather
 * than deriving it from the Workbench shell.
 */
export interface ProjectIndexConfiguration {
	readonly cacheRoot: ProjectIndexCacheRoot;
}

/**
 * Status, refresh/rebuild, bounded queries and distinct-package counts over committed
 * generations. Consumers must retain generation identity throughout pagination.
 */
export interface ProjectIndexApi {
	/**
	 * Seeds the index from an exported snapshot and refreshes it (see `importProjectIndex`).
	 * Adapters without it fail imports as an incompatible worker.
	 */
	readonly import?: (
		target: ProjectIndexImportTarget
	) => Stream.Stream<ProjectIndexRefreshEvent, ProjectIndexError | ProjectIndexAlreadyExists>;
	readonly count: (
		request: ProjectIndexCount
	) => Effect.Effect<ProjectIndexCountResult, ProjectIndexError>;
	readonly rebuild: (
		target: ProjectIndexRefreshTarget
	) => Stream.Stream<ProjectIndexRefreshEvent, ProjectIndexError>;
	readonly refresh: (
		target: ProjectIndexRefreshTarget
	) => Stream.Stream<ProjectIndexRefreshEvent, ProjectIndexError>;
	readonly query: (
		request: ProjectIndexQuery
	) => Effect.Effect<ProjectIndexPage, ProjectIndexError>;
	readonly status: (
		target: ProjectIndexTarget
	) => Effect.Effect<ProjectIndexStatus, ProjectIndexError>;
}

/**
 * Replaceable saved-project catalog port. The service supports headless library/CLI consumers
 * and does not require a Workbench-owned inventory.
 */
export class ProjectIndex extends Context.Service<ProjectIndex, ProjectIndexApi>()(
	"@ue-shed/unreal-assets/ProjectIndex"
) {}

/**
 * Persistent catalog configuration service. Provide an explicit host layer or
 * ProjectIndexConfigLive; absence is an input error rather than an implicit machine-specific
 * default.
 */
export class ProjectIndexConfig extends Context.Service<
	ProjectIndexConfig,
	ProjectIndexConfiguration
>()("@ue-shed/unreal-assets/ProjectIndexConfig") {}

/**
 * Effect Config decoder for UE_SHED_PROJECT_INDEX_CACHE_ROOT. Requires a bounded non-empty
 * path and does not create or access the directory during decoding.
 */
export const projectIndexCacheRootConfig = Config.schema(
	ProjectIndexCacheRoot,
	PROJECT_INDEX_CACHE_ROOT_ENV
);

/**
 * Provides an explicit catalog cache root. Suitable for host-owned project caches without
 * relying on environment variables.
 */
export function projectIndexConfigLayer(
	configuration: ProjectIndexConfiguration
): Layer.Layer<ProjectIndexConfig> {
	return Layer.succeed(ProjectIndexConfig, ProjectIndexConfig.of(configuration));
}

/**
 * Loads the catalog cache root through Effect Config. Missing/invalid configuration fails
 * layer construction rather than silently selecting an ambient directory.
 */
export const ProjectIndexConfigLive = Layer.effect(
	ProjectIndexConfig,
	Effect.gen(function* () {
		const cacheRoot = yield* projectIndexCacheRootConfig;
		return ProjectIndexConfig.of({ cacheRoot });
	})
);

const invalidRequest = (message: string, cause?: unknown): ProjectIndexInvalidRequest =>
	new ProjectIndexInvalidRequest({
		message,
		...(cause === undefined ? undefined : { cause }),
		recovery: "Correct the Project Index request and retry.",
		retrySafe: false,
		nextStep: "fix_input"
	});

const decodeCount = Schema.decodeUnknownEffect(ProjectIndexCount);
const decodeTarget = Schema.decodeUnknownEffect(ProjectIndexTarget);
const decodeRefreshTarget = Schema.decodeUnknownEffect(ProjectIndexRefreshTarget);
const decodeImportTarget = Schema.decodeUnknownEffect(ProjectIndexImportTarget);
const decodeQuery = Schema.decodeUnknownEffect(ProjectIndexQuery);

/**
 * Validates a generation-bound distinct-package count request with one through sixteen
 * bounded filters. Invalid input retains the schema failure as cause.
 */
export const decodeProjectIndexCount = <Input>(input: Input) =>
	decodeCount(input).pipe(
		Effect.mapError((cause) =>
			invalidRequest("Project Index counts require between 1 and 16 bounded filters.", cause)
		)
	);

/**
 * Validates a count request and its returned identity/generation through ProjectIndex.
 * Rejects a result from another snapshot rather than presenting a misleading count.
 */
export const countProjectIndex = Effect.fn("ProjectIndex.count")(function* (
	request: ProjectIndexCount
) {
	const decoded = yield* decodeProjectIndexCount(request);
	const index = yield* ProjectIndex;
	const result = yield* index.count(decoded);
	return yield* decodeProjectIndexCountResult(result).pipe(
		Effect.filterOrFail(
			(value) =>
				value.projectId === decoded.projectId &&
				value.generation === decoded.expectedGeneration,
			() => invalidRequest("Project Index count returned a different identity or generation.")
		),
		Effect.mapError(
			(cause) =>
				new ProjectIndexUnavailable({
					cause,
					message: "Project Index returned an invalid count result.",
					recovery: "Refresh the Catalog, then retry the count.",
					retrySafe: true,
					nextStep: "retry"
				})
		)
	);
});

/** Portable fallback for adapters whose storage has no aggregate operation. */
export const countProjectIndexPages = Effect.fn("ProjectIndex.countPages")(function* (
	query: ProjectIndexApi["query"],
	request: ProjectIndexCount
) {
	const decoded = yield* decodeProjectIndexCount(request);
	const paths = new Set<string>();
	for (const filter of decoded.filters) {
		let cursor: ProjectIndexCursor | undefined;
		do {
			const page = yield* query({
				...filter,
				projectId: decoded.projectId,
				expectedGeneration: decoded.expectedGeneration,
				limit: PROJECT_INDEX_MAX_PAGE_SIZE,
				...(cursor === undefined ? undefined : { cursor })
			}).pipe(Effect.flatMap(decodeProjectIndexPage));
			if (
				page.projectId !== decoded.projectId ||
				page.generation !== decoded.expectedGeneration
			)
				return yield* invalidRequest(
					"Count page belongs to a different identity or generation."
				);
			for (const item of page.items)
				paths.add(item.kind === "map" ? item.mapPath : item.packagePath);
			cursor = page.nextCursor;
		} while (cursor !== undefined);
	}
	return {
		projectId: decoded.projectId,
		generation: decoded.expectedGeneration,
		count: paths.size
	};
});

/**
 * Validates an untrusted catalog target into the domain schema. Fails with
 * ProjectIndexInvalidRequest retaining the parser cause; it does not check filesystem
 * existence.
 */
export const decodeProjectIndexTarget = Effect.fn("ProjectIndex.decodeTarget")(
	<Input>(input: Input) =>
		decodeTarget(input).pipe(
			Effect.mapError((cause) =>
				invalidRequest("Project Index target must include a non-empty project root.", cause)
			)
		)
);

/**
 * Validates bounded filters, pagination, project identity and expected generation. Returns a
 * typed invalid-request failure before invoking the catalog service.
 */
export const decodeProjectIndexQuery = Effect.fn("ProjectIndex.decodeQuery")(
	<Input>(input: Input) =>
		decodeQuery(input).pipe(
			Effect.mapError((cause) =>
				invalidRequest(
					`Project Index queries must be bounded to at most ${PROJECT_INDEX_MAX_PAGE_SIZE} items.`,
					cause
				)
			)
		)
);

const decodePage = Schema.decodeUnknownEffect(ProjectIndexPage);

/**
 * Validates a returned domain page before consumption, including item/page bounds. Invalid
 * service output fails as unavailable rather than yielding partially trusted rows.
 */
export const decodeProjectIndexPage = Effect.fn("ProjectIndex.decodePage")(<Input>(input: Input) =>
	Effect.suspend(() => {
		// Only an already validated, deeply frozen result can cross another library boundary
		// without walking every name again. Untrusted or mutable pages always run the schema.
		const validated = findValidatedPage(input);
		if (validated !== undefined) return Effect.succeed(validated);
		return decodePage(input).pipe(
			Effect.map(retainValidatedPage),
			Effect.mapError(
				(cause) =>
					new ProjectIndexUnavailable({
						cause,
						message: "The Project Index adapter returned an unbounded or invalid page.",
						recovery: "Rebuild the Catalog, then retry with a bounded query.",
						retrySafe: true,
						nextStep: "retry"
					})
			)
		);
	})
);

/**
 * Extracts the last Completed summary from collected refresh events. Fails with
 * ProjectIndexRefreshFailed if the sequence never completed; progress alone is not success.
 */
export function foldProjectIndexRefresh(
	events: Iterable<ProjectIndexRefreshEvent>
): Effect.Effect<ProjectIndexSummary, ProjectIndexRefreshFailed> {
	let summary: ProjectIndexSummary | undefined;
	for (const event of events) {
		if (event._tag === "Completed") summary = event.summary;
	}
	if (summary === undefined) {
		return Effect.fail(
			new ProjectIndexRefreshFailed({
				message: "Project Index refresh ended without a completed summary.",
				recovery: "Retry the refresh. If it keeps failing, rebuild the Catalog.",
				retrySafe: true,
				nextStep: "retry"
			})
		);
	}
	return Effect.succeed(summary);
}

const decodeProjectIndexRefreshTarget = <Input>(input: Input) =>
	decodeRefreshTarget(input).pipe(
		Effect.mapError((cause) =>
			invalidRequest("Project Index target must include a non-empty project root.", cause)
		)
	);

const acquireRefresh = Effect.fn("ProjectIndex.refresh")((target: ProjectIndexRefreshTarget) =>
	Effect.gen(function* () {
		const decoded = yield* decodeProjectIndexRefreshTarget(target);
		const index = yield* ProjectIndex;
		return index.refresh(decoded);
	})
);

const acquireRebuild = Effect.fn("ProjectIndex.rebuild")((target: ProjectIndexRefreshTarget) =>
	Effect.gen(function* () {
		const decoded = yield* decodeProjectIndexRefreshTarget(target);
		const index = yield* ProjectIndex;
		return index.rebuild(decoded);
	})
);

/**
 * Streams an incremental catalog refresh for an explicit project target. Await Completed
 * before using the new generation; query consumers must restart stale pagination.
 */
export function refreshProjectIndex(
	target: ProjectIndexRefreshTarget
): Stream.Stream<ProjectIndexRefreshEvent, ProjectIndexError, ProjectIndex> {
	return Stream.unwrap(acquireRefresh(target));
}

/**
 * Streams a full catalog rebuild rather than trusting prior header evidence. Completion
 * returns the new committed generation; it does not change the host's selected project.
 */
export function rebuildProjectIndex(
	target: ProjectIndexRefreshTarget
): Stream.Stream<ProjectIndexRefreshEvent, ProjectIndexError, ProjectIndex> {
	return Stream.unwrap(acquireRebuild(target));
}

const acquireImport = Effect.fn("ProjectIndex.import")((target: ProjectIndexImportTarget) =>
	Effect.gen(function* () {
		const decoded = yield* decodeImportTarget(target).pipe(
			Effect.mapError((cause) =>
				invalidRequest(
					"A Project Index import needs a project root, a snapshot file and changed paths without line breaks or NUL.",
					cause
				)
			)
		);
		const index = yield* ProjectIndex;
		if (index.import === undefined)
			return yield* new ProjectIndexIncompatibleWorker({
				message: "This Project Index adapter cannot import a snapshot.",
				recovery: "Use the native process adapter with a uasset-io v1.29 worker.",
				retrySafe: false,
				nextStep: "fix_input"
			});
		return index.import(decoded);
	})
);

/**
 * Seeds the index from an exported snapshot and refreshes it, reading only files `changedPaths`
 * lists or that differ in size or kind. A changed file wrongly left off the list keeps a wrong
 * entry until it next changes. Publishes nothing unless it commits; an existing index fails with
 * `ProjectIndexAlreadyExists` unless `force`. See the package README.
 */
export function importProjectIndex(
	target: ProjectIndexImportTarget
): Stream.Stream<
	ProjectIndexRefreshEvent,
	ProjectIndexError | ProjectIndexAlreadyExists,
	ProjectIndex
> {
	return Stream.unwrap(acquireImport(target));
}

const foldAsciiCase = (value: string): string =>
	value.replace(/[A-Z]/gu, (letter) => letter.toLowerCase());

/**
 * Per-root closures from the `package` items of a transitive `Dependencies` query, following only
 * the dependencies `follow` accepts. Roots match as the query does (exact, else ignoring ASCII
 * case); closures are keyed by the root given and hold canonical paths, root included.
 */
export function projectIndexDependencyClosures(
	items: Iterable<ProjectIndexItem>,
	roots: Iterable<string>,
	follow: (dependency: ProjectIndexDependency) => boolean = () => true
): ReadonlyMap<
	string,
	{ readonly packages: ReadonlySet<string>; readonly unresolved: ReadonlySet<string> }
> {
	const packages = new Map<string, ProjectIndexPackage>();
	const folded = new Map<string, string>();
	for (const item of items) {
		if (item.kind !== "package") continue;
		packages.set(item.packagePath, item);
		const key = foldAsciiCase(item.packagePath);
		const kept = folded.get(key);
		if (kept === undefined || item.packagePath < kept) folded.set(key, item.packagePath);
	}
	const closures = new Map<
		string,
		{ readonly packages: ReadonlySet<string>; readonly unresolved: ReadonlySet<string> }
	>();
	for (const root of roots) {
		const reached = new Set<string>();
		const unresolved = new Set<string>();
		const start = packages.has(root) ? root : folded.get(foldAsciiCase(root));
		const pending = start === undefined ? [] : [start];
		if (start !== undefined) reached.add(start);
		for (let path = pending.pop(); path !== undefined; path = pending.pop()) {
			for (const dependency of packages.get(path)?.dependencies ?? []) {
				if (!follow(dependency)) continue;
				const target = dependency.packagePath;
				if (target === undefined) unresolved.add(dependency.package);
				else if (!reached.has(target)) {
					reached.add(target);
					pending.push(target);
				}
			}
		}
		closures.set(root, { packages: reached, unresolved });
	}
	return closures;
}

/**
 * Validates a bounded page request, calls ProjectIndex and validates the result. Requires the
 * service in the Effect environment; it does not refresh automatically on stale generation.
 */
export const queryProjectIndex = Effect.fn("ProjectIndex.query")((request: ProjectIndexQuery) =>
	Effect.gen(function* () {
		const decoded = yield* decodeProjectIndexQuery(request);
		const index = yield* ProjectIndex;
		const page = yield* index.query(decoded);
		return yield* decodeProjectIndexPage(page);
	})
);

/**
 * Validates an explicit target and reads its committed catalog status through ProjectIndex.
 * Does not create or refresh an absent catalog.
 */
export const getProjectIndexStatus = Effect.fn("ProjectIndex.status")(
	(target: ProjectIndexTarget) =>
		Effect.gen(function* () {
			const decoded = yield* decodeProjectIndexTarget(target);
			const index = yield* ProjectIndex;
			return yield* index.status(decoded);
		})
);

/**
 * Reads the host-provided ProjectIndexConfig cache root. This does not validate directory
 * permissions, create storage or infer a project selection.
 */
export const getProjectIndexCacheRoot = Effect.fn("ProjectIndex.cacheRoot")(() =>
	Effect.map(ProjectIndexConfig, (configuration) => configuration.cacheRoot)
);

/**
 * Provides explicit test catalog operations. The optional count implementation defaults to
 * counting the supplied query pages; no operation falls back to a native worker.
 */
export function makeProjectIndexTestLayer(
	service: Omit<ProjectIndexApi, "count"> & Partial<Pick<ProjectIndexApi, "count">>
): Layer.Layer<ProjectIndex> {
	return Layer.succeed(
		ProjectIndex,
		ProjectIndex.of({
			...service,
			count: service.count ?? ((request) => countProjectIndexPages(service.query, request))
		})
	);
}

/**
 * Unwraps an explicit or optional cache root, failing with typed input guidance when absent.
 * Does not select a fallback machine directory.
 */
export function requireProjectIndexCacheRoot(
	cacheRoot: Option.Option<ProjectIndexCacheRoot> | ProjectIndexCacheRoot | undefined
): Effect.Effect<ProjectIndexCacheRoot, ProjectIndexInvalidRequest> {
	if (cacheRoot === undefined) {
		return Effect.fail(
			invalidRequest(
				`Project Index requires ${PROJECT_INDEX_CACHE_ROOT_ENV} or an explicit cache root.`
			)
		);
	}
	if (Option.isOption(cacheRoot)) {
		return Effect.fromOption(cacheRoot, () =>
			invalidRequest(
				`Project Index requires ${PROJECT_INDEX_CACHE_ROOT_ENV} or an explicit cache root.`
			)
		);
	}
	return Effect.succeed(cacheRoot);
}
