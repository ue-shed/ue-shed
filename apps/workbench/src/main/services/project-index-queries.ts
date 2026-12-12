import { TEXTURE_CLASS } from "@ue-shed/asset-audits";
import {
	ENHANCED_INPUT_CLASS_NAME_SUFFIXES,
	ENHANCED_INPUT_CLASS_PREFIX
} from "@ue-shed/enhanced-input";
import { STRING_TABLE_CLASS, TEXT_PROPERTY_NAME } from "@ue-shed/game-text/index";
import { NIAGARA_SYSTEM_CLASS } from "@ue-shed/niagara";
import type { SavedAssetHeaderScanEntry } from "@ue-shed/protocol";
import {
	BLUEPRINT_ASSET_CLASS_NAME_SUFFIXES,
	PROJECT_INDEX_MAX_PAGE_SIZE,
	ProjectIndexUnavailable,
	SAVED_TABLE_SCAN_CLASSES,
	countProjectIndex,
	queryProjectIndex,
	type ProjectIndex,
	type ProjectIndexError,
	type ProjectIndexHeader,
	type ProjectIndexHeaderFields,
	type ProjectIndexHeaderFilter,
	type ProjectIndexItem,
	type ProjectIndexQuery,
	type ProjectIndexSummary,
	type SavedAssetScan
} from "@ue-shed/unreal-assets";
import { Effect, Option, Stream } from "effect";
import { join } from "node:path";

const blueprint = {
	_tag: "ClassNameSuffixes",
	values: BLUEPRINT_ASSET_CLASS_NAME_SUFFIXES
} as const;

// Counts and scans must select the same packages. A scan only needs the evidence the
// feature reads. Tables and Niagara rescan the selected paths for real export identities.
const candidates = {
	saved_review: {
		filters: [
			blueprint,
			{ _tag: "ExactClasses", values: ["/Script/LevelSequence.LevelSequence"] }
		],
		fields: ["classes"]
	},
	blueprint: { filters: [blueprint], fields: ["classes"] },
	enhanced_input: {
		filters: [
			{ _tag: "ClassPrefixes", values: [ENHANCED_INPUT_CLASS_PREFIX] },
			{ _tag: "ClassNameSuffixes", values: ENHANCED_INPUT_CLASS_NAME_SUFFIXES }
		],
		fields: ["classes"]
	},
	game_text: {
		filters: [
			{ _tag: "ExactClasses", values: [STRING_TABLE_CLASS] },
			{ _tag: "SerializedNames", values: [TEXT_PROPERTY_NAME] }
		],
		fields: ["classes", "matchedSerializedNames"]
	},
	niagara_system: {
		filters: [{ _tag: "ExactClasses", values: [NIAGARA_SYSTEM_CLASS] }],
		fields: []
	},
	saved_tables: {
		filters: [{ _tag: "ExactClasses", values: SAVED_TABLE_SCAN_CLASSES }],
		fields: []
	},
	texture: { filters: [{ _tag: "ExactClasses", values: [TEXTURE_CLASS] }], fields: ["classes"] }
} as const satisfies Record<
	string,
	{
		readonly filters: readonly ProjectIndexHeaderFilter[];
		readonly fields: ProjectIndexHeaderFields;
	}
>;

export type WorkbenchProjectCandidateKind = keyof typeof candidates;

function snapshot(summary: ProjectIndexSummary) {
	return { projectId: summary.projectId, expectedGeneration: summary.generation };
}

export function countCandidates(summary: ProjectIndexSummary, kind: WorkbenchProjectCandidateKind) {
	return countProjectIndex({ ...snapshot(summary), filters: candidates[kind].filters });
}

/** Every cursor belongs to the original request. A stale generation restarts the whole read. */
function indexItems(request: ProjectIndexQuery) {
	return Stream.paginate<ProjectIndexQuery, ProjectIndexItem, ProjectIndexError, ProjectIndex>(
		request,
		(query) =>
			Effect.gen(function* () {
				const page = yield* queryProjectIndex(query);
				if (
					page.generation !== request.expectedGeneration ||
					page.projectId !== request.projectId
				) {
					return yield* new ProjectIndexUnavailable({
						retrySafe: false,
						nextStep: "escalate",
						message:
							"Project Index returned a page from a different project or generation.",
						recovery: "Refresh the Project Index, then retry the project summary."
					});
				}
				const next =
					page.nextCursor === undefined
						? Option.none<ProjectIndexQuery>()
						: Option.some<ProjectIndexQuery>({ ...request, cursor: page.nextCursor });
				return [page.items, next] as const;
			})
	);
}

export function projectMapPaths(summary: ProjectIndexSummary) {
	return indexItems({
		...snapshot(summary),
		_tag: "Maps",
		limit: PROJECT_INDEX_MAX_PAGE_SIZE
	}).pipe(
		Stream.filter((item) => item.kind === "map"),
		Stream.map((item) => item.mapPath),
		Stream.runCollect
	);
}

const headers = (query: ProjectIndexQuery) =>
	indexItems(query).pipe(Stream.filter((item) => item.kind === "header"));

function sortedUnique(values: readonly string[]) {
	return values.length < 2 ? values : [...new Set(values)].sort();
}

function headerEntry(item: ProjectIndexHeader): SavedAssetHeaderScanEntry {
	return {
		depth: "header",
		fileBytes: 0,
		header: {
			exports: sortedUnique(item.classes).map((classPath) => ({
				class_name: classPath.slice(classPath.lastIndexOf(".") + 1),
				class_path: classPath,
				object_path: item.packageName
			})),
			matched_names: sortedUnique(item.serializedNames),
			package: { name: item.packageName },
			path: item.packagePath,
			schema_version: 8
		}
	};
}

// Workers predating v1.27 support individual filters only. A package may match several,
// and the serialized-name query can supply evidence the class query did not include.
function legacyEntries(summary: ProjectIndexSummary, filters: readonly ProjectIndexHeaderFilter[]) {
	const names = filters.flatMap((filter) =>
		filter._tag === "SerializedNames" ? filter.values : []
	);
	return Stream.fromIterable(filters).pipe(
		Stream.flatMap((filter) =>
			headers({ ...snapshot(summary), ...filter, limit: PROJECT_INDEX_MAX_PAGE_SIZE })
		),
		Stream.runFold(
			() => new Map<string, ProjectIndexHeader>(),
			(byPath, item) => {
				const previous = byPath.get(item.packagePath);
				const matches = names.filter((name) => item.serializedNames.includes(name));
				return byPath.set(item.packagePath, {
					kind: "header",
					packageName: item.packageName,
					packagePath: item.packagePath,
					classes: previous ? [...previous.classes, ...item.classes] : item.classes,
					serializedNames: previous ? [...previous.serializedNames, ...matches] : matches
				});
			}
		),
		Effect.map((byPath) => Array.from(byPath.values(), headerEntry))
	);
}

export const projectCandidateScan = Effect.fn(
	"Workbench.WorkbenchProject.headerIndexFromProjectIndex"
)(function* (
	projectRoot: string,
	summary: ProjectIndexSummary,
	kind: WorkbenchProjectCandidateKind
) {
	const { filters, fields } = candidates[kind];
	const filter = filters.length === 1 ? filters[0] : { _tag: "Union" as const, filters };
	const query = { ...snapshot(summary), ...filter, fields, limit: PROJECT_INDEX_MAX_PAGE_SIZE };
	const assets = yield* headers(query).pipe(
		Stream.map(headerEntry),
		Stream.runCollect,
		Effect.catchTag("ProjectIndexIncompatibleWorker", (error) =>
			filter._tag === "Union" ? legacyEntries(summary, filters) : Effect.fail(error)
		)
	);
	// Native path ordering differs from the locale order the Workbench displays.
	assets.sort((left, right) => left.header.path.localeCompare(right.header.path));
	return {
		assets,
		failures: [],
		summary: {
			cacheHits: 0,
			depth: "header",
			diagnostics: [],
			emittedAssets: assets.length,
			failedAssets: 0,
			partialAssets: 0,
			projectRoot,
			roots: [join(projectRoot, "Content")],
			scannedAssets: summary.packageCount,
			schema_version: 8,
			skippedAssets: Math.max(0, summary.packageCount - assets.length)
		}
	} satisfies SavedAssetScan;
});
