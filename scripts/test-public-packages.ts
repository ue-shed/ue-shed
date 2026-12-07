import { createHash } from "node:crypto";
import { cp, copyFile, mkdtemp, mkdir, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import assert from "node:assert/strict";
import { basename, dirname, join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
	CONFIG_EXPLORER_PACKAGE_NAME,
	ENGINE_PACKAGE_NAME,
	GAME_TEXT_PACKAGE_NAME,
	MAP_HISTORY_PACKAGE_NAME,
	NIAGARA_PACKAGE_NAME,
	packPublicPackages,
	PLUGIN_DISTRIBUTION_PACKAGE_NAME,
	PUBLIC_PACKAGES,
	PROJECT_CUSTODIAN_PACKAGE_NAME,
	WASM_PACKAGE_NAME
} from "./pack-public-packages.ts";
import { traceProcess } from "./process-trace.ts";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");

interface RunOptions {
	readonly env?: NodeJS.ProcessEnv;
}

function executable(name: string) {
	return process.platform === "win32" ? `${name}.cmd` : name;
}

function run(command: string, args: readonly string[], cwd: string, options: RunOptions = {}) {
	// Keep Corepack on the repository's pnpm version for temporary packed consumers too.
	const isPnpm = command === executable("pnpm");
	const commandArgs = isPnpm ? ["--dir", cwd, ...args] : args;
	const isCommandShim = process.platform === "win32" && command.endsWith(".cmd");
	const result = traceProcess(command, args, () =>
		spawnSync(
			isCommandShim ? (process.env.ComSpec ?? "cmd.exe") : command,
			isCommandShim ? ["/d", "/s", "/c", command, ...commandArgs] : commandArgs,
			{
				cwd: isPnpm ? repositoryRoot : cwd,
				encoding: "utf8",
				shell: false,
				env: options.env ?? process.env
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

function sha256(bytes: string | NodeJS.ArrayBufferView) {
	return createHash("sha256").update(bytes).digest("hex");
}

const temporaryRoot = await mkdtemp(join(tmpdir(), "ue-shed-public-packages-"));
try {
	const packageDirectory = join(temporaryRoot, "packages");
	const consumerDirectory = join(temporaryRoot, "consumer");
	await mkdir(packageDirectory);
	await mkdir(consumerDirectory);
	// Packaging does not depend on optimization, and the debug executables are usually built
	// already. `create-release-candidate` packs the release build.
	const packed = await packPublicPackages({ output: packageDirectory, nativeProfile: "debug" });
	assert.deepEqual(
		packed.map((entry) => entry.name),
		PUBLIC_PACKAGES.map((entry) => entry.name),
		"packed package order must match the protected release order"
	);
	for (const entry of packed) {
		assert.equal(entry.manifest.license, "MIT", `${entry.name} must retain MIT metadata`);
	}
	for (const packageName of [
		ENGINE_PACKAGE_NAME,
		CONFIG_EXPLORER_PACKAGE_NAME,
		PROJECT_CUSTODIAN_PACKAGE_NAME,
		NIAGARA_PACKAGE_NAME
	]) {
		const entry = packed.find((candidate) => candidate.name === packageName);
		assert.ok(entry, `the public package graph must contain ${packageName}`);
		assert.ok(entry.manifest.exports?.["."], `${packageName} must export its public root`);
	}
	const wasmEntry = packed.find((entry) => entry.name === WASM_PACKAGE_NAME);
	assert.ok(wasmEntry, "the public package graph must contain the WASM package");
	const wasmFiles = run("tar", ["-tzf", basename(wasmEntry.path)], packageDirectory)
		.split(/\r?\n/u)
		.filter(Boolean);
	assert.ok(
		wasmFiles.some((file) => file.endsWith(".wasm")),
		"the packed WASM package must contain a .wasm artifact"
	);
	assert.ok(
		wasmFiles.some((file) => file.endsWith(".d.ts")),
		"the packed WASM package must contain TypeScript declarations"
	);
	const wasmBuildInfo = JSON.parse(
		run(
			"tar",
			["-xOf", basename(wasmEntry.path), "package/dist/build-info.json"],
			packageDirectory
		)
	);
	assert.equal(wasmBuildInfo.packageVersion, wasmEntry.manifest.version);
	assert.deepEqual(wasmBuildInfo.targets, ["nodejs", "web"]);
	assert.ok(
		wasmBuildInfo.optimizer?.enabled === true || wasmBuildInfo.optimizer?.enabled === false
	);
	assert.equal(Object.prototype.toString.call(wasmBuildInfo.tools?.wasmOpt), "[object String]");
	if (wasmBuildInfo.optimizer.enabled) {
		assert.equal(
			Object.prototype.toString.call(wasmBuildInfo.optimizer.version),
			"[object String]"
		);
		assert.equal(wasmBuildInfo.tools.wasmOpt, wasmBuildInfo.optimizer.version);
	} else {
		assert.equal(wasmBuildInfo.optimizer.status, "disabled");
		assert.equal(
			Object.prototype.toString.call(wasmBuildInfo.optimizer.reason),
			"[object String]"
		);
		assert.match(wasmBuildInfo.tools.wasmOpt, /disabled|no[ -]?opt/iu);
	}
	const wasmPublicationDirectory = join(temporaryRoot, "wasm-publication-pack");
	await mkdir(wasmPublicationDirectory);
	run(
		executable("pnpm"),
		["pack", "--pack-destination", wasmPublicationDirectory],
		join(repositoryRoot, "packages", "uasset-inspection-wasm")
	);
	const wasmPublicationTarballs = (await readdir(wasmPublicationDirectory)).filter((file) =>
		file.endsWith(".tgz")
	);
	assert.equal(
		wasmPublicationTarballs.length,
		1,
		"pnpm must produce one WASM publication tarball"
	);
	const wasmPublicationTarball = wasmPublicationTarballs[0];
	assert.ok(wasmPublicationTarball);
	assert.equal(
		sha256(await readFile(join(wasmPublicationDirectory, wasmPublicationTarball))),
		wasmEntry.sha256,
		"staged WASM release packing must reproduce pnpm publication bytes"
	);
	const gameTextEntry = packed.find((entry) => entry.name === GAME_TEXT_PACKAGE_NAME);
	assert.ok(gameTextEntry, "the public package graph must contain Game Text");
	const gameTextFiles = run("tar", ["-tzf", basename(gameTextEntry.path)], packageDirectory)
		.split(/\r?\n/u)
		.filter(Boolean);
	assert.ok(gameTextFiles.includes("package/ADOPTING.md"));
	assert.ok(gameTextFiles.includes("package/adoption.manifest.json"));
	assert.ok(gameTextFiles.includes("package/dist/native-query.js"));
	assert.ok(gameTextFiles.includes("package/dist/index-query-native.js"));
	for (const name of [
		"search-worker",
		"search-worker-node",
		"search-worker-protocol",
		"query",
		"columnar-query",
		"localization-query"
	])
		assert.equal(
			gameTextFiles.includes(`package/dist/${name}.js`),
			false,
			`obsolete JS query runtime ${name} must not ship`
		);
	assert.equal(
		gameTextFiles.some((name) => name.includes(".test-support.")),
		false
	);
	assert.equal(gameTextFiles.includes("package/dist/quality-worker.js"), false);
	const gameTextAdoption = JSON.parse(
		run(
			"tar",
			["-xOf", basename(gameTextEntry.path), "package/adoption.manifest.json"],
			packageDirectory
		)
	);
	assert.equal(gameTextAdoption.feature, "game-text");
	assert.equal(gameTextAdoption.entrypoints.workspace, "@ue-shed/game-text/workspace");
	assert.equal(gameTextAdoption.release.versionSource, "package.json");
	assert.equal(gameTextAdoption.release.nativeBinaryBundled, false);
	assert.equal(gameTextAdoption.release.uiBundled, false);
	assert.equal(gameTextAdoption.indexing.productionLayer, "GameTextIndexBuilderLive");
	assert.equal(gameTextAdoption.indexing.queryEngine, "rust");
	assert.equal(gameTextAdoption.indexing.queryCapability, "game_text_engine_v1");
	assert.equal(gameTextAdoption.indexing.minimumProtocolMinor, 15);
	assert.equal(gameTextAdoption.indexing.automaticQueryFallback, false);
	assert.equal(gameTextAdoption.indexing.readerCapability, "game_text_index");
	assert.equal(gameTextAdoption.indexing.automaticWriterFallback, false);
	assert.deepEqual(
		gameTextAdoption.packageGraph.peerDependencies,
		gameTextEntry.manifest.peerDependencies
	);
	assert.equal(
		gameTextAdoption.packageGraph.dependencies["@ue-shed/unreal-assets"],
		"package.json#dependencies"
	);
	assert.deepEqual(gameTextAdoption.capabilities.required, [
		"saved-project",
		"saved-asset-reader"
	]);
	assert.ok(gameTextAdoption.capabilities.notRequired.includes("ue-shed-unreal-plugin"));
	const connectionEntry = packed.find((entry) => entry.name === "@ue-shed/unreal-connection");
	assert.ok(connectionEntry, "the public package graph must contain Unreal connectivity");
	const connectionFiles = run("tar", ["-tzf", basename(connectionEntry.path)], packageDirectory)
		.split(/\r?\n/u)
		.filter(Boolean);
	assert.ok(connectionFiles.includes("package/ADOPTING.md"));
	assert.ok(connectionFiles.includes("package/adoption.manifest.json"));
	const connectionAdoption = JSON.parse(
		run(
			"tar",
			["-xOf", basename(connectionEntry.path), "package/adoption.manifest.json"],
			packageDirectory
		)
	);
	assert.equal(connectionAdoption.feature, "unreal-connection");
	assert.equal(connectionAdoption.mode, "existing-host-package");
	assert.equal(connectionAdoption.release.package, connectionEntry.name);
	assert.equal(connectionAdoption.release.versionSource, "package.json");
	assert.equal(connectionAdoption.release.exactVersionRequired, true);
	assert.equal(connectionAdoption.release.nativeBinaryBundled, false);
	assert.equal(connectionAdoption.release.uiBundled, false);
	assert.deepEqual(
		Object.keys(connectionAdoption.packageGraph.dependencies).sort(),
		Object.keys(connectionEntry.manifest.dependencies ?? {}).sort()
	);
	assert.deepEqual(connectionAdoption.packageGraph.peerDependencies, { effect: "^4.0.0" });
	assert.deepEqual(
		connectionEntry.manifest.peerDependencies,
		connectionAdoption.packageGraph.peerDependencies
	);
	assert.equal(
		connectionEntry.manifest.dependencies?.["@ue-shed/protocol"],
		connectionEntry.manifest.version
	);
	assert.ok(connectionAdoption.capabilities.optional.includes("automation.input.v1"));
	assert.ok(connectionAdoption.capabilities.optional.includes("authoring.actor-references.v1"));
	assert.deepEqual(connectionAdoption.conformance.nativeEngineMatrix, ["5.7", "5.8"]);
	const pluginDistributionEntry = packed.find(
		(entry) => entry.name === PLUGIN_DISTRIBUTION_PACKAGE_NAME
	);
	assert.ok(pluginDistributionEntry, "the public package graph must contain plugin distribution");
	const pluginDistributionFiles = run(
		"tar",
		["-tzf", basename(pluginDistributionEntry.path)],
		packageDirectory
	)
		.split(/\r?\n/u)
		.filter(Boolean);
	assert.ok(pluginDistributionFiles.includes("package/ADOPTING.md"));
	assert.ok(pluginDistributionFiles.includes("package/adoption.manifest.json"));
	const pluginDistributionAdoption = JSON.parse(
		run(
			"tar",
			["-xOf", basename(pluginDistributionEntry.path), "package/adoption.manifest.json"],
			packageDirectory
		)
	);
	assert.equal(pluginDistributionAdoption.feature, "plugin-distribution");
	assert.equal(pluginDistributionAdoption.release.versionSource, "package.json");
	assert.equal(pluginDistributionAdoption.release.nativeBinaryBundled, false);
	assert.equal(pluginDistributionAdoption.release.uiBundled, false);
	assert.equal(
		pluginDistributionAdoption.packageGraph.dependencies["@ue-shed/engine"],
		"package.json#dependencies"
	);
	assert.deepEqual(
		pluginDistributionAdoption.packageGraph.peerDependencies,
		pluginDistributionEntry.manifest.peerDependencies
	);
	assert.equal(
		pluginDistributionEntry.manifest.dependencies?.["@ue-shed/engine"],
		pluginDistributionEntry.manifest.version,
		"the packed adoption dependency must stay on the exact synchronized engine version"
	);
	const packageChecksums = await readFile(join(packageDirectory, "SHA256SUMS"), "utf8");
	const checksumRows = packageChecksums
		.trim()
		.split(/\r?\n/u)
		.map((line) => line.trim().split(/\s+/u));
	assert.equal(checksumRows.length, packed.length, "checksum manifest must cover every package");
	for (const [expectedDigest, filename] of checksumRows) {
		const entry = packed.find((candidate) => candidate.filename === filename);
		assert.ok(entry, `checksum manifest contains an unknown package ${filename}`);
		assert.equal(
			sha256(await readFile(entry.path)),
			expectedDigest,
			`checksum mismatch for ${filename}`
		);
		assert.equal(entry.sha256, expectedDigest, `returned digest mismatch for ${filename}`);
	}
	const packagesManifest = JSON.parse(
		await readFile(join(packageDirectory, "packages-manifest.json"), "utf8")
	);
	assert.equal(packagesManifest.schemaVersion, 1);
	assert.deepEqual(
		packagesManifest.packages.map(({ name }: { readonly name: string }) => name),
		PUBLIC_PACKAGES.map(({ name }) => name)
	);
	for (const packageEntry of packagesManifest.packages) {
		const packedEntry = packed.find((entry) => entry.name === packageEntry.name);
		assert.ok(
			packedEntry,
			`packages manifest contains an unknown package ${packageEntry.name}`
		);
		assert.equal(packageEntry.version, packedEntry.manifest.version);
		assert.equal(packageEntry.license, "MIT");
		assert.equal(packageEntry.filename, packedEntry.filename);
		assert.equal(packageEntry.sha256, packedEntry.sha256);
		assert.equal(packageEntry.bytes, packedEntry.bytes);
	}
	const packageLocators = Object.fromEntries(
		packed.map((entry) => [entry.name, `file:${entry.path.replaceAll("\\", "/")}`])
	);
	const dependencyEntries = Object.fromEntries(
		packed
			.filter(
				(entry) =>
					entry.manifest.os === undefined || entry.manifest.os.includes(process.platform)
			)
			.map((entry) => [entry.name, `file:${entry.path.replaceAll("\\", "/")}`])
	);
	await writeFile(
		join(consumerDirectory, "package.json"),
		`${JSON.stringify(
			{
				name: "ue-shed-packed-consumer",
				private: true,
				type: "module",
				dependencies: {
					...dependencyEntries,
					effect: "4.0.0",
					"@effect/opentelemetry": "4.0.0"
				}
			},
			null,
			2
		)}\n`,
		"utf8"
	);
	const overrideLines = Object.entries(packageLocators).map(
		([name, locator]) => `  "${name}": "${locator}"`
	);
	await writeFile(
		join(consumerDirectory, "pnpm-workspace.yaml"),
		`overrides:\n${overrideLines.join("\n")}\n`,
		"utf8"
	);
	// Seed the store with the consumer's resolved graph (catalog ranges can float past the
	// monorepo lockfile), then prove that graph reinstalls offline from store alone.
	run(executable("pnpm"), ["install", "--ignore-scripts"], consumerDirectory);
	await rm(join(consumerDirectory, "node_modules"), { recursive: true, force: true });
	run(
		executable("pnpm"),
		["install", "--offline", "--ignore-scripts", "--frozen-lockfile"],
		consumerDirectory
	);
	const peerConsumer = join(consumerDirectory, "verify-effect-peers.mjs");
	await writeFile(
		peerConsumer,
		[
			'import assert from "node:assert/strict";',
			'import { createRequire } from "node:module";',
			"const app = createRequire(import.meta.url);",
			'const effect = app.resolve("effect");',
			'assert.equal(app("effect/package.json").version, "4.0.0");',
			`const packages = ${JSON.stringify(
				packed
					.filter((entry) => entry.manifest.peerDependencies?.effect)
					.map((entry) => {
						// A package with only focused entry points resolves through its first one.
						const subpaths = Object.keys(entry.manifest.exports ?? {});
						return !subpaths[0]?.startsWith("./")
							? entry.name
							: `${entry.name}${subpaths[0]!.slice(1)}`;
					})
			)};`,
			'for (const name of [...packages, "@effect/opentelemetry"]) {',
			"  const library = createRequire(import.meta.resolve(name));",
			'  assert.equal(library.resolve("effect"), effect, `${name} must share the app Effect`);',
			"}",
			'const observability = createRequire(import.meta.resolve("@ue-shed/observability"));',
			'assert.equal(observability.resolve("@effect/opentelemetry"), app.resolve("@effect/opentelemetry"));',
			'console.log("effect-peers-ok");',
			""
		].join("\n")
	);
	assert.equal(run(process.execPath, [peerConsumer], consumerDirectory), "effect-peers-ok");
	const consumerEnvironment = { ...process.env };
	delete consumerEnvironment.UE_SHED_UASSET_EXECUTABLE;
	const configFixture = join(consumerDirectory, "config-source");
	await cp(
		join(repositoryRoot, "packages", "config-explorer", "fixtures", "config-source"),
		configFixture,
		{
			recursive: true
		}
	);
	const custodianRoot = join(consumerDirectory, "custodian-root");
	await cp(
		join(repositoryRoot, "fixtures", "unreal-427-localization"),
		join(consumerDirectory, "localization-project"),
		{ recursive: true }
	);
	const custodianProject = join(custodianRoot, "PackedFixture");
	const custodianTarget = join(custodianProject, "Intermediate");
	await mkdir(join(custodianProject, "Content"), { recursive: true });
	await mkdir(custodianTarget, { recursive: true });
	await writeFile(
		join(custodianProject, "PackedFixture.uproject"),
		JSON.stringify({ EngineAssociation: "5.7" }),
		"utf8"
	);
	await writeFile(
		join(custodianProject, ".ueclean.json"),
		JSON.stringify({ min_age_days: 0, min_free_gb: 1000000, targets: ["intermediate"] }),
		"utf8"
	);
	await writeFile(join(custodianTarget, "cache.bin"), "before", "utf8");
	const consumerScript = join(consumerDirectory, "verify-map-review.mjs");
	const cameraConsumer = join(consumerDirectory, "verify-camera-authoring.mjs");
	await copyFile(join(repositoryRoot, "examples/camera-authoring/verify.mjs"), cameraConsumer);
	assert.equal(
		run(process.execPath, [cameraConsumer], consumerDirectory, { env: consumerEnvironment }),
		"camera-adoption-ok"
	);
	const mapSourcesConsumer = join(consumerDirectory, "verify-map-tile-sources.mjs");
	await copyFile(
		join(repositoryRoot, "examples/map-tile-sources/verify.mjs"),
		mapSourcesConsumer
	);
	assert.equal(
		run(process.execPath, [mapSourcesConsumer], consumerDirectory, {
			env: consumerEnvironment
		}),
		"map-tile-sources-adoption-ok"
	);
	await writeFile(
		consumerScript,
		`${[
			"import { access } from 'node:fs/promises';",
			"import { resolve } from 'node:path';",
			"import { Effect, Schema } from 'effect';",
			"import * as protocol from '@ue-shed/protocol';",
			"import { ErrorNextStep, ErrorGuidanceFields, ErrorCauseFields } from '@ue-shed/protocol/errors';",
			"if (ErrorNextStep !== protocol.ErrorNextStep || ErrorGuidanceFields !== protocol.ErrorGuidanceFields || ErrorCauseFields !== protocol.ErrorCauseFields) throw new Error('protocol error subpath differs from root');",
			"import * as assets from '@ue-shed/unreal-assets';",
			"import * as observability from '@ue-shed/observability';",
			"import * as connection from '@ue-shed/unreal-connection';",
			"import * as pluginDistribution from '@ue-shed/plugin-distribution';",
			"import * as engine from '@ue-shed/engine';",
			"import * as cameras from '@ue-shed/cameras';",
			"import { makeWorldPreparation, withPreparedWorld } from '@ue-shed/world';",
			"import { WorldRequest } from '@ue-shed/world/browser';",
			"if (typeof withPreparedWorld !== 'function') throw new Error('bad world scope export');",
			"const worldClient = makeWorldPreparation({ request: () => Effect.succeed({ schemaVersion: 1, producerKind: 'unreal_editor', capabilities: [] }) }, 'http://fixture');",
			"const unavailableWorld = await Effect.runPromise(worldClient.describe.pipe(Effect.result));",
			"if (unavailableWorld._tag !== 'Failure' || unavailableWorld.failure.code !== 'capability_unavailable') throw new Error('world capability negotiation failed');",
			"Schema.decodeUnknownSync(WorldRequest)({ contract: { name: 'ue-shed-world-preparation', version: { major: 1, minor: 0 } }, action: 'describe' });",
			"import { makeSceneOverrides, withSceneOverrides } from '@ue-shed/scene';",
			"import { SceneRequest } from '@ue-shed/scene/browser';",
			"if (typeof withSceneOverrides !== 'function') throw new Error('bad scene scope export');",
			"const sceneClient = makeSceneOverrides({ request: () => Effect.succeed({ schemaVersion: 1, producerKind: 'unreal_editor', capabilities: [] }) }, 'http://fixture');",
			"const unavailableScene = await Effect.runPromise(sceneClient.describe().pipe(Effect.result));",
			"if (unavailableScene._tag !== 'Failure' || unavailableScene.failure.code !== 'capability_unavailable') throw new Error('scene capability negotiation failed');",
			"Schema.decodeUnknownSync(SceneRequest)({ contract: { name: 'ue-shed-scene-overrides', version: { major: 1, minor: 0 } }, action: 'describe' });",
			"import * as reviewContracts from '@ue-shed/cameras/review-contracts';",
			"import * as observatory from '@ue-shed/observatory';",
			"import * as presentation from '@ue-shed/observatory/presentation';",
			"import { NiagaraPreview, runNiagaraPreview } from '@ue-shed/niagara';",
			"import { NiagaraPreviewRunManifest } from '@ue-shed/niagara/browser';",
			"import { ConfigExplorer, ConfigExplorerNodeLive, ConfigFamily, ConfigKey, ConfigPlatform, ConfigSection } from '@ue-shed/config-explorer';",
			"import { ConfigExplanation } from '@ue-shed/config-explorer/browser';",
			"import { LocalizationEvidence, LocalizationEvidenceNodeLive } from '@ue-shed/localization';",
			"import { LocalizationTargetEvidence, LocalizationChangeSet, decodeLocalizationChangeSet, parsePO, serializePO, planLocalizationOperation, LocalizationOperationPlan, availableLocalizationOperations } from '@ue-shed/localization/browser';",
			"import { joinLocalizationTarget, localizationProgressReport, LocalizationProgressReport, createLocalizationBaseline, decodeLocalizationBaselineJson, diffLocalizationBaselines } from '@ue-shed/game-text/corpus';",
			"import { enabledLocalizationChecks } from '@ue-shed/game-text/checks';",
			"import { decodeGameTextRuleDocumentJson } from '@ue-shed/game-text/rules';",
			"import { TextCorpus } from '@ue-shed/game-text/schema';",
			"import { TEXT_AUDIENCE_LABELS } from '@ue-shed/game-text/labels';",
			"if (TEXT_AUDIENCE_LABELS === undefined) throw new Error('bad game-text labels export');",
			"import { Custodian, CustodianNodeLive } from '@ue-shed/project-custodian';",
			"import { CustodianReceipt } from '@ue-shed/project-custodian/browser';",
			"if (protocol.CURRENT_PROTOCOL_VERSION.major !== 0) throw new Error('bad protocol');",
			"if (typeof assets.decodeSavedAssetInspection !== 'function') {",
			"  throw new Error('bad assets export');",
			"}",
			"if (typeof connection.RemoteControlClient !== 'function') {",
			"  throw new Error('bad unreal-connection export');",
			"}",
			"for (const name of ['connectUnrealAuthoring', 'findUnrealActorsReferencingRow', 'connectUnrealAutomation']) {",
			"  if (typeof connection[name] !== 'function') throw new Error('bad connection export ' + name);",
			"}",
			"if (protocol.AUTHORING_SNAPSHOT_CONTRACT_VERSION.minor !== 4) throw new Error('old snapshot property name contract');",
			"Schema.decodeUnknownSync(protocol.AutomationPlayersRequest)({ contract: { name: 'unreal-automation-players', version: { major: 1, minor: 0 } }, worldObjectPath: '/Game/Fixture/L_World.L_World' });",
			"Schema.decodeUnknownSync(protocol.AutomationInputRequest)({ contract: { name: 'unreal-automation-input', version: { major: 1, minor: 0 } }, worldObjectPath: '/Game/Fixture/L_World.L_World', playerControllerObjectPath: '/Game/Fixture/L_World.L_World:PersistentLevel.PlayerController_0', actionObjectPath: '/Game/Fixture/Input/IA_Move.IA_Move', value: { kind: 'axis2d', x: 1, y: 0 } });",
			"Schema.decodeUnknownSync(protocol.AutomationCsvRequest)({ contract: { name: 'unreal-automation-csv', version: { major: 1, minor: 0 } }, command: 'status' });",
			"Schema.decodeUnknownSync(protocol.AuthoringActorReferencesRequest)({ contract: { name: 'unreal-authoring-actor-references', version: { major: 1, minor: 0 } }, worldObjectPath: '/Game/Fixture/L_World.L_World', tableObjectPath: '/Game/Fixture/DT_Items.DT_Items', rowName: 'Item', maxActors: 100, maxResults: 10 });",
			"for (const name of ['PluginDistribution', 'PluginReleaseSource', 'PluginStore', 'pluginDistributionLayer', 'pluginStoreLayer', 'localPluginReleaseSourceLayer', 'httpPluginReleaseSourceLayer']) {",
			"  if (typeof pluginDistribution[name] !== 'function') throw new Error('bad plugin-distribution export ' + name);",
			"}",
			"for (const name of ['UnrealProjectLauncher', 'EditorConnection', 'EditorPlaySession', 'EditorWorldControl']) {",
			"  if (typeof engine[name] !== 'function') throw new Error('bad engine export ' + name);",
			"}",
			"const launchArgs = engine.unrealProjectLaunchArguments({",
			"  mode: { kind: 'normal' },",
			"  projectDescriptor: './PackedFixture.uproject'",
			"});",
			"if (launchArgs.length !== 1 || !launchArgs[0].endsWith('PackedFixture.uproject')) {",
			"  throw new Error('bad engine launch arguments');",
			"}",
			"if (typeof cameras.decodeReviewSet !== 'function') {",
			"  throw new Error('bad cameras decodeReviewSet');",
			"}",
			"if (typeof cameras.ReviewCapture !== 'function') {",
			"  throw new Error('bad cameras ReviewCapture');",
			"}",
			"for (const name of ['makeCameraAuthoringStore', 'makeCameraAuthoringBridge', 'attachArrangementCamera', 'synchronizeArrangementCamera', 'resolveArrangementCamera', 'makeCameraAuthoringPanelSession', 'proposeCameraLayout', 'exportCameraArrangementRecipe', 'importCameraArrangementRecipe', 'mapCaptureVisibilityVariants']) {",
			"  if (typeof cameras[name] !== 'function') throw new Error('bad camera authoring export ' + name);",
			"}",
			"if (typeof NiagaraPreview !== 'function' || typeof runNiagaraPreview !== 'function') {",
			"  throw new Error('bad Niagara service exports');",
			"}",
			"if (Schema.decodeUnknownOption(NiagaraPreviewRunManifest)({})._tag !== 'None') {",
			"  throw new Error('bad Niagara browser manifest schema');",
			"}",
			"if (reviewContracts.MapReviewResult === undefined) {",
			"  throw new Error('bad review-contracts MapReviewResult');",
			"}",
			"if (typeof observability.aggregateHealth !== 'function') {",
			"  throw new Error('bad observability aggregateHealth');",
			"}",
			"if (typeof observatory.ActorStreamDecoder !== 'function' || typeof presentation.applyTransformBatch !== 'function') {",
			"  throw new Error('bad observatory exports');",
			"}",
			"const reviewSet = await Effect.runPromise(cameras.decodeReviewSet({",
			"  captureProfiles: [{",
			"    id: 'fixture-hd',",
			"    imageFormat: 'png',",
			"    renderProfile: 'full_fidelity',",
			"    resolution: { height: 720, width: 1280 },",
			"    variantPolicy: 'pure_only'",
			"  }],",
			"  contract: { name: 'ue-shed-review-set', version: { major: 1, minor: 0 } },",
			"  displayName: 'Offline Consumer',",
			"  id: 'set-offline-consumer',",
			"  project: { id: 'offline-consumer', mapPath: '/Game/Maps/Demo.Demo' },",
			"  views: []",
			"}));",
			"if (reviewSet.id !== 'set-offline-consumer') throw new Error('review set decode failed');",
			"await Effect.runPromise(",
			"  Schema.decodeUnknownEffect(reviewContracts.MapReviewResult)({ status: 'not_configured' })",
			");",
			"const health = observability.aggregateHealth(observability.defaultHealthInput);",
			"if (health.status !== 'healthy') throw new Error('health aggregation failed');",
			"const explanation = await Effect.runPromise(",
			"  Effect.flatMap(ConfigExplorer, (explorer) => explorer.explain({",
			"    project: resolve('./config-source'),",
			"    engineRoot: resolve('./config-source'),",
			"    platform: ConfigPlatform.make('PlatformA'),",
			"    family: ConfigFamily.make('Game'),",
			"    section: ConfigSection.make('Fixture.Settings'),",
			"    key: ConfigKey.make('Entries')",
			"  })).pipe(Effect.provide(ConfigExplorerNodeLive))",
			");",
			"await Effect.runPromise(Schema.decodeUnknownEffect(ConfigExplanation)(explanation));",
			"if (explanation.status !== 'complete' || explanation.effectiveValue?.values?.[0] !== 'PlatformA') {",
			"  throw new Error('packed Config Explorer journey failed');",
			"}",
			"await Effect.runPromise(",
			"  Effect.gen(function* () {",
			"    const reader = yield* LocalizationEvidence;",
			"    const projectRoot = resolve('./localization-project');",
			"    const discovery = yield* reader.targets({ projectRoot });",
			"    const target = discovery.targets[0];",
			"    if (!target) throw new Error('packed localization target missing');",
			"    const operationPlan = planLocalizationOperation({ target, operation: 'gather', engine: '4.27', projectDescriptor: resolve(projectRoot, 'UEShedLocalization427.uproject'), logPath: resolve('./private-log/Commandlet.log') });",
			"    yield* Schema.decodeUnknownEffect(LocalizationOperationPlan)(operationPlan);",
			"    if (!operationPlan.wholeRecipe || operationPlan.files.length !== 13 || availableLocalizationOperations(target).includes('sync')) throw new Error('packed localization operation plan failed');",
			"    if (!target || target.source !== 'config_only' || target.nativeCulture !== 'en') throw new Error('packed localization discovery failed');",
			"    const evidence = yield* reader.read({ projectRoot, target });",
			"    yield* Schema.decodeUnknownEffect(LocalizationTargetEvidence)(evidence);",
			"    if (evidence.manifest.status !== 'read' || evidence.manifest.value.entries.length !== 3) throw new Error('packed localization manifest failed');",
			"    if (evidence.cultures.length !== 3 || evidence.cultures.some(c => c.archive.status !== 'read' || c.po.status !== 'read')) throw new Error('packed localization cultures failed');",
			"    const corpus = Schema.decodeUnknownSync(TextCorpus)({ schemaVersion: 1, status: 'complete', units: [], diagnostics: [], packageCoverage: [], coverage: { discoveredPackages: 0, inspectedPackages: 0, partialPackages: 0, failedPackages: 0, textUnits: 0, textOccurrences: 0, resolvedOccurrences: 0, unresolvedOccurrences: 0, unsupportedTextProperties: 0 } });",
			"    const joined = joinLocalizationTarget(corpus, evidence, target);",
			"    // Findings come from the native engine; the checks entry still lists what a rules file runs.",
			"    const rules = yield* decodeGameTextRuleDocumentJson(JSON.stringify({ schemaVersion: 1, roles: [{ id: 'menu', scopes: [{ matchers: [{ kind: 'location_kind', value: 'string_table_entry' }] }] }], rules: [{ kind: 'whitespace' }, { kind: 'localization_character_budget', id: 'menu.translation', role: 'menu', cultures: { de: 12 }, recovery: 'Shorten this translation.' }] }));",
			"    const enabled = enabledLocalizationChecks(joined, evidence, {}, rules);",
			"    if (enabled.length !== 1 || enabled[0] !== 'whitespace') throw new Error('packed localization rules failed: ' + enabled.join(','));",
			"    const baseline = createLocalizationBaseline(corpus, evidence, '2026-10-07T00:00:00Z');",
			"    const baselineRoundTrip = decodeLocalizationBaselineJson(JSON.stringify(baseline));",
			"    if (baselineRoundTrip._tag !== 'Success' || diffLocalizationBaselines(baseline, baselineRoundTrip.success).changedCounts.lines !== 0) throw new Error('packed localization baseline failed');",
			"    const progress = localizationProgressReport(corpus, joined, evidence, baseline);",
			"    yield* Schema.decodeUnknownEffect(LocalizationProgressReport)(progress);",
			"    if (progress.cultures.some(culture => culture.total.sourceWords !== 9 || culture.reviewed !== 'not_tracked' || culture.baselineDelta?.addedCounts.lines !== 0)) throw new Error('packed localization report failed');",
			"    const changeSet = Schema.decodeUnknownSync(LocalizationChangeSet)({ schemaVersion: 1, provenance: { producer: 'packed-consumer', files: [] }, changes: [] });",
			"    const changes = decodeLocalizationChangeSet(Schema.encodeSync(Schema.fromJsonString(LocalizationChangeSet))(changeSet));",
			"    if (changes._tag !== 'Success') throw new Error('packed localization change sets failed');",
			'    const bytes = new TextEncoder().encode(\'msgctxt "NS,Key"\\r\\nmsgid "Source"\\r\\nmsgstr "Translation"\');',
			"    const po = parsePO(bytes);",
			"    if (po._tag !== 'Success' || !Buffer.from(serializePO(po.success)).equals(Buffer.from(bytes))) throw new Error('packed localization browser round trip failed');",
			"  }).pipe(Effect.provide(LocalizationEvidenceNodeLive))",
			");",
			"const custodian = await Effect.runPromise(",
			"  Effect.gen(function* () {",
			"    const service = yield* Custodian;",
			"    const root = resolve('./custodian-root');",
			"    const report = yield* service.scan({ root, ignorePressure: true });",
			"    const target = report.projects[0]?.targets.find((item) => item.relativePath === 'Intermediate');",
			"    if (target === undefined) throw new Error('packed Custodian scan found no Intermediate target');",
			"    const proposal = yield* service.prepare({",
			"      root,",
			"      ignorePressure: true,",
			"      mode: 'trash',",
			"      proposalDirectory: resolve('./custodian-proposals'),",
			"      targetIds: [target.id]",
			"    });",
			"    return yield* service.execute({",
			"      proposalPath: proposal.proposalPath,",
			"      approvalPhrase: `${proposal.approvalPhrase}-not-approved`",
			"    });",
			"  }).pipe(Effect.provide(CustodianNodeLive))",
			");",
			"await Effect.runPromise(Schema.decodeUnknownEffect(CustodianReceipt)(custodian));",
			"if (custodian.status !== 'refused' || custodian.refusal?.code !== 'approval_mismatch') {",
			"  throw new Error('packed Custodian did not refuse unapproved cleanup');",
			"}",
			"await access(resolve('./custodian-root/PackedFixture/Intermediate/cache.bin'));",
			"const bytes = observatory.encodeActorStreamPacket({",
			"  catalogRevision: 1n,",
			"  records: [{ flags: 0, location: { x: 1, y: 2, z: 3 }, rotation: { pitch: 0, roll: 0, yaw: 0 }, streamIndex: 0 }],",
			"  sequence: 1n,",
			"  sessionId: '00112233445566778899aabbccddeeff'",
			"});",
			"const packets = new observatory.ActorStreamDecoder().push(bytes).packets;",
			"if (packets.length !== 1 || packets[0].records.length !== 1) throw new Error('observatory decode failed');",
			"console.log('public-suite-offline-ok');"
		].join("\n")}\n`,
		"utf8"
	);
	const mapReviewStatus = run(process.execPath, [consumerScript], consumerDirectory, {
		env: consumerEnvironment
	});
	if (mapReviewStatus !== "public-suite-offline-ok") {
		throw new Error(
			`Public suite offline consumer returned ${JSON.stringify(mapReviewStatus)}.`
		);
	}
	let nativeEvidence: string;
	if (process.platform === "win32") {
		const version = run(
			executable("pnpm"),
			["exec", "uasset", "--version"],
			consumerDirectory,
			{
				env: consumerEnvironment
			}
		);
		const uassetVersion = packed.find((entry) => entry.name === "@ue-shed/uasset")?.manifest
			.version;
		if (version !== `uasset ${uassetVersion}`) {
			throw new Error(`Packed CLI returned ${JSON.stringify(version)}.`);
		}
		nativeEvidence = version;
		const fixtureDirectory = join(consumerDirectory, "fixture");
		await mkdir(fixtureDirectory);
		const fixturePath = join(fixtureDirectory, "DT_Scalars.uasset");
		await copyFile(
			join(
				repositoryRoot,
				"fixtures",
				"unreal-project",
				"Content",
				"Fixture",
				"Authoring",
				"DT_Scalars.uasset"
			),
			fixturePath
		);
		const inspectionRaw = run(
			executable("pnpm"),
			["exec", "uasset", "inspect", fixturePath, "--format", "json"],
			consumerDirectory,
			{ env: consumerEnvironment }
		);
		const inspection = JSON.parse(inspectionRaw);
		if (inspection.schema_version !== 8 || inspection.assets?.[0]?.kind !== "DataTable") {
			throw new Error("Packed CLI did not produce the stable DataTable inspection contract.");
		}
		const gameTextProject = join(consumerDirectory, "game-text-project");
		const gameTextContent = join(gameTextProject, "Content", "Fixture", "Text");
		await mkdir(dirname(gameTextContent), { recursive: true });
		await cp(
			join(repositoryRoot, "fixtures", "unreal-project", "Content", "Fixture", "Text"),
			gameTextContent,
			{ recursive: true }
		);
		const gameTextConsumerScript = join(consumerDirectory, "verify-game-text.mjs");
		await writeFile(
			gameTextConsumerScript,
			`${[
				"import { resolve } from 'node:path';",
				"import { Effect, Layer } from 'effect';",
				"import { resolveUassetExecutable } from '@ue-shed/uasset';",
				"import { assetReaderLayer } from '@ue-shed/unreal-assets';",
				"import { LocalizationEvidence, LocalizationEvidenceNodeLive } from '@ue-shed/localization';",
				"import { scanTextCorpus, GameTextIndexSteps, gameTextIndexStepsLayer, gameTextIndexSourceNodeLayer, GameTextIndexBuilderLive, nativeIndexBuilderLayer, gameTextActionsRequest } from '@ue-shed/game-text/index';",
				"import { makeGameTextWorkspace, makeGameTextOperations, GameTextWorkspaceHostFailure } from '@ue-shed/game-text/workspace';",
				"import { GameTextOperationRequest } from '@ue-shed/game-text/schema';",
				"if (!GameTextOperationRequest) throw new Error('packed operation schema is missing');",
				"if (typeof makeGameTextOperations !== 'function') throw new Error('packed operations entry is missing');",
				"if (!Layer.isLayer(nativeIndexBuilderLayer({ executable: resolveUassetExecutable() }))) throw new Error('packed native builder entry is missing');",
				"const actionRequest = gameTextActionsRequest({ mode: 'dry_run', actions: [{ id: 'text', place: { packageFile: 'Content/Notes.uasset', objectPath: '/Game/Notes.Notes', propertyPath: 'Title' }, expected: { namespace: '', key: 'k', source: 'Notes' }, edit: { kind: 'regenerate_key' } }] });",
				"if (actionRequest.actions[0].place.packageFile !== 'Content/Notes.uasset') throw new Error('packed actions entry lost file provenance');",
				"const corpus = await Effect.runPromise(",
				"  scanTextCorpus({ projectRoot: resolve('./game-text-project') }).pipe(",
				"    Effect.provide(assetReaderLayer({ executable: resolveUassetExecutable() }))",
				"  )",
				");",
				"if (corpus.coverage.discoveredPackages !== 3 || corpus.coverage.textUnits < 1) {",
				"  throw new Error('packed Game Text scan did not account for the fixture');",
				"}",
				"const cache = resolve('./game-text-index-cache');",
				"await Effect.runPromise(Effect.scoped(Effect.gen(function* () {",
				"  const steps = yield* GameTextIndexSteps;",
				"  const project = yield* steps.refreshProject({ projectRoot: resolve('./game-text-project') });",
				"  const imported = yield* steps.importTarget(project);",
				"  const built = yield* steps.buildTarget(project, imported);",
				// Any native join format; the version moves with the joined layout.
				"  if (!/^joined-native-v\\d+:/u.test(built.join.key)) throw new Error('packed production builder is not native');",
				"  const model = yield* steps.openTarget(built);",
				"  const indexedPage = yield* model.search({ capability: 'all', pageSize: 50, query: '' });",
				"  const nativeSummary = model.summary;",
				"  if (nativeSummary.coverage.textUnits !== corpus.coverage.textUnits) throw new Error('packed native summary lost coverage');",
				"  const nativeFocus = yield* model.query.focus({ id: indexedPage.units[0].id, pageSize: 50 });",
				"  if (indexedPage.total < 1 || !nativeFocus || nativeFocus.totalOccurrences < 1) {",
				"    throw new Error('packed Game Text native queries lost saved-package evidence');",
				"  }",
				"  const projectRoot = resolve('./game-text-project');",
				"  const ready = { status: 'ready', project: { projectRoot, generation: 1 } };",
				"  const cancelled = () => Effect.succeed({ status: 'cancelled' });",
				"  const unavailable = () => new GameTextWorkspaceHostFailure({ message: 'No file selected.', recovery: 'Choose a file.', retrySafe: false, nextStep: 'fix_input' });",
				"  const workspace = yield* makeGameTextWorkspace({",
				"    project: { current: Effect.succeed(ready), refresh: Effect.succeed(ready), candidates: Effect.succeed({ generation: 1, summary: { projectRoot } }), progress: Effect.succeed({ completed: 0, total: 0, phase: 'idle' }) },",
				"    files: { chooseFile: cancelled, chooseSaveFile: cancelled, readFile: unavailable, readFileWithin: unavailable, writeFile: unavailable }",
				"  });",
				"  const refreshed = yield* workspace.configuredRefresh({});",
				"  const searched = yield* workspace.search({ capability: 'all', pageSize: 50, query: '' });",
				"  if (refreshed.status !== 'completed' || searched.status !== 'ready' || searched.page.total !== indexedPage.total) throw new Error('packed workspace scan/search differs from oracle');",
				"  const focused = yield* workspace.focus({ id: searched.page.units[0].id, pageSize: 50 });",
				"  if (focused.status !== 'found' || focused.focus.totalOccurrences < 1) throw new Error('packed workspace lost focus evidence');",
				"  const locRoot = resolve('./localization-project');",
				"  const discovery = yield* (yield* LocalizationEvidence).discover({ projectRoot: locRoot });",
				"  const target = discovery.targets[0];",
				"  if (!target) throw new Error('packed localization target missing');",
				"  const locProject = yield* steps.refreshProject({ projectRoot: locRoot });",
				"  const locImport = yield* steps.importTarget(locProject, { targetName: target.name });",
				"  const locModel = yield* steps.openTarget(yield* steps.buildTarget(locProject, locImport));",
				"  const localized = yield* locModel.query.search({ query: '', capability: 'all', pageSize: 50, localization: { target: target.name } });",
				"  if (localized.total !== 3 || localized.localization.lines.some(line => line.cultures.some(mark => mark.state !== 'gathered_only'))) throw new Error('packed native localization query differs from evidence');",
				"})).pipe(Effect.provide(gameTextIndexStepsLayer(cache).pipe(",
				"  Layer.provide(gameTextIndexSourceNodeLayer(cache)),",
				"  Layer.provide(GameTextIndexBuilderLive),",
				"  Layer.provideMerge(LocalizationEvidenceNodeLive),",
				"  Layer.provide(assetReaderLayer({ executable: resolveUassetExecutable() }))",
				"))));",
				"console.log('game-text-packed-ok');"
			].join("\n")}\n`,
			"utf8"
		);
		const gameTextStatus = run(process.execPath, [gameTextConsumerScript], consumerDirectory, {
			env: consumerEnvironment
		});
		if (gameTextStatus !== "game-text-packed-ok") {
			throw new Error(
				`Game Text packed consumer returned ${JSON.stringify(gameTextStatus)}.`
			);
		}
	} else {
		const unsupportedPlatformScript = join(consumerDirectory, "verify-uasset-platform.mjs");
		await writeFile(
			unsupportedPlatformScript,
			`${[
				"import { platformPackageName } from '@ue-shed/uasset';",
				"try {",
				"  platformPackageName();",
				"  throw new Error('unsupported host unexpectedly resolved a native package');",
				"} catch (cause) {",
				"  if (cause?.code !== 'UE_SHED_UASSET_UNSUPPORTED_PLATFORM') throw cause;",
				"}",
				"console.log('uasset-platform-guard-ok');"
			].join("\n")}\n`,
			"utf8"
		);
		const platformStatus = run(
			process.execPath,
			[unsupportedPlatformScript],
			consumerDirectory,
			{ env: consumerEnvironment }
		);
		if (platformStatus !== "uasset-platform-guard-ok") {
			throw new Error(
				`Packed uasset platform guard returned ${JSON.stringify(platformStatus)}.`
			);
		}
		nativeEvidence = platformStatus;
	}
	const mapHistoryConsumerScript = join(consumerDirectory, "verify-map-history.mjs");
	await writeFile(
		mapHistoryConsumerScript,
		`${[
			"import * as mapHistory from '@ue-shed/map-history';",
			"import { MapHistoryQuery } from '@ue-shed/map-history/contract';",
			"import { mapHistoryPlaybackFrameAt } from '@ue-shed/map-history/playback';",
			"import { diffSavedWorldSnapshots } from '@ue-shed/map-history/diff';",
			"if (typeof diffSavedWorldSnapshots !== 'function') throw new Error('missing Map History diff');",
			"if (typeof mapHistory.readPerforceMapHistory !== 'function') throw new Error('missing Map History service');",
			"if (MapHistoryQuery === undefined) throw new Error('missing Map History contract');",
			"const frame = mapHistoryPlaybackFrameAt({",
			"  history: {",
			"    baseline: { status: 'map_not_yet_created' },",
			"    completeness: 'complete',",
			"    diagnostics: [],",
			"    mapDepotPath: '//fixture/Content/Maps/World.umap',",
			"    query: {",
			"      limits: { maxChangelists: 1, maxFilesPerChangelist: 1, maxMaterializedBytes: 1, maxMaterializedFiles: 1 },",
			"      mapPath: 'Content/Maps/World.umap',",
			"      projectRoot: '.',",
			"      range: { since: '2026-01-01T00:00:00.000Z', until: '2026-01-02T00:00:00.000Z' }",
			"    },",
			"    revisions: [],",
			"    schemaVersion: 1",
			"  },",
			"  revisionIndex: undefined",
			"});",
			"if (frame.kind !== 'range_start' || frame.actors.length !== 0) throw new Error('Map History playback failed');",
			"console.log('world-log-packed-ok');"
		].join("\n")}\n`,
		"utf8"
	);
	const mapHistoryStatus = run(process.execPath, [mapHistoryConsumerScript], consumerDirectory, {
		env: consumerEnvironment
	});
	if (mapHistoryStatus !== "world-log-packed-ok") {
		throw new Error(
			`${MAP_HISTORY_PACKAGE_NAME} packed consumer returned ${JSON.stringify(mapHistoryStatus)}.`
		);
	}
	const wasmConsumerScript = join(consumerDirectory, "verify-wasm.mjs");
	await mkdir(join(consumerDirectory, "fixture"), { recursive: true });
	await copyFile(
		join(
			repositoryRoot,
			"fixtures/unreal-project/Content/Fixture/Blueprints/BP_ReviewFixture.uasset"
		),
		join(consumerDirectory, "fixture/BP_ReviewFixture.uasset")
	);
	await writeFile(
		wasmConsumerScript,
		`${[
			"import { readFile } from 'node:fs/promises';",
			"import * as imported from '@ue-shed/uasset-inspection-wasm';",
			"import { Schema } from 'effect';",
			"import * as blueprints from '@ue-shed/blueprints';",
			"const api = { ...imported };",
			"if (imported.default && typeof imported.default === 'object') Object.assign(api, imported.default);",
			"if (typeof api.initialize === 'function') await api.initialize();",
			"if (typeof api.init === 'function') await api.init();",
			"if (typeof api.inspect !== 'function' && typeof imported.default === 'function') {",
			"  const initialized = await imported.default();",
			"  if (initialized && typeof initialized === 'object') Object.assign(api, initialized);",
			"}",
			"const extractText = api.extractText ?? api.extract_text;",
			"const extractTextures = api.extractTextures ?? api.extract_textures;",
			"for (const [name, value] of [['inspect', api.inspect], ['version', api.version], ['extractText', extractText], ['extractTextures', extractTextures]]) {",
			"  if (typeof value !== 'function') throw new Error(`missing WASM export ${name}`);",
			"}",
			"const bytes = new Uint8Array(await readFile('./fixture/DT_Scalars.uasset'));",
			"const path = 'fixture/DT_Scalars.uasset';",
			"const decode = async (fn, input = bytes) => {",
			"  const output = await fn(path, input);",
			"  return typeof output === 'string' ? JSON.parse(output) : output;",
			"};",
			"const version = String(await api.version()).replace(/^uasset\\s+/u, '');",
			`if (version !== '${wasmEntry.manifest.version}') throw new Error('unexpected WASM version ' + version);`,
			"const inspection = await decode(api.inspect);",
			"if (inspection.schema_version !== 8 || inspection.assets?.[0]?.kind !== 'DataTable') throw new Error('WASM inspection contract failed');",
			"const repeated = await decode(api.inspect);",
			"if (JSON.stringify(repeated) !== JSON.stringify(inspection)) throw new Error('WASM repeated call changed output');",
			"const text = await decode(extractText);",
			"if (text.schema_version !== 1) throw new Error('WASM text projection contract failed');",
			"const textures = await decode(extractTextures);",
			"if (textures.schema_version !== 1) throw new Error('WASM texture projection contract failed');",
			"const malformed = new Uint8Array([0, 1, 2, 3]);",
			"const malformedInspection = await decode(api.inspect, malformed);",
			"if (malformedInspection.schema_version !== 8 || malformedInspection.status !== 'error') throw new Error('WASM malformed-input contract failed');",
			"const blueprintBytes = new Uint8Array(await readFile('./fixture/BP_ReviewFixture.uasset'));",
			"const blueprintResult = api.extractBlueprints('fixture/BP_ReviewFixture.uasset', blueprintBytes);",
			"if (blueprintResult.status === 'error') throw new Error(blueprintResult.message);",
			"const blueprint = Schema.decodeUnknownSync(blueprints.BlueprintGraphProjection)(blueprintResult.blueprints[0]);",
			"const found = blueprints.searchBlueprint({ blueprint, query: 'Saved review fixture' });",
			"if (!found.hits.some(hit => hit.kind === 'node' && hit.label === 'EdGraphNode_Comment')) throw new Error('packed Blueprint search failed');",
			"for (const graph of blueprint.graphs) {",
			"  const index = blueprints.indexBlueprintGraph(graph);",
			"  const layout = blueprints.layoutBlueprintGraph(graph);",
			"  if (index.issues.length || layout.nodes.size !== graph.nodes.length) throw new Error('packed Blueprint indexing failed');",
			"  for (const link of graph.links) {",
			"    if (!blueprints.findBlueprintPin(index, link.from) || !blueprints.blueprintLinkPath(layout, link)) throw new Error('packed Blueprint link failed');",
			"  }",
			"}",
			"console.log('wasm-offline-ok');"
		].join("\n")}\n`,
		"utf8"
	);
	const wasmStatus = run(process.execPath, [wasmConsumerScript], consumerDirectory, {
		env: consumerEnvironment
	});
	if (wasmStatus !== "wasm-offline-ok") {
		throw new Error(`WASM offline consumer returned ${JSON.stringify(wasmStatus)}.`);
	}
	const lockfile = await readFile(join(consumerDirectory, "pnpm-lock.yaml"), "utf8");
	for (const entry of packed) {
		if (!lockfile.includes(entry.filename)) {
			throw new Error(`Consumer lockfile does not resolve ${entry.name} from its tarball.`);
		}
	}
	console.log(
		`Public package conformance passed: ${packed.length} tarballs, clean offline consumer, ${nativeEvidence}.`
	);
} finally {
	await rm(temporaryRoot, { recursive: true, force: true });
}
