import { Effect } from "effect";
import {
	type AssetQueryError,
	normalizeMsysUnrealPath,
	runNativeAssetQueryCommand
} from "./package-query.js";

/** Common options shared across Project Index diagnostic commands. */
export interface ProjectIndexDiagnosticOptions {
	readonly cacheRoot?: string;
	readonly cached?: boolean;
	readonly plugins?: boolean;
	readonly reader?: string;
}

/** One direct dependency entry returned by `indexDeps`. */
export interface IndexDirectDepEntry {
	readonly package_name: string;
	readonly resolved_path?: string;
	readonly hard: boolean;
	readonly soft: boolean;
	readonly game: boolean;
	readonly build: boolean;
}

/** Result payload returned by `indexDeps`. */
export interface IndexDirectDepsReport {
	readonly target_path: string;
	readonly target_name: string;
	readonly dependencies: ReadonlyArray<IndexDirectDepEntry>;
}

/** One referencer entry returned by `indexRefs`. */
export interface IndexPackageRefEntry {
	readonly package_path: string;
	readonly package_name: string;
	readonly classes: ReadonlyArray<string>;
	readonly hard: boolean;
	readonly soft: boolean;
	readonly hops: number;
}

/** Uncooked disk-size rollup for one primary asset class in a dependency closure. */
export interface IndexClosureClassSize {
	readonly class_name: string;
	readonly package_count: number;
	readonly total_bytes: number;
}

/** One package included in a transitive dependency closure. */
export interface IndexClosurePackageEntry {
	readonly package_path: string;
	readonly package_name: string;
	readonly primary_class: string;
	readonly total_bytes: number;
	readonly hops: number;
}

/** Transitive dependency closure report returned by `indexClosure`. */
export interface IndexClosureReport {
	readonly roots: ReadonlyArray<string>;
	readonly minus_roots?: ReadonlyArray<string>;
	readonly total_packages: number;
	readonly total_bytes: number;
	readonly by_class?: ReadonlyArray<IndexClosureClassSize>;
	readonly packages: ReadonlyArray<IndexClosurePackageEntry>;
}

/** One hop along a dependency path returned by `indexWhy`, with optional exact reference sites. */
export interface IndexWhyHop {
	readonly from_path: string;
	readonly from_name: string;
	readonly to_path: string | null;
	readonly to_name: string;
	readonly hard: boolean;
	readonly soft: boolean;
	readonly via?: ReadonlyArray<string>;
}

/** One dependency path from source to target returned by `indexWhy`. */
export interface IndexWhyPath {
	readonly hops: ReadonlyArray<IndexWhyHop>;
}

/** Shortest (or bounded all-paths) dependency explanation returned by `indexWhy`. */
export interface IndexWhyReport {
	readonly from_path: string;
	readonly from_name: string;
	readonly to_name: string;
	readonly to_path?: string;
	readonly shortest_hops?: number;
	readonly paths: ReadonlyArray<IndexWhyPath>;
}

/** One package whose full indexed name table matched a `indexNamegrep` regex. */
export interface IndexNameGrepHit {
	readonly package_path: string;
	readonly package_name: string;
	readonly matched_names: ReadonlyArray<string>;
}

/** Offline cook-root closure report returned by `indexCook`. */
export interface IndexCookReport {
	readonly config_path: string;
	readonly directories_to_cook: ReadonlyArray<string>;
	readonly maps_to_cook: ReadonlyArray<string>;
	readonly always_cook_packages: ReadonlyArray<string>;
	readonly directories_to_never_cook: ReadonlyArray<string>;
	readonly seed_package_count: number;
	readonly closure: IndexClosureReport;
}

/** One class node in a transitive C++ + Blueprint inheritance tree returned by `indexSubclasses`. */
export interface IndexSubclassNode {
	readonly name: string;
	readonly parent: string;
	readonly kind: string;
	readonly source: string;
	readonly depth: number;
}

/** Transitive C++ + Blueprint subclass tree report returned by `indexSubclasses`. */
export interface IndexSubclassesReport {
	readonly base_class: string;
	readonly cpp_classes_indexed: number;
	readonly blueprint_classes_indexed: number;
	readonly total_subclasses: number;
	readonly subclasses: ReadonlyArray<IndexSubclassNode>;
}

/** Portable Project Index snapshot export summary returned by `exportProjectIndexSnapshot`. */
export interface IndexSnapshotExportReport {
	readonly output_path: string;
	readonly bytes: number;
	readonly package_count: number;
	readonly map_count: number;
	readonly generation: number;
	readonly profile_version: number;
	readonly format_version: number;
	readonly compacted_delta: boolean;
	readonly fingerprint: string;
	/** The zstd level of a compact export; absent for a block-format snapshot. */
	readonly compact_level?: number;
}

/** Portable Project Index snapshot seed summary returned by `seedProjectIndexSnapshot`. */
export interface IndexSnapshotSeedReport {
	readonly snapshot_path: string;
	readonly generation: number;
	readonly bytes: number;
	readonly package_count: number;
	readonly map_count: number;
	readonly profile_version: number;
	readonly completeness: string;
	readonly replaced_existing: boolean;
	readonly fingerprint: string;
}

/** Background OS/AV header warm-up summary returned by `warmProjectIndexCache`. */
export interface IndexWarmCacheReport {
	readonly source: "catalog" | "filesystem";
	readonly total_candidates: number;
	readonly files_warmed: number;
	readonly files_missing: number;
	readonly errors: number;
	readonly bytes_read: number;
	readonly concurrency: number;
	readonly elapsed_ms: number;
}

function appendCommonIndexArgs(args: string[], options: ProjectIndexDiagnosticOptions): void {
	if (options.cacheRoot !== undefined) args.push("--cache", options.cacheRoot);
	if (options.cached) args.push("--cached");
	if (options.plugins) args.push("--plugins");
}

/** Lists direct hard/soft dependencies of `target` from the Project Index. */
export const indexDeps = Effect.fn("UnrealAssets.indexDeps")(function* (
	projectRoot: string,
	target: string,
	options: ProjectIndexDiagnosticOptions & {
		readonly hard?: boolean;
		readonly soft?: boolean;
	} = {}
): Effect.fn.Return<IndexDirectDepsReport, AssetQueryError> {
	const args = ["index", "deps", projectRoot, normalizeMsysUnrealPath(target)];
	if (options.hard) args.push("--hard");
	if (options.soft) args.push("--soft");
	appendCommonIndexArgs(args, options);
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset index deps --format json` serializes `DirectDepsReport` (ADR 0012).
	// Verified by: packages/unreal-assets/src/project-index-diagnostics.test.ts
	return JSON.parse(result.stdout) as IndexDirectDepsReport;
});

/** Lists direct or transitive referencers of `targets` from the Project Index. */
export const indexRefs = Effect.fn("UnrealAssets.indexRefs")(function* (
	projectRoot: string,
	targets: ReadonlyArray<string>,
	options: ProjectIndexDiagnosticOptions & {
		readonly transitive?: boolean;
		readonly hard?: boolean;
		readonly soft?: boolean;
		readonly classes?: ReadonlyArray<string>;
	} = {}
): Effect.fn.Return<ReadonlyArray<IndexPackageRefEntry>, AssetQueryError> {
	const args = ["index", "refs", projectRoot, ...targets.map(normalizeMsysUnrealPath)];
	if (options.transitive) args.push("--transitive");
	if (options.hard) args.push("--hard");
	if (options.soft) args.push("--soft");
	if (options.classes !== undefined) {
		for (const cls of options.classes) args.push("--class", cls);
	}
	appendCommonIndexArgs(args, options);
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset index refs --format json` serializes `Vec<PackageRefEntry>` (ADR 0012).
	// Verified by: packages/unreal-assets/src/project-index-diagnostics.test.ts
	return JSON.parse(result.stdout) as ReadonlyArray<IndexPackageRefEntry>;
});

/** Computes transitive dependency closure with optional `--minus`, `--within`, and `--sizes`. */
export const indexClosure = Effect.fn("UnrealAssets.indexClosure")(function* (
	projectRoot: string,
	roots: ReadonlyArray<string>,
	options: ProjectIndexDiagnosticOptions & {
		readonly soft?: boolean;
		readonly minus?: ReadonlyArray<string>;
		readonly withinFile?: string;
		readonly sizes?: boolean;
	} = {}
): Effect.fn.Return<IndexClosureReport, AssetQueryError> {
	const args = ["index", "closure", projectRoot, ...roots.map(normalizeMsysUnrealPath)];
	if (options.soft) args.push("--soft");
	if (options.minus !== undefined && options.minus.length > 0) {
		args.push("--minus", options.minus.map(normalizeMsysUnrealPath).join(","));
	}
	if (options.withinFile !== undefined) args.push("--within", options.withinFile);
	if (options.sizes) args.push("--sizes");
	appendCommonIndexArgs(args, options);
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset index closure --format json` serializes `ClosureReport` (ADR 0012).
	// Verified by: packages/unreal-assets/src/project-index-diagnostics.test.ts
	return JSON.parse(result.stdout) as IndexClosureReport;
});

/** Explains shortest (or bounded all-paths) dependency paths from `from` to `to` with exact `via` sites. */
export const indexWhy = Effect.fn("UnrealAssets.indexWhy")(function* (
	projectRoot: string,
	from: string,
	to: string,
	options: ProjectIndexDiagnosticOptions & {
		readonly soft?: boolean;
		readonly all?: boolean;
		readonly slack?: number;
		readonly maxPaths?: number;
		readonly explainVia?: boolean;
	} = {}
): Effect.fn.Return<IndexWhyReport, AssetQueryError> {
	const args = [
		"index",
		"why",
		projectRoot,
		normalizeMsysUnrealPath(from),
		normalizeMsysUnrealPath(to)
	];
	if (options.soft) args.push("--soft");
	if (options.all) args.push("--all");
	if (options.slack !== undefined) args.push("--slack", String(options.slack));
	if (options.maxPaths !== undefined) args.push("--max-paths", String(options.maxPaths));
	if (options.explainVia === false) args.push("--no-via");
	appendCommonIndexArgs(args, options);
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset index why --format json` serializes `WhyPathsReport` (ADR 0012).
	// Verified by: packages/unreal-assets/src/project-index-diagnostics.test.ts
	return JSON.parse(result.stdout) as IndexWhyReport;
});

/** Runs a regex search across the full indexed package name tables in the Project Index. */
export const indexNamegrep = Effect.fn("UnrealAssets.indexNamegrep")(function* (
	projectRoot: string,
	pattern: string,
	options: ProjectIndexDiagnosticOptions = {}
): Effect.fn.Return<ReadonlyArray<IndexNameGrepHit>, AssetQueryError> {
	const args = ["index", "namegrep", projectRoot, pattern];
	appendCommonIndexArgs(args, options);
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset index namegrep --format json` serializes `Vec<NameGrepHit>` (ADR 0012).
	// Verified by: packages/unreal-assets/src/project-index-diagnostics.test.ts
	return JSON.parse(result.stdout) as ReadonlyArray<IndexNameGrepHit>;
});

/** Computes the offline cook-root closure from `Config/DefaultGame.ini` using the Project Index. */
export const indexCook = Effect.fn("UnrealAssets.indexCook")(function* (
	projectRoot: string,
	options: ProjectIndexDiagnosticOptions & { readonly sizes?: boolean } = {}
): Effect.fn.Return<IndexCookReport, AssetQueryError> {
	const args = ["index", "cook", projectRoot];
	if (options.sizes === false) args.push("--no-sizes");
	appendCommonIndexArgs(args, options);
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset index cook --format json` serializes `CookReport` (ADR 0012).
	// Verified by: packages/unreal-assets/src/project-index-diagnostics.test.ts
	return JSON.parse(result.stdout) as IndexCookReport;
});

/** Computes the transitive C++ + Blueprint subclass tree for `baseClass`. */
export const indexSubclasses = Effect.fn("UnrealAssets.indexSubclasses")(function* (
	projectRoot: string,
	baseClass: string,
	options: ProjectIndexDiagnosticOptions & {
		readonly sourceDirs?: ReadonlyArray<string>;
	} = {}
): Effect.fn.Return<IndexSubclassesReport, AssetQueryError> {
	const args = ["index", "subclasses", projectRoot, baseClass];
	if (options.sourceDirs !== undefined) {
		for (const dir of options.sourceDirs) args.push("--source", dir);
	}
	appendCommonIndexArgs(args, options);
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset index subclasses --format json` serializes `SubclassesReport` (ADR 0012).
	// Verified by: packages/unreal-assets/src/project-index-diagnostics.test.ts
	return JSON.parse(result.stdout) as IndexSubclassesReport;
});

/**
 * Exports the committed Project Index generation as one verified portable snapshot. `compact`
 * writes a smaller long-window zstd transfer file instead (`compactLevel` 1 to 22, 9 by default),
 * which seeding and importing recognise and unpack.
 */
export const exportProjectIndexSnapshot = Effect.fn("UnrealAssets.exportProjectIndexSnapshot")(
	function* (
		projectRoot: string,
		outputPath: string,
		options: Omit<ProjectIndexDiagnosticOptions, "cached"> & {
			readonly compact?: boolean;
			readonly compactLevel?: number;
		} = {}
	): Effect.fn.Return<IndexSnapshotExportReport, AssetQueryError> {
		const args = ["index", "export", projectRoot, outputPath];
		if (options.cacheRoot !== undefined) args.push("--cache", options.cacheRoot);
		if (options.plugins) args.push("--plugins");
		if (options.compact || options.compactLevel !== undefined) args.push("--compact");
		if (options.compactLevel !== undefined)
			args.push("--compact-level", String(options.compactLevel));
		args.push("--format", "json");
		const result = yield* runNativeAssetQueryCommand({
			args,
			...(options.reader === undefined ? undefined : { reader: options.reader })
		});
		// SAFETY: Same-build native `uasset index export --format json` serializes `SnapshotExportReport` (ADR 0012).
		// Verified by: packages/unreal-assets/src/project-index-diagnostics.test.ts
		return JSON.parse(result.stdout) as IndexSnapshotExportReport;
	}
);

/**
 * Validates and atomically installs a portable base `.catalog` snapshot into the local Project
 * Index cache for `projectRoot`, clearing any source-machine USN journal cursor.
 */
export const seedProjectIndexSnapshot = Effect.fn("UnrealAssets.seedProjectIndexSnapshot")(
	function* (
		projectRoot: string,
		snapshotPath: string,
		options: Omit<ProjectIndexDiagnosticOptions, "cached"> & {
			readonly force?: boolean;
		} = {}
	): Effect.fn.Return<IndexSnapshotSeedReport, AssetQueryError> {
		const args = ["index", "seed", projectRoot, snapshotPath];
		if (options.cacheRoot !== undefined) args.push("--cache", options.cacheRoot);
		if (options.plugins) args.push("--plugins");
		if (options.force) args.push("--force");
		args.push("--format", "json");
		const result = yield* runNativeAssetQueryCommand({
			args,
			...(options.reader === undefined ? undefined : { reader: options.reader })
		});
		// SAFETY: Same-build native `uasset index seed --format json` serializes `SnapshotSeedReport` (ADR 0012).
		// Verified by: packages/unreal-assets/src/project-index-diagnostics.test.ts
		return JSON.parse(result.stdout) as IndexSnapshotSeedReport;
	}
);

/**
 * Lock-free background pre-warmer: reads package headers in alphabetical path order at bounded
 * concurrency to populate OS standby cache and clear first-open antivirus scans without locking
 * the Project Index or modifying file access times.
 */
export const warmProjectIndexCache = Effect.fn("UnrealAssets.warmProjectIndexCache")(function* (
	projectRoot: string,
	options: Omit<ProjectIndexDiagnosticOptions, "cached"> & {
		readonly concurrency?: number;
		readonly filter?: string;
		readonly limit?: number;
	} = {}
): Effect.fn.Return<IndexWarmCacheReport, AssetQueryError> {
	const args = ["index", "warm", projectRoot];
	if (options.cacheRoot !== undefined) args.push("--cache", options.cacheRoot);
	if (options.plugins) args.push("--plugins");
	if (options.concurrency !== undefined) args.push("--concurrency", String(options.concurrency));
	if (options.filter !== undefined) args.push("--filter", options.filter);
	if (options.limit !== undefined) args.push("--limit", String(options.limit));
	args.push("--format", "json");
	const result = yield* runNativeAssetQueryCommand({
		args,
		...(options.reader === undefined ? undefined : { reader: options.reader })
	});
	// SAFETY: Same-build native `uasset index warm --format json` serializes `WarmCacheReport` (ADR 0012).
	// Verified by: packages/unreal-assets/src/project-index-diagnostics.test.ts
	return JSON.parse(result.stdout) as IndexWarmCacheReport;
});
