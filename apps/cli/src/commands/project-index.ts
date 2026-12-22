import { Argument, Command, Flag } from "effect/cli";
import { Option } from "effect";
import {
	nonNegativeIntegerFlag,
	optionalFlag,
	optionalValue,
	positiveIntegerFlag,
	readerFields
} from "./options.js";
import { lazyWorkflow } from "../lazy-workflows.js";

const runProjectIndexCount = lazyWorkflow(
	() => import("../workflows/project-index.js"),
	(module) => module.runProjectIndexCount
);
const runProjectIndexDeps = lazyWorkflow(
	() => import("../workflows/project-index-diagnostics.js"),
	(module) => module.runProjectIndexDeps
);
const runProjectIndexRefs = lazyWorkflow(
	() => import("../workflows/project-index-diagnostics.js"),
	(module) => module.runProjectIndexRefs
);
const runProjectIndexClosure = lazyWorkflow(
	() => import("../workflows/project-index-diagnostics.js"),
	(module) => module.runProjectIndexClosure
);
const runProjectIndexWhy = lazyWorkflow(
	() => import("../workflows/project-index-diagnostics.js"),
	(module) => module.runProjectIndexWhy
);
const runProjectIndexNamegrep = lazyWorkflow(
	() => import("../workflows/project-index-diagnostics.js"),
	(module) => module.runProjectIndexNamegrep
);
const runProjectIndexCook = lazyWorkflow(
	() => import("../workflows/project-index-diagnostics.js"),
	(module) => module.runProjectIndexCook
);
const runProjectIndexSubclasses = lazyWorkflow(
	() => import("../workflows/project-index-diagnostics.js"),
	(module) => module.runProjectIndexSubclasses
);
const runProjectIndexExport = lazyWorkflow(
	() => import("../workflows/project-index-diagnostics.js"),
	(module) => module.runProjectIndexExport
);
const runProjectIndexSeed = lazyWorkflow(
	() => import("../workflows/project-index-diagnostics.js"),
	(module) => module.runProjectIndexSeed
);
const runProjectIndexImport = lazyWorkflow(
	() => import("../workflows/project-index-diagnostics.js"),
	(module) => module.runProjectIndexImport
);
const runProjectIndexWarm = lazyWorkflow(
	() => import("../workflows/project-index-diagnostics.js"),
	(module) => module.runProjectIndexWarm
);
const runProjectIndexMaps = lazyWorkflow(
	() => import("../workflows/project-index.js"),
	(module) => module.runProjectIndexMaps
);
const runProjectIndexQuery = lazyWorkflow(
	() => import("../workflows/project-index.js"),
	(module) => module.runProjectIndexQuery
);
const runProjectIndexRebuild = lazyWorkflow(
	() => import("../workflows/project-index.js"),
	(module) => module.runProjectIndexRebuild
);
const runProjectIndexRefresh = lazyWorkflow(
	() => import("../workflows/project-index.js"),
	(module) => module.runProjectIndexRefresh
);
const runProjectIndexStatus = lazyWorkflow(
	() => import("../workflows/project-index.js"),
	(module) => module.runProjectIndexStatus
);

const target = {
	projectRoot: Argument.String("project-root"),
	cacheRoot: Argument.String("cache-root"),
	reader: optionalFlag("reader")
};

function targetFields(value: {
	readonly cacheRoot: string;
	readonly projectRoot: string;
	readonly reader: Option.Option<string>;
}) {
	return {
		cacheRoot: value.cacheRoot,
		projectRoot: value.projectRoot,
		...readerFields(value.reader)
	};
}

const status = Command.make("status", target, (value) =>
	runProjectIndexStatus({ _tag: "ProjectIndexStatus", ...targetFields(value) })
).pipe(Command.withDescription("Read the committed Project Index status without refreshing."));

const refresh = Command.make("refresh", target, (value) =>
	runProjectIndexRefresh({ _tag: "ProjectIndexRefresh", ...targetFields(value) })
).pipe(Command.withDescription("Refresh the disposable Project Index Catalog."));

const rebuild = Command.make("rebuild", target, (value) =>
	runProjectIndexRebuild({ _tag: "ProjectIndexRebuild", ...targetFields(value) })
).pipe(Command.withDescription("Rebuild the disposable Project Index Catalog."));

const pageOptions = {
	...target,
	limit: positiveIntegerFlag("limit", "--limit requires a positive integer").pipe(
		Flag.withDefault(100)
	),
	cursor: optionalFlag("cursor")
};

const maps = Command.make("maps", pageOptions, ({ cursor, limit, ...value }) => {
	const cursorValue = optionalValue(cursor);
	return runProjectIndexMaps({
		_tag: "ProjectIndexMaps",
		...targetFields(value),
		limit,
		...(cursorValue === undefined ? undefined : { cursor: cursorValue })
	});
}).pipe(Command.withDescription("Read one bounded page of saved maps."));

const query = Command.make(
	"query",
	{
		...pageOptions,
		kind: Argument.Literals("kind", [
			"exact-class",
			"class-prefix",
			"class-name-suffix",
			"serialized-name"
		]),
		values: Argument.String("value").pipe(Argument.variadic({ min: 1 }))
	},
	({ cursor, kind, limit, values, ...value }) => {
		const cursorValue = optionalValue(cursor);
		return runProjectIndexQuery({
			_tag: "ProjectIndexQuery",
			...targetFields(value),
			kind,
			limit,
			values,
			...(cursorValue === undefined ? undefined : { cursor: cursorValue })
		});
	}
).pipe(Command.withDescription("Read one bounded domain-neutral candidate page."));

const count = Command.make(
	"count",
	{
		...target,
		exactClasses: Flag.String("exact-class").pipe(Flag.atMost(64)),
		classPrefixes: Flag.String("class-prefix").pipe(Flag.atMost(64)),
		classNameSuffixes: Flag.String("class-name-suffix").pipe(Flag.atMost(64)),
		serializedNames: Flag.String("serialized-name").pipe(Flag.atMost(64))
	},
	({ exactClasses, classPrefixes, classNameSuffixes, serializedNames, ...value }) =>
		runProjectIndexCount({
			_tag: "ProjectIndexCount",
			...targetFields(value),
			exactClasses,
			classPrefixes,
			classNameSuffixes,
			serializedNames
		})
).pipe(
	Command.withDescription(
		"Count distinct packages matching any supplied selector. No selectors returns zero."
	)
);

const diagnosticFlags = {
	projectRoot: Argument.String("project-root"),
	cache: optionalFlag("cache"),
	cached: Flag.Boolean("cached").pipe(Flag.optional),
	plugins: Flag.Boolean("plugins").pipe(Flag.optional),
	format: Flag.Literals("format", ["text", "json"]).pipe(Flag.optional),
	reader: optionalFlag("reader")
};

function sharedDiagnosticFields(value: {
	readonly projectRoot: string;
	readonly cache: Option.Option<string>;
	readonly cached: Option.Option<boolean>;
	readonly plugins: Option.Option<boolean>;
	readonly format: Option.Option<"text" | "json">;
	readonly reader: Option.Option<string>;
}) {
	const cacheRoot = optionalValue(value.cache);
	const cached = optionalValue(value.cached);
	const plugins = optionalValue(value.plugins);
	const format = optionalValue(value.format);
	return {
		projectRoot: value.projectRoot,
		...(cacheRoot === undefined ? undefined : { cacheRoot }),
		...(cached === undefined ? undefined : { cached }),
		...(plugins === undefined ? undefined : { plugins }),
		...(format === undefined ? undefined : { format }),
		...readerFields(value.reader)
	};
}

const depsCommand = Command.make(
	"deps",
	{
		...diagnosticFlags,
		target: Argument.String("package"),
		hard: Flag.Boolean("hard").pipe(Flag.optional),
		soft: Flag.Boolean("soft").pipe(Flag.optional)
	},
	({ target, hard, soft, ...rest }) => {
		const hardValue = optionalValue(hard);
		const softValue = optionalValue(soft);
		return runProjectIndexDeps({
			_tag: "ProjectIndexDeps",
			target,
			...(hardValue === undefined ? undefined : { hard: hardValue }),
			...(softValue === undefined ? undefined : { soft: softValue }),
			...sharedDiagnosticFields(rest)
		});
	}
).pipe(Command.withDescription("List direct hard/soft dependencies of a package."));

const refsCommand = Command.make(
	"refs",
	{
		...diagnosticFlags,
		targets: Argument.String("package").pipe(Argument.variadic({ min: 1 })),
		transitive: Flag.Boolean("transitive").pipe(Flag.optional),
		hard: Flag.Boolean("hard").pipe(Flag.optional),
		soft: Flag.Boolean("soft").pipe(Flag.optional),
		classes: Flag.String("class").pipe(Flag.atMost(64))
	},
	({ targets, transitive, hard, soft, classes, ...rest }) => {
		const transitiveValue = optionalValue(transitive);
		const hardValue = optionalValue(hard);
		const softValue = optionalValue(soft);
		return runProjectIndexRefs({
			_tag: "ProjectIndexRefs",
			targets,
			...(transitiveValue === undefined ? undefined : { transitive: transitiveValue }),
			...(hardValue === undefined ? undefined : { hard: hardValue }),
			...(softValue === undefined ? undefined : { soft: softValue }),
			...(classes.length === 0 ? undefined : { classes }),
			...sharedDiagnosticFields(rest)
		});
	}
).pipe(Command.withDescription("List direct or transitive referencers from the Project Index."));

const closureCommand = Command.make(
	"closure",
	{
		...diagnosticFlags,
		roots: Argument.String("package").pipe(Argument.variadic({ min: 1 })),
		soft: Flag.Boolean("soft").pipe(Flag.optional),
		minus: Flag.String("minus").pipe(Flag.atMost(64)),
		within: optionalFlag("within"),
		sizes: Flag.Boolean("sizes").pipe(Flag.optional)
	},
	({ roots, soft, minus, within, sizes, ...rest }) => {
		const softValue = optionalValue(soft);
		const withinValue = optionalValue(within);
		const sizesValue = optionalValue(sizes);
		return runProjectIndexClosure({
			_tag: "ProjectIndexClosure",
			roots,
			...(softValue === undefined ? undefined : { soft: softValue }),
			...(minus.length === 0 ? undefined : { minus }),
			...(withinValue === undefined ? undefined : { within: withinValue }),
			...(sizesValue === undefined ? undefined : { sizes: sizesValue }),
			...sharedDiagnosticFields(rest)
		});
	}
).pipe(
	Command.withDescription(
		"Compute transitive dependency closure with optional --minus, --within, and --sizes."
	)
);

const whyCommand = Command.make(
	"why",
	{
		...diagnosticFlags,
		from: Argument.String("from-package"),
		to: Argument.String("to-package"),
		soft: Flag.Boolean("soft").pipe(Flag.optional),
		all: Flag.Boolean("all").pipe(Flag.optional),
		slack: nonNegativeIntegerFlag("slack", "--slack requires a non-negative integer").pipe(
			Flag.optional
		),
		maxPaths: positiveIntegerFlag("max-paths", "--max-paths requires a positive integer").pipe(
			Flag.optional
		),
		noVia: Flag.Boolean("no-via").pipe(Flag.optional)
	},
	({ from, to, soft, all, slack, maxPaths, noVia, ...rest }) => {
		const softValue = optionalValue(soft);
		const allValue = optionalValue(all);
		const slackValue = optionalValue(slack);
		const maxPathsValue = optionalValue(maxPaths);
		const noViaValue = optionalValue(noVia);
		return runProjectIndexWhy({
			_tag: "ProjectIndexWhy",
			from,
			to,
			...(softValue === undefined ? undefined : { soft: softValue }),
			...(allValue === undefined ? undefined : { all: allValue }),
			...(slackValue === undefined ? undefined : { slack: slackValue }),
			...(maxPathsValue === undefined ? undefined : { maxPaths: maxPathsValue }),
			...(noViaValue === undefined ? undefined : { noVia: noViaValue }),
			...sharedDiagnosticFields(rest)
		});
	}
).pipe(
	Command.withDescription(
		"Explain shortest dependency path(s) from source to target with exact reference sites."
	)
);

const namegrepCommand = Command.make(
	"namegrep",
	{
		...diagnosticFlags,
		pattern: Argument.String("regex")
	},
	({ pattern, ...rest }) =>
		runProjectIndexNamegrep({
			_tag: "ProjectIndexNamegrep",
			pattern,
			...sharedDiagnosticFields(rest)
		})
).pipe(Command.withDescription("Regex search across full indexed package name tables."));

const cookCommand = Command.make(
	"cook",
	{
		...diagnosticFlags,
		noSizes: Flag.Boolean("no-sizes").pipe(Flag.optional)
	},
	({ noSizes, ...rest }) => {
		const noSizesValue = optionalValue(noSizes);
		return runProjectIndexCook({
			_tag: "ProjectIndexCook",
			...(noSizesValue === undefined ? undefined : { noSizes: noSizesValue }),
			...sharedDiagnosticFields(rest)
		});
	}
).pipe(Command.withDescription("Compute offline cook-root closure from Config/DefaultGame.ini."));

const subclassesCommand = Command.make(
	"subclasses",
	{
		...diagnosticFlags,
		baseClass: Argument.String("class"),
		sourceDirs: Flag.String("source").pipe(Flag.atMost(32))
	},
	({ baseClass, sourceDirs, ...rest }) =>
		runProjectIndexSubclasses({
			_tag: "ProjectIndexSubclasses",
			baseClass,
			...(sourceDirs.length === 0 ? undefined : { sourceDirs }),
			...sharedDiagnosticFields(rest)
		})
).pipe(
	Command.withDescription("Compute transitive C++ and Blueprint subclass tree for a base class.")
);

const portabilityFlags = {
	projectRoot: Argument.String("project-root"),
	cache: optionalFlag("cache"),
	plugins: Flag.Boolean("plugins").pipe(Flag.optional),
	format: Flag.Literals("format", ["text", "json"]).pipe(Flag.optional),
	reader: optionalFlag("reader")
};

function sharedPortabilityFields(value: {
	readonly projectRoot: string;
	readonly cache: Option.Option<string>;
	readonly plugins: Option.Option<boolean>;
	readonly format: Option.Option<"text" | "json">;
	readonly reader: Option.Option<string>;
}) {
	const cacheRoot = optionalValue(value.cache);
	const plugins = optionalValue(value.plugins);
	const format = optionalValue(value.format);
	return {
		projectRoot: value.projectRoot,
		...(cacheRoot === undefined ? undefined : { cacheRoot }),
		...(plugins === undefined ? undefined : { plugins }),
		...(format === undefined ? undefined : { format }),
		...readerFields(value.reader)
	};
}

const exportCommand = Command.make(
	"export",
	{
		...portabilityFlags,
		outputPath: Argument.String("output-file"),
		compact: Flag.Boolean("compact").pipe(
			Flag.withDescription(
				"Write a smaller compact transfer file; seed and import read either format."
			),
			Flag.optional
		),
		compactLevel: positiveIntegerFlag(
			"compact-level",
			"--compact-level requires a zstd level from 1 to 22"
		).pipe(Flag.optional)
	},
	({ outputPath, compact, compactLevel, ...rest }) => {
		const compactValue = optionalValue(compact);
		const levelValue = optionalValue(compactLevel);
		return runProjectIndexExport({
			_tag: "ProjectIndexExport",
			outputPath,
			...(compactValue === undefined ? undefined : { compact: compactValue }),
			...(levelValue === undefined ? undefined : { compactLevel: levelValue }),
			...sharedPortabilityFields(rest)
		});
	}
).pipe(
	Command.withDescription(
		"Export the committed Project Index generation as a single portable .catalog snapshot."
	)
);

const seedCommand = Command.make(
	"seed",
	{
		...portabilityFlags,
		snapshotPath: Argument.String("snapshot-file"),
		force: Flag.Boolean("force").pipe(Flag.optional)
	},
	({ snapshotPath, force, ...rest }) => {
		const forceValue = optionalValue(force);
		return runProjectIndexSeed({
			_tag: "ProjectIndexSeed",
			snapshotPath,
			...(forceValue === undefined ? undefined : { force: forceValue }),
			...sharedPortabilityFields(rest)
		});
	}
).pipe(
	Command.withDescription(
		"Validate and install a portable .catalog snapshot into the local Project Index cache."
	)
);

const importCommand = Command.make(
	"import",
	{
		...portabilityFlags,
		snapshotPath: Argument.String("snapshot-file"),
		changed: Flag.String("changed").pipe(
			Flag.withDescription(
				"File of the project-relative paths that differ from the snapshot, one per line (empty: none)."
			)
		),
		readOnlyOnly: Flag.Boolean("read-only-only").pipe(
			Flag.withDescription("Read writable files again instead of keeping their entries."),
			Flag.optional
		),
		force: Flag.Boolean("force").pipe(
			Flag.withDescription("Replace an existing Project Index if the import commits."),
			Flag.optional
		)
	},
	({ snapshotPath, changed, readOnlyOnly, force, ...rest }) => {
		const readOnlyValue = optionalValue(readOnlyOnly);
		const forceValue = optionalValue(force);
		return runProjectIndexImport({
			_tag: "ProjectIndexImport",
			snapshotPath,
			changedPathsFile: changed,
			...(readOnlyValue === undefined ? undefined : { onlyReadOnly: readOnlyValue }),
			...(forceValue === undefined ? undefined : { force: forceValue }),
			...sharedPortabilityFields(rest)
		});
	}
).pipe(
	Command.withDescription(
		"Seed the Project Index from another workspace's snapshot and refresh it, reading only files that differ."
	)
);

const warmCommand = Command.make(
	"warm",
	{
		...portabilityFlags,
		concurrency: positiveIntegerFlag(
			"concurrency",
			"--concurrency requires a positive integer"
		).pipe(Flag.optional),
		filter: optionalFlag("filter"),
		limit: positiveIntegerFlag("limit", "--limit requires a positive integer").pipe(
			Flag.optional
		)
	},
	({ concurrency, filter, limit, ...rest }) => {
		const concurrencyValue = optionalValue(concurrency);
		const filterValue = optionalValue(filter);
		const limitValue = optionalValue(limit);
		return runProjectIndexWarm({
			_tag: "ProjectIndexWarm",
			...(concurrencyValue === undefined ? undefined : { concurrency: concurrencyValue }),
			...(filterValue === undefined ? undefined : { filter: filterValue }),
			...(limitValue === undefined ? undefined : { limit: limitValue }),
			...sharedPortabilityFields(rest)
		});
	}
).pipe(
	Command.withDescription(
		"Pre-warm OS and antivirus file caches for project packages without locking the index."
	)
);

export const projectIndexCommand = Command.make("project-index").pipe(
	Command.withDescription("Refresh and query the headless Project Index."),
	Command.withSubcommands([
		status,
		refresh,
		rebuild,
		maps,
		query,
		count,
		depsCommand,
		refsCommand,
		closureCommand,
		whyCommand,
		namegrepCommand,
		cookCommand,
		subclassesCommand,
		exportCommand,
		seedCommand,
		importCommand,
		warmCommand
	])
);
