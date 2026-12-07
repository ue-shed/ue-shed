import assert from "node:assert/strict";
import { cp, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { spawnSync } from "node:child_process";
import test from "node:test";
import {
	buildPluginBundle,
	GAME_TEXT_PLUGIN_IDS,
	GAME_TEXT_UNREAL_RANGE,
	AUTHORING_AUTOMATION_PLUGIN_IDS,
	CAMERA_AUTHORING_PLUGIN_IDS,
	EDITOR_HOST_PLUGIN_IDS,
	FULL_BUNDLE_ONLY_PLUGIN_IDS,
	MAP_REVIEW_PLUGIN_IDS,
	NIAGARA_PLUGIN_IDS,
	OBSERVATORY_PLUGIN_IDS,
	SCENE_PLUGIN_IDS,
	validatePublicPluginBundle
} from "./plugin-bundle.ts";
import { PUBLIC_VERSION } from "./pack-public-packages.ts";

async function writeFixtureFile(root: string, relativePath: string, contents: string) {
	const path = join(root, relativePath);
	await mkdir(join(path, ".."), { recursive: true });
	await writeFile(path, contents, "utf8");
}

async function createFixture() {
	const root = await mkdtemp(join(tmpdir(), "ue-shed-plugin-fixture-"));
	const pluginRoot = join(root, "Plugins");
	await writeFixtureFile(root, "LICENSE", "MIT License\n");
	await writeFixtureFile(
		pluginRoot,
		"UEShedAlpha/UEShedAlpha.uplugin",
		JSON.stringify({
			FileVersion: 3,
			Version: 1,
			VersionName: "0.1.0",
			Name: "UEShedAlpha",
			Plugins: []
		})
	);
	await writeFixtureFile(pluginRoot, "UEShedAlpha/README.md", "Alpha\n");
	await writeFixtureFile(pluginRoot, "UEShedAlpha/Source/Alpha.cpp", "source\n");
	await writeFixtureFile(pluginRoot, "UEShedAlpha/Intermediate/generated.cpp", "generated\n");
	await writeFixtureFile(pluginRoot, "UEShedAlpha/Binaries/Win64/Alpha.dll", "binary\n");
	await writeFixtureFile(pluginRoot, "UEShedAlpha/.vs/local.json", "local\n");
	await writeFixtureFile(pluginRoot, "UEShedAlpha/Project.sln", "local\n");
	await writeFixtureFile(
		pluginRoot,
		"UEShedBeta/UEShedBeta.uplugin",
		JSON.stringify({
			FileVersion: 3,
			Version: 2,
			VersionName: "0.2.0",
			Name: "UEShedBeta",
			Plugins: [{ Name: "UEShedAlpha", Enabled: true }]
		})
	);
	await writeFixtureFile(pluginRoot, "UEShedBeta/Source/Beta.cpp", "source\n");
	await writeFixtureFile(
		pluginRoot,
		"UEShedNiagara/UEShedNiagara.uplugin",
		JSON.stringify({
			FileVersion: 3,
			Version: 1,
			VersionName: "0.3.0",
			Name: "UEShedNiagara",
			Plugins: [{ Name: "Niagara", Enabled: true }]
		})
	);
	await writeFixtureFile(pluginRoot, "UEShedNiagara/Source/Niagara.cpp", "source\n");
	await writeFixtureFile(pluginRoot, "UEShedScenarios/README.md", "Roadmap only\n");
	return { root, pluginRoot };
}

function archiveEntries(path: string) {
	const result = spawnSync("tar", ["-tzf", basename(path)], {
		cwd: dirname(path),
		encoding: "utf8",
		shell: false,
		windowsHide: true
	});
	if (result.status !== 0) throw new Error(`${result.stdout ?? ""}\n${result.stderr ?? ""}`);
	return result.stdout.split(/\r?\n/u).filter(Boolean);
}

void test("source bundles support 5.6 through 5.8.2 while preserving an explicit engine range", async () => {
	const fixture = await createFixture();
	try {
		for (const [name, unreal, expected] of [
			["default", undefined, { minimum: "5.6", maximum: "5.8.2" }],
			["explicit", { minimum: "5.7" }, { minimum: "5.7", maximum: "5.7" }]
		] as const) {
			const result = await buildPluginBundle({
				output: join(fixture.root, name),
				releaseVersion: "0.1.0",
				pluginRoot: fixture.pluginRoot,
				licensePath: join(fixture.root, "LICENSE"),
				unreal
			});
			assert.deepEqual(
				"unreal" in result.manifest
					? result.manifest.unreal
					: result.manifest.compatibility.unrealVersionRange,
				expected
			);
		}
	} finally {
		await rm(fixture.root, { recursive: true, force: true });
	}
});

void test("builds deterministic source archive and excludes local Unreal output", async () => {
	const fixture = await createFixture();
	const candidatePath = join(fixture.root, "candidate-manifest.json");
	await writeFile(
		candidatePath,
		`${JSON.stringify({
			candidateVersion: "0.1.0-rc.1",
			packages: [
				{
					bytes: 1024,
					filename: "ue-shed-cameras-0.1.0-rc.1.tgz",
					name: "@ue-shed/cameras",
					sha256: "a".repeat(64),
					version: "0.1.0-rc.1"
				}
			]
		})}\n`,
		"utf8"
	);
	const firstOutput = join(fixture.root, "first");
	const secondOutput = join(fixture.root, "second");
	try {
		const first = await buildPluginBundle({
			output: firstOutput,
			releaseVersion: "0.1.0-rc.1",
			pluginRoot: fixture.pluginRoot,
			licensePath: join(fixture.root, "LICENSE"),
			sourceRef: "refs/tags/v0.1.0-rc.1",
			candidateManifest: candidatePath,
			unreal: { minimum: "5.7", maximum: "5.7" }
		});
		const second = await buildPluginBundle({
			output: secondOutput,
			releaseVersion: "0.1.0-rc.1",
			pluginRoot: fixture.pluginRoot,
			licensePath: join(fixture.root, "LICENSE"),
			sourceRef: "refs/tags/v0.1.0-rc.1",
			candidateManifest: candidatePath,
			unreal: { minimum: "5.7", maximum: "5.7" }
		});
		const firstArchive = await readFile(first.archivePath);
		const secondArchive = await readFile(second.archivePath);
		assert.deepEqual(firstArchive, secondArchive);
		assert.equal(first.manifest.artifact.sha256, second.manifest.artifact.sha256);
		assert.equal(first.manifest.artifact.bytes, firstArchive.byteLength);
		assert.equal(first.manifest.schemaVersion, 3);
		assert.ok("contracts" in first.manifest && "packages" in first.manifest);
		if (!("contracts" in first.manifest) || !("packages" in first.manifest)) {
			throw new Error("Attested candidate did not produce a schema-v3 source manifest.");
		}
		assert.deepEqual(first.manifest.contracts, []);
		assert.deepEqual(first.manifest.packages, [
			{
				bytes: 1024,
				filename: "ue-shed-cameras-0.1.0-rc.1.tgz",
				name: "@ue-shed/cameras",
				sha256: `sha256:${"a".repeat(64)}`,
				version: "0.1.0-rc.1"
			}
		]);
		assert.deepEqual(
			first.manifest.plugins.map(({ id, version, dependencies, engineDependencies }) => ({
				id,
				version,
				dependencies,
				engineDependencies
			})),
			[
				{
					id: "UEShedAlpha",
					version: "0.1.0",
					dependencies: [],
					engineDependencies: []
				},
				{
					id: "UEShedBeta",
					version: "0.2.0",
					dependencies: ["UEShedAlpha"],
					engineDependencies: []
				},
				{
					id: "UEShedNiagara",
					version: "0.3.0",
					dependencies: [],
					engineDependencies: ["Niagara"]
				}
			]
		);
		assert.equal(first.manifest.provenance.candidateManifest.version, "0.1.0-rc.1");
		assert.equal(
			first.manifest.provenance.candidateManifest.manifestPath,
			"candidate-manifest.json"
		);
		const entries = archiveEntries(first.archivePath);
		assert.ok(entries.includes("UEShed/LICENSE"));
		assert.ok(entries.includes("UEShed/Plugins/UEShedAlpha/UEShedAlpha.uplugin"));
		assert.ok(entries.includes("UEShed/Plugins/UEShedAlpha/Source/Alpha.cpp"));
		assert.ok(
			!entries.some((entry) => /(?:Intermediate|Binaries|\.vs|\.sln)(?:\/|$)/iu.test(entry))
		);
		assert.ok(!entries.some((entry) => entry.includes("UEShedScenarios")));
	} finally {
		await rm(fixture.root, { recursive: true, force: true });
	}
});

void test("rejects local, unpinned, inconsistent, corrupt, or missing public plugin assets", async () => {
	const output = await mkdtemp(join(tmpdir(), "ue-shed-public-plugin-negative-"));
	try {
		const archivePath = join(output, "built.tar.gz");
		await writeFile(archivePath, "wrong bytes\n");
		await assert.rejects(
			validatePublicPluginBundle({
				archivePath,
				manifestPath: join(output, "missing.manifest.json"),
				manifest: {
					artifact: { path: "declared.tar.gz", sha256: `sha256:${"c".repeat(64)}` },
					plugins: [{ id: "UEShedCore", version: "0.4.0" }],
					provenance: {
						candidateManifest: {
							sha256: `sha256:${"0".repeat(64)}`,
							version: "0.5.0"
						},
						source: { commit: "short", ref: "local" }
					},
					releaseVersion: "0.5.0"
				}
			}),
			/local.*full lowercase Git SHA.*all zeroes.*descriptor version.*declared archive path.*missing.*digest/s
		);
	} finally {
		await rm(output, { recursive: true, force: true });
	}
});

void test("fails the integrity check when the archive cannot be hashed", async () => {
	const output = await mkdtemp(join(tmpdir(), "ue-shed-public-plugin-unhashable-"));
	try {
		// A directory where the archive should be: hashing it fails.
		const archivePath = join(output, "built.tar.gz");
		await mkdir(archivePath);
		const manifestPath = join(output, "built.manifest.json");
		await writeFile(manifestPath, "{}\n");
		await assert.rejects(
			validatePublicPluginBundle({
				archivePath,
				manifestPath,
				manifest: {
					artifact: { path: "built.tar.gz", sha256: `sha256:${"c".repeat(64)}` },
					plugins: [{ id: "UEShedCore", version: "0.5.0" }],
					provenance: {
						candidateManifest: { sha256: `sha256:${"a".repeat(64)}`, version: "0.5.0" },
						source: { commit: "b".repeat(40), ref: "refs/tags/v0.5.0" }
					},
					releaseVersion: "0.5.0"
				}
			}),
			/declared archive could not be hashed/
		);
	} finally {
		await rm(output, { recursive: true, force: true });
	}
});

void test("camera authoring preset includes the complete native dependency graph", async () => {
	const output = await mkdtemp(join(tmpdir(), "ue-shed-camera-authoring-plugins-"));
	try {
		const result = await buildPluginBundle({
			output,
			releaseVersion: "0.8.0",
			requestedPlugins: [...CAMERA_AUTHORING_PLUGIN_IDS]
		});
		const ids = new Set(result.manifest.plugins.map(({ id }) => id));
		assert.ok(ids.has("UEShedCameraAuthoring"));
		assert.equal(ids.size, 5);
		for (const plugin of result.manifest.plugins) {
			for (const dependency of plugin.dependencies) assert.ok(ids.has(dependency));
		}
	} finally {
		await rm(output, { recursive: true, force: true });
	}
});

void test("editor host preset adds DataTable authoring and text key fixes to camera authoring", async () => {
	const output = await mkdtemp(join(tmpdir(), "ue-shed-editor-host-plugins-"));
	try {
		const result = await buildPluginBundle({
			output,
			releaseVersion: "0.8.0",
			requestedPlugins: [...EDITOR_HOST_PLUGIN_IDS]
		});
		const ids = new Set(result.manifest.plugins.map(({ id }) => id));
		assert.deepEqual([...ids].toSorted(), [...EDITOR_HOST_PLUGIN_IDS].toSorted());
		for (const plugin of result.manifest.plugins) {
			for (const dependency of plugin.dependencies) assert.ok(ids.has(dependency));
		}
		assert.ok(!ids.has("UEShedAutomation"));
	} finally {
		await rm(output, { recursive: true, force: true });
	}
});

void test("every plugin belongs to a preset or is explicitly full-bundle-only", async () => {
	const presets = new Set([
		...MAP_REVIEW_PLUGIN_IDS,
		...CAMERA_AUTHORING_PLUGIN_IDS,
		...AUTHORING_AUTOMATION_PLUGIN_IDS,
		...EDITOR_HOST_PLUGIN_IDS,
		...NIAGARA_PLUGIN_IDS,
		...OBSERVATORY_PLUGIN_IDS,
		...SCENE_PLUGIN_IDS
	]);
	const plugins = await readdir(join(import.meta.dirname, "..", "unreal", "Plugins"));
	// A new plugin otherwise ships only in the full bundle without anyone deciding so.
	assert.deepEqual(
		plugins.filter((id) => !presets.has(id)).toSorted(),
		[...FULL_BUNDLE_ONLY_PLUGIN_IDS].toSorted()
	);
	for (const id of FULL_BUNDLE_ONLY_PLUGIN_IDS) assert.ok(!presets.has(id));
});

void test("authoring automation source closure attests its contracts and passes release validation", async () => {
	const output = await mkdtemp(join(tmpdir(), "ue-shed-authoring-automation-plugins-"));
	try {
		const pluginRoot = join(output, "Plugins");
		const repository = join(import.meta.dirname, "..");
		for (const id of AUTHORING_AUTOMATION_PLUGIN_IDS) {
			await cp(join(repository, "unreal", "Plugins", id), join(pluginRoot, id), {
				recursive: true
			});
		}
		const candidateManifest = join(output, "candidate-manifest.json");
		await writeFile(
			candidateManifest,
			JSON.stringify({ candidateVersion: PUBLIC_VERSION, packages: [] })
		);
		const releaseAssetStem = `ue-shed-plugins-authoring-automation-${PUBLIC_VERSION}`;
		const result = await buildPluginBundle({
			output: join(output, "bundle"),
			pluginRoot,
			candidateManifest,
			licensePath: join(repository, "LICENSE"),
			releaseAssetStem,
			releaseVersion: PUBLIC_VERSION,
			requestedPlugins: AUTHORING_AUTOMATION_PLUGIN_IDS,
			sourceCommit: "a".repeat(40),
			sourceRef: `refs/tags/v${PUBLIC_VERSION}`
		});
		assert.deepEqual(
			result.manifest.plugins.map(({ id, dependencies, engineDependencies }) => ({
				id,
				dependencies,
				engineDependencies
			})),
			[
				{ id: "UEShedAuthoring", dependencies: ["UEShedCore"], engineDependencies: [] },
				{
					id: "UEShedAutomation",
					dependencies: ["UEShedCore"],
					engineDependencies: ["EnhancedInput"]
				},
				{ id: "UEShedCore", dependencies: [], engineDependencies: [] }
			]
		);
		assert.ok("contracts" in result.manifest);
		if (!("contracts" in result.manifest)) throw new Error("Missing contract attestations.");
		assert.deepEqual(result.manifest.contracts, [
			{ name: "unreal-authoring", version: { major: 2, minor: 3 } },
			{ name: "unreal-authoring-table-list", version: { major: 1, minor: 0 } },
			{ name: "unreal-authoring-apply", version: { major: 1, minor: 3 } },
			{ name: "unreal-authoring-save", version: { major: 1, minor: 2 } },
			{ name: "unreal-authoring-actor-references", version: { major: 1, minor: 0 } },
			{ name: "unreal-automation-players", version: { major: 1, minor: 0 } },
			{ name: "unreal-automation-input", version: { major: 1, minor: 0 } },
			{ name: "unreal-automation-csv", version: { major: 1, minor: 0 } }
		]);
		assert.equal(basename(result.archivePath), `${releaseAssetStem}.tar.gz`);
		assert.equal(basename(result.manifestPath), `${releaseAssetStem}.manifest.json`);
		const entries = archiveEntries(result.archivePath);
		for (const id of AUTHORING_AUTOMATION_PLUGIN_IDS) {
			assert.ok(entries.includes(`UEShed/Plugins/${id}/${id}.uplugin`));
		}
		assert.ok(!entries.some((entry) => /UEShedCameras|UEShedScenarios|Workbench/u.test(entry)));
		assert.equal(await validatePublicPluginBundle(result), result.manifest);
		const full = await buildPluginBundle({
			output: join(output, "full"),
			pluginRoot,
			releaseVersion: PUBLIC_VERSION
		});
		assert.ok(full.manifest.plugins.some(({ id }) => id === "UEShedAutomation"));
	} finally {
		await rm(output, { recursive: true, force: true });
	}
});

void test("an explicit plugin selection rejects missing requested sources", async () => {
	const fixture = await createFixture();
	try {
		await assert.rejects(
			buildPluginBundle({
				output: join(fixture.root, "bundle"),
				pluginRoot: fixture.pluginRoot,
				releaseVersion: "0.1.0",
				requestedPlugins: ["UEShedAlpha", "UEShedAutomation"]
			}),
			/Requested plugin UEShedAutomation is absent/
		);
	} finally {
		await rm(fixture.root, { recursive: true, force: true });
	}
});

void test("selects the Map Review Core+World+Cameras graph without Observatory or UI plugins", async () => {
	const output = await mkdtemp(join(tmpdir(), "ue-shed-map-review-plugins-"));
	try {
		const pluginRoot = join(output, "Plugins");
		const repository = join(import.meta.dirname, "..");
		for (const id of MAP_REVIEW_PLUGIN_IDS) {
			await writeFixtureFile(
				pluginRoot,
				`${id}/${id}.uplugin`,
				await readFile(join(repository, "unreal/Plugins", id, `${id}.uplugin`), "utf8")
			);
			await cp(
				join(repository, "unreal/Plugins", id, "Source"),
				join(pluginRoot, id, "Source"),
				{ recursive: true }
			);
		}
		const releaseAssetStem = "ue-shed-plugins-map-review-0.1.0-rc.2";
		const result = await buildPluginBundle({
			output: join(output, "bundle"),
			pluginRoot,
			licensePath: join(repository, "LICENSE"),
			releaseAssetStem,
			releaseVersion: "0.1.0-rc.2",
			requestedPlugins: [...MAP_REVIEW_PLUGIN_IDS],
			unreal: { minimum: "5.7", maximum: "5.7" }
		});
		assert.deepEqual(
			result.manifest.plugins.map(({ id, dependencies }) => ({ id, dependencies })),
			[
				{ id: "UEShedCameras", dependencies: ["UEShedCore", "UEShedWorld"] },
				{ id: "UEShedCore", dependencies: [] },
				{ id: "UEShedWorld", dependencies: ["UEShedCore"] }
			]
		);
		assert.equal(basename(result.archivePath), `${releaseAssetStem}.tar.gz`);
		assert.equal(basename(result.manifestPath), `${releaseAssetStem}.manifest.json`);
		assert.equal(result.manifest.artifact.path, `${releaseAssetStem}.tar.gz`);
		const entries = archiveEntries(result.archivePath);
		assert.ok(entries.some((entry) => entry.includes("UEShedCameras/")));
		assert.ok(entries.some((entry) => entry.includes("UEShedCore/")));
		assert.ok(!entries.some((entry) => entry.includes("UEShedObservatory")));
		assert.ok(!entries.some((entry) => entry.includes("UEShedAuthoring")));
		assert.ok(!entries.some((entry) => entry.includes("UEShedAssetAudits")));
		assert.ok(!entries.some((entry) => /workbench|camera-review/iu.test(entry)));
	} finally {
		await rm(output, { recursive: true, force: true });
	}
});

void test("separates Niagara's stock engine dependency from the bundle graph", async () => {
	const fixture = await createFixture();
	const output = join(fixture.root, "output");
	try {
		const result = await buildPluginBundle({
			output,
			releaseVersion: "0.1.0-rc.2",
			pluginRoot: fixture.pluginRoot,
			licensePath: join(fixture.root, "LICENSE"),
			requestedPlugins: [...NIAGARA_PLUGIN_IDS],
			unreal: { minimum: "5.7", maximum: "5.7" }
		});
		assert.deepEqual(
			result.manifest.plugins.map(({ id, dependencies, engineDependencies }) => ({
				id,
				dependencies,
				engineDependencies
			})),
			[{ id: "UEShedNiagara", dependencies: [], engineDependencies: ["Niagara"] }]
		);
		assert.ok(
			archiveEntries(result.archivePath).some((entry) => entry.includes("UEShedNiagara/"))
		);
	} finally {
		await rm(fixture.root, { recursive: true, force: true });
	}
});

void test("selects scene overrides with its Core dependency and attests its contract", async () => {
	const output = await mkdtemp(join(tmpdir(), "ue-shed-scene-plugin-"));
	try {
		const pluginRoot = join(output, "Plugins");
		const repository = join(import.meta.dirname, "..");
		for (const id of SCENE_PLUGIN_IDS) {
			await cp(join(repository, "unreal/Plugins", id), join(pluginRoot, id), {
				recursive: true,
				filter: (path) => !/[/\\](Binaries|Intermediate)([/\\]|$)/u.test(path)
			});
		}
		const candidateManifest = join(output, "candidate-manifest.json");
		await writeFile(
			candidateManifest,
			JSON.stringify({ candidateVersion: PUBLIC_VERSION, packages: [] })
		);
		const result = await buildPluginBundle({
			output: join(output, "bundle"),
			pluginRoot,
			candidateManifest,
			licensePath: join(repository, "LICENSE"),
			releaseAssetStem: `ue-shed-plugins-scene-${PUBLIC_VERSION}`,
			releaseVersion: PUBLIC_VERSION,
			requestedPlugins: [...SCENE_PLUGIN_IDS],
			sourceCommit: "a".repeat(40),
			sourceRef: `refs/tags/v${PUBLIC_VERSION}`,
			unreal: { minimum: "5.7", maximum: "5.8" }
		});
		await validatePublicPluginBundle(result);
		assert.deepEqual(
			result.manifest.plugins.map(({ id, dependencies }) => ({ id, dependencies })),
			[
				{ id: "UEShedCore", dependencies: [] },
				{ id: "UEShedScene", dependencies: ["UEShedCore"] }
			]
		);
		assert.ok("contracts" in result.manifest);
		if ("contracts" in result.manifest) {
			assert.deepEqual(result.manifest.contracts, [
				{ name: "ue-shed-scene-overrides", version: { major: 1, minor: 0 } }
			]);
		}
		const entries = archiveEntries(result.archivePath);
		assert.ok(entries.some((entry) => entry.includes("UEShedCore/")));
		assert.ok(entries.some((entry) => entry.includes("UEShedScene/")));
	} finally {
		await rm(output, { recursive: true, force: true });
	}
});

void test("selects headless Observatory with its Core dependency and without UI packages", async () => {
	const output = await mkdtemp(join(tmpdir(), "ue-shed-observatory-plugin-"));
	try {
		const result = await buildPluginBundle({
			output,
			releaseVersion: "0.1.0-rc.2",
			requestedPlugins: [...OBSERVATORY_PLUGIN_IDS],
			unreal: { minimum: "5.7", maximum: "5.7" }
		});
		assert.deepEqual(
			result.manifest.plugins.map(({ id, dependencies }) => ({ id, dependencies })),
			[
				{ id: "UEShedCore", dependencies: [] },
				{ id: "UEShedObservatory", dependencies: ["UEShedCore"] }
			]
		);
		const entries = archiveEntries(result.archivePath);
		assert.ok(entries.some((entry) => entry.includes("UEShedCore/")));
		assert.ok(entries.some((entry) => entry.includes("UEShedObservatory/")));
		assert.ok(!entries.some((entry) => /workbench|camera-review/iu.test(entry)));
	} finally {
		await rm(output, { recursive: true, force: true });
	}
});

void test("rejects a descriptor dependency that is absent from the bundle", async () => {
	const fixture = await createFixture();
	const descriptorPath = join(fixture.pluginRoot, "UEShedBeta", "UEShedBeta.uplugin");
	await writeFile(
		descriptorPath,
		JSON.stringify({
			VersionName: "0.2.0",
			Name: "UEShedBeta",
			Plugins: [{ Name: "MissingPlugin", Enabled: true }]
		}),
		"utf8"
	);
	try {
		await assert.rejects(
			buildPluginBundle({
				output: join(fixture.root, "output"),
				releaseVersion: "0.1.0-rc.1",
				pluginRoot: fixture.pluginRoot,
				licensePath: join(fixture.root, "LICENSE")
			}),
			/missing plugin dependencies: MissingPlugin/
		);
	} finally {
		await rm(fixture.root, { recursive: true, force: true });
	}
});

void test("Game Text bundle stages legacy Core with asset navigation and the separate legacy range", async () => {
	const output = await mkdtemp(join(tmpdir(), "ue-shed-game-text-bundle-"));
	try {
		const pluginRoot = join(output, "Plugins");
		for (const id of GAME_TEXT_PLUGIN_IDS) {
			await cp(join(import.meta.dirname, "../unreal/Plugins", id), join(pluginRoot, id), {
				recursive: true,
				filter: (path) => !/[/\\](Binaries|Intermediate)([/\\]|$)/u.test(path)
			});
		}
		const descriptorPath = join(pluginRoot, "UEShedCore/UEShedCore.uplugin");
		const before = await readFile(descriptorPath, "utf8");
		const result = await buildPluginBundle({
			output: join(output, "bundle"),
			pluginRoot,
			releaseVersion: PUBLIC_VERSION,
			requestedPlugins: GAME_TEXT_PLUGIN_IDS,
			legacyCore: true,
			unreal: GAME_TEXT_UNREAL_RANGE,
			releaseAssetStem: `ue-shed-plugins-game-text-${PUBLIC_VERSION}`
		});
		assert.deepEqual(
			result.manifest.plugins.map(({ id }) => id),
			GAME_TEXT_PLUGIN_IDS
		);
		assert.deepEqual(
			"unreal" in result.manifest
				? result.manifest.unreal
				: result.manifest.compatibility.unrealVersionRange,
			GAME_TEXT_UNREAL_RANGE
		);
		const entries = archiveEntries(result.archivePath);
		// UE 4.27 gets asset navigation and window activation, not the UE5 editor features.
		const editor = "UEShed/Plugins/UEShedCore/Source/UEShedCoreEditor/";
		assert.deepEqual(
			entries
				.filter((entry) => entry.startsWith(editor))
				.map((entry) => entry.slice(editor.length))
				.sort(),
			[
				"Private/UEShedCoreEditorModule.cpp",
				"Private/UEShedEditorAssetNavigationLibrary.cpp",
				"Private/UEShedEditorAssetNavigationTests.cpp",
				"Private/UEShedEditorWindowLibrary.cpp",
				"Public/UEShedEditorAssetNavigationLibrary.h",
				"Public/UEShedEditorWindowLibrary.h",
				"UEShedCoreEditor.Build.cs"
			]
		);
		assert.ok(
			entries.includes("UEShed/Plugins/UEShedCore/Source/UEShedCore/UEShedCore.Build.cs")
		);
		assert.ok(
			!entries.some((entry) => /UEShedAuthoring|UEShedWorld|UEShedCameras/u.test(entry))
		);
		const extracted = spawnSync(
			"tar",
			["-xOf", basename(result.archivePath), "UEShed/Plugins/UEShedCore/UEShedCore.uplugin"],
			{ cwd: dirname(result.archivePath), encoding: "utf8" }
		);
		assert.equal(extracted.status, 0);
		// Both modules ship, so the canonical descriptor is used unchanged.
		assert.equal(extracted.stdout, before);
		assert.equal(await readFile(descriptorPath, "utf8"), before);
	} finally {
		await rm(output, { recursive: true, force: true });
	}
});
