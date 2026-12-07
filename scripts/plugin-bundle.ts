import { createHash } from "node:crypto";
import {
	copyFile,
	lstat,
	mkdir,
	mkdtemp,
	readdir,
	readFile,
	rm,
	stat,
	writeFile
} from "node:fs/promises";
import { gzipSync, type ZlibOptions } from "node:zlib";
import { basename, dirname, join, relative, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { isJsonNumber, isJsonObject, isJsonString, parseJsonObject } from "./json.ts";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const defaultPluginRoot = join(repositoryRoot, "unreal", "Plugins");
const canonicalRepository = "https://github.com/ue-shed/ue-shed";
const archivePrefix = "UEShed/Plugins";
const releaseVersionPattern = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z.-]+)?$/u;
const commitPattern = /^[0-9a-f]{40}$/u;

interface RunOptions {
	readonly cwd?: string;
}

interface UnrealRange {
	readonly minimum: string;
	readonly maximum: string;
}

interface PluginDescriptor {
	readonly directory: string;
	readonly id: string;
	readonly version: string;
	readonly dependencies: readonly string[];
	readonly engineDependencies: readonly string[];
	readonly descriptorPath: string;
}

interface BuildPluginBundleOptions {
	/** Stage UEShedCore for UE 4.27, keeping only `isLegacyCoreSource` files. */
	readonly legacyCore?: boolean | undefined;
	readonly output: string;
	readonly releaseVersion: string;
	readonly pluginRoot?: string | undefined;
	readonly gitRoot?: string | undefined;
	readonly sourceCommit?: string | null | undefined;
	readonly sourceRef?: string | null | undefined;
	readonly repository?: string | undefined;
	readonly candidateManifest?: string | undefined;
	readonly licensePath?: string | null | undefined;
	readonly unreal?: Partial<UnrealRange> | undefined;
	readonly requestedPlugins?: readonly string[] | undefined;
	readonly releaseAssetStem?: string | undefined;
}

export interface PublicPluginBundleManifest {
	readonly artifact: { readonly path: string; readonly sha256: string };
	readonly plugins: ReadonlyArray<{ readonly id: string; readonly version: string }>;
	readonly provenance: {
		readonly candidateManifest: { readonly sha256: string; readonly version: string };
		readonly source: { readonly commit: string; readonly ref: string };
	};
	readonly releaseVersion: string;
}

export async function validatePublicPluginBundle({
	archivePath,
	manifest,
	manifestPath
}: {
	readonly archivePath: string;
	readonly manifest: PublicPluginBundleManifest;
	readonly manifestPath: string;
}) {
	const failures: string[] = [];
	if (manifest.provenance.source.ref === "local") failures.push("source ref cannot be local");
	if (!commitPattern.test(manifest.provenance.source.commit))
		failures.push("source commit must be a full lowercase Git SHA");
	if (/^sha256:0{64}$/u.test(manifest.provenance.candidateManifest.sha256))
		failures.push("candidate-manifest digest cannot be all zeroes");
	if (!/^sha256:[a-f0-9]{64}$/u.test(manifest.provenance.candidateManifest.sha256))
		failures.push("candidate-manifest digest must be a full lowercase SHA-256");
	if (manifest.provenance.candidateManifest.version !== manifest.releaseVersion)
		failures.push("candidate and plugin release versions must match");
	for (const plugin of manifest.plugins) {
		if (plugin.version !== manifest.releaseVersion)
			failures.push(`${plugin.id} descriptor version must be ${manifest.releaseVersion}`);
	}
	if (basename(archivePath) !== manifest.artifact.path)
		failures.push("declared archive path must name the built release asset");
	for (const [label, path] of [
		["archive", archivePath],
		["manifest", manifestPath]
	] as const) {
		const details = await stat(path).catch(() => undefined);
		if (!details?.isFile()) failures.push(`declared ${label} release asset is missing`);
	}
	// An archive that cannot be hashed has not been verified, so it fails the check too.
	const archiveDigest = await sha256(archivePath).then(
		(digest) => ({ digest }),
		(cause: unknown) => ({ cause })
	);
	if ("cause" in archiveDigest)
		failures.push(
			`declared archive could not be hashed: ${archiveDigest.cause instanceof Error ? archiveDigest.cause.message : String(archiveDigest.cause)}`
		);
	else if (`sha256:${archiveDigest.digest}` !== manifest.artifact.sha256)
		failures.push("declared archive digest does not match the release asset");
	if (failures.length > 0)
		throw new Error(`Public plugin release integrity failed:\n- ${failures.join("\n- ")}`);
	return manifest;
}

/** Localization graph for UE 4.27, with the legacy Core sources (`isLegacyCoreSource`). */
export const GAME_TEXT_PLUGIN_IDS = Object.freeze(["UEShedCore", "UEShedGameText"]);

/**
 * The UEShedCoreEditor sources UE 4.27 builds: asset navigation and the window activation it
 * raises Unreal with. Play sessions, world control and foreground responsiveness use UE5 editor
 * APIs and stay out of the legacy bundle; the capability manifest advertises only built classes.
 */
const LEGACY_CORE_EDITOR_SOURCES = new Set([
	"UEShedCoreEditor.Build.cs",
	"Private/UEShedCoreEditorModule.cpp",
	"Private/UEShedEditorAssetNavigationLibrary.cpp",
	"Private/UEShedEditorAssetNavigationTests.cpp",
	"Private/UEShedEditorWindowLibrary.cpp",
	"Public/UEShedEditorAssetNavigationLibrary.h",
	"Public/UEShedEditorWindowLibrary.h"
]);

/** Whether a UEShedCore file, relative to the plugin directory, belongs to the UE 4.27 build. */
export function isLegacyCoreSource(path: string): boolean {
	const editor = "Source/UEShedCoreEditor/";
	const normalized = path.replaceAll("\\", "/");
	return (
		!normalized.startsWith(editor) ||
		LEGACY_CORE_EDITOR_SOURCES.has(normalized.slice(editor.length))
	);
}
export const GAME_TEXT_UNREAL_RANGE = Object.freeze({ minimum: "4.27", maximum: "4.27.2" });

/** Exact Unreal plugin graph for Plan 028's first Map Review vertical. */
export const MAP_REVIEW_PLUGIN_IDS = Object.freeze(["UEShedCore", "UEShedWorld", "UEShedCameras"]);
/** Optional reference authoring menu with its bridge and capture dependencies resolved transitively. */
export const CAMERA_AUTHORING_PLUGIN_IDS = Object.freeze([
	...MAP_REVIEW_PLUGIN_IDS,
	"UEShedCameraAuthoringBridge",
	"UEShedCameraAuthoring"
]);
/** Exact Unreal plugin graph for the headless Observatory host. */
export const OBSERVATORY_PLUGIN_IDS = Object.freeze(["UEShedCore", "UEShedObservatory"]);
/** Exact Unreal plugin graph for the headless Niagara preview capability. */
export const NIAGARA_PLUGIN_IDS = Object.freeze(["UEShedNiagara"]);
/** Optional DataTable authoring and runtime automation capabilities for an existing host. */
export const AUTHORING_AUTOMATION_PLUGIN_IDS = Object.freeze([
	"UEShedCore",
	"UEShedAuthoring",
	"UEShedAutomation"
]);
/** Camera authoring, editor DataTable authoring, text key fixes and scene overrides for a host that offers them. */
export const EDITOR_HOST_PLUGIN_IDS = Object.freeze([
	...CAMERA_AUTHORING_PLUGIN_IDS,
	"UEShedAuthoring",
	"UEShedGameText",
	"UEShedScene"
]);
/** Scene overrides capability (Runtime + Editor modules) with its Core dependency. */
export const SCENE_PLUGIN_IDS = Object.freeze(["UEShedCore", "UEShedScene"]);
/** Plugins shipped only in the full bundle; every other plugin must belong to a preset. */
export const FULL_BUNDLE_ONLY_PLUGIN_IDS = Object.freeze(["UEShedAssetAudits", "UEShedScenarios"]);

function bundleContracts(pluginIds: ReadonlySet<string>) {
	const contracts: Array<{ name: string; version: { major: number; minor: number } }> = [];
	if (pluginIds.has("UEShedWorld")) {
		contracts.push({ name: "ue-shed-world-preparation", version: { major: 1, minor: 1 } });
	}
	if (pluginIds.has("UEShedScene")) {
		contracts.push({ name: "ue-shed-scene-overrides", version: { major: 1, minor: 0 } });
	}
	if (pluginIds.has("UEShedCameras")) {
		contracts.push({ name: "ue-shed-review-capture", version: { major: 1, minor: 5 } });
	}
	if (pluginIds.has("UEShedAuthoring")) {
		contracts.push(
			{ name: "unreal-authoring", version: { major: 2, minor: 3 } },
			{ name: "unreal-authoring-table-list", version: { major: 1, minor: 0 } },
			{ name: "unreal-authoring-apply", version: { major: 1, minor: 3 } },
			{ name: "unreal-authoring-save", version: { major: 1, minor: 2 } },
			{ name: "unreal-authoring-actor-references", version: { major: 1, minor: 0 } }
		);
	}
	if (pluginIds.has("UEShedGameText")) {
		contracts.push({ name: "ue-shed-game-text-actions", version: { major: 1, minor: 0 } });
	}
	if (pluginIds.has("UEShedAutomation")) {
		contracts.push(
			{ name: "unreal-automation-players", version: { major: 1, minor: 0 } },
			{ name: "unreal-automation-input", version: { major: 1, minor: 0 } },
			{ name: "unreal-automation-csv", version: { major: 1, minor: 0 } }
		);
	}
	return contracts;
}

const supportedEnginePluginIds = new Set(["EnhancedInput", "Niagara"]);

const ignoredDirectoryNames = new Set([
	".git",
	".ue-shed",
	".vs",
	"binaries",
	"deriveddatacache",
	"intermediate",
	"node_modules",
	"saved",
	"target"
]);

const ignoredFilePattern = /(?:\.sln|\.suo|\.user|\.userprefs|\.vcxproj\.user|\.xcuserstate)$/iu;

function toPosix(path: string) {
	return path.replaceAll("\\", "/");
}

function run(command: string, args: readonly string[], options: RunOptions = {}) {
	const result = spawnSync(command, args, {
		cwd: options.cwd ?? repositoryRoot,
		encoding: "utf8",
		shell: false,
		windowsHide: true
	});
	if (result.error) throw result.error;
	if (result.status !== 0) {
		throw new Error(
			`${command} ${args.join(" ")} failed:\n${result.stdout ?? ""}\n${result.stderr ?? ""}`
		);
	}
	return result.stdout ?? "";
}

async function sha256(path: string) {
	return createHash("sha256")
		.update(await readFile(path))
		.digest("hex");
}

function validateReleaseVersion(value: string) {
	if (!releaseVersionPattern.test(value)) {
		throw new Error(`Plugin release version must be SemVer, received ${value}.`);
	}
	return value;
}

function validateCommit(value: string | null | undefined) {
	if (value === undefined || value === null) return value;
	if (!commitPattern.test(value)) {
		throw new Error(
			`Plugin source commit must be a full lowercase Git SHA, received ${value}.`
		);
	}
	return value;
}

function validateUnrealRange(unreal?: Partial<UnrealRange>): UnrealRange {
	const minimum = unreal?.minimum ?? "5.6";
	const maximum = unreal?.maximum ?? unreal?.minimum ?? "5.8.2";
	if (minimum.length === 0) {
		throw new Error("Unreal compatibility minimum must be a non-empty version string.");
	}
	if (maximum.length === 0) {
		throw new Error("Unreal compatibility maximum must be a non-empty version string.");
	}
	return { minimum, maximum };
}

function isIgnoredPath(path: string) {
	const normalized = toPosix(path);
	const parts = normalized.split("/");
	return (
		parts.some((part) => ignoredDirectoryNames.has(part.toLowerCase())) ||
		ignoredFilePattern.test(parts.at(-1) ?? "")
	);
}

function relativePluginPath(pluginRoot: string, path: string) {
	const relativePath = toPosix(relative(pluginRoot, path));
	if (!relativePath || relativePath === "." || relativePath.startsWith("../")) {
		throw new Error(`Plugin source path escapes the plugin root: ${path}`);
	}
	return relativePath;
}

async function walkFiles(directory: string, prefix = ""): Promise<string[]> {
	const entries = (await readdir(directory, { withFileTypes: true })).sort((left, right) =>
		left.name < right.name ? -1 : left.name > right.name ? 1 : 0
	);
	const files: string[] = [];
	for (const entry of entries) {
		const relativePath = prefix ? `${prefix}/${entry.name}` : entry.name;
		if (isIgnoredPath(relativePath)) continue;
		const path = join(directory, entry.name);
		if (entry.isDirectory()) {
			files.push(...(await walkFiles(path, relativePath)));
		} else if (entry.isFile()) {
			files.push(relativePath);
		} else if (entry.isSymbolicLink()) {
			throw new Error(`Plugin source cannot contain symbolic links: ${relativePath}`);
		}
	}
	return files;
}

function gitPaths({
	gitRoot,
	sourceCommit,
	pluginRoot
}: {
	readonly gitRoot: string;
	readonly sourceCommit?: string | null | undefined;
	readonly pluginRoot: string;
}) {
	const relativeRoot = toPosix(relative(gitRoot, pluginRoot));
	if (!relativeRoot || relativeRoot.startsWith("../")) return [];
	const output = sourceCommit
		? run("git", ["ls-tree", "-r", "--name-only", "-z", sourceCommit, "--", relativeRoot], {
				cwd: gitRoot
			})
		: run("git", ["ls-files", "-z", "--", relativeRoot], { cwd: gitRoot });
	const prefix = `${relativeRoot}/`;
	return output
		.split("\0")
		.filter(Boolean)
		.filter((path) => path.startsWith(prefix))
		.map((path) => path.slice(prefix.length))
		.filter((path) => !isIgnoredPath(path))
		.sort();
}

async function sourcePaths({
	pluginRoot,
	gitRoot,
	sourceCommit
}: {
	readonly pluginRoot: string;
	readonly gitRoot: string;
	readonly sourceCommit?: string | null | undefined;
}) {
	const pluginRootExists = await stat(pluginRoot).catch(() => undefined);
	if (!pluginRootExists?.isDirectory())
		throw new Error(`Plugin source root does not exist: ${pluginRoot}`);
	const canUseGit =
		resolve(pluginRoot) === resolve(defaultPluginRoot) ||
		resolve(gitRoot) !== resolve(repositoryRoot);
	if (canUseGit) {
		const tracked = gitPaths({ gitRoot, sourceCommit, pluginRoot });
		if (tracked.length > 0) return tracked;
	}
	return walkFiles(pluginRoot);
}

async function readDescriptors({
	pluginRoot,
	paths,
	requestedPlugins
}: {
	readonly pluginRoot: string;
	readonly paths: readonly string[];
	readonly requestedPlugins?: readonly string[] | undefined;
}): Promise<PluginDescriptor[]> {
	const directories = new Set(paths.map((path) => path.split("/")[0]));
	const requested = requestedPlugins ? new Set(requestedPlugins) : undefined;
	const descriptors: PluginDescriptor[] = [];
	for (const directory of [...directories].sort()) {
		if (requested && !requested.has(directory)) continue;
		const descriptorPath = join(pluginRoot, directory, `${directory}.uplugin`);
		const descriptorExists = await stat(descriptorPath).catch(() => undefined);
		if (!descriptorExists?.isFile()) {
			if (requested)
				throw new Error(
					`Requested plugin ${directory} has no ${directory}.uplugin descriptor.`
				);
			continue;
		}
		// SAFETY: these are Unreal plugin descriptors; the optional fields are validated below.
		const descriptor = JSON.parse(await readFile(descriptorPath, "utf8")) as {
			readonly Name?: string;
			readonly VersionName?: string;
			readonly Version?: string | number;
			readonly Plugins?: ReadonlyArray<{ readonly Name?: string }>;
		};
		if (descriptor.Name !== undefined && descriptor.Name !== directory) {
			throw new Error(
				`Plugin descriptor ${directory}.uplugin declares mismatched Name ${descriptor.Name}.`
			);
		}
		const version =
			descriptor.VersionName ??
			(descriptor.Version === undefined ? undefined : String(descriptor.Version));
		if (!version)
			throw new Error(
				`Plugin descriptor ${directory}.uplugin must declare VersionName or Version.`
			);
		const declaredDependencies = [
			...new Set(
				(descriptor.Plugins ?? [])
					.map((dependency) => dependency.Name)
					.filter((dependency): dependency is string => dependency !== undefined)
			)
		].sort();
		const dependencies = declaredDependencies.filter(
			(dependency) => !supportedEnginePluginIds.has(dependency)
		);
		const engineDependencies = declaredDependencies.filter((dependency) =>
			supportedEnginePluginIds.has(dependency)
		);
		descriptors.push({
			directory,
			id: descriptor.Name ?? directory,
			version,
			dependencies,
			engineDependencies,
			descriptorPath: `${directory}/${directory}.uplugin`
		});
	}
	if (descriptors.length === 0)
		throw new Error(`No Unreal plugin descriptors found below ${pluginRoot}.`);
	const ids = new Set(descriptors.map((descriptor) => descriptor.id));
	for (const id of requested ?? []) {
		if (!ids.has(id))
			throw new Error(`Requested plugin ${id} is absent from the source bundle.`);
	}
	for (const descriptor of descriptors) {
		const missing = descriptor.dependencies.filter((dependency) => !ids.has(dependency));
		if (missing.length > 0) {
			throw new Error(
				`${descriptor.id} declares missing plugin dependencies: ${missing.join(", ")}.`
			);
		}
	}
	return descriptors;
}

function sortArchivePaths(paths: readonly string[]) {
	return [...paths].sort((left, right) => (left < right ? -1 : left > right ? 1 : 0));
}

async function prepareArchiveTree({
	legacyCore,
	pluginRoot,
	sourceFiles,
	licensePath,
	stageRoot
}: {
	readonly pluginRoot: string;
	readonly legacyCore?: boolean | undefined;
	readonly sourceFiles: readonly string[];
	readonly licensePath?: string | undefined;
	readonly stageRoot: string;
}) {
	const archivePaths: string[] = [];
	for (const sourceFile of sourceFiles) {
		if (
			legacyCore &&
			sourceFile.startsWith("UEShedCore/") &&
			!isLegacyCoreSource(sourceFile.slice("UEShedCore/".length))
		)
			continue;
		const relativePath = relativePluginPath(pluginRoot, join(pluginRoot, sourceFile));
		const destination = join(stageRoot, archivePrefix, relativePath);
		await mkdir(dirname(destination), { recursive: true });
		const source = join(pluginRoot, sourceFile);
		const details = await lstat(source);
		if (!details.isFile())
			throw new Error(`Plugin source must be a regular file: ${sourceFile}`);
		await copyFile(source, destination);
		archivePaths.push(`${archivePrefix}/${relativePath}`);
	}
	if (licensePath) {
		const details = await lstat(licensePath).catch(() => undefined);
		if (details?.isFile()) {
			const destination = join(stageRoot, "UEShed", "LICENSE");
			await mkdir(dirname(destination), { recursive: true });
			await copyFile(licensePath, destination);
			archivePaths.push("UEShed/LICENSE");
		}
	}
	return sortArchivePaths(archivePaths);
}

async function writeArchive({
	stageRoot,
	archivePaths,
	output
}: {
	readonly stageRoot: string;
	readonly archivePaths: readonly string[];
	readonly output: string;
}) {
	const tarName = "plugins.tar";
	const tarPath = join(stageRoot, tarName);
	const listName = ".ue-shed-archive-files.txt";
	const listPath = join(stageRoot, listName);
	await writeFile(listPath, `${archivePaths.join("\n")}\n`, "utf8");
	run(
		"tar",
		[
			"--format=ustar",
			"--mtime=1970-01-01 00:00:00Z",
			"-c",
			"--file",
			tarName,
			"-C",
			stageRoot,
			"-T",
			listName
		],
		{ cwd: stageRoot }
	);
	const tarBytes = await readFile(tarPath);
	const gzipOptions: ZlibOptions & { readonly mtime: number } = { level: 9, mtime: 0 };
	await writeFile(output, gzipSync(tarBytes, gzipOptions));
}

async function candidateProvenance(path: string | undefined, releaseVersion: string) {
	if (!path) {
		return {
			reference: {
				version: releaseVersion,
				manifestPath: "local-candidate-manifest.json",
				sha256: `sha256:${"0".repeat(64)}`
			},
			packages: undefined
		};
	}
	const resolvedPath = resolve(path);
	const raw = await readFile(resolvedPath, "utf8");
	const candidate = parseJsonObject(raw);
	const versionValue = candidate.candidateVersion ?? candidate.version;
	if (versionValue !== undefined && !isJsonString(versionValue)) {
		throw new Error("Candidate manifest version must be a string.");
	}
	const version = versionValue;
	if (version && version !== releaseVersion) {
		throw new Error(
			`Candidate manifest version ${version} does not match plugin release ${releaseVersion}.`
		);
	}
	let packages:
		| ReadonlyArray<{
				readonly bytes: number;
				readonly filename: string;
				readonly name: string;
				readonly sha256: string;
				readonly version: string;
		  }>
		| undefined;
	if (candidate.packages !== undefined) {
		if (!Array.isArray(candidate.packages)) {
			throw new Error("Candidate package provenance must be an array.");
		}
		packages = candidate.packages.map((value) => {
			if (!isJsonObject(value)) {
				throw new Error("Candidate package provenance must be an object.");
			}
			const { bytes, filename, name, sha256, version: packageVersion } = value;
			if (
				!isJsonString(name) ||
				!isJsonString(filename) ||
				!isJsonNumber(bytes) ||
				!Number.isSafeInteger(bytes) ||
				bytes <= 0 ||
				!isJsonString(sha256) ||
				!isJsonString(packageVersion) ||
				!(/^[a-f0-9]{64}$/u.test(sha256) || /^sha256:[a-f0-9]{64}$/u.test(sha256))
			) {
				throw new Error("Candidate package manifest has incomplete package provenance.");
			}
			if (packageVersion !== releaseVersion) {
				throw new Error(
					`Candidate package manifest contains version ${packageVersion}, expected ${releaseVersion}.`
				);
			}
			return {
				bytes,
				filename,
				name,
				sha256: sha256.startsWith("sha256:") ? sha256 : `sha256:${sha256}`,
				version: packageVersion
			};
		});
	}
	return {
		reference: {
			version: version ?? releaseVersion,
			manifestPath: basename(resolvedPath),
			sha256: `sha256:${createHash("sha256").update(raw).digest("hex")}`
		},
		packages
	};
}

async function ensureEmptyOutput(output: string) {
	await mkdir(output, { recursive: true });
	const entries = await readdir(output);
	if (entries.length > 0)
		throw new Error(`Plugin bundle output must be absent or empty: ${output}`);
}

/**
 * Build a deterministic, source-compatible Unreal plugin bundle and its release manifest.
 *
 * The source tree is read from Git when the default repository plugin root is used, so ignored
 * build output and untracked local files cannot accidentally enter a release artifact. A custom
 * pluginRoot is useful for fixtures and is walked with the same portability exclusions.
 */
export async function buildPluginBundle({
	legacyCore,
	output,
	releaseVersion,
	pluginRoot = defaultPluginRoot,
	gitRoot = repositoryRoot,
	sourceCommit,
	sourceRef = null,
	repository = canonicalRepository,
	candidateManifest,
	licensePath,
	unreal,
	requestedPlugins,
	releaseAssetStem
}: BuildPluginBundleOptions) {
	validateReleaseVersion(releaseVersion);
	validateCommit(sourceCommit);
	if (
		releaseAssetStem !== undefined &&
		!/^ue-shed-plugins-[a-z0-9.-]+$/u.test(releaseAssetStem)
	) {
		throw new Error(`Plugin release asset stem is invalid: ${releaseAssetStem}.`);
	}
	const outputDirectory = resolve(output);
	await ensureEmptyOutput(outputDirectory);
	const resolvedPluginRoot = resolve(pluginRoot);
	const resolvedGitRoot = resolve(gitRoot);
	const defaultSourceCommit =
		sourceCommit ??
		(resolvedPluginRoot === resolve(defaultPluginRoot)
			? run("git", ["rev-parse", "HEAD"], { cwd: resolvedGitRoot }).trim()
			: undefined);
	validateCommit(defaultSourceCommit);
	const provenanceCommit = defaultSourceCommit ?? "0".repeat(40);
	const provenanceRef = sourceRef ?? "local";
	const paths = await sourcePaths({
		pluginRoot: resolvedPluginRoot,
		gitRoot: resolvedGitRoot,
		sourceCommit: defaultSourceCommit
	});
	const descriptors = await readDescriptors({
		pluginRoot: resolvedPluginRoot,
		paths,
		requestedPlugins
	});
	const pluginIds = new Set(descriptors.map((descriptor) => descriptor.directory));
	const sourceFiles = paths.filter((path) => pluginIds.has(path.split("/")[0]));
	const resolvedLicensePath =
		licensePath === undefined
			? join(resolvedPluginRoot, "..", "..", "LICENSE")
			: licensePath === null
				? undefined
				: resolve(licensePath);
	const unrealRange = validateUnrealRange(unreal);
	const tempRoot = await mkdtemp(join(outputDirectory, ".plugin-bundle-"));
	try {
		const archiveName = `${releaseAssetStem ?? `ue-shed-plugins-${releaseVersion}`}.tar.gz`;
		const archivePath = join(outputDirectory, archiveName);
		const stageRoot = join(tempRoot, "tree");
		await mkdir(stageRoot, { recursive: true });
		const archivePaths = await prepareArchiveTree({
			legacyCore,
			pluginRoot: resolvedPluginRoot,
			sourceFiles,
			licensePath: resolvedLicensePath,
			stageRoot
		});
		await writeArchive({ stageRoot, archivePaths, output: archivePath });
		const candidateManifestData = await candidateProvenance(candidateManifest, releaseVersion);
		const archiveDetails = await stat(archivePath);
		const attestedCandidate = candidateManifestData.packages !== undefined;
		const manifest = {
			schemaVersion: attestedCandidate ? 3 : 1,
			releaseVersion,
			...(attestedCandidate
				? {
						compatibility: { kind: "source", unrealVersionRange: unrealRange },
						contracts: bundleContracts(pluginIds),
						packages: candidateManifestData.packages
					}
				: { unreal: unrealRange }),
			plugins: descriptors.map(
				({ id, version, directory, descriptorPath, dependencies, engineDependencies }) => ({
					id,
					version,
					descriptorPath,
					directory,
					dependencies,
					engineDependencies
				})
			),
			artifact: {
				id: `ue-shed-plugin-source-${releaseVersion}`,
				kind: "plugin-source",
				path: archiveName,
				bytes: archiveDetails.size,
				sha256: `sha256:${await sha256(archivePath)}`
			},
			provenance: {
				candidateManifest: candidateManifestData.reference,
				source: {
					repository,
					commit: provenanceCommit,
					ref: provenanceRef
				}
			}
		};
		const manifestName =
			releaseAssetStem === undefined
				? "plugins.manifest.json"
				: `${releaseAssetStem}.manifest.json`;
		const manifestPath = join(outputDirectory, manifestName);
		await writeFile(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
		return { manifest, archivePath, manifestPath };
	} finally {
		await rm(tempRoot, { recursive: true, force: true });
	}
}

function parseArguments(args: readonly string[]) {
	if (args[0] !== "bundle") {
		throw new Error(
			"Usage: node scripts/plugin-bundle.ts bundle --version <semver> --output <empty-dir> [options]"
		);
	}
	const values = new Map<string, string>();
	for (let index = 1; index < args.length; index += 2) {
		const key = args[index];
		const value = args[index + 1];
		if (!key?.startsWith("--") || value === undefined) {
			throw new Error(`Expected --key value arguments, received ${args.join(" ")}.`);
		}
		values.set(key.slice(2), value);
	}
	for (const required of ["version", "output"]) {
		if (!values.has(required)) throw new Error(`Missing required --${required} argument.`);
	}
	return values;
}

async function main() {
	const args = parseArguments(process.argv.slice(2));
	const requestedPlugins = args.get("plugins")?.split(",").filter(Boolean);
	const result = await buildPluginBundle({
		output: args.get("output")!,
		releaseVersion: args.get("version")!,
		pluginRoot: args.get("source-root"),
		sourceCommit: args.get("commit"),
		sourceRef: args.get("ref") ?? null,
		candidateManifest: args.get("candidate-manifest"),
		repository: args.get("repository") ?? canonicalRepository,
		licensePath: args.get("license"),
		unreal: {
			minimum: args.get("ue-minimum") ?? "5.6",
			maximum: args.get("ue-maximum") ?? args.get("ue-minimum") ?? "5.8.2"
		},
		requestedPlugins
	});
	console.log(
		`Built ${result.manifest.plugins.length} Unreal plugin sources: ${relative(repositoryRoot, result.archivePath)}`
	);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	await main();
}
