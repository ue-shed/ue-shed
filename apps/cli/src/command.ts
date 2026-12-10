import { format } from "node:util";
// The package root loads every Node service module (about 0.75 s of CLI startup).
import * as NodeServices from "@effect/platform-node/NodeServices";
import { CURRENT_PROTOCOL_VERSION } from "@ue-shed/protocol";
import { CliError, CliOutput, Command } from "effect/cli";
import { Cause, Console, Effect, Exit, Layer, Logger, Option } from "effect";
import { CliCommandError, CliRuntime, isCliCommandError } from "./cli-runtime.js";
import type { CliCommand as CliCommandType } from "./command-model.js";
import { normalizeCliArgs } from "./msys-path.js";

export type CliCommand = CliCommandType;

const version = `0.0.0 (protocol ${CURRENT_PROTOCOL_VERSION.major}.${CURRENT_PROTOCOL_VERSION.minor})`;

/**
 * Top-level commands in help order, each loaded on demand. Building the whole tree imports every
 * command module and the packages behind their flags (about 0.4 s), so a run that names one
 * command loads only that one. Help and anything not naming a known command load them all.
 */
export const cliSubcommands = [
	["version", () => import("./commands/core.js").then((module) => module.versionCommand)],
	["doctor", () => import("./commands/core.js").then((module) => module.doctorCommand)],
	["guide", () => import("./commands/guide.js").then((module) => module.guideCommand)],
	[
		"custodian",
		() => import("./commands/custodian.js").then((module) => module.custodianCommand)
	],
	["config", () => import("./commands/config.js").then((module) => module.configCommand)],
	["editor", () => import("./commands/editor.js").then((module) => module.editorCommand)],
	["scenarios", () => import("./commands/scenario.js").then((module) => module.scenarioCommand)],
	["audit", () => import("./commands/audit.js").then((module) => module.auditCommand)],
	[
		"investigations",
		() => import("./commands/investigation.js").then((module) => module.investigationsCommand)
	],
	[
		"authoring",
		() => import("./commands/authoring.js").then((module) => module.authoringCommand)
	],
	["assets", () => import("./commands/asset.js").then((module) => module.assetsCommand)],
	["text", () => import("./commands/asset.js").then((module) => module.textCommand)],
	[
		"loc",
		() => import("./commands/localization.js").then((module) => module.localizationCommand)
	],
	["input", () => import("./commands/input.js").then((module) => module.inputCommand)],
	["map", () => import("./commands/map.js").then((module) => module.mapCommand)],
	[
		"map-capture",
		() => import("./commands/map-capture.js").then((module) => module.mapCaptureCommand)
	],
	["niagara", () => import("./commands/niagara.js").then((module) => module.niagaraCommand)],
	[
		"project-index",
		() => import("./commands/project-index.js").then((module) => module.projectIndexCommand)
	],
	["code", () => import("./commands/code.js").then((module) => module.codeCommand)],
	["review", () => import("./commands/review.js").then((module) => module.reviewCommand)],
	["camera", () => import("./commands/camera-render.js").then((module) => module.cameraCommand)],
	["scene", () => import("./commands/scene.js").then((module) => module.sceneCommand)],
	["world", () => import("./commands/world.js").then((module) => module.worldCommand)],
	["plugins", () => import("./commands/plugins.js").then((module) => module.pluginsCommand)]
] as const;

type CliSubcommand = Awaited<ReturnType<(typeof cliSubcommands)[number][1]>>;

/**
 * The command tree for one run: only the top-level command named by the first argument when there
 * is one, otherwise every command so help, completions and unknown-command errors see the whole
 * tree.
 */
export const loadCliCommand = Effect.fn("Cli.loadCommand")(function* (
	firstArgument: string | undefined
) {
	const named = cliSubcommands.find(([name]) => name === firstArgument);
	const subcommands: ReadonlyArray<CliSubcommand> = yield* Effect.promise(() =>
		Promise.all((named === undefined ? cliSubcommands : [named]).map(([, load]) => load()))
	);
	return Command.make("ue-shed").pipe(
		Command.withDescription("UE Shed — External tools for Unreal Engine development."),
		Command.withSubcommands(subcommands)
	);
});

const cliFormatter = (() => {
	const formatter = CliOutput.defaultFormatter({ colors: false });
	return CliOutput.layer({
		...formatter,
		formatErrors: (errors) =>
			errors.map((error) => `ue-shed: ${formatter.formatCliError(error)}`).join("\n"),
		formatVersion: (name, value) => `${name} ${value}`
	});
})();

function makeBufferedConsole(help: string[], errors: string[]): Console.Console {
	return {
		...globalThis.console,
		log: (...args) => help.push(format(...args)),
		error: (...args) => errors.push(format(...args))
	};
}

function normalizeArgs(args: readonly string[]): ReadonlyArray<string> {
	return args.length === 0 || args[0] === "help" ? ["--help"] : normalizeCliArgs(args);
}

export const runCli = Effect.fn("Cli.run")(function* (
	args: readonly string[]
): Effect.fn.Return<void, CliCommandError, CliRuntime> {
	const input = normalizeArgs(args);
	return yield* runCliCommand(yield* loadCliCommand(input[0]), input);
});

/** Runs normalized `input` against `command`, printing help and errors through {@link CliRuntime}. */
export const runCliCommand = Effect.fn("Cli.runCommand")(function* (
	command: Effect.Success<ReturnType<typeof loadCliCommand>>,
	input: ReadonlyArray<string>
): Effect.fn.Return<void, CliCommandError, CliRuntime> {
	const runtime = yield* CliRuntime;
	const help: string[] = [];
	const errors: string[] = [];
	const consoleLayer = Layer.succeed(Console.Console, makeBufferedConsole(help, errors));
	const result = yield* Effect.exit(
		Command.runWith(command, { version })(input).pipe(
			Effect.provide(Layer.provideMerge(cliFormatter, consoleLayer)),
			Effect.provideService(Logger.LogToStderr, true),
			Effect.provide(NodeServices.layer)
		)
	);
	if (errors.length > 0) yield* runtime.printError(`${errors.join("\n")}\n`);
	if (Exit.isSuccess(result)) {
		for (const message of help) yield* runtime.print(`${message}\n`);
		return;
	}
	const error = Cause.findErrorOption(result.cause);
	if (Option.isSome(error) && CliError.isCliError(error.value)) {
		if (errors.length === 0) {
			yield* runtime.printError(`ue-shed: ${error.value.message}\n`);
		}
		yield* runtime.setExitCode(2);
		return;
	}
	if (Option.isSome(error) && isCliCommandError(error.value)) {
		return yield* error.value;
	}
	return yield* Effect.die(Cause.squash(result.cause));
});
