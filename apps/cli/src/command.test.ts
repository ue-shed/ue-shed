import { it } from "@effect/vitest";
import { Cause, Effect, Exit, Layer, Ref } from "effect";
import { expect } from "vitest";
import { type CliCommandError, CliRuntime, type CliRuntimeApi } from "./cli-runtime.js";
import { cliSubcommands, loadCliCommand, runCli, runCliCommand } from "./command.js";
import { normalizeCliArgs } from "./msys-path.js";

function runtimeLayer(output: Ref.Ref<string>, errors: Ref.Ref<string>, exitCode: Ref.Ref<number>) {
	const runtime: CliRuntimeApi = {
		print: (value) => Ref.update(output, (current) => current + value),
		printError: (value) => Ref.update(errors, (current) => current + value),
		setExitCode: (value) => Ref.set(exitCode, value)
	};
	return Layer.succeed(CliRuntime, CliRuntime.of(runtime));
}

it.effect("preserves the underlying defect when a command has no typed failure", () =>
	Effect.gen(function* () {
		const defect = new Error("Synthetic output defect");
		const layer = Layer.succeed(
			CliRuntime,
			CliRuntime.of({
				print: () => Effect.die(defect),
				printError: () => Effect.void,
				setExitCode: () => Effect.void
			})
		);
		const result = yield* runCli(["version"]).pipe(Effect.provide(layer), Effect.exit);
		expect(Exit.isFailure(result)).toBe(true);
		if (Exit.isFailure(result)) expect(Cause.squash(result.cause)).toBe(defect);
	})
);

it.effect("renders generated help through the Effect CLI command tree", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);
		yield* runCli(["--help"]).pipe(Effect.provide(runtimeLayer(output, errors, exitCode)));

		expect(yield* Ref.get(output)).toContain(
			"UE Shed — External tools for Unreal Engine development."
		);
		expect(yield* Ref.get(output)).toContain("authoring");
		expect(yield* Ref.get(output)).toContain("project-index");
		expect(yield* Ref.get(output)).toContain("custodian");
		expect(yield* Ref.get(output)).toContain("scenarios");
		expect(yield* Ref.get(output)).toContain("niagara");
		expect(yield* Ref.get(errors)).toBe("");
		expect(yield* Ref.get(exitCode)).toBe(0);
	})
);

it.effect("validates Niagara render bounds before launching Unreal", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);

		yield* runCli([
			"niagara",
			"preview",
			"Fixture.uproject",
			"/Game/Fixture/Niagara/NS_Preview.NS_Preview",
			"--frames",
			"0"
		]).pipe(Effect.provide(runtimeLayer(output, errors, exitCode)));

		expect(yield* Ref.get(output)).toBe("");
		expect(yield* Ref.get(errors)).toContain("--frames requires a positive integer");
		expect(yield* Ref.get(exitCode)).toBe(2);
	})
);

it.effect("rejects invalid Niagara exposure before engine discovery", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);
		yield* runCli([
			"niagara",
			"preview",
			"Fixture.uproject",
			"/Game/Fixture/Niagara/NS_Preview.NS_Preview",
			"--profile",
			"ground_impact",
			"--background",
			"dark",
			"--exposure",
			"99"
		]).pipe(Effect.provide(runtimeLayer(output, errors, exitCode)));
		expect(yield* Ref.get(output)).toContain("invalid_request");
		expect(yield* Ref.get(exitCode)).toBe(2);
	})
);

it.effect("validates the public scenarios command before contacting Unreal", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);

		yield* runCli(["scenarios", "run", "http://editor", "--evidence-limit", "0"]).pipe(
			Effect.provide(runtimeLayer(output, errors, exitCode))
		);

		expect(yield* Ref.get(output)).toBe("");
		expect(yield* Ref.get(errors)).toContain("--evidence-limit requires a positive integer");
		expect(yield* Ref.get(exitCode)).toBe(2);
	})
);

it.effect("keeps help, version, and the help command on the public boundary", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);
		const layer = runtimeLayer(output, errors, exitCode);

		yield* runCli([]).pipe(Effect.provide(layer));
		expect(yield* Ref.get(output)).toContain("USAGE");

		yield* Ref.set(output, "");
		yield* runCli(["help"]).pipe(Effect.provide(layer));
		expect(yield* Ref.get(output)).toContain("SUBCOMMANDS");

		yield* Ref.set(output, "");
		yield* runCli(["--version"]).pipe(Effect.provide(layer));
		expect(yield* Ref.get(output)).toMatch(/^ue-shed 0\.0\.0 \(protocol \d+\.\d+\)\r?\n$/);
	})
);

it.effect("reports parser failures as usage errors without leaking generated help to stdout", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);

		yield* runCli(["not-a-command"]).pipe(
			Effect.provide(runtimeLayer(output, errors, exitCode))
		);

		expect(yield* Ref.get(output)).toBe("");
		expect(yield* Ref.get(errors)).toContain("ue-shed: Unknown subcommand");
		expect(yield* Ref.get(exitCode)).toBe(2);
	})
);

it.effect("parses declarative cross-option validation before running product services", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);
		const layer = runtimeLayer(output, errors, exitCode);

		const mapError = yield* runCli([
			"map",
			"history",
			"project",
			"Content/Maps/L_Example.umap",
			"--since",
			"7 days",
			"--mode",
			"fast"
		]).pipe(Effect.provide(layer), Effect.flip);
		expect(mapError.message).toContain("--mode fast requires exactly one target");

		const captureError = yield* runCli([
			"review",
			"capture",
			"project",
			"set.json",
			"http://editor",
			"--correlation",
			"daily-fixture"
		]).pipe(Effect.provide(layer), Effect.flip);
		expect(captureError.message).toContain("--cause external_automation");
	})
);

it.effect("validates repeated filter inputs through the declarative parser", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);

		const result = yield* runCli([
			"assets",
			"scan",
			"project",
			"--maximum-assets",
			"0",
			"--class",
			"InputAction",
			"--class",
			"InputMappingContext",
			"--"
		]).pipe(Effect.provide(runtimeLayer(output, errors, exitCode)), Effect.exit);

		expect(result._tag).toBe("Success");
		expect(yield* Ref.get(output)).toBe("");
		expect(yield* Ref.get(errors)).toContain("--maximum-assets");
		expect(yield* Ref.get(exitCode)).toBe(2);
	})
);

it.effect("requires an explicit rule file for Game Text review", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);

		yield* runCli(["text", "review", "project"]).pipe(
			Effect.provide(runtimeLayer(output, errors, exitCode))
		);

		expect(yield* Ref.get(output)).toBe("");
		expect(yield* Ref.get(errors)).toContain("--rules");
		expect(yield* Ref.get(exitCode)).toBe(2);
	})
);

it.effect("rejects a compiled plugin request without exact engine identity", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);
		const error = yield* runCli([
			"plugins",
			"cache",
			"install",
			"--cache",
			"fixture-cache",
			"--release",
			"0.4.0",
			"--kind",
			"compiled",
			"--plugin",
			"UEShedCore"
		]).pipe(Effect.provide(runtimeLayer(output, errors, exitCode)), Effect.flip);
		expect(error.message).toContain("require exact --unreal and --build-id");
	})
);
it.effect("reports malformed authoring JSON before accessing a session", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);
		const error = yield* runCli([
			"authoring",
			"sessions",
			"set-cell",
			"draft",
			"/Game/Table",
			"Row",
			"Field",
			"{",
			"--project",
			"project"
		]).pipe(Effect.provide(runtimeLayer(output, errors, exitCode)), Effect.flip);
		expect(error.message).toBe("Authoring value is not valid JSON.");
		expect(yield* Ref.get(output)).toBe("");
	})
);

it.effect("lists general-purpose asset query subcommands in assets --help", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);

		yield* runCli(["assets", "--help"]).pipe(
			Effect.provide(runtimeLayer(output, errors, exitCode))
		);

		const text = yield* Ref.get(output);
		expect(text).toContain("info");
		expect(text).toContain("names");
		expect(text).toContain("exp");
		expect(text).toContain("dt");
		expect(text).toContain("query");
		expect(text).toContain("diff");
		expect(text).toContain("effective");
		expect(text).toContain("volumes");
		expect(text).toContain("collision");
		expect(yield* Ref.get(errors)).toBe("");
		expect(yield* Ref.get(exitCode)).toBe(0);
	})
);

it.effect("rejects invalid assets query format and concurrency with exit code 2", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);

		yield* runCli(["assets", "query", "Content", "--format", "yaml"]).pipe(
			Effect.provide(runtimeLayer(output, errors, exitCode))
		);
		expect(yield* Ref.get(exitCode)).toBe(2);

		yield* Ref.set(exitCode, 0);
		yield* Ref.set(errors, "");
		yield* runCli(["assets", "query", "Content", "--concurrency", "0"]).pipe(
			Effect.provide(runtimeLayer(output, errors, exitCode))
		);
		expect(yield* Ref.get(errors)).toContain("--concurrency requires a positive integer");
		expect(yield* Ref.get(exitCode)).toBe(2);

		yield* Ref.set(exitCode, 0);
		yield* Ref.set(errors, "");
		yield* runCli(["assets", "diff", "a.uasset", "b.uasset", "--format", "yaml"]).pipe(
			Effect.provide(runtimeLayer(output, errors, exitCode))
		);
		expect(yield* Ref.get(exitCode)).toBe(2);
	})
);

it.effect("reverses Windows Git Bash MSYS path rewriting on CLI arguments", () =>
	Effect.sync(() => {
		expect(
			normalizeCliArgs([
				"assets",
				"info",
				"C:/Program Files/Git/Game/Maps/L_Town",
				"--path=C:/msys64/Game/Data"
			])
		).toEqual(["assets", "info", "/Game/Maps/L_Town", "--path=/Game/Data"]);
	})
);

it.effect("lists Project Index diagnostic subcommands in project-index --help", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);

		yield* runCli(["project-index", "--help"]).pipe(
			Effect.provide(runtimeLayer(output, errors, exitCode))
		);

		const text = yield* Ref.get(output);
		expect(text).toContain("deps");
		expect(text).toContain("refs");
		expect(text).toContain("closure");
		expect(text).toContain("why");
		expect(text).toContain("namegrep");
		expect(text).toContain("cook");
		expect(text).toContain("subclasses");
		expect(text).toContain("export");
		expect(text).toContain("seed");
		expect(text).toContain("import");
		expect(text).toContain("warm");
		expect(yield* Ref.get(errors)).toBe("");
		expect(yield* Ref.get(exitCode)).toBe(0);
	})
);

it.effect("project-index import requires its changed-path list and documents its flags", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);

		yield* runCli(["project-index", "import", "--help"]).pipe(
			Effect.provide(runtimeLayer(output, errors, exitCode))
		);
		const help = yield* Ref.get(output);
		for (const flag of ["--changed", "--read-only-only", "--force", "--cache", "--plugins"])
			expect(help).toContain(flag);
		expect(yield* Ref.get(exitCode)).toBe(0);

		yield* runCli(["project-index", "import", "project", "snapshot.ueshz"]).pipe(
			Effect.provide(runtimeLayer(output, errors, exitCode))
		);
		expect(yield* Ref.get(errors)).toContain("changed");
		expect(yield* Ref.get(exitCode)).toBe(2);

		yield* Ref.set(exitCode, 0);
		yield* Ref.set(errors, "");
		yield* runCli([
			"project-index",
			"export",
			"project",
			"out.ueshz",
			"--compact-level",
			"0"
		]).pipe(Effect.provide(runtimeLayer(output, errors, exitCode)));
		expect(yield* Ref.get(errors)).toContain("--compact-level requires a zstd level");
		expect(yield* Ref.get(exitCode)).toBe(2);
	})
);

it.effect("rejects invalid project-index warm concurrency and limit with exit code 2", () =>
	Effect.gen(function* () {
		const output = yield* Ref.make("");
		const errors = yield* Ref.make("");
		const exitCode = yield* Ref.make(0);

		yield* runCli(["project-index", "warm", "project", "--concurrency", "0"]).pipe(
			Effect.provide(runtimeLayer(output, errors, exitCode))
		);
		expect(yield* Ref.get(errors)).toContain("--concurrency requires a positive integer");
		expect(yield* Ref.get(exitCode)).toBe(2);

		yield* Ref.set(exitCode, 0);
		yield* Ref.set(errors, "");
		yield* runCli(["project-index", "warm", "project", "--limit", "0"]).pipe(
			Effect.provide(runtimeLayer(output, errors, exitCode))
		);
		expect(yield* Ref.get(errors)).toContain("--limit requires a positive integer");
		expect(yield* Ref.get(exitCode)).toBe(2);
	})
);

it.effect(
	"loads each named command alone with the same help, errors and exit codes as the full tree",
	() =>
		Effect.gen(function* () {
			const whole = yield* loadCliCommand(undefined);
			const capture = Effect.fn(function* (
				run: (
					args: ReadonlyArray<string>
				) => Effect.Effect<void, CliCommandError, CliRuntime>,
				args: ReadonlyArray<string>
			) {
				const output = yield* Ref.make("");
				const errors = yield* Ref.make("");
				const exitCode = yield* Ref.make(0);
				yield* run(args).pipe(Effect.provide(runtimeLayer(output, errors, exitCode)));
				return {
					output: yield* Ref.get(output),
					errors: yield* Ref.get(errors),
					exitCode: yield* Ref.get(exitCode)
				};
			});
			for (const [name] of cliSubcommands) {
				const loaded = yield* loadCliCommand(name);
				expect(
					loaded.subcommands.flatMap((group) =>
						group.commands.map((command) => command.name)
					)
				).toEqual([name]);
				for (const args of [
					[name, "--help"],
					[name, "--not-a-ue-shed-flag"]
				]) {
					const alone = yield* capture(runCli, args);
					expect(alone, args.join(" ")).toEqual(
						yield* capture((input) => runCliCommand(whole, input), args)
					);
					expect(alone.output + alone.errors, args.join(" ")).not.toBe("");
				}
			}
		}),
	60_000
);
