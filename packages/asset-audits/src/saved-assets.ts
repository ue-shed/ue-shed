import { readdir } from "node:fs/promises";
import { join, relative } from "node:path";
import {
	extractProjectAssets,
	type AssetReader,
	type AssetReaderError,
	type SavedAssetInspection
} from "@ue-shed/unreal-assets";
import { Effect, Stream } from "effect";
import type { ScanDiagnostic } from "./schema.js";
import { TextureAuditScanError } from "./texture.js";

/** What folding a project's assets leaves: the caller's state plus package coverage. */
export interface FoldedAssets<S> {
	readonly state: S;
	/** Packages holding at least one export of the requested classes. */
	readonly packages: number;
	/** Packages the reader could not read or parse. */
	readonly diagnostics: readonly ScanDiagnostic[];
}

/**
 * The long package name a saved file has under the project: `Content/A/B.uasset` is `/Game/A/B`,
 * `Plugins/.../P/Content/A/B.uasset` is `/P/A/B`. Undefined outside a content folder.
 */
export function packagePathFromFile(projectRoot: string, file: string): string | undefined {
	const segments = relative(projectRoot, file).split(/[\\/]/u);
	const content = segments.lastIndexOf("Content");
	if (content === -1 || content === segments.length - 1) return undefined;
	const mount = content === 0 ? "Game" : segments[content - 1];
	if (!mount || (content > 0 && segments[0] !== "Plugins")) return undefined;
	const rest = segments.slice(content + 1).join("/");
	return `/${mount}/${rest.replace(/\.(uasset|umap)$/u, "")}`;
}

interface DirectoryEntry {
	readonly name: string;
	readonly directory: boolean;
}
type DirectoryEntries = ReadonlyMap<string, readonly DirectoryEntry[]>;
type ListDirectory = (directory: string) => Effect.Effect<DirectoryEntries>;

/** A directory's entries by lower-cased name; empty when it cannot be listed. */
function listDirectory(directory: string): Effect.Effect<DirectoryEntries> {
	return Effect.promise(() =>
		// A missing or unreadable directory holds no packages.
		readdir(directory, { withFileTypes: true }).catch(() => [])
	).pipe(
		Effect.map((dirents) => {
			const entries = new Map<string, DirectoryEntry[]>();
			for (const entry of dirents) {
				const key = entry.name.toLowerCase();
				const named = entries.get(key) ?? [];
				named.push({ name: entry.name, directory: entry.isDirectory() });
				entries.set(key, named);
			}
			return entries;
		})
	);
}

/**
 * Plugin content folders by lower-cased mount name, as Unreal finds plugins: a folder under
 * `Plugins` holding a `.uplugin` is a plugin named after it, and is not searched further.
 * Folders are visited in order so the first of two same-named plugins wins every time.
 */
function pluginContentFolders(
	projectRoot: string,
	list: ListDirectory
): Effect.Effect<ReadonlyMap<string, string>> {
	const folders = new Map<string, string>();
	const visit = (directory: string): Effect.Effect<void> =>
		list(directory).pipe(
			Effect.flatMap((listing) => {
				const entries = [...listing.values()]
					.flat()
					.sort((left, right) => (left.name < right.name ? -1 : 1));
				const descriptor = entries.find(
					(entry) => !entry.directory && entry.name.toLowerCase().endsWith(".uplugin")
				);
				if (descriptor) {
					const mount = descriptor.name.slice(0, -".uplugin".length).toLowerCase();
					if (!folders.has(mount)) folders.set(mount, join(directory, "Content"));
					return Effect.void;
				}
				return Effect.forEach(
					entries.filter((entry) => entry.directory),
					(entry) => visit(join(directory, entry.name)),
					{ discard: true }
				);
			})
		);
	return visit(join(projectRoot, "Plugins")).pipe(Effect.as(folders));
}

/**
 * The saved files of long package names (`/Game/A/T_Rock`, `/Plugin/A/T_Rock`) under a project,
 * as their names are on disk. Unreal names ignore case, so each folder and file is matched
 * whatever its case, and every match is returned; names with no file are left out.
 */
export const packageFiles = Effect.fn("AssetAudits.packageFiles")(function* (
	projectRoot: string,
	packageNames: Iterable<string>
) {
	// Each folder is listed once, however many names pass through it.
	const listings = new Map<string, Effect.Effect<DirectoryEntries>>();
	const list: ListDirectory = (directory) =>
		Effect.suspend(() => {
			const listed = listings.get(directory);
			if (listed) return listed;
			return Effect.cached(listDirectory(directory)).pipe(
				Effect.flatMap((listing) => {
					listings.set(directory, listing);
					return listing;
				})
			);
		});
	const plugins = yield* Effect.cached(pluginContentFolders(projectRoot, list));
	const resolve = Effect.fnUntraced(function* (packageName: string) {
		const files: string[] = [];
		const [, mount, ...segments] = packageName.split("/");
		const leaf = segments.pop();
		if (!mount || !leaf) return files;
		const content =
			mount.toLowerCase() === "game"
				? join(projectRoot, "Content")
				: (yield* plugins).get(mount.toLowerCase());
		if (content === undefined) return files;
		let folders = [content];
		for (const segment of segments) {
			const next: string[] = [];
			for (const folder of folders) {
				for (const entry of (yield* list(folder)).get(segment.toLowerCase()) ?? []) {
					if (entry.directory) next.push(join(folder, entry.name));
				}
			}
			folders = next;
		}
		for (const folder of folders) {
			const entries = yield* list(folder);
			for (const extension of [".uasset", ".umap"]) {
				for (const entry of entries.get(`${leaf}${extension}`.toLowerCase()) ?? []) {
					if (!entry.directory) files.push(join(folder, entry.name));
				}
			}
		}
		return files;
	});
	const unique = new Map<string, string>();
	for (const name of packageNames) unique.set(name.toLowerCase(), name);
	const files = yield* Effect.forEach(unique.values(), resolve, { concurrency: "unbounded" });
	return [...new Set(files.flat())].sort();
});

/**
 * UE 4 editor packages save their name as `None`, so their object paths come back relative to
 * the package (`T_Rock`). Prefixes such paths with the package name from the file's location so
 * they match the `/Game/A/T_Rock.T_Rock` form references use.
 */
function withPackageObjectPaths(
	projectRoot: string,
	inspection: SavedAssetInspection
): SavedAssetInspection {
	if (inspection.assets.every((asset) => asset.object_path.startsWith("/"))) return inspection;
	const packagePath = packagePathFromFile(projectRoot, inspection.path);
	if (packagePath === undefined) return inspection;
	return {
		...inspection,
		assets: inspection.assets.map((asset) =>
			asset.object_path.startsWith("/")
				? asset
				: { ...asset, object_path: `${packagePath}.${asset.object_path}` }
		)
	};
}

function scanFailure(error: AssetReaderError): TextureAuditScanError {
	const discovery = error.kind === "discovery";
	return new TextureAuditScanError({
		cause: error,
		code: discovery ? "invalid_project" : "scan_failed",
		message: error.message,
		recovery: discovery
			? "Choose an Unreal project directory containing a Content folder."
			: "Retry the scan, then verify the saved-asset reader is installed.",
		retrySafe: error.retrySafe,
		nextStep: discovery ? "fix_input" : error.nextStep
	});
}

/**
 * Visits each package's exports of `classes` as the reader streams them, so no more than one
 * package's inspection is held at a time. `visit` updates `state` in place. Object paths are
 * package-qualified (see `withPackageObjectPaths`).
 */
export function foldProjectAssets<S>(
	options: {
		readonly projectRoot: string;
		readonly classes: readonly string[];
		/** Package files to read instead of every package under the project's `Content`. */
		readonly paths?: readonly string[];
		/** The tagged properties `visit` reads, by name at any depth; all when absent. */
		readonly properties?: readonly string[];
	},
	state: S,
	visit: (state: S, inspection: SavedAssetInspection) => void
): Effect.Effect<FoldedAssets<S>, TextureAuditScanError, AssetReader> {
	return extractProjectAssets(options).pipe(
		Stream.runFold(
			(): FoldedAssets<S> => ({ state, packages: 0, diagnostics: [] }),
			(folded, event): FoldedAssets<S> => {
				if (event.event === "asset_package") {
					visit(
						folded.state,
						withPackageObjectPaths(options.projectRoot, event.inspection)
					);
					return { ...folded, packages: folded.packages + 1 };
				}
				return {
					...folded,
					diagnostics: event.diagnostics.map((diagnostic) => ({
						code: diagnostic.code,
						message: diagnostic.message,
						filePath: relative(options.projectRoot, diagnostic.path)
					}))
				};
			}
		),
		Effect.mapError(scanFailure)
	);
}
