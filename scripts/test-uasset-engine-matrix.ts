import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
	closeSync,
	cpSync,
	existsSync,
	mkdirSync,
	mkdtempSync,
	openSync,
	readFileSync,
	rmSync,
	writeFileSync
} from "node:fs";
import { basename, join, resolve } from "node:path";
import { isJsonObject, isJsonString, parseJsonObject } from "./json.ts";
import { localizationFixtureSteps } from "./localization-fixture-steps.ts";
import {
	assertLocalizationIntent,
	canonicalLocalizationEvidence
} from "./localization-fixture-evidence.ts";
import { ensureUassetExecutable } from "./native-tools.ts";
import { findUnrealEngine } from "./unreal-engines.ts";
import {
	repositoryRoot,
	unrealEngineTools,
	unrealEngineVersion,
	localDerivedDataCacheArguments
} from "./unreal-plugin-host.ts";
import { stageSpans } from "./gate-trace.ts";
import { traceProcess } from "./process-trace.ts";

// Require both engines before starting work. The ordinary fixture command remains the
// committed 5.7 baseline; this lane generates disposable assets for each engine.
const engines: { readonly version: string; readonly root: string }[] = [];
for (const version of ["5.7", "5.8"]) {
	const variable = `UE_SHED_UNREAL_${version.replace(".", "")}_ROOT`;
	const shared = process.env.UE_SHED_UNREAL_ENGINE_ROOT;
	const configured =
		process.env[variable] ??
		(shared !== undefined && unrealEngineVersion(shared)?.label === version
			? shared
			: await findUnrealEngine([version]));
	if (!configured || unrealEngineVersion(configured)?.label !== version) {
		throw new Error(
			`Could not discover Unreal ${version}. Install it or set ${variable} to its root.`
		);
	}
	engines.push({ version, root: resolve(configured) });
}

const outputParent = resolve(
	process.env.UE_SHED_UASSET_ENGINE_MATRIX_OUTPUT_ROOT ?? join(repositoryRoot, "out")
);
mkdirSync(outputParent, { recursive: true });
const output = mkdtempSync(join(outputParent, "uasset-engine-matrix-"));
process.stdout.write(`UAsset engine matrix evidence: ${output}\n`);

function run(
	log: string,
	command: string,
	args: readonly string[],
	env: NodeJS.ProcessEnv = process.env
) {
	process.stdout.write(`Running ${basename(log)}\n`);
	const batch = /\.(bat|cmd)$/iu.test(command);
	const executable = batch
		? [command, ...args].map((arg) => `"${arg.replaceAll('"', '""')}"`).join(" ")
		: command;
	const descriptor = openSync(log, "w");
	try {
		const result = traceProcess(command, args, () =>
			spawnSync(executable, batch ? [] : args, {
				cwd: repositoryRoot,
				env,
				shell: batch,
				stdio: ["ignore", descriptor, descriptor],
				windowsHide: true,
				timeout: 900_000
			})
		);
		if (result.error) throw result.error;
		if (result.status !== 0) {
			throw new Error(`${basename(command)} failed (${result.status}); see ${log}`);
		}
	} finally {
		closeSync(descriptor);
	}
}

// Each engine is a span and each of its phases a span inside it.
const engineStages = stageSpans();
const phases = stageSpans();
engineStages.start("matrix prerequisites");
const packageManager =
	process.env.npm_execpath ?? (process.platform === "win32" ? "pnpm.cmd" : "pnpm");
const packageManagerIsScript = /\.(?:c|m)?js$/iu.test(packageManager);
// In dependency order: the collision checks also read config through Config Explorer.
for (const name of [
	"protocol",
	"unreal-connection",
	"engine",
	"config-explorer",
	"blueprints",
	"unreal-assets"
])
	run(
		join(output, `build-${name}.log`),
		packageManagerIsScript ? process.execPath : packageManager,
		[
			...(packageManagerIsScript ? [packageManager] : []),
			"--filter",
			`@ue-shed/${name}`,
			"build"
		]
	);
run(join(output, "build-native.log"), "cargo", ["build", "--locked", "-p", "uasset-io"]);
run(join(output, "build-wasm.log"), process.execPath, ["scripts/build-uasset-wasm.ts"]);

const results: Array<{
	version: string;
	status: "passed" | "failed" | "skipped";
	error?: string;
	message?: string;
}> = [];
const fixtureSource = join(repositoryRoot, "fixtures", "unreal-project");
// Explicit replay mode verifies existing saves and fresh reflection without generating assets.
const retainedRoot = process.env.UE_SHED_UASSET_ENGINE_MATRIX_RETAINED_ROOT;

const omittedDirectories = new Set([
	"Binaries",
	"Intermediate",
	"Saved",
	"DerivedDataCache",
	".vs"
]);
for (const engine of engines) {
	const root = join(output, engine.version);
	mkdirSync(root);
	engineStages.start(`UE ${engine.version}`, { "unreal.engine": engine.version });
	try {
		phases.start("source models");
		const bagModel = parseJsonObject(
			readFileSync(
				join(repositoryRoot, "crates/uasset-parser/source-models/ue58-property-bags.json"),
				"utf8"
			)
		);
		if (engine.version === "5.8") {
			run(join(root, "property-bag-codegen.log"), "cargo", [
				"run",
				"--locked",
				"-p",
				"uasset-source-gen",
				"--",
				"check",
				"--config",
				"crates/uasset-source-gen/config/ue58-property-bags.json",
				"--engine-source",
				join(engine.root, "Engine", "Source"),
				"--workspace",
				repositoryRoot,
				"--output",
				"crates/uasset-parser/source-models/ue58-property-bags.json"
			]);
		}
		for (const model of [
			{
				name: "engine",
				config: "crates/uasset-source-gen/config/ue57-engine-data-assets.json",
				expected: "crates/uasset-parser/source-models/ue57-data-assets.json"
			},
			{
				name: "fixture",
				config: "crates/uasset-source-gen/config/ue57-data-assets.json",
				expected: "fixtures/unreal-project/FixtureExpected/parser-source-model.json"
			}
		]) {
			const config = join(root, `${model.name}-config.json`);
			const generated = join(root, `${model.name}-model.json`);
			writeFileSync(
				config,
				JSON.stringify({
					...parseJsonObject(readFileSync(join(repositoryRoot, model.config), "utf8")),
					engine_version: engine.version
				})
			);
			run(join(root, `${model.name}-codegen.log`), "cargo", [
				"run",
				"--locked",
				"-p",
				"uasset-source-gen",
				"--",
				"generate",
				"--config",
				config,
				"--engine-source",
				join(engine.root, "Engine", "Source"),
				"--workspace",
				repositoryRoot,
				"--output",
				generated
			]);
			const actual = parseJsonObject(readFileSync(generated, "utf8"));
			const expected = parseJsonObject(
				readFileSync(join(repositoryRoot, model.expected), "utf8")
			);
			if (engine.version === "5.7") {
				assert.deepEqual(
					actual,
					expected,
					`${model.name}: committed source model is stale`
				);
			} else {
				// Tagged class fields can evolve independently. The parser currently shares
				// native layouts; fail if source-derived wire recipes diverge between engines.
				assert.equal(actual.schema_version, expected.schema_version);
				assert.ok(
					isJsonObject(expected.native_layouts) && isJsonObject(bagModel.native_layouts)
				);
				assert.deepEqual(
					actual.native_layouts,
					{ ...expected.native_layouts, ...bagModel.native_layouts },
					`${model.name}: native layout drift`
				);
				assert.deepEqual(
					actual.structs,
					expected.structs,
					`${model.name}: struct layout drift`
				);
			}
		}

		const fixture = retainedRoot
			? resolve(retainedRoot, engine.version, "fixture")
			: join(root, "fixture");
		const evidence = join(root, "evidence");
		if (retainedRoot) {
			phases.start("verify retained fixture");
			assert.ok(
				existsSync(join(fixture, "UEShedFixture.uproject")),
				"Retained fixture missing"
			);
			const tools = unrealEngineTools(engine.root);
			for (const [mode, flag] of [
				["native", "-NativeParserOnly"],
				["review", "-SavedReviewOnly"],
				["composed", "-ComposedStateOnly"]
			])
				run(join(root, `verify-${mode}.log`), tools.editorCommandlet, [
					join(fixture, "UEShedFixture.uproject"),
					"-run=UEShedBuildFixture",
					flag!,
					"-VerifyOnly",
					`-NativeParserEvidence=${evidence}`,
					`-SavedReviewEvidence=${evidence}`,
					`-ComposedStateEvidence=${evidence}`,
					"-unattended",
					"-SCCProvider=None",
					...localDerivedDataCacheArguments,
					"-NullRHI",
					"-nosplash"
				]);
		} else {
			cpSync(fixtureSource, fixture, {
				recursive: true,
				filter: (source) =>
					!omittedDirectories.has(basename(source)) &&
					// All native assets must be generated by the selected engine.
					source !== join(fixtureSource, "Content", "Fixture", "ParserNative") &&
					source !== join(fixtureSource, "Content", "Fixture", "Localization") &&
					source !== join(fixtureSource, "Content", "Localization", "FixtureGame")
			});
			const project = join(fixture, "UEShedFixture.uproject");
			writeFileSync(
				project,
				JSON.stringify({
					...parseJsonObject(readFileSync(project, "utf8")),
					EngineAssociation: engine.version
				})
			);
			const tools = unrealEngineTools(engine.root);
			phases.start("build fixture editor");
			run(join(root, "build-fixture.log"), tools.build, [
				"UEShedFixtureEditor",
				"Win64",
				"Development",
				project,
				"-NoUBTMakefiles",
				"-WaitMutex",
				"-NoHotReloadFromIDE"
			]);
			// Fresh archives/report history are essential to reproduce stale-source behavior.
			rmSync(join(fixture, "Content/Localization/FixtureGame"), {
				recursive: true,
				force: true
			});
			const localizationEvidence = join(root, "localization-evidence");
			const localizationSteps = localizationFixtureSteps(project, localizationEvidence);
			phases.start("localization commandlets", {
				"unreal.processes": localizationSteps.length
			});
			for (const [index, args] of localizationSteps.entries())
				run(join(root, `localization-${index}.log`), tools.editorCommandlet, args);
			const freshLocalization = parseJsonObject(
				readFileSync(
					join(localizationEvidence, `evidence.ue${engine.version}.json`),
					"utf8"
				)
			);
			assertLocalizationIntent(
				freshLocalization,
				parseJsonObject(
					readFileSync(
						join(fixtureSource, "FixtureSource/Localization/expected-states.json"),
						"utf8"
					)
				)
			);
			assert.deepEqual(
				canonicalLocalizationEvidence(freshLocalization),
				canonicalLocalizationEvidence(
					parseJsonObject(
						readFileSync(
							join(
								fixtureSource,
								`FixtureExpected/localization/evidence.ue${engine.version}.json`
							),
							"utf8"
						)
					)
				),
				`UE ${engine.version} localization evidence drift`
			);
			const commandletArgs = [
				project,
				"-run=UEShedBuildFixture",
				"-NativeParserOnly",
				"-unattended",
				"-SCCProvider=None",
				...localDerivedDataCacheArguments,
				"-NullRHI",
				"-nosplash"
			];
			phases.start("generate and verify native fixtures");
			run(join(root, "generate.log"), tools.editorCommandlet, commandletArgs);
			// This directory did not exist in the source copy, so stale committed evidence
			// cannot satisfy the oracle check if the commandlet fails to produce output.
			const reviewArgs = commandletArgs.map((arg) =>
				arg === "-NativeParserOnly" ? "-SavedReviewOnly" : arg
			);
			for (const path of [
				"Blueprints/BP_GraphFixture",
				"Blueprints/BP_ReviewFixture",
				"Sequences/LS_TextTimeline",
				"Sequences/LS_NestedTimeline"
			]) {
				rmSync(join(fixture, "Content/Fixture", `${path}.uasset`), { force: true });
			}
			run(join(root, "generate-review.log"), tools.editorCommandlet, reviewArgs);
			run(join(root, "verify-review.log"), tools.editorCommandlet, [
				...reviewArgs,
				"-VerifyOnly",
				`-SavedReviewEvidence=${evidence}`
			]);

			// The selected engine must save these itself: archetype and attachment layout is
			// what the composed-state checks read.
			const composedArgs = commandletArgs.map((arg) =>
				arg === "-NativeParserOnly" ? "-ComposedStateOnly" : arg
			);
			rmSync(join(fixture, "Content/Fixture/Composed"), { recursive: true, force: true });
			run(join(root, "generate-composed.log"), tools.editorCommandlet, composedArgs);
			run(join(root, "verify-composed.log"), tools.editorCommandlet, [
				...composedArgs,
				"-VerifyOnly",
				`-ComposedStateEvidence=${evidence}`
			]);

			run(join(root, "verify.log"), tools.editorCommandlet, [
				...commandletArgs,
				"-VerifyOnly",
				`-NativeParserEvidence=${evidence}`
			]);
		}
		phases.start("texture audit fixtures");
		const textureEvidence = join(root, "texture-audit-evidence");
		const textureArgs = [
			join(fixture, "UEShedFixture.uproject"),
			"-run=UEShedBuildFixture",
			"-TextureAuditOnly",
			`-TextureAuditEvidence=${textureEvidence}`,
			"-unattended",
			"-SCCProvider=None",
			...localDerivedDataCacheArguments,
			"-NullRHI",
			"-nosplash"
		];
		const textureTools = unrealEngineTools(engine.root);
		if (!retainedRoot) {
			// The selected engine must save every texture and sprite the oracle reads back.
			for (const directory of ["Cooked", "Sprites"])
				rmSync(join(fixture, "Content/Fixture/Audits", directory), {
					recursive: true,
					force: true
				});
			run(
				join(root, "texture-audit-generate.log"),
				textureTools.editorCommandlet,
				textureArgs
			);
		}
		run(join(root, "texture-audit-verify.log"), textureTools.editorCommandlet, [
			...textureArgs,
			"-VerifyOnly"
		]);
		for (const name of ["texture-cook", "paper-sprites"]) {
			const withoutProducer = (path: string) => {
				const { producer, ...rest } = parseJsonObject(readFileSync(path, "utf8"));
				assert.ok(
					isJsonString(producer) && producer.startsWith(`Unreal ${engine.version}.`)
				);
				return rest;
			};
			assert.deepEqual(
				withoutProducer(join(textureEvidence, `${name}.json`)),
				withoutProducer(
					join(
						fixtureSource,
						`FixtureExpected/texture-audit/${name}.ue${engine.version}.json`
					)
				),
				`UE ${engine.version} ${name} evidence drift`
			);
		}

		const oracle = parseJsonObject(
			readFileSync(join(evidence, "native-coverage.json"), "utf8")
		);
		assert.ok(isJsonString(oracle.producer), "missing oracle producer");
		assert.ok(oracle.producer.startsWith(`Unreal ${engine.version}.`), "wrong oracle engine");
		if (!retainedRoot) {
			for (const filename of [
				"native-coverage.json",
				"blueprint-review.json",
				"composed-state.json",
				"mesh-components.json",
				"morph-targets.json",
				"body-setups.json",
				"curve-samples.json"
			])
				cpSync(
					join(evidence, filename),
					join(fixture, "FixtureExpected/parser-targets", filename)
				);
			cpSync(
				join(evidence, "parser-targets"),
				join(fixture, "FixtureExpected/parser-targets"),
				{
					recursive: true
				}
			);
		}

		phases.start("parser parity");
		const environment = {
			...process.env,
			UE_SHED_UASSET_FIXTURE_ROOT: fixture,
			UE_SHED_NATIVE_EVIDENCE_DIR: evidence,
			UE_SHED_UASSET_EXECUTABLE: ensureUassetExecutable()
		};
		run(
			join(root, "native-parity.log"),
			"cargo",
			[
				"test",
				"--locked",
				"-p",
				"uasset-inspection",
				"--test",
				"native_coverage",
				"--test",
				"mesh_components",
				"--test",
				"morph_targets",
				"--test",
				"body_setups",
				"--test",
				"rich_curve"
			],
			environment
		);
		run(
			join(root, "composed-state-parity.log"),
			"cargo",
			["test", "--locked", "-p", "uasset-io", "--test", "composed_state"],
			environment
		);
		// Collision: the resolver against what the editor loaded, and Config Explorer's own
		// layering of this engine's Base config against the config the editor merged.
		run(
			join(root, "collision-parity.log"),
			process.execPath,
			[
				join(repositoryRoot, "node_modules", "vitest", "vitest.mjs"),
				"run",
				"packages/unreal-assets/src/collision-parity.test.ts",
				"apps/cli/src/workflows/asset-collision.integration.test.ts"
			],
			{ ...environment, UE_SHED_UNREAL_ENGINE_ROOT: engine.root }
		);
		run(
			join(root, "wasm-parity.log"),
			process.execPath,
			["scripts/test-uasset-wasm.ts"],
			environment
		);
		run(
			join(root, "saved-review-parity.log"),
			process.execPath,
			["--import", "tsx", "scripts/test-saved-review.ts"],
			environment
		);
		run(
			join(root, "texture-audit-parity.log"),
			process.execPath,
			[
				join(repositoryRoot, "node_modules", "vitest", "vitest.mjs"),
				"run",
				"packages/asset-audits/src/cooked-texture.integration.test.ts",
				"packages/asset-audits/src/paper-sprite.integration.test.ts"
			],
			{ ...environment, UE_SHED_TEXTURE_AUDIT_PROJECT: fixture }
		);
		phases.end();
		engineStages.end();
		results.push({ version: engine.version, status: "passed" });
		process.stdout.write(`UE ${engine.version}: passed\n`);
	} catch (error) {
		const message = error instanceof Error ? error.message : String(error);
		phases.end("error");
		engineStages.end("error");
		results.push({ version: engine.version, status: "failed", error: message });
		process.stderr.write(`UE ${engine.version}: ${message}\n`);
	}
}
const legacyResults = join(output, "legacy-results.json");
engineStages.start("legacy fixtures");
try {
	if (!retainedRoot)
		run(join(output, "legacy-fixtures.log"), process.execPath, [
			"scripts/generate-legacy-unreal-fixtures.ts",
			`--results=${legacyResults}`
		]);
} catch (error) {
	process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
}
if (existsSync(legacyResults)) {
	// SAFETY: the repository-owned generator writes these per-version results even on failure.
	const legacy = JSON.parse(readFileSync(legacyResults, "utf8")) as Array<{
		version: string;
		status: "passed" | "failed" | "skipped";
		message: string;
	}>;
	results.push(...legacy);
	for (const result of legacy) {
		process.stdout.write(`UE ${result.version}: ${result.status} — ${result.message}\n`);
	}
} else {
	for (const version of ["4.27", "5.3"]) {
		results.push({
			version,
			status: retainedRoot ? "skipped" : "failed",
			...(retainedRoot
				? {
						message:
							"No regeneration requested; saved legacy fixtures covered by portable audit."
					}
				: { error: "Legacy generator did not report results." })
		});
	}
}
engineStages.end();
writeFileSync(join(output, "results.json"), JSON.stringify(results, null, "\t") + "\n");
process.exitCode = results.some((result) => result.status === "failed") ? 1 : 0;
