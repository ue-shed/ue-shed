import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdir, readFile, readdir, stat, writeFile } from "node:fs/promises";
import { basename, dirname, isAbsolute, join, relative, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { isJsonObject, isJsonString, type JsonObject, type JsonValue } from "./json.ts";
import { assertCleanReleaseSource } from "./release-source.ts";
import { withSpan, withSpanAsync } from "./gate-trace.ts";
import { traceProcess } from "./process-trace.ts";

export interface PublicPackage {
	readonly name: string;
	readonly directory: string;
}

export interface PackageManifest {
	readonly name: string;
	readonly version: string;
	readonly license?: string;
	readonly private?: boolean;
	readonly type?: string;
	readonly publishConfig?: { readonly access?: string };
	readonly repository?: { readonly url?: string };
	readonly exports?: JsonObject;
	readonly main?: string;
	readonly types?: string;
	readonly bin?: string | Readonly<Record<string, string>>;
	readonly dependencies?: Readonly<Record<string, string>>;
	readonly optionalDependencies?: Readonly<Record<string, string>>;
	readonly peerDependencies?: Readonly<Record<string, string>>;
	readonly peerDependenciesMeta?: Readonly<Record<string, { readonly optional?: boolean }>>;
	readonly os?: readonly string[];
	readonly cpu?: readonly string[];
}

export interface PackedPackage {
	readonly name: string;
	readonly filename: string;
	readonly path: string;
	readonly manifest: PackageManifest;
	readonly sha256: string;
	readonly bytes: number;
}

interface RunOptions {
	readonly cwd?: string;
}

export const WASM_PACKAGE_NAME = "@ue-shed/uasset-inspection-wasm";
export const GAME_TEXT_PACKAGE_NAME = "@ue-shed/game-text";
export const GAME_TEXT_CORPUS_PACKAGE_NAME = "@ue-shed/game-text-corpus";
export const MAP_HISTORY_PACKAGE_NAME = "@ue-shed/map-history";
export const ENGINE_PACKAGE_NAME = "@ue-shed/engine";
export const ENGINE_WINDOWS_PACKAGE_NAME = "@ue-shed/engine-win32-x64";
export const CONFIG_EXPLORER_PACKAGE_NAME = "@ue-shed/config-explorer";
export const LOCALIZATION_PACKAGE_NAME = "@ue-shed/localization";
export const PROJECT_CUSTODIAN_PACKAGE_NAME = "@ue-shed/project-custodian";
export const NIAGARA_PACKAGE_NAME = "@ue-shed/niagara";
export const PLUGIN_DISTRIBUTION_PACKAGE_NAME = "@ue-shed/plugin-distribution";
/**
 * Exact public npm allowlist for candidate construction and protected publication.
 * Every entry belongs to the synchronized public suite. Applications, extensions, UI packages,
 * and unreviewed domain implementations remain private and are recorded in the release ledger.
 */
export const PUBLIC_PACKAGES: readonly PublicPackage[] = [
	{ name: "@ue-shed/protocol", directory: "packages/protocol" },
	{ name: "@ue-shed/observability", directory: "packages/observability" },
	{ name: "@ue-shed/unreal-connection", directory: "packages/unreal-connection" },
	{
		name: PLUGIN_DISTRIBUTION_PACKAGE_NAME,
		directory: "packages/plugin-distribution"
	},
	{ name: ENGINE_PACKAGE_NAME, directory: "packages/engine" },
	{ name: ENGINE_WINDOWS_PACKAGE_NAME, directory: "packages/engine-win32-x64" },
	{ name: "@ue-shed/cameras", directory: "packages/cameras" },
	{ name: "@ue-shed/world", directory: "packages/world" },
	{ name: "@ue-shed/scene", directory: "packages/scene" },
	{ name: "@ue-shed/observatory", directory: "packages/observatory" },
	{ name: WASM_PACKAGE_NAME, directory: "packages/uasset-inspection-wasm" },
	{ name: "@ue-shed/uasset-win32-x64", directory: "packages/uasset-win32-x64" },
	{ name: "@ue-shed/unreal-assets", directory: "packages/unreal-assets" },
	{ name: "@ue-shed/blueprints", directory: "packages/blueprints" },
	{ name: MAP_HISTORY_PACKAGE_NAME, directory: "packages/map-history" },
	{ name: "@ue-shed/uasset", directory: "packages/uasset" },
	{ name: GAME_TEXT_PACKAGE_NAME, directory: "packages/game-text" },
	{ name: GAME_TEXT_CORPUS_PACKAGE_NAME, directory: "packages/game-text-corpus" },
	{ name: CONFIG_EXPLORER_PACKAGE_NAME, directory: "packages/config-explorer" },
	{ name: LOCALIZATION_PACKAGE_NAME, directory: "packages/localization" },
	{ name: PROJECT_CUSTODIAN_PACKAGE_NAME, directory: "packages/project-custodian" },
	{ name: NIAGARA_PACKAGE_NAME, directory: "packages/niagara" }
];

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
// Every public npm package and plugin candidate shares one suite release identity through 1.0.0.
// SAFETY: this repository-owned package.json is validated by the release checks before publication.
const versionManifest = JSON.parse(
	await readFile(join(repositoryRoot, "packages/uasset/package.json"), "utf8")
) as PackageManifest;
export const PUBLIC_VERSION = versionManifest.version;
const localProtocolPattern = /(?:workspace|catalog|file|link|portal):/;
const canonicalRepository = "git+https://github.com/ue-shed/ue-shed.git";
const effectPeerRange = "^4.0.0";
const exactUnrealRcVersion = "0.6.0";
const exactTrashVersion = "10.1.1";
const WINDOWS_GNU_TARGET = "x86_64-pc-windows-gnu";

function packedPath(path: string) {
	return `package/${path.replace(/^\.\//u, "")}`;
}

function executable(name: string) {
	return process.platform === "win32" ? `${name}.cmd` : name;
}

function run(command: string, args: readonly string[], options: RunOptions = {}) {
	const isCommandShim = process.platform === "win32" && command.endsWith(".cmd");
	const result = traceProcess(command, args, () =>
		spawnSync(
			isCommandShim ? (process.env.ComSpec ?? "cmd.exe") : command,
			isCommandShim ? ["/d", "/s", "/c", command, ...args] : args,
			{
				cwd: options.cwd ?? repositoryRoot,
				encoding: "utf8",
				shell: false
			}
		)
	);
	if (result.error) throw result.error;
	if (result.status !== 0) {
		throw new Error(
			`${command} ${args.join(" ")} failed:\n${result.stdout ?? ""}\n${result.stderr ?? ""}`
		);
	}
	return result.stdout.trim();
}

/**
 * Selects every public package and its workspace dependencies for one recursive pnpm run. pnpm
 * orders recursive runs by the workspace graph, so a clean clone needs no prior build.
 */
export function publicPackageSelectionArgs(
	packages: readonly PublicPackage[] = PUBLIC_PACKAGES
): string[] {
	return [...packages.flatMap(({ name }) => ["--filter", `${name}...`]), "--recursive"];
}

function publicPackageBuildArgs() {
	return [...publicPackageSelectionArgs(), "--if-present", "run", "build"];
}

async function ensureEmptyOutput(output: string) {
	if (existsSync(output) && (await readdir(output)).length > 0) {
		throw new Error(`Package output must be absent or empty: ${output}`);
	}
	await mkdir(output, { recursive: true });
}

async function assertPublicPackageSet() {
	const expected = new Set(PUBLIC_PACKAGES.map(({ name }) => name));
	const actual: string[] = [];
	for (const root of ["apps", "examples", "extensions", "packages"]) {
		const directory = join(repositoryRoot, root);
		for (const entry of await readdir(directory, { withFileTypes: true })) {
			if (!entry.isDirectory()) continue;
			const manifestPath = join(directory, entry.name, "package.json");
			if (!existsSync(manifestPath)) continue;
			// SAFETY: workspace package manifests are repository-owned and checked by this release gate.
			const manifest = JSON.parse(await readFile(manifestPath, "utf8")) as PackageManifest;
			if (manifest.private !== true) actual.push(manifest.name);
		}
	}
	const unexpected = actual.filter((name) => !expected.has(name));
	const missing = [...expected].filter((name) => !actual.includes(name));
	if (unexpected.length > 0 || missing.length > 0) {
		throw new Error(
			`Public package set differs from the release allowlist.` +
				`\nUnexpected: ${unexpected.join(", ") || "none"}` +
				`\nMissing: ${missing.join(", ") || "none"}`
		);
	}
}

async function digest(path: string) {
	return createHash("sha256")
		.update(await readFile(path))
		.digest("hex");
}

function readPackedFile(tarball: string, path: string) {
	return run("tar", ["-xOf", basename(tarball), path], { cwd: dirname(tarball) });
}

function listPackedFiles(tarball: string) {
	return run("tar", ["-tzf", basename(tarball)], { cwd: dirname(tarball) })
		.split(/\r?\n/u)
		.filter(Boolean);
}

const NATIVE_PACKAGE_NAMES: ReadonlySet<string> = new Set([
	ENGINE_WINDOWS_PACKAGE_NAME,
	"@ue-shed/uasset-win32-x64"
]);

async function packWorkspacePackage(
	workspacePackage: PublicPackage,
	outputDirectory: string,
	assembled: boolean
) {
	const packageDirectory = join(repositoryRoot, workspacePackage.directory);
	const before = new Set(await readdir(outputDirectory));
	// Native packages assembled above from an explicit build must not re-assemble in `prepack`,
	// which defaults to the release build and fails (or packs another binary) after a debug build.
	const ignoreScripts =
		workspacePackage.name === WASM_PACKAGE_NAME ||
		(assembled && NATIVE_PACKAGE_NAMES.has(workspacePackage.name));
	const packArguments = [
		...(ignoreScripts ? ["--config.ignore-scripts=true"] : []),
		"pack",
		"--pack-destination",
		outputDirectory
	];
	// Pack the already-built WASM package in place with lifecycle scripts disabled. Copying it to a
	// staging directory changes filesystem traversal order and therefore immutable tarball bytes.
	run(executable("pnpm"), ["--dir", packageDirectory, ...packArguments], {
		cwd: repositoryRoot
	});
	const filename = (await readdir(outputDirectory)).find(
		(entry) => !before.has(entry) && entry.endsWith(".tgz")
	);
	if (!filename) throw new Error(`${workspacePackage.name} did not produce a tarball.`);
	return join(outputDirectory, filename);
}

function collectExportTargets(
	exportsValue: JsonValue | undefined,
	failures: string[],
	prefix = "exports"
): string[] {
	if (exportsValue !== undefined && isJsonString(exportsValue)) return [exportsValue];
	if (Array.isArray(exportsValue)) {
		return exportsValue.flatMap((value, index) =>
			collectExportTargets(value, failures, `${prefix}[${index}]`)
		);
	}
	if (exportsValue === undefined || !isJsonObject(exportsValue)) {
		failures.push(`${prefix} must be a string or object`);
		return [];
	}
	const targets: string[] = [];
	for (const [key, value] of Object.entries(exportsValue)) {
		targets.push(...collectExportTargets(value, failures, `${prefix}.${key}`));
	}
	return targets;
}

export function validateWasmPackageManifest({
	manifest,
	files
}: {
	readonly manifest: PackageManifest;
	readonly files: readonly string[];
}) {
	const failures: string[] = [];
	if (manifest.type !== "module") failures.push("WASM package must use ES modules");
	if (manifest.publishConfig?.access !== "public") {
		failures.push("WASM package must declare publishConfig.access public");
	}
	if (manifest.exports === undefined) failures.push("WASM package must declare exports");
	const exportTargets = collectExportTargets(manifest.exports, failures);
	const exportDescription = JSON.stringify(manifest.exports ?? "");
	const hasBrowserTarget =
		/\b(?:browser|web)\b/iu.test(exportDescription) ||
		exportTargets.some((target) => /(?:^|[/._-])(?:browser|web)(?:[/._-]|$)/iu.test(target));
	const hasNodeTarget =
		/\b(?:node|server)\b/iu.test(exportDescription) ||
		exportTargets.some((target) => /(?:^|[/._-])(?:node|server)(?:[/._-]|$)/iu.test(target));
	if (!hasBrowserTarget) failures.push("WASM package must expose a browser runtime target");
	if (!hasNodeTarget) failures.push("WASM package must expose a Node runtime target");
	if (!files.some((path) => path.endsWith(".wasm"))) {
		failures.push("WASM package must contain a generated .wasm artifact");
	}
	if (!files.some((path) => path.endsWith(".d.ts"))) {
		failures.push("WASM package must contain generated TypeScript declarations");
	}
	if (!files.includes("package/dist/build-info.json")) {
		failures.push("WASM package must contain dist/build-info.json build evidence");
	}
	const sourceLeak = files.filter((path) =>
		/(?:^|\/)(?:Cargo\.(?:toml|lock)|\.cargo|target)(?:\/|$)/iu.test(path)
	);
	if (sourceLeak.length > 0) {
		failures.push(`WASM package contains source-build files: ${sourceLeak.join(", ")}`);
	}
	return failures;
}

const typeScriptOutputSuffixes = [".d.ts.map", ".d.ts", ".js.map", ".js"] as const;

/**
 * Returns packed `dist` files that the package's current TypeScript build does not emit.
 * `sourceFiles` are the build's input files relative to `src` (the shared `rootDir`), so
 * `package/dist/a/b.js` is accepted only while `src/a/b.ts` is part of the build.
 */
export function findStrayTypeScriptOutput({
	files,
	sourceFiles
}: {
	readonly files: readonly string[];
	readonly sourceFiles: readonly string[];
}) {
	const sources = new Set(sourceFiles.map((path) => path.replaceAll("\\", "/")));
	return files.filter((path) => {
		if (!path.startsWith("package/dist/") || path.endsWith("/")) return false;
		const emitted = path.slice("package/dist/".length);
		const suffix = typeScriptOutputSuffixes.find((candidate) => emitted.endsWith(candidate));
		return suffix === undefined || !sources.has(`${emitted.slice(0, -suffix.length)}.ts`);
	});
}

function listTypeScriptBuildSources(packageDirectory: string) {
	const sourceDirectory = join(packageDirectory, "src");
	return run(
		executable("pnpm"),
		["exec", "tsc", "-p", "tsconfig.build.json", "--listFilesOnly"],
		{
			cwd: packageDirectory
		}
	)
		.split(/\r?\n/u)
		.map((path) => relative(sourceDirectory, resolve(packageDirectory, path.trim())))
		.filter((path) => path !== "" && !path.startsWith("..") && !isAbsolute(path))
		.filter((path) => path.endsWith(".ts") && !path.endsWith(".d.ts"));
}

export function validatePackedManifest({
	manifest,
	manifestRaw,
	expectedName,
	expectedVersion,
	files,
	typeScriptSources
}: {
	readonly manifest: PackageManifest;
	readonly manifestRaw: string;
	readonly expectedName: string;
	readonly expectedVersion: string;
	readonly files: readonly string[];
	/** Build inputs relative to `src` for packages compiled by `tsconfig.build.json`. */
	readonly typeScriptSources?: readonly string[] | undefined;
}) {
	const failures: string[] = [];
	if (typeScriptSources !== undefined) {
		const stray = findStrayTypeScriptOutput({ files, sourceFiles: typeScriptSources });
		if (stray.length > 0) {
			failures.push(
				`archive contains dist files that no current source emits (stale build output; ` +
					`rebuild from a clean dist): ${stray.join(", ")}`
			);
		}
	}
	if (manifest.name !== expectedName) failures.push(`expected package name ${expectedName}`);
	if (manifest.version !== expectedVersion) {
		failures.push(`expected exact version ${expectedVersion}, received ${manifest.version}`);
	}
	if (manifest.private === true) failures.push("package must not be private");
	if (manifest.license !== "MIT") failures.push("package license must be MIT");
	if (manifest.repository?.url !== canonicalRepository) {
		failures.push(`repository must be ${canonicalRepository}`);
	}
	for (const requiredFile of ["package/LICENSE", "package/README.md"]) {
		if (!files.includes(requiredFile)) failures.push(`archive is missing ${requiredFile}`);
	}
	if (localProtocolPattern.test(manifestRaw)) {
		failures.push("packed manifest contains a local workspace/catalog/file/link protocol");
	}
	failures.push(...validateEffectPeers(manifest));
	for (const field of ["main", "types"] as const) {
		if (manifest[field] !== undefined && !files.includes(packedPath(manifest[field]))) {
			failures.push(`${field} points to missing packed file ${manifest[field]}`);
		}
	}
	for (const exportPath of collectExportTargets(manifest.exports, failures)) {
		if (!files.includes(packedPath(exportPath))) {
			failures.push(`exports points to missing packed file ${exportPath}`);
		}
	}
	if (expectedName === WASM_PACKAGE_NAME) {
		failures.push(...validateWasmPackageManifest({ manifest, files }));
	}
	if (
		expectedName === GAME_TEXT_PACKAGE_NAME ||
		expectedName === PLUGIN_DISTRIBUTION_PACKAGE_NAME
	) {
		for (const requiredFile of ["package/ADOPTING.md", "package/adoption.manifest.json"]) {
			if (!files.includes(requiredFile)) failures.push(`archive is missing ${requiredFile}`);
		}
	}
	const bins =
		manifest.bin !== undefined && isJsonString(manifest.bin)
			? { [manifest.name]: manifest.bin }
			: manifest.bin;
	for (const path of Object.values(bins ?? {})) {
		if (!files.includes(packedPath(path)))
			failures.push(`bin points to missing packed file ${path}`);
	}
	const forbidden = files.filter((path) => {
		const isPromisedProtocolFixture =
			expectedName === "@ue-shed/protocol" && path.startsWith("package/contracts/");
		return (
			/(?:^|\/)(?:node_modules|target|test-results|\.worktrees)(?:\/|$)|\.test\./u.test(
				path
			) ||
			(!isPromisedProtocolFixture && /(?:^|\/)fixtures(?:\/|$)/u.test(path))
		);
	});
	if (forbidden.length > 0)
		failures.push(`archive contains forbidden files: ${forbidden.join(", ")}`);
	return failures;
}

export function validateEffectPeers(manifest: PackageManifest) {
	const failures: string[] = [];
	for (const field of ["dependencies", "optionalDependencies", "peerDependencies"] as const) {
		for (const [name, range] of Object.entries(manifest[field] ?? {})) {
			if (name !== "effect" && !name.startsWith("@effect/")) continue;
			if (field !== "peerDependencies") {
				failures.push(`${manifest.name} must declare ${name} as a peer dependency`);
			} else if (
				range !== effectPeerRange ||
				manifest.peerDependenciesMeta?.[name]?.optional === true
			) {
				failures.push(
					`${manifest.name} must declare required peer ${name} ${effectPeerRange}`
				);
			}
		}
	}
	return failures;
}

function requireExactDependency(
	manifest: PackageManifest | undefined,
	name: string,
	expected: string,
	failures: string[]
) {
	const actual = manifest?.dependencies?.[name];
	if (actual !== expected) {
		failures.push(`${manifest?.name ?? "package"} must pin ${name} ${expected}`);
	}
}

function requirePeerDependency(
	manifest: PackageManifest | undefined,
	name: string,
	expected: string,
	failures: string[]
) {
	const actual = manifest?.peerDependencies?.[name];
	if (actual !== expected) {
		failures.push(`${manifest?.name ?? "package"} must declare peer ${name} ${expected}`);
	}
}

function requireExactInternalDependency(
	manifest: PackageManifest | undefined,
	targetName: string,
	byName: ReadonlyMap<string, PackageManifest>,
	failures: string[]
) {
	const target = byName.get(targetName);
	if (target === undefined) {
		failures.push(
			`${manifest?.name ?? "package"} references missing public package ${targetName}`
		);
		return;
	}
	requireExactDependency(manifest, targetName, target.version, failures);
}

function validateExactPackageGraph(manifests: readonly PackedPackage[]) {
	const byName = new Map(manifests.map((entry) => [entry.manifest.name, entry.manifest]));
	const failures: string[] = [];
	const protocol = byName.get("@ue-shed/protocol");
	const observability = byName.get("@ue-shed/observability");
	const unrealConnection = byName.get("@ue-shed/unreal-connection");
	const pluginDistribution = byName.get(PLUGIN_DISTRIBUTION_PACKAGE_NAME);
	const engine = byName.get(ENGINE_PACKAGE_NAME);
	const engineWindows = byName.get(ENGINE_WINDOWS_PACKAGE_NAME);
	const cameras = byName.get("@ue-shed/cameras");
	const observatory = byName.get("@ue-shed/observatory");
	const wasm = byName.get(WASM_PACKAGE_NAME);
	const unrealAssets = byName.get("@ue-shed/unreal-assets");
	const launcher = byName.get("@ue-shed/uasset");
	const platform = byName.get("@ue-shed/uasset-win32-x64");
	const gameText = byName.get(GAME_TEXT_PACKAGE_NAME);
	const gameTextCorpus = byName.get(GAME_TEXT_CORPUS_PACKAGE_NAME);
	const mapHistory = byName.get(MAP_HISTORY_PACKAGE_NAME);
	const configExplorer = byName.get(CONFIG_EXPLORER_PACKAGE_NAME);
	const localization = byName.get(LOCALIZATION_PACKAGE_NAME);
	const projectCustodian = byName.get(PROJECT_CUSTODIAN_PACKAGE_NAME);
	const niagara = byName.get(NIAGARA_PACKAGE_NAME);
	for (const entry of manifests) {
		if (entry.manifest.version !== PUBLIC_VERSION) {
			failures.push(
				`${entry.name} must share suite version ${PUBLIC_VERSION}, received ${entry.manifest.version}`
			);
		}
	}
	requirePeerDependency(byName.get("@ue-shed/blueprints"), "effect", effectPeerRange, failures);
	requirePeerDependency(byName.get("@ue-shed/world"), "effect", effectPeerRange, failures);
	requirePeerDependency(byName.get("@ue-shed/scene"), "effect", effectPeerRange, failures);
	requirePeerDependency(protocol, "effect", effectPeerRange, failures);
	requirePeerDependency(observability, "effect", effectPeerRange, failures);
	requirePeerDependency(observability, "@effect/opentelemetry", effectPeerRange, failures);
	requireExactInternalDependency(unrealConnection, "@ue-shed/protocol", byName, failures);
	requirePeerDependency(unrealConnection, "effect", effectPeerRange, failures);
	requireExactDependency(unrealConnection, "unreal-rc", exactUnrealRcVersion, failures);
	requirePeerDependency(pluginDistribution, "effect", effectPeerRange, failures);
	requireExactInternalDependency(engine, "@ue-shed/protocol", byName, failures);
	requireExactInternalDependency(engine, "@ue-shed/unreal-connection", byName, failures);
	requirePeerDependency(engine, "effect", effectPeerRange, failures);
	const enginePlatformVersion =
		engine?.optionalDependencies?.[ENGINE_WINDOWS_PACKAGE_NAME] ??
		engine?.dependencies?.[ENGINE_WINDOWS_PACKAGE_NAME];
	if (enginePlatformVersion !== engineWindows?.version) {
		failures.push(
			`${ENGINE_PACKAGE_NAME} must pin its Windows package ${engineWindows?.version}`
		);
	}
	if (JSON.stringify(engineWindows?.os) !== JSON.stringify(["win32"])) {
		failures.push(`${ENGINE_WINDOWS_PACKAGE_NAME} must declare os [win32]`);
	}
	if (JSON.stringify(engineWindows?.cpu) !== JSON.stringify(["x64"])) {
		failures.push(`${ENGINE_WINDOWS_PACKAGE_NAME} must declare cpu [x64]`);
	}
	requireExactInternalDependency(cameras, "@ue-shed/observability", byName, failures);
	requireExactInternalDependency(cameras, "@ue-shed/protocol", byName, failures);
	requireExactInternalDependency(cameras, "@ue-shed/unreal-connection", byName, failures);
	requirePeerDependency(cameras, "effect", effectPeerRange, failures);
	requireExactInternalDependency(observatory, "@ue-shed/observability", byName, failures);
	requireExactInternalDependency(observatory, "@ue-shed/unreal-connection", byName, failures);
	requirePeerDependency(observatory, "effect", effectPeerRange, failures);
	requireExactInternalDependency(unrealAssets, "@ue-shed/protocol", byName, failures);
	requirePeerDependency(unrealAssets, "effect", effectPeerRange, failures);
	requireExactInternalDependency(gameText, "@ue-shed/unreal-assets", byName, failures);
	requireExactInternalDependency(gameText, LOCALIZATION_PACKAGE_NAME, byName, failures);
	requirePeerDependency(gameText, "effect", effectPeerRange, failures);
	requireExactInternalDependency(gameTextCorpus, GAME_TEXT_PACKAGE_NAME, byName, failures);
	requireExactInternalDependency(gameTextCorpus, LOCALIZATION_PACKAGE_NAME, byName, failures);
	requireExactInternalDependency(gameTextCorpus, "@ue-shed/unreal-assets", byName, failures);
	requireExactInternalDependency(gameTextCorpus, "@ue-shed/protocol", byName, failures);
	requirePeerDependency(gameTextCorpus, "effect", effectPeerRange, failures);
	requireExactInternalDependency(mapHistory, "@ue-shed/protocol", byName, failures);
	requireExactInternalDependency(mapHistory, "@ue-shed/unreal-assets", byName, failures);
	requirePeerDependency(mapHistory, "effect", effectPeerRange, failures);
	requireExactDependency(mapHistory, "p4client-ts", "0.16.0", failures);
	requireExactInternalDependency(configExplorer, ENGINE_PACKAGE_NAME, byName, failures);
	requirePeerDependency(configExplorer, "effect", effectPeerRange, failures);
	requireExactInternalDependency(localization, CONFIG_EXPLORER_PACKAGE_NAME, byName, failures);
	requirePeerDependency(localization, "effect", effectPeerRange, failures);
	if (localization?.exports?.["./browser"] === undefined) {
		failures.push(`${LOCALIZATION_PACKAGE_NAME} must export ./browser`);
	}
	for (const field of ["dependencies", "optionalDependencies", "peerDependencies"] as const) {
		if (localization?.[field]?.[GAME_TEXT_PACKAGE_NAME] !== undefined) {
			failures.push(
				`${LOCALIZATION_PACKAGE_NAME} must not depend on ${GAME_TEXT_PACKAGE_NAME}`
			);
		}
	}
	requirePeerDependency(projectCustodian, "effect", effectPeerRange, failures);
	requireExactDependency(projectCustodian, "trash", exactTrashVersion, failures);
	requireExactInternalDependency(niagara, ENGINE_PACKAGE_NAME, byName, failures);
	requirePeerDependency(niagara, "effect", effectPeerRange, failures);
	for (const dependencyField of [
		"dependencies",
		"optionalDependencies",
		"peerDependencies"
	] as const) {
		if (gameText?.[dependencyField]?.["@ue-shed/uasset"] !== undefined) {
			failures.push(
				`${GAME_TEXT_PACKAGE_NAME} must select its native reader through host configuration, not ${dependencyField}`
			);
		}
	}
	if (wasm?.license !== "MIT") {
		failures.push(`${WASM_PACKAGE_NAME} must retain MIT license metadata`);
	}
	const platformVersion =
		launcher?.optionalDependencies?.["@ue-shed/uasset-win32-x64"] ??
		launcher?.dependencies?.["@ue-shed/uasset-win32-x64"];
	if (platformVersion !== platform?.version) {
		failures.push(`@ue-shed/uasset must pin its Windows package ${platform?.version}`);
	}
	if (JSON.stringify(platform?.os) !== JSON.stringify(["win32"])) {
		failures.push("@ue-shed/uasset-win32-x64 must declare os [win32]");
	}
	if (JSON.stringify(platform?.cpu) !== JSON.stringify(["x64"])) {
		failures.push("@ue-shed/uasset-win32-x64 must declare cpu [x64]");
	}
	if (cameras?.exports?.["./review-contracts"] === undefined) {
		failures.push("@ue-shed/cameras must export ./review-contracts");
	}
	if (observability?.exports?.["./health"] === undefined) {
		failures.push("@ue-shed/observability must export ./health");
	}
	if (observatory?.exports?.["./presentation"] === undefined) {
		failures.push("@ue-shed/observatory must export ./presentation");
	}
	for (const entrypoint of [
		"./schema",
		"./rules",
		"./checks",
		"./labels",
		"./corpus",
		"./index",
		"./workspace"
	]) {
		if (gameText?.exports?.[entrypoint] === undefined) {
			failures.push(`${GAME_TEXT_PACKAGE_NAME} must export ${entrypoint}`);
		}
	}
	if (gameText?.exports?.["./browser"] !== undefined || gameText?.exports?.["."] !== undefined) {
		failures.push(`${GAME_TEXT_PACKAGE_NAME} must not export its removed aggregates`);
	}
	if (configExplorer?.exports?.["./browser"] === undefined) {
		failures.push(`${CONFIG_EXPLORER_PACKAGE_NAME} must export ./browser`);
	}
	if (projectCustodian?.exports?.["./browser"] === undefined) {
		failures.push(`${PROJECT_CUSTODIAN_PACKAGE_NAME} must export ./browser`);
	}
	for (const entrypoint of ["./contract", "./playback"]) {
		if (mapHistory?.exports?.[entrypoint] === undefined) {
			failures.push(`${MAP_HISTORY_PACKAGE_NAME} must export ${entrypoint}`);
		}
	}
	if (failures.length > 0)
		throw new Error(`Invalid public package graph:\n- ${failures.join("\n- ")}`);
}

async function packAndValidate(
	workspacePackage: PublicPackage,
	outputDirectory: string,
	assembled: boolean
): Promise<PackedPackage> {
	// SAFETY: PUBLIC_PACKAGES contains only repository-owned package manifests.
	const workspaceManifest = JSON.parse(
		await readFile(join(repositoryRoot, workspacePackage.directory, "package.json"), "utf8")
	) as PackageManifest;
	const path = await packWorkspacePackage(workspacePackage, outputDirectory, assembled);
	const filename = basename(path);
	const manifestRaw = readPackedFile(path, "package/package.json");
	// SAFETY: npm pack generated this manifest from workspaceManifest and it is validated below.
	const manifest = JSON.parse(manifestRaw) as PackageManifest;
	const files = listPackedFiles(path);
	const packageDirectory = join(repositoryRoot, workspacePackage.directory);
	// Native and WASM packages either allowlist exact files or rebuild `dist` from scratch;
	// every `tsc`-built package is checked against the sources its build currently compiles.
	const typeScriptSources = existsSync(join(packageDirectory, "tsconfig.build.json"))
		? listTypeScriptBuildSources(packageDirectory)
		: undefined;
	const failures = validatePackedManifest({
		manifest,
		manifestRaw,
		expectedName: workspacePackage.name,
		expectedVersion: workspaceManifest.version,
		files,
		typeScriptSources
	});
	if (
		workspacePackage.name === ENGINE_WINDOWS_PACKAGE_NAME &&
		!files.includes("package/bin/ue-shed-process-supervisor.exe")
	) {
		failures.push(`${ENGINE_WINDOWS_PACKAGE_NAME} must contain its Job Object supervisor`);
	}
	if (workspacePackage.name === "@ue-shed/uasset-win32-x64") {
		if (!files.includes("package/bin/uasset.exe")) {
			failures.push("@ue-shed/uasset-win32-x64 must contain package/bin/uasset.exe");
		}
		if (!files.includes("package/bin/game-text-engine.exe")) {
			failures.push(
				"@ue-shed/uasset-win32-x64 must contain package/bin/game-text-engine.exe"
			);
		}
	}
	if (failures.length > 0) {
		throw new Error(
			`${workspacePackage.name} pack validation failed:\n- ${failures.join("\n- ")}`
		);
	}
	return {
		name: workspacePackage.name,
		filename,
		path,
		manifest,
		sha256: await digest(path),
		bytes: (await stat(path)).size
	};
}

export async function packPublicPackages({
	output,
	build = true,
	nativeProfile = "release"
}: {
	readonly output: string;
	readonly build?: boolean;
	/**
	 * Cargo profile of the bundled native executables. Releases use `release`; packaging tests can
	 * use the `debug` build the repository checks already made.
	 */
	readonly nativeProfile?: "release" | "debug";
}): Promise<PackedPackage[]> {
	const outputDirectory = resolve(output);
	await ensureEmptyOutput(outputDirectory);
	await assertPublicPackageSet();
	if (build) {
		const windowsTarget = process.platform === "win32" ? undefined : WINDOWS_GNU_TARGET;
		const commonNativeBuildArgs = [
			"build",
			"--locked",
			...(nativeProfile === "release" ? ["--release"] : []),
			...(windowsTarget === undefined ? [] : ["--target", windowsTarget])
		];
		// Build `uasset-io` separately from `game-text-index` so Cargo feature unification does
		// not enable `game-text-index`'s default `engine` feature inside `uasset.exe`.
		withSpan("build uasset executable", { "cargo.profile": nativeProfile }, () =>
			run("cargo", [...commonNativeBuildArgs, "-p", "uasset-io", "--bin", "uasset"])
		);
		withSpan(
			"build engine and supervisor executables",
			{ "cargo.profile": nativeProfile },
			() =>
				run("cargo", [
					...commonNativeBuildArgs,
					"-p",
					"game-text-index",
					"--bin",
					"game-text-engine",
					"-p",
					"engine-process-supervisor",
					// A `--bin` filter applies to every selected package, so name this one too.
					"--bin",
					"ue-shed-process-supervisor"
				])
		);
		const cargoTargetDirectory = process.env.CARGO_TARGET_DIR
			? resolve(repositoryRoot, process.env.CARGO_TARGET_DIR)
			: join(repositoryRoot, "target");
		const nativeReleaseDirectory = join(
			cargoTargetDirectory,
			...(windowsTarget === undefined ? [] : [windowsTarget]),
			nativeProfile
		);
		const assembleArgs = (packageName: string, executableName: string) => [
			"--filter",
			packageName,
			"assemble",
			"--",
			"--source",
			join(nativeReleaseDirectory, executableName),
			...(process.platform === "win32" ? [] : ["--skip-version-check"])
		];
		withSpan("assemble native packages", {}, () => {
			run(
				executable("pnpm"),
				assembleArgs(ENGINE_WINDOWS_PACKAGE_NAME, "ue-shed-process-supervisor.exe")
			);
			run(executable("pnpm"), assembleArgs("@ue-shed/uasset-win32-x64", "uasset.exe"));
		});
		withSpan("build public packages", { "packages.count": PUBLIC_PACKAGES.length }, () =>
			run(executable("pnpm"), publicPackageBuildArgs())
		);
	}
	const packed: PackedPackage[] = [];
	for (const workspacePackage of PUBLIC_PACKAGES) {
		packed.push(
			await withSpanAsync(
				`pack ${workspacePackage.name}`,
				{ "package.name": workspacePackage.name },
				(span) =>
					packAndValidate(workspacePackage, outputDirectory, build).then((entry) => {
						span.setAttributes({ "package.bytes": entry.bytes });
						return entry;
					})
			)
		);
	}
	withSpan("validate package graph", {}, () => validateExactPackageGraph(packed));
	await writeFile(
		join(outputDirectory, "SHA256SUMS"),
		`${packed.map((entry) => `${entry.sha256}  ${entry.filename}`).join("\n")}\n`,
		"utf8"
	);
	await writeFile(
		join(outputDirectory, "packages-manifest.json"),
		`${JSON.stringify(
			{
				schemaVersion: 1,
				version: PUBLIC_VERSION,
				packages: packed.map(({ name, filename, sha256, bytes, manifest }) => ({
					name,
					version: manifest.version,
					license: manifest.license,
					filename,
					sha256,
					bytes
				}))
			},
			null,
			2
		)}\n`,
		"utf8"
	);
	return packed;
}

function parseOutput(args: readonly string[]) {
	const index = args.indexOf("--output");
	const output = index === -1 ? undefined : args[index + 1];
	if (!output)
		throw new Error("Usage: node scripts/pack-public-packages.ts --output <empty-dir>");
	return output;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	assertCleanReleaseSource();
	const output = parseOutput(process.argv.slice(2));
	const packed = await packPublicPackages({ output });
	console.log(
		`Packed ${packed.length} public packages at ${relative(repositoryRoot, resolve(output))}.`
	);
}
