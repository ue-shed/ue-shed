import { Argument, Command, Flag } from "effect/cli";
import { Option } from "effect";
import {
	localizationFlags,
	optionalLocalizationFlags,
	optionalWhereFlags,
	optionalFilterFlags
} from "./localization-flags.js";
import { lazyWorkflow } from "../lazy-workflows.js";

const runSavedReview = lazyWorkflow(
	() => import("../saved-review-workflows.js"),
	(module) => module.runSavedReview
);
const runAssetsScan = lazyWorkflow(
	() => import("../asset-workflows.js"),
	(module) => module.runAssetsScan
);
const runAssetsInfo = lazyWorkflow(
	() => import("../workflows/asset-query.js"),
	(module) => module.runAssetsInfo
);
const runAssetsNames = lazyWorkflow(
	() => import("../workflows/asset-query.js"),
	(module) => module.runAssetsNames
);
const runAssetsExp = lazyWorkflow(
	() => import("../workflows/asset-query.js"),
	(module) => module.runAssetsExp
);
const runAssetsDt = lazyWorkflow(
	() => import("../workflows/asset-query.js"),
	(module) => module.runAssetsDt
);
const runAssetsQuery = lazyWorkflow(
	() => import("../workflows/asset-query.js"),
	(module) => module.runAssetsQuery
);
const runAssetsDiff = lazyWorkflow(
	() => import("../workflows/asset-query.js"),
	(module) => module.runAssetsDiff
);
const runAssetsEffective = lazyWorkflow(
	() => import("../workflows/asset-query.js"),
	(module) => module.runAssetsEffective
);
const runAssetsVolumes = lazyWorkflow(
	() => import("../workflows/asset-query.js"),
	(module) => module.runAssetsVolumes
);
const runAssetsCollision = lazyWorkflow(
	() => import("../workflows/asset-collision.js"),
	(module) => module.runAssetsCollision
);
const runTextReview = lazyWorkflow(
	() => import("../asset-workflows.js"),
	(module) => module.runTextReview
);
const runTextRulesInit = lazyWorkflow(
	() => import("../asset-workflows.js"),
	(module) => module.runTextRulesInit
);
const runTextScan = lazyWorkflow(
	() => import("../asset-workflows.js"),
	(module) => module.runTextScan
);
const runTextSearch = lazyWorkflow(
	() => import("../asset-workflows.js"),
	(module) => module.runTextSearch
);

const optionalFlag = (name: string) => Flag.String(name).pipe(Flag.optional);

function optionalValue<A>(value: Option.Option<A>): A | undefined {
	return Option.isSome(value) ? value.value : undefined;
}

function readerFields(reader: Option.Option<string>) {
	const value = optionalValue(reader);
	return value === undefined ? undefined : { reader: value };
}

function repeatedStringFlag(name: string) {
	return Flag.String(name).pipe(Flag.atMost(Number.MAX_SAFE_INTEGER));
}

function positiveIntegerFlag(name: string, message: string) {
	return Flag.Int(name).pipe(
		Flag.filter(
			(value) => value > 0,
			() => message
		)
	);
}

const readerFlag = optionalFlag("reader");

const assetsScanCommand = Command.make(
	"scan",
	{
		path: Argument.String("path"),
		classPrefixes: repeatedStringFlag("class-prefix"),
		classes: repeatedStringFlag("class"),
		names: repeatedStringFlag("name"),
		maximumAssets: positiveIntegerFlag(
			"maximum-assets",
			"--maximum-assets requires a positive integer"
		).pipe(Flag.optional),
		full: Flag.Boolean("full").pipe(Flag.optional),
		reader: readerFlag
	},
	({ path, classPrefixes, classes, names, maximumAssets, full, reader }) => {
		const maximumAssetsValue = optionalValue(maximumAssets);
		const fullValue = optionalValue(full);
		return runAssetsScan({
			_tag: "AssetsScan",
			path,
			...(classPrefixes.length === 0 ? undefined : { classPrefixes }),
			...(classes.length === 0 ? undefined : { classes }),
			...(names.length === 0 ? undefined : { names }),
			...(maximumAssetsValue === undefined
				? undefined
				: { maximumAssets: maximumAssetsValue }),
			...(fullValue === undefined ? undefined : { full: fullValue }),
			...readerFields(reader)
		});
	}
).pipe(Command.withDescription("Scan saved assets under a project or explicit path."));

const infoFormatFlag = Flag.Literals("format", ["text", "json"]).pipe(Flag.optional);
const expFormatFlag = Flag.Literals("format", ["text", "flat", "json"]).pipe(Flag.optional);
const dtFormatFlag = Flag.Literals("format", ["text", "table", "flat", "json"]).pipe(Flag.optional);
const queryFormatFlag = Flag.Literals("format", ["text", "tsv", "flat", "json"]).pipe(
	Flag.optional
);

function splitCsvFlags(values: ReadonlyArray<string>): ReadonlyArray<string> | undefined {
	const items = values
		.flatMap((value) => value.split(","))
		.map((part) => part.trim())
		.filter((part) => part.length > 0);
	return items.length === 0 ? undefined : items;
}

const assetsInfoCommand = Command.make(
	"info",
	{
		path: Argument.String("asset-path"),
		format: infoFormatFlag,
		reader: readerFlag
	},
	({ path, format, reader }) => {
		const formatValue = optionalValue(format);
		return runAssetsInfo({
			_tag: "AssetsInfo",
			path,
			...(formatValue === undefined ? undefined : { format: formatValue }),
			...readerFields(reader)
		});
	}
).pipe(Command.withDescription("Show package header summary, version, imports, and exports."));

const assetsNamesCommand = Command.make(
	"names",
	{
		path: Argument.String("asset-path"),
		pattern: Argument.String("regex").pipe(Argument.optional),
		format: infoFormatFlag,
		reader: readerFlag
	},
	({ path, pattern, format, reader }) => {
		const patternValue = optionalValue(pattern);
		const formatValue = optionalValue(format);
		return runAssetsNames({
			_tag: "AssetsNames",
			path,
			...(patternValue === undefined ? undefined : { pattern: patternValue }),
			...(formatValue === undefined ? undefined : { format: formatValue }),
			...readerFields(reader)
		});
	}
).pipe(
	Command.withDescription(
		"List the complete package name table (header-only), optionally filtered by regex."
	)
);

const assetsExpCommand = Command.make(
	"exp",
	{
		path: Argument.String("asset-path"),
		classPattern: optionalFlag("class"),
		namePattern: optionalFlag("name"),
		outerPattern: optionalFlag("outer"),
		outerClassPattern: optionalFlag("outer-class"),
		rootOnly: Flag.Boolean("root").pipe(Flag.optional),
		fields: repeatedStringFlag("fields"),
		childFields: repeatedStringFlag("child-fields"),
		where: repeatedStringFlag("where"),
		box: optionalFlag("box"),
		format: expFormatFlag,
		reader: readerFlag
	},
	({
		path,
		classPattern,
		namePattern,
		outerPattern,
		outerClassPattern,
		rootOnly,
		fields,
		childFields,
		where,
		box,
		format,
		reader
	}) => {
		const classValue = optionalValue(classPattern);
		const nameValue = optionalValue(namePattern);
		const outerValue = optionalValue(outerPattern);
		const outerClassValue = optionalValue(outerClassPattern);
		const rootValue = optionalValue(rootOnly);
		const fieldList = splitCsvFlags(fields);
		const childFieldList = splitCsvFlags(childFields);
		const boxValue = optionalValue(box);
		const formatValue = optionalValue(format);
		return runAssetsExp({
			_tag: "AssetsExp",
			path,
			...(classValue === undefined ? undefined : { classPattern: classValue }),
			...(nameValue === undefined ? undefined : { namePattern: nameValue }),
			...(outerValue === undefined ? undefined : { outerPattern: outerValue }),
			...(outerClassValue === undefined ? undefined : { outerClassPattern: outerClassValue }),
			...(rootValue === undefined ? undefined : { rootOnly: rootValue }),
			...(fieldList === undefined ? undefined : { fields: fieldList }),
			...(childFieldList === undefined ? undefined : { childFields: childFieldList }),
			...(where.length === 0 ? undefined : { where }),
			...(boxValue === undefined ? undefined : { box: boxValue }),
			...(formatValue === undefined ? undefined : { format: formatValue }),
			...readerFields(reader)
		});
	}
).pipe(Command.withDescription("Inspect and filter exports inside one saved package."));

const assetsDtCommand = Command.make(
	"dt",
	{
		path: Argument.String("asset-path"),
		rowsPattern: optionalFlag("rows"),
		fields: repeatedStringFlag("fields"),
		where: repeatedStringFlag("where"),
		format: dtFormatFlag,
		reader: readerFlag
	},
	({ path, rowsPattern, fields, where, format, reader }) => {
		const rowsValue = optionalValue(rowsPattern);
		const fieldList = splitCsvFlags(fields);
		const formatValue = optionalValue(format);
		return runAssetsDt({
			_tag: "AssetsDt",
			path,
			...(rowsValue === undefined ? undefined : { rowsPattern: rowsValue }),
			...(fieldList === undefined ? undefined : { fields: fieldList }),
			...(where.length === 0 ? undefined : { where }),
			...(formatValue === undefined ? undefined : { format: formatValue }),
			...readerFields(reader)
		});
	}
).pipe(Command.withDescription("Inspect and filter DataTable rows inside one saved package."));

const assetsQueryCommand = Command.make(
	"query",
	{
		paths: Argument.String("path").pipe(Argument.variadic({ min: 1 })),
		extensions: repeatedStringFlag("ext"),
		classPattern: optionalFlag("class"),
		namePattern: optionalFlag("name"),
		outerPattern: optionalFlag("outer"),
		outerClassPattern: optionalFlag("outer-class"),
		rowsPattern: optionalFlag("rows"),
		rootOnly: Flag.Boolean("root").pipe(Flag.optional),
		includeAllProperties: Flag.Boolean("props").pipe(Flag.optional),
		fields: repeatedStringFlag("fields"),
		childFields: repeatedStringFlag("child-fields"),
		where: repeatedStringFlag("where"),
		box: optionalFlag("box"),
		concurrency: positiveIntegerFlag(
			"concurrency",
			"--concurrency requires a positive integer"
		).pipe(Flag.optional),
		quiet: Flag.Boolean("quiet").pipe(Flag.optional),
		format: queryFormatFlag,
		reader: readerFlag
	},
	({
		paths,
		extensions,
		classPattern,
		namePattern,
		outerPattern,
		outerClassPattern,
		rowsPattern,
		rootOnly,
		includeAllProperties,
		fields,
		childFields,
		where,
		box,
		concurrency,
		quiet,
		format,
		reader
	}) => {
		const extList = splitCsvFlags(extensions);
		const classValue = optionalValue(classPattern);
		const nameValue = optionalValue(namePattern);
		const outerValue = optionalValue(outerPattern);
		const outerClassValue = optionalValue(outerClassPattern);
		const rowsValue = optionalValue(rowsPattern);
		const rootValue = optionalValue(rootOnly);
		const propsValue = optionalValue(includeAllProperties);
		const fieldList = splitCsvFlags(fields);
		const childFieldList = splitCsvFlags(childFields);
		const boxValue = optionalValue(box);
		const concurrencyValue = optionalValue(concurrency);
		const quietValue = optionalValue(quiet);
		const formatValue = optionalValue(format);
		return runAssetsQuery({
			_tag: "AssetsQuery",
			paths,
			...(extList === undefined ? undefined : { extensions: extList }),
			...(classValue === undefined ? undefined : { classPattern: classValue }),
			...(nameValue === undefined ? undefined : { namePattern: nameValue }),
			...(outerValue === undefined ? undefined : { outerPattern: outerValue }),
			...(outerClassValue === undefined ? undefined : { outerClassPattern: outerClassValue }),
			...(rowsValue === undefined ? undefined : { rowsPattern: rowsValue }),
			...(rootValue === undefined ? undefined : { rootOnly: rootValue }),
			...(propsValue === undefined ? undefined : { includeAllProperties: propsValue }),
			...(fieldList === undefined ? undefined : { fields: fieldList }),
			...(childFieldList === undefined ? undefined : { childFields: childFieldList }),
			...(where.length === 0 ? undefined : { where }),
			...(boxValue === undefined ? undefined : { box: boxValue }),
			...(concurrencyValue === undefined ? undefined : { concurrency: concurrencyValue }),
			...(quietValue === undefined ? undefined : { quiet: quietValue }),
			...(formatValue === undefined ? undefined : { format: formatValue }),
			...readerFields(reader)
		});
	}
).pipe(
	Command.withDescription(
		"Header-first parallel query across arbitrary directories or saved package files."
	)
);

const assetsDiffCommand = Command.make(
	"diff",
	{
		leftPath: Argument.String("left-path"),
		rightPath: Argument.String("right-path"),
		classPattern: optionalFlag("class"),
		rowsPattern: optionalFlag("rows"),
		filterPattern: optionalFlag("filter"),
		noImports: Flag.Boolean("no-imports").pipe(Flag.optional),
		noExports: Flag.Boolean("no-exports").pipe(Flag.optional),
		noNames: Flag.Boolean("no-names").pipe(Flag.optional),
		noFlags: Flag.Boolean("no-flags").pipe(Flag.optional),
		propertiesOnly: Flag.Boolean("properties-only").pipe(Flag.optional),
		format: infoFormatFlag,
		reader: readerFlag
	},
	({
		leftPath,
		rightPath,
		classPattern,
		rowsPattern,
		filterPattern,
		noImports,
		noExports,
		noNames,
		noFlags,
		propertiesOnly,
		format,
		reader
	}) => {
		const classValue = optionalValue(classPattern);
		const rowsValue = optionalValue(rowsPattern);
		const filterValue = optionalValue(filterPattern);
		const noImportsValue = optionalValue(noImports);
		const noExportsValue = optionalValue(noExports);
		const noNamesValue = optionalValue(noNames);
		const noFlagsValue = optionalValue(noFlags);
		const propertiesOnlyValue = optionalValue(propertiesOnly);
		const formatValue = optionalValue(format);
		return runAssetsDiff({
			_tag: "AssetsDiff",
			leftPath,
			rightPath,
			...(classValue === undefined ? undefined : { classPattern: classValue }),
			...(rowsValue === undefined ? undefined : { rowsPattern: rowsValue }),
			...(filterValue === undefined ? undefined : { filterPattern: filterValue }),
			...(noImportsValue === undefined ? undefined : { noImports: noImportsValue }),
			...(noExportsValue === undefined ? undefined : { noExports: noExportsValue }),
			...(noNamesValue === undefined ? undefined : { noNames: noNamesValue }),
			...(noFlagsValue === undefined ? undefined : { noFlags: noFlagsValue }),
			...(propertiesOnlyValue === undefined
				? undefined
				: { propertiesOnly: propertiesOnlyValue }),
			...(formatValue === undefined ? undefined : { format: formatValue }),
			...readerFields(reader)
		});
	}
).pipe(
	Command.withDescription(
		"Semantic value-by-value diff of two saved packages (exit 0 identical, 1 differences found)."
	)
);

const assetsEffectiveCommand = Command.make(
	"effective",
	{
		path: Argument.String("asset-path"),
		fields: repeatedStringFlag("fields"),
		classPattern: optionalFlag("class"),
		namePattern: optionalFlag("name"),
		outerPattern: optionalFlag("outer"),
		outerClassPattern: optionalFlag("outer-class"),
		projectRoot: optionalFlag("project"),
		engineRoot: optionalFlag("engine"),
		format: infoFormatFlag,
		reader: readerFlag
	},
	({
		path,
		fields,
		classPattern,
		namePattern,
		outerPattern,
		outerClassPattern,
		projectRoot,
		engineRoot,
		format,
		reader
	}) => {
		const classValue = optionalValue(classPattern);
		const nameValue = optionalValue(namePattern);
		const outerValue = optionalValue(outerPattern);
		const outerClassValue = optionalValue(outerClassPattern);
		const projectValue = optionalValue(projectRoot);
		const engineValue = optionalValue(engineRoot);
		const formatValue = optionalValue(format);
		return runAssetsEffective({
			_tag: "AssetsEffective",
			path,
			fields: splitCsvFlags(fields) ?? [],
			...(classValue === undefined ? undefined : { classPattern: classValue }),
			...(nameValue === undefined ? undefined : { namePattern: nameValue }),
			...(outerValue === undefined ? undefined : { outerPattern: outerValue }),
			...(outerClassValue === undefined ? undefined : { outerClassPattern: outerClassValue }),
			...(projectValue === undefined ? undefined : { projectRoot: projectValue }),
			...(engineValue === undefined ? undefined : { engineRoot: engineValue }),
			...(formatValue === undefined ? undefined : { format: formatValue }),
			...readerFields(reader)
		});
	}
).pipe(
	Command.withDescription(
		"Effective property values of saved exports, following archetypes into other packages."
	)
);

const volumesFormatFlag = Flag.Literals("format", ["text", "tsv", "json"]).pipe(Flag.optional);

const assetsVolumesCommand = Command.make(
	"volumes",
	{
		paths: Argument.String("path").pipe(Argument.variadic({ min: 1 })),
		classPattern: optionalFlag("class"),
		namePattern: optionalFlag("name"),
		kindPattern: optionalFlag("shape"),
		box: optionalFlag("box"),
		at: optionalFlag("at"),
		nativeVolumeClasses: repeatedStringFlag("shape-class"),
		nativeAttachRoot: Flag.Boolean("native-attach-root").pipe(Flag.optional),
		projectRoot: optionalFlag("project"),
		engineRoot: optionalFlag("engine"),
		concurrency: positiveIntegerFlag(
			"concurrency",
			"--concurrency requires a positive integer"
		).pipe(Flag.optional),
		quiet: Flag.Boolean("quiet").pipe(Flag.optional),
		format: volumesFormatFlag,
		reader: readerFlag
	},
	({
		paths,
		classPattern,
		namePattern,
		kindPattern,
		box,
		at,
		nativeVolumeClasses,
		nativeAttachRoot,
		projectRoot,
		engineRoot,
		concurrency,
		quiet,
		format,
		reader
	}) => {
		const classValue = optionalValue(classPattern);
		const nameValue = optionalValue(namePattern);
		const kindValue = optionalValue(kindPattern);
		const boxValue = optionalValue(box);
		const atValue = optionalValue(at);
		const attachValue = optionalValue(nativeAttachRoot);
		const projectValue = optionalValue(projectRoot);
		const engineValue = optionalValue(engineRoot);
		const concurrencyValue = optionalValue(concurrency);
		const quietValue = optionalValue(quiet);
		const formatValue = optionalValue(format);
		return runAssetsVolumes({
			_tag: "AssetsVolumes",
			paths,
			...(classValue === undefined ? undefined : { classPattern: classValue }),
			...(nameValue === undefined ? undefined : { namePattern: nameValue }),
			...(kindValue === undefined ? undefined : { kindPattern: kindValue }),
			...(boxValue === undefined ? undefined : { box: boxValue }),
			...(atValue === undefined ? undefined : { at: atValue }),
			...(nativeVolumeClasses.length === 0 ? undefined : { nativeVolumeClasses }),
			...(attachValue === undefined ? undefined : { nativeAttachRoot: attachValue }),
			...(projectValue === undefined ? undefined : { projectRoot: projectValue }),
			...(engineValue === undefined ? undefined : { engineRoot: engineValue }),
			...(concurrencyValue === undefined ? undefined : { concurrency: concurrencyValue }),
			...(quietValue === undefined ? undefined : { quiet: quietValue }),
			...(formatValue === undefined ? undefined : { format: formatValue }),
			...readerFields(reader)
		});
	}
).pipe(
	Command.withDescription(
		"World-space box, sphere and capsule components of the actors placed in saved maps."
	)
);

const assetsCollisionCommand = Command.make(
	"collision",
	{
		path: Argument.String("asset-path"),
		engineRoot: Flag.String("engine"),
		projectRoot: optionalFlag("project"),
		platform: optionalFlag("platform"),
		classPattern: optionalFlag("class"),
		namePattern: optionalFlag("name"),
		nativeProfiles: repeatedStringFlag("native-profile"),
		format: infoFormatFlag,
		reader: readerFlag
	},
	({
		path,
		engineRoot,
		projectRoot,
		platform,
		classPattern,
		namePattern,
		nativeProfiles,
		format,
		reader
	}) => {
		const projectValue = optionalValue(projectRoot);
		const platformValue = optionalValue(platform);
		const classValue = optionalValue(classPattern);
		const nameValue = optionalValue(namePattern);
		const formatValue = optionalValue(format);
		return runAssetsCollision({
			_tag: "AssetsCollision",
			path,
			engineRoot,
			...(projectValue === undefined ? undefined : { projectRoot: projectValue }),
			...(platformValue === undefined ? undefined : { platform: platformValue }),
			...(classValue === undefined ? undefined : { classPattern: classValue }),
			...(nameValue === undefined ? undefined : { namePattern: nameValue }),
			...(nativeProfiles.length === 0 ? undefined : { nativeProfiles }),
			...(formatValue === undefined ? undefined : { format: formatValue }),
			...readerFields(reader)
		});
	}
).pipe(
	Command.withDescription(
		"Effective collision of saved primitive components: the saved body instance with the project's collision profiles."
	)
);

export const assetsCommand = Command.make("assets").pipe(
	Command.withDescription("Inspect saved Unreal assets."),
	Command.withSubcommands([
		assetsInfoCommand,
		assetsNamesCommand,
		assetsExpCommand,
		assetsDtCommand,
		assetsQueryCommand,
		assetsDiffCommand,
		assetsEffectiveCommand,
		assetsVolumesCommand,
		assetsCollisionCommand,
		assetsScanCommand,
		...(["blueprint", "sequence"] as const).map((name) =>
			Command.make(
				name,
				{
					path: Argument.String("asset-path"),
					baseline: optionalFlag("baseline"),
					reader: readerFlag
				},
				({ path, baseline, reader }) => {
					const before = optionalValue(baseline);
					return runSavedReview({
						_tag: "SavedReview",
						domain: name === "blueprint" ? "blueprint" : "level_sequence",
						path,
						...(before === undefined ? undefined : { baseline: before }),
						...readerFields(reader)
					});
				}
			).pipe(
				Command.withDescription(
					"Inspect saved structure, values and references; optionally compare with --baseline <path>."
				)
			)
		)
	])
);

const textScanCommand = Command.make(
	"scan",
	{ projectRoot: Argument.String("project-root"), reader: readerFlag },
	({ projectRoot, reader }) =>
		runTextScan({ _tag: "TextScan", projectRoot, ...readerFields(reader) })
).pipe(Command.withDescription("Build the saved player-facing text corpus."));

const textSearchCommand = Command.make(
	"search",
	{
		projectRoot: Argument.String("project-root"),
		query: Argument.String("query").pipe(Argument.variadic({ min: 1 })),
		target: optionalFlag("target"),
		searchTranslations: Flag.Boolean("search-translations").pipe(Flag.optional),
		...localizationFlags(),
		reader: readerFlag
	},
	({
		projectRoot,
		query,
		reader,
		target,
		culture,
		state,
		limit,
		searchTranslations,
		kinds,
		path,
		files,
		filters,
		group,
		cultures
	}) => {
		const value = query.join(" ").trim();
		return runTextSearch({
			_tag: "TextSearch",
			projectRoot,
			query: value,
			limit,
			...optionalLocalizationFlags(culture, state),
			...optionalWhereFlags(kinds, path, files),
			...optionalFilterFlags(filters, cultures, group),
			...(Option.isSome(target) ? { target: target.value } : undefined),
			...(Option.isSome(searchTranslations)
				? { searchTranslations: searchTranslations.value }
				: undefined),
			...readerFields(reader)
		});
	}
).pipe(Command.withDescription("Search the saved player-facing text corpus."));

const textReviewCommand = Command.make(
	"review",
	{
		projectRoot: Argument.String("project-root"),
		reader: readerFlag,
		rules: Flag.String("rules")
	},
	({ projectRoot, reader, rules }) =>
		runTextReview({
			_tag: "TextReview",
			projectRoot,
			ruleFile: rules,
			...readerFields(reader)
		})
).pipe(
	Command.withDescription("Review the saved text corpus with project-authored quality rules.")
);

const textRulesCommand = Command.make("rules").pipe(
	Command.withSubcommands([
		Command.make(
			"init",
			{ projectRoot: Argument.String("project-root"), output: optionalFlag("output") },
			({ projectRoot, output }) => {
				const value = optionalValue(output);
				return runTextRulesInit({
					_tag: "TextRulesInit",
					projectRoot,
					...(value === undefined ? undefined : { output: value })
				});
			}
		).pipe(Command.withDescription("Create example writing checks without overwriting a file."))
	])
);

export const textCommand = Command.make("text").pipe(
	Command.withDescription("Inspect, search, and review saved player-facing text."),
	Command.withSubcommands([
		textScanCommand,
		textSearchCommand,
		textReviewCommand,
		textRulesCommand
	])
);
