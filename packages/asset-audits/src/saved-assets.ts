import { relative } from "node:path";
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
	options: { readonly projectRoot: string; readonly classes: readonly string[] },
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
