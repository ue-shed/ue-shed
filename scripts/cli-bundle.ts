/**
 * The CLI bundle `scripts/ue-shed.ts` runs, rebuilt under `apps/cli/dist` whenever an input changes.
 * Bundled modules keep their source `import.meta.url`, so files beside a module (guides, workers,
 * native package manifests) resolve as they do from source.
 */

import { mkdir, readdir, readFile, rename, rm, stat, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import type { Plugin } from "esbuild";
import { isJsonNumber, isJsonObject, isJsonString, parseJsonObject } from "./json.ts";

export const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const manifestFormat = 1;
/** Builds older than this that are no longer current are removed after a rebuild. */
const retiredBuildAge = 24 * 60 * 60 * 1000;

export interface CliBundleLocation {
	/** Folder that holds the manifest, the builds and the compile cache. */
	readonly directory: string;
}

export const defaultCliBundleLocation: CliBundleLocation = {
	directory: join(repositoryRoot, "apps", "cli", "dist")
};

interface CliBundleManifest {
	readonly format: number;
	readonly root: string;
	readonly build: string;
	/** Repository-relative input path to its modification time in milliseconds. */
	readonly inputs: Readonly<Record<string, number>>;
}

/**
 * Inputs that are not modules but still decide what the bundle contains: this builder and the
 * installed dependency set (a reinstall can switch a package version without touching the old
 * version's files).
 */
const extraInputs = [
	"scripts/cli-bundle.ts",
	"node_modules/.modules.yaml",
	"node_modules/.pnpm/lock.yaml"
];

function manifestPath(location: CliBundleLocation) {
	return join(location.directory, "manifest.json");
}

function entryPath(location: CliBundleLocation, build: string) {
	return join(location.directory, build, "index.js");
}

/** Directory for Node's compile cache of bundle modules. */
export function cliBundleCompileCache(location = defaultCliBundleLocation) {
	return join(location.directory, ".compile-cache");
}

/** The manifest in `contents`, or `undefined` when it is from another format or malformed. */
function parseManifest(contents: string): CliBundleManifest | undefined {
	const value = parseJsonObject(contents);
	const { format, root, build, inputs } = value;
	if (
		format !== manifestFormat ||
		root === undefined ||
		!isJsonString(root) ||
		build === undefined ||
		!isJsonString(build) ||
		inputs === undefined ||
		!isJsonObject(inputs)
	) {
		return undefined;
	}
	const times: Record<string, number> = {};
	for (const [path, time] of Object.entries(inputs)) {
		if (time === undefined || !isJsonNumber(time)) return undefined;
		times[path] = time;
	}
	return { format, root, build, inputs: times };
}

/** Modification time of a file, given relative to the repository root or as an absolute path. */
async function modifiedTime(path: string) {
	try {
		return (await stat(resolve(repositoryRoot, path))).mtimeMs;
	} catch {
		return undefined;
	}
}

/** The bundle entry when a built bundle matches every input it was built from. */
export async function freshCliBundle(
	location = defaultCliBundleLocation
): Promise<string | undefined> {
	let manifest: CliBundleManifest | undefined;
	try {
		manifest = parseManifest(await readFile(manifestPath(location), "utf8"));
	} catch {
		return undefined;
	}
	if (manifest === undefined || manifest.root !== repositoryRoot) return undefined;
	const inputs = Object.entries(manifest.inputs);
	const times = await Promise.all(inputs.map(([path]) => modifiedTime(path)));
	if (inputs.some(([, time], index) => times[index] !== time)) return undefined;
	const entry = entryPath(location, manifest.build);
	return (await modifiedTime(entry)) === undefined ? undefined : entry;
}

const moduleMetaProperty = /\bimport\.meta\.(url|dirname|filename)\b/gu;

/**
 * Replaces `import.meta.url`, `dirname` and `filename` with the module's own source location, so
 * a bundled module finds the files beside it (and resolves packages) from where it was written.
 */
const sourceModuleMeta: Plugin = {
	name: "ue-shed-source-module-meta",
	setup(build) {
		build.onLoad({ filter: /\.(?:[cm]?js|[cm]?ts)$/ }, async (args) => {
			if (args.namespace !== "file") return undefined;
			const contents = await readFile(args.path, "utf8");
			if (!contents.includes("import.meta.")) return undefined;
			const values = {
				url: pathToFileURL(args.path).href,
				dirname: dirname(args.path),
				filename: args.path
			};
			return {
				contents: contents.replace(moduleMetaProperty, (_, property: keyof typeof values) =>
					JSON.stringify(values[property])
				),
				loader: /\.[cm]?ts$/u.test(args.path) ? "ts" : "js",
				resolveDir: dirname(args.path)
			};
		});
	}
};

async function removeRetiredBuilds(location: CliBundleLocation, current: string) {
	const now = Date.now();
	for (const entry of await readdir(location.directory, { withFileTypes: true })) {
		if (!entry.isDirectory() || entry.name === current || entry.name.startsWith(".")) continue;
		const path = join(location.directory, entry.name);
		try {
			// A long-running CLI may still load chunks from a build it started with.
			if (now - (await stat(path)).mtimeMs < retiredBuildAge) continue;
			await rm(path, { recursive: true, force: true });
		} catch {
			// Another process removed it, or still has it open; a later rebuild retries.
		}
	}
}

/** Builds the bundle into a new build folder and makes it current; returns its entry. */
export async function buildCliBundle(location = defaultCliBundleLocation): Promise<string> {
	const { build } = await import("esbuild");
	const id = `${Date.now().toString(36)}-${process.pid.toString(36)}`;
	const result = await build({
		absWorkingDir: repositoryRoot,
		entryPoints: { index: "apps/cli/src/index.ts" },
		outdir: join(location.directory, id),
		bundle: true,
		splitting: true,
		format: "esm",
		platform: "node",
		target: "node22",
		sourcemap: "linked",
		metafile: true,
		logLevel: "silent",
		// Bundled CommonJS dependencies call `require` for Node built-ins.
		banner: {
			js: 'import { createRequire as __ueShedCreateRequire } from "node:module";\nconst require = __ueShedCreateRequire(import.meta.url);'
		},
		plugins: [sourceModuleMeta]
	});
	const inputPaths = [
		...new Set([
			...Object.keys(result.metafile.inputs).map((path) =>
				relative(repositoryRoot, resolve(repositoryRoot, path)).replaceAll("\\", "/")
			),
			...extraInputs
		])
	];
	const times = await Promise.all(inputPaths.map((path) => modifiedTime(path)));
	const inputs: Record<string, number> = {};
	for (const [index, path] of inputPaths.entries()) {
		const time = times[index];
		if (time !== undefined) inputs[path] = time;
	}
	const manifest: CliBundleManifest = {
		format: manifestFormat,
		root: repositoryRoot,
		build: id,
		inputs
	};
	await mkdir(location.directory, { recursive: true });
	const staged = `${manifestPath(location)}.${id}`;
	await writeFile(staged, `${JSON.stringify(manifest)}\n`);
	await rename(staged, manifestPath(location));
	await removeRetiredBuilds(location, id);
	return entryPath(location, id);
}

/**
 * The current bundle entry, rebuilt first when stale; `undefined` when it cannot be built, so the
 * caller runs the CLI from source instead.
 */
export async function ensureCliBundle(
	location = defaultCliBundleLocation
): Promise<string | undefined> {
	const fresh = await freshCliBundle(location);
	if (fresh !== undefined) return fresh;
	try {
		return await buildCliBundle(location);
	} catch (error) {
		process.stderr.write(
			`ue-shed: could not bundle the CLI, running it from source instead (${String(error)})\n`
		);
		return undefined;
	}
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	const entry = await buildCliBundle();
	process.stdout.write(`${relative(repositoryRoot, entry)}\n`);
}
