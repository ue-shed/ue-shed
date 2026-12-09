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
}

/** Captured UTF-8 standard output and standard error from `runNativeAssetQueryCommand`. */
export interface NativeQueryCommandOutput {
	readonly stdout: string;
	readonly stderr: string;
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
		if (outcome.exitCode === 0) {
			return { stdout: outcome.stdout, stderr: outcome.stderr };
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
