import { ErrorCauseFields, ErrorNextStep } from "@ue-shed/protocol";
import { type Brand, Config, Effect, Option, Schema } from "effect";
import { resolveAssetReaderExecutable } from "./asset-reader.js";
import { runNativeCliSubcommand } from "./protocol-transport.js";

const MSYS_VIRTUAL_MARKERS = [
	"/git/game/",
	"/git/engine/",
	"/git/script/",
	"/git/temp/",
	"/msys64/game/",
	"/msys64/engine/",
	"/msys64/script/",
	"/msys64/temp/",
	"/msys32/game/",
	"/msys32/engine/",
	"/msys32/script/",
	"/msys32/temp/",
	"/mingw64/game/",
	"/mingw64/engine/",
	"/mingw64/script/",
	"/mingw64/temp/"
] as const;

const MSYS_BARE_SUFFIXES: ReadonlyArray<readonly [string, string]> = [
	["/git/game", "/Game"],
	["/git/engine", "/Engine"],
	["/git/script", "/Script"],
	["/msys64/game", "/Game"],
	["/msys64/engine", "/Engine"],
	["/msys64/script", "/Script"]
];

/**
 * Reverses Windows Git Bash / MSYS path rewriting on Unreal virtual paths
 * (for example `C:/Program Files/Git/Game/Maps/L_Town` -> `/Game/Maps/L_Town`).
 * Ordinary filesystem paths are returned unchanged.
 */
export function normalizeMsysUnrealPath(input: string): string {
	const normalized = input.replaceAll("\\", "/");
	if (normalized.length < 4 || !/^[A-Za-z]:\//.test(normalized)) {
		return input;
	}
	const lower = normalized.toLowerCase();
	for (const marker of MSYS_VIRTUAL_MARKERS) {
		const pos = lower.indexOf(marker);
		if (pos !== -1) {
			const lastSlash = marker.lastIndexOf("/");
			const prevSlash = marker.lastIndexOf("/", lastSlash - 1);
			return normalized.slice(pos + prevSlash);
		}
	}
	for (const [suffix, replacement] of MSYS_BARE_SUFFIXES) {
		if (lower.endsWith(suffix)) return replacement;
	}
	return input;
}

/** Typed failure returned by native package query commands (`info`, `names`, `exp`, `dt`, `query`). */
export class AssetQueryError extends Schema.TaggedError<
	AssetQueryError,
	Brand.Brand<"packages/unreal-assets/src/package-query/AssetQueryError">
>()("AssetQueryError", {
	code: Schema.String,
	exitCode: Schema.Int,
	message: Schema.String,
	recovery: Schema.String,
	retrySafe: Schema.Boolean,
	nextStep: ErrorNextStep,
	...ErrorCauseFields
}) {}

/** Serialized Unreal Engine package file version fields from a package header. */
export interface PackageVersionInfo {
	readonly legacy_file: number;
	readonly legacy_ue3: number | null;
	readonly ue4: number;
	readonly ue5: number;
	readonly licensee: number;
}

/** One entry in a saved package's import table. */
export interface ImportSummary {
	readonly index: number;
	readonly class_path: string;
	readonly object_path: string;
}

/** Header metadata for one export inside a saved package. */
export interface ExportSummary {
	readonly index: number;
	readonly name: string;
	readonly object_path: string;
	readonly local_path: string;
	readonly class_path: string | null;
	readonly class_name: string;
	readonly outer_path: string | null;
	readonly object_flags: number;
	readonly serial_offset: number;
	readonly serial_size: number;
}

/** Compact header, metadata, import, and export summary produced by `readPackageInfo`. */
export interface PackageInfo {
	readonly schema_version: number;
	readonly path: string;
	readonly package_name: string;
	readonly version: PackageVersionInfo;
	readonly package_flags: number;
	readonly total_header_size: number;
	readonly localization_id?: string;
	readonly package_localization_namespace?: string;
	readonly name_count: number;
	readonly soft_object_paths: ReadonlyArray<string>;
	readonly imports: ReadonlyArray<ImportSummary>;
	readonly exports: ReadonlyArray<ExportSummary>;
}

/** One entry in a saved package's complete name table. */
export interface PackageNameEntry {
	readonly index: number;
	readonly name: string;
}

/** Flattened canonical property path and single-line formatted value. */
export interface KeyValueField {
	readonly path: string;
	readonly value: string;
}

/** Matched export and its projected properties returned by export or multi-package queries. */
export interface QueriedExport {
	readonly index: number;
	readonly name: string;
	readonly object_path: string;
	readonly local_path: string;
	readonly class_path: string | null;
	readonly class_name: string;
	readonly outer_path?: string;
	readonly root_component?: string;
	readonly properties: ReadonlyArray<KeyValueField>;
	readonly child_properties?: ReadonlyArray<KeyValueField>;
	readonly decode_error?: string;
}

/** One matched DataTable row with its projected flattened fields. */
export interface QueriedDataTableRow {
	readonly name: string;
	readonly fields: ReadonlyArray<KeyValueField>;
}

/** One queried DataTable export and its matched rows. */
export interface QueriedDataTable {
	readonly export_index: number;
	readonly object_path: string;
	readonly row_struct?: string;
	readonly total_rows: number;
	readonly rows: ReadonlyArray<QueriedDataTableRow>;
}

/** Result payload for single-package export queries (`queryPackageExports`). */
export interface PackageExportQueryResult {
	readonly schema_version: number;
	readonly path: string;
	readonly package_name: string;
	readonly exports: ReadonlyArray<QueriedExport>;
}

/** Result payload for single-package DataTable queries (`queryPackageDataTable`). */
export interface PackageDataTableQueryResult {
	readonly schema_version: number;
	readonly path: string;
	readonly package_name: string;
	readonly tables: ReadonlyArray<QueriedDataTable>;
}

/** Per-file matches emitted by a multi-package `queryPackages` scan. */
export interface MultiPackageFileHit {
	readonly path: string;
	readonly package_name: string;
	readonly exports?: ReadonlyArray<QueriedExport>;
	readonly tables?: ReadonlyArray<QueriedDataTable>;
}

/** Per-file read or parse error recorded without aborting a multi-package query. */
export interface QueryFileError {
	readonly path: string;
	readonly code: string;
	readonly message: string;
}

/** Aggregated result payload returned by a multi-package `queryPackages` scan. */
export interface MultiPackageQueryResult {
	readonly schema_version: number;
	readonly files_scanned: number;
	readonly files_matched: number;
	readonly total_hits: number;
	readonly hits: ReadonlyArray<MultiPackageFileHit>;
	readonly errors?: ReadonlyArray<QueryFileError>;
}

/** Header, property, subobject, and spatial filter options for export and directory queries. */
export interface ExportFilterOptions {
	readonly classPattern?: string;
	readonly namePattern?: string;
	readonly outerPattern?: string;
	readonly outerClassPattern?: string;
	readonly rootOnly?: boolean;
	readonly includeAllProperties?: boolean;
	readonly fields?: ReadonlyArray<string>;
	readonly childFields?: ReadonlyArray<string>;
	readonly where?: ReadonlyArray<string>;
	readonly box?: string;
}

/** Arguments and optional native executable override for `runNativeAssetQueryCommand`. */
export interface NativeQueryCommandOptions {
	readonly reader?: string;
	readonly args: ReadonlyArray<string>;
	/** Exit codes treated as successful completions (defaults to `[0]`; diff accepts `[0, 1]`). */
	readonly acceptedExitCodes?: ReadonlyArray<number>;
}

/** Captured UTF-8 standard output, standard error, and exit code from `runNativeAssetQueryCommand`. */
export interface NativeQueryCommandOutput {
	readonly stdout: string;
	readonly stderr: string;
	readonly exitCode: number;
}

const readerExecutableConfig = Config.option(Config.String("UE_SHED_UASSET_EXECUTABLE"));

function classifyExitCode(exitCode: number) {
	switch (exitCode) {
		case 64:
			return {
				code: "invalid_request" as const,
				recovery: "Check command options, regex syntax, and paths, then retry.",
				retrySafe: false,
				nextStep: "fix_input" as const
			};
		case 2:
			return {
				code: "malformed_data" as const,
				recovery: "Verify the target package is a valid saved .uasset/.umap file.",
				retrySafe: false,
				nextStep: "fix_input" as const
			};
		case 3:
			return {
				code: "unsupported" as const,
				recovery: "This package format or version is not yet supported by uasset.",
				retrySafe: false,
				nextStep: "escalate" as const
			};
		case 4:
			return {
				code: "io" as const,
				recovery: "Verify the target path exists and is readable, then retry.",
				retrySafe: true,
				nextStep: "retry" as const
			};
		default:
			return {
				code: "uasset_query_failed" as const,
				recovery: "Inspect stderr output from the native uasset reader.",
				retrySafe: false,
				nextStep: "escalate" as const
			};
	}
}

/**
 * Executes a native `uasset` query subcommand (`info`, `names`, `exp`, `dt`, `query`) and returns
 * its raw stdout/stderr without double-encoding large text/TSV/JSON payloads.
 */
export const runNativeAssetQueryCommand = Effect.fn("UnrealAssets.runNativeAssetQueryCommand")(
	function* (
		options: NativeQueryCommandOptions
	): Effect.fn.Return<NativeQueryCommandOutput, AssetQueryError> {
		const configuredEnv = yield* readerExecutableConfig.pipe(
			Effect.catchTag("ConfigError", () => Effect.succeed(Option.none<string>()))
		);
		const resolved = resolveAssetReaderExecutable(
			options.reader ?? Option.getOrUndefined(configuredEnv)
		);
		const executable = resolved.executable;

		const outcome = yield* runNativeCliSubcommand(executable, options.args).pipe(
			Effect.mapError((error) => {
				const missing = error.code === "ENOENT";
				return new AssetQueryError({
					code: missing ? "executable_missing" : "process_spawn_failed",
					exitCode: 2,
					message: missing
						? `Native uasset executable was not found at ${executable}.`
						: `Failed to start native uasset executable: ${error.message}`,
					recovery:
						"Build the native uasset reader or configure UE_SHED_UASSET_EXECUTABLE / --reader.",
					retrySafe: false,
					nextStep: "escalate",
					cause: error
				});
			})
		);
		const accepted = options.acceptedExitCodes ?? [0];
		if (accepted.includes(outcome.exitCode)) {
			return { stdout: outcome.stdout, stderr: outcome.stderr, exitCode: outcome.exitCode };
		}
		const info = classifyExitCode(outcome.exitCode);
		const detail =
			outcome.stderr.trim() ||
			outcome.stdout.trim() ||
			`uasset exited with code ${outcome.exitCode}`;
		return yield* new AssetQueryError({
			code: info.code,
			exitCode: outcome.exitCode,
			message: detail,
			recovery: info.recovery,
			retrySafe: info.retrySafe,
			nextStep: info.nextStep
		});
	}
);

function appendExportFilterArgs(args: string[], options: ExportFilterOptions): void {
	if (options.classPattern !== undefined) args.push("--class", options.classPattern);
	if (options.namePattern !== undefined) args.push("--name", options.namePattern);
	if (options.outerPattern !== undefined) args.push("--outer", options.outerPattern);
	if (options.outerClassPattern !== undefined) {
		args.push("--outer-class", options.outerClassPattern);
	}
	if (options.rootOnly) args.push("--root");
	if (options.includeAllProperties) args.push("--props");
	if (options.fields !== undefined && options.fields.length > 0) {
		args.push("--fields", options.fields.join(","));
	}
	if (options.childFields !== undefined && options.childFields.length > 0) {
		args.push("--child-fields", options.childFields.join(","));
	}
	if (options.where !== undefined) {
		for (const clause of options.where) args.push("--where", clause);
	}
	if (options.box !== undefined) args.push("--box", options.box);
}

/** Reads a package header/metadata summary via `uasset info --format json`. */
export const readPackageInfo = Effect.fn("UnrealAssets.readPackageInfo")(function* (
	path: string,
	options?: { readonly reader?: string }
): Effect.fn.Return<PackageInfo, AssetQueryError> {
	const result = yield* runNativeAssetQueryCommand({
		args: ["info", normalizeMsysUnrealPath(path), "--format", "json"],
		...(options?.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset info --format json` serializes `uasset_inspection::query::PackageInfo` (ADR 0012).
	// Verified by: packages/unreal-assets/src/package-query.test.ts
	return JSON.parse(result.stdout) as PackageInfo;
});

/** Reads the complete package name table (header-only) via `uasset names --format json`. */
export const readPackageNames = Effect.fn("UnrealAssets.readPackageNames")(function* (
	path: string,
	options?: { readonly pattern?: string; readonly reader?: string }
): Effect.fn.Return<ReadonlyArray<PackageNameEntry>, AssetQueryError> {
	const args = ["names", normalizeMsysUnrealPath(path)];
	if (options?.pattern !== undefined) args.push(options.pattern);
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options?.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset names --format json` serializes `Vec<PackageNameEntry>` (ADR 0012).
	// Verified by: packages/unreal-assets/src/package-query.test.ts
	return JSON.parse(result.stdout) as ReadonlyArray<PackageNameEntry>;
});

/** Queries and filters exports inside one package via `uasset exp --format json`. */
export const queryPackageExports = Effect.fn("UnrealAssets.queryPackageExports")(function* (
	path: string,
	options: ExportFilterOptions & { readonly reader?: string } = {}
): Effect.fn.Return<PackageExportQueryResult, AssetQueryError> {
	const args = ["exp", normalizeMsysUnrealPath(path)];
	appendExportFilterArgs(args, { ...options, includeAllProperties: false });
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset exp --format json` serializes `PackageExportQueryResult` (ADR 0012).
	// Verified by: packages/unreal-assets/src/package-query.test.ts
	return JSON.parse(result.stdout) as PackageExportQueryResult;
});

/** Queries and filters DataTable rows inside one package via `uasset dt --format json`. */
export const queryPackageDataTable = Effect.fn("UnrealAssets.queryPackageDataTable")(function* (
	path: string,
	options: {
		readonly rowsPattern?: string;
		readonly fields?: ReadonlyArray<string>;
		readonly where?: ReadonlyArray<string>;
		readonly reader?: string;
	} = {}
): Effect.fn.Return<PackageDataTableQueryResult, AssetQueryError> {
	const args = ["dt", normalizeMsysUnrealPath(path)];
	if (options.rowsPattern !== undefined) args.push("--rows", options.rowsPattern);
	if (options.fields !== undefined && options.fields.length > 0) {
		args.push("--fields", options.fields.join(","));
	}
	if (options.where !== undefined) {
		for (const clause of options.where) args.push("--where", clause);
	}
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset dt --format json` serializes `PackageDataTableQueryResult` (ADR 0012).
	// Verified by: packages/unreal-assets/src/package-query.test.ts
	return JSON.parse(result.stdout) as PackageDataTableQueryResult;
});

/** Runs a header-first parallel query across arbitrary files/directories via `uasset query --format json`. */
export const queryPackages = Effect.fn("UnrealAssets.queryPackages")(function* (
	paths: ReadonlyArray<string>,
	options: ExportFilterOptions & {
		readonly extensions?: ReadonlyArray<string>;
		readonly rowsPattern?: string;
		readonly concurrency?: number;
		readonly reader?: string;
	} = {}
): Effect.fn.Return<MultiPackageQueryResult, AssetQueryError> {
	const args = ["query", ...paths.map(normalizeMsysUnrealPath)];
	if (options.extensions !== undefined && options.extensions.length > 0) {
		args.push("--ext", options.extensions.join(","));
	}
	if (options.rowsPattern !== undefined) args.push("--rows", options.rowsPattern);
	if (options.concurrency !== undefined) args.push("--concurrency", String(options.concurrency));
	appendExportFilterArgs(args, options);
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset query --format json` serializes `MultiPackageQueryResult` (ADR 0012).
	// Verified by: packages/unreal-assets/src/package-query.test.ts
	return JSON.parse(result.stdout) as MultiPackageQueryResult;
});

/** Kind of semantic change detected between left and right packages. */
export type PackageDiffChangeKind = "added" | "removed" | "changed";

/** Package side associated with a decode error during semantic diffing. */
export type PackageDiffSide = "left" | "right";

/** Added or removed entry in a package's import, export, or name set. */
export interface PackageDiffSetChange {
	readonly kind: PackageDiffChangeKind;
	readonly entry: string;
}

/** Object flag change on a matched export path. */
export interface PackageDiffFlagChange {
	readonly object_path: string;
	readonly left_flags: number;
	readonly right_flags: number;
}

/** Added, removed, or modified property or DataTable row value. */
export interface PackageDiffPropertyChange {
	readonly kind: PackageDiffChangeKind;
	readonly path: string;
	readonly left?: string;
	readonly right?: string;
}

/** Export decode failure recorded truthfully on one side of a package diff. */
export interface PackageDiffDecodeError {
	readonly side: PackageDiffSide;
	readonly object_path: string;
	readonly message: string;
}

/** Summary counts across all sections of a {@link PackageDiff}. */
export interface PackageDiffCounts {
	readonly imports_added: number;
	readonly imports_removed: number;
	readonly exports_added: number;
	readonly exports_removed: number;
	readonly names_added: number;
	readonly names_removed: number;
	readonly flags_changed: number;
	readonly properties_added: number;
	readonly properties_removed: number;
	readonly properties_changed: number;
	readonly decode_errors: number;
}

/** Semantic value-by-value diff between two saved `.uasset` / `.umap` packages. */
export interface PackageDiff {
	readonly schema_version: number;
	readonly left_label: string;
	readonly right_label: string;
	readonly left_bytes: number;
	readonly right_bytes: number;
	readonly identical_bytes: boolean;
	readonly total_changes: number;
	readonly counts: PackageDiffCounts;
	readonly imports?: ReadonlyArray<PackageDiffSetChange>;
	readonly exports?: ReadonlyArray<PackageDiffSetChange>;
	readonly names?: ReadonlyArray<PackageDiffSetChange>;
	readonly flags?: ReadonlyArray<PackageDiffFlagChange>;
	readonly properties?: ReadonlyArray<PackageDiffPropertyChange>;
	readonly decode_errors?: ReadonlyArray<PackageDiffDecodeError>;
}

/** Filter and section toggles for {@link diffPackages}. */
export interface PackageDiffOptions {
	readonly classPattern?: string;
	readonly rowsPattern?: string;
	readonly filterPattern?: string;
	readonly includeImports?: boolean;
	readonly includeExports?: boolean;
	readonly includeNames?: boolean;
	readonly includeFlags?: boolean;
	readonly propertiesOnly?: boolean;
	readonly reader?: string;
}

/**
 * Computes a semantic value-by-value diff between two saved `.uasset` / `.umap` packages via
 * `uasset diff --format json`. Both exit code `0` (identical) and `1` (differences found) return
 * the typed {@link PackageDiff} payload.
 */
export const diffPackages = Effect.fn("UnrealAssets.diffPackages")(function* (
	leftPath: string,
	rightPath: string,
	options: PackageDiffOptions = {}
): Effect.fn.Return<PackageDiff, AssetQueryError> {
	const args = ["diff", normalizeMsysUnrealPath(leftPath), normalizeMsysUnrealPath(rightPath)];
	if (options.classPattern !== undefined) args.push("--class", options.classPattern);
	if (options.rowsPattern !== undefined) args.push("--rows", options.rowsPattern);
	if (options.filterPattern !== undefined) args.push("--filter", options.filterPattern);
	if (options.propertiesOnly) {
		args.push("--properties-only");
	} else {
		if (options.includeImports === false) args.push("--no-imports");
		if (options.includeExports === false) args.push("--no-exports");
		if (options.includeNames === false) args.push("--no-names");
		if (options.includeFlags === false) args.push("--no-flags");
	}
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		acceptedExitCodes: [0, 1],
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset diff --format json` serializes `uasset_inspection::package_diff::PackageDiff` (ADR 0012).
	// Verified by: packages/unreal-assets/src/package-query.test.ts
	return JSON.parse(result.stdout) as PackageDiff;
});

/** How an archetype was found for the object before it in an {@link EffectiveExport} chain. */
export type ArchetypeVia =
	| "outer_archetype_subobject"
	| "construction_script_template"
	| "inherited_component_override"
	| "class_subobject"
	| "super_class_template"
	| "class_default"
	| "super_class_default";

/** One saved object an export inherits unsaved values from. */
export interface EffectiveArchetypeLink {
	readonly object_path: string;
	readonly package_name: string;
	readonly via: ArchetypeVia;
	/** False when both classes are native, which saved packages cannot compare. */
	readonly class_proven: boolean;
}

/** Where an archetype chain leaves saved packages. */
export interface EffectiveChainEnd {
	readonly kind: "native_default" | "unresolved";
	readonly class_path?: string;
	/** The last object is a default subobject created by a native constructor. */
	readonly native_constructor?: boolean;
	readonly reason?: string;
	readonly path?: string;
}

/**
 * Where a value comes from. `class_default` and `native_constructor` values are not in any saved
 * package: the first is the native class default, the second may have been changed by a native
 * constructor and cannot be known offline.
 */
export type EffectiveValueSource = "saved" | "class_default" | "native_constructor" | "unresolved";

/** The effective value of one requested property path. */
export interface EffectiveField {
	readonly path: string;
	readonly source: EffectiveValueSource;
	readonly value?: string;
	/** 0 for the export itself, otherwise the 1-based position in `chain`. */
	readonly depth?: number;
	readonly owner?: string;
	/**
	 * Why an `unresolved` value is unknown, such as `unsupported_version` for an object saved
	 * before UE 4.27 whose properties cannot be read, `decode_failed` or `missing_package`.
	 */
	readonly reason?: string;
	/** The object an `unresolved` value stopped at. */
	readonly unresolved_path?: string;
}

/** One export with its archetype chain and the requested effective values. */
export interface EffectiveExport {
	readonly index: number;
	readonly name: string;
	readonly object_path: string;
	readonly class_path: string;
	readonly class_name: string;
	readonly chain: ReadonlyArray<EffectiveArchetypeLink>;
	readonly chain_end: EffectiveChainEnd;
	readonly fields: ReadonlyArray<EffectiveField>;
}

/** Typed payload returned by `uasset effective --format json`. */
export interface EffectivePropertiesResult {
	readonly schema_version: number;
	readonly path: string;
	readonly package_name: string;
	readonly exports: ReadonlyArray<EffectiveExport>;
}

/** Filters and project lookup for {@link readEffectiveProperties}. */
export interface EffectivePropertiesOptions {
	/** Dotted property paths, for example `BodyInstance.CollisionProfileName`. */
	readonly fields: ReadonlyArray<string>;
	readonly classPattern?: string;
	readonly namePattern?: string;
	readonly outerPattern?: string;
	readonly outerClassPattern?: string;
	/** Project root; defaults to the nearest folder above the package holding a `.uproject`. */
	readonly project?: string;
	/** Engine root, to follow archetypes into `/Engine` content. */
	readonly engine?: string;
	readonly reader?: string;
}

function appendProjectArgs(
	args: Array<string>,
	options: { readonly project?: string; readonly engine?: string }
) {
	if (options.project !== undefined)
		args.push("--project", normalizeMsysUnrealPath(options.project));
	if (options.engine !== undefined)
		args.push("--engine", normalizeMsysUnrealPath(options.engine));
}

/**
 * Resolves property values an export does not save itself by following its archetypes through
 * Blueprint classes in other packages, via `uasset effective --format json`.
 */
export const readEffectiveProperties = Effect.fn("UnrealAssets.readEffectiveProperties")(function* (
	path: string,
	options: EffectivePropertiesOptions
): Effect.fn.Return<EffectivePropertiesResult, AssetQueryError> {
	const args = ["effective", normalizeMsysUnrealPath(path), "--fields", options.fields.join(",")];
	if (options.classPattern !== undefined) args.push("--class", options.classPattern);
	if (options.namePattern !== undefined) args.push("--name", options.namePattern);
	if (options.outerPattern !== undefined) args.push("--outer", options.outerPattern);
	if (options.outerClassPattern !== undefined)
		args.push("--outer-class", options.outerClassPattern);
	appendProjectArgs(args, options);
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset effective --format json` serializes `EffectiveResult` (ADR 0012).
	// Verified by: packages/unreal-assets/src/package-query.test.ts
	return JSON.parse(result.stdout) as EffectivePropertiesResult;
});

/** Collision shape of a placed component. */
export type VolumeKind = "box" | "sphere" | "capsule";

/** Shape size before and after the component's world scale. */
export interface VolumeExtent {
	/** Box: half extents. Sphere: `[radius]`. Capsule: `[radius, half height]`. */
	readonly unscaled: ReadonlyArray<number>;
	readonly scaled: ReadonlyArray<number>;
	readonly source: "saved" | "class_default" | "native_constructor";
}

/** One box, sphere or capsule component of a placed actor, in world space. */
export interface PlacedVolume {
	readonly actor: string;
	readonly actor_class: string;
	readonly component: string;
	readonly component_path: string;
	readonly component_class: string;
	readonly kind: VolumeKind;
	readonly location: readonly [number, number, number];
	/** Pitch, yaw, roll in degrees. */
	readonly rotation: readonly [number, number, number];
	/** X, Y, Z, W. */
	readonly quaternion: readonly [number, number, number, number];
	readonly scale: readonly [number, number, number];
	readonly extent: VolumeExtent;
	readonly bounds_min: readonly [number, number, number];
	readonly bounds_max: readonly [number, number, number];
	readonly bounds_sphere_radius: number;
	readonly attachment: "none" | "parent" | "assumed_root";
	readonly attach_parent?: string;
	/** The transform, or a parent's, used a value a native constructor may have changed. */
	readonly depends_on_native_constructor?: boolean;
}

/** A shape component whose world transform saved packages cannot answer. */
export interface UnresolvedVolume {
	readonly actor: string;
	readonly actor_class: string;
	readonly component: string;
	readonly component_path: string;
	readonly component_class: string;
	readonly kind: VolumeKind;
	readonly issue: string;
	readonly detail: string;
}

/** Volumes of one map. */
export interface VolumeFileHit {
	readonly path: string;
	readonly package_name: string;
	readonly volumes?: ReadonlyArray<PlacedVolume>;
	readonly unresolved?: ReadonlyArray<UnresolvedVolume>;
}

/** Typed payload returned by `uasset volumes --format json`. */
export interface PlacedVolumesResult {
	readonly schema_version: number;
	readonly files_scanned: number;
	readonly files_matched: number;
	readonly total_volumes: number;
	readonly total_unresolved: number;
	readonly hits: ReadonlyArray<VolumeFileHit>;
	readonly errors?: ReadonlyArray<QueryFileError>;
}

/** Filters and host knowledge for {@link queryPlacedVolumes}. */
export interface PlacedVolumesOptions {
	/** Regex on the actor class. */
	readonly classPattern?: string;
	/** Regex on the actor or component name. */
	readonly namePattern?: string;
	readonly kinds?: ReadonlyArray<VolumeKind>;
	/** World XY rectangle `[x0, x1, y0, y1]` the volume's bounds must touch. */
	readonly box?: readonly [number, number, number, number];
	/** World point the volume must contain; without Z the test is on XY only. */
	readonly at?: readonly [number, number] | readonly [number, number, number];
	/** Native classes of the project that are shapes, by class path. Saved packages cannot tell. */
	readonly nativeVolumeClasses?: Readonly<Record<string, VolumeKind>>;
	/**
	 * Treat a native component with no saved attachment as attached to its actor's root. True for
	 * most engine actors, but a host decision: the real attachment lives in native constructors.
	 */
	readonly nativeSubobjectsAttachToRoot?: boolean;
	readonly project?: string;
	readonly engine?: string;
	readonly concurrency?: number;
	readonly reader?: string;
}

/**
 * Finds box, sphere and capsule components of actors placed in maps and composes their world
 * transform, scaled size and bounds via `uasset volumes --format json`.
 */
export const queryPlacedVolumes = Effect.fn("UnrealAssets.queryPlacedVolumes")(function* (
	paths: ReadonlyArray<string>,
	options: PlacedVolumesOptions = {}
): Effect.fn.Return<PlacedVolumesResult, AssetQueryError> {
	const args = ["volumes", ...paths.map(normalizeMsysUnrealPath)];
	if (options.classPattern !== undefined) args.push("--class", options.classPattern);
	if (options.namePattern !== undefined) args.push("--name", options.namePattern);
	if (options.kinds !== undefined && options.kinds.length > 0)
		args.push("--shape", `^(${options.kinds.join("|")})$`);
	if (options.box !== undefined) args.push("--box", options.box.join(","));
	if (options.at !== undefined) args.push("--at", options.at.join(","));
	for (const [classPath, kind] of Object.entries(options.nativeVolumeClasses ?? {}))
		args.push("--shape-class", `${classPath}=${kind}`);
	if (options.nativeSubobjectsAttachToRoot) args.push("--native-attach-root");
	appendProjectArgs(args, options);
	if (options.concurrency !== undefined) args.push("--concurrency", String(options.concurrency));
	args.push("--quiet", "--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset volumes --format json` serializes `VolumesResult` (ADR 0012).
	// Verified by: packages/unreal-assets/src/package-query.test.ts
	return JSON.parse(result.stdout) as PlacedVolumesResult;
});
