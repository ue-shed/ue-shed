import { format } from "node:util";
import { investigationsCommand } from "./commands/investigation.js";
// The package root loads every Node service module (about 0.75 s of CLI startup).
import * as NodeServices from "@effect/platform-node/NodeServices";
import { CURRENT_PROTOCOL_VERSION } from "@ue-shed/protocol";
import { CliError, CliOutput, Command } from "effect/cli";
import { Cause, Console, Effect, Exit, Layer, Logger, Option } from "effect";
import { CliCommandError, CliRuntime, isCliCommandError } from "./cli-runtime.js";
import {
	CliCommand as CliCommandSchema,
	type CliCommand as CliCommandType
} from "./command-model.js";
import { assetsCommand, textCommand } from "./commands/asset.js";
import { inputCommand } from "./commands/input.js";
import { auditCommand } from "./commands/audit.js";
import { authoringCommand } from "./commands/authoring.js";
import { configCommand } from "./commands/config.js";
import { custodianCommand } from "./commands/custodian.js";
import { doctorCommand, versionCommand } from "./commands/core.js";
import { editorCommand } from "./commands/editor.js";
import { mapCommand } from "./commands/map.js";
import { mapCaptureCommand } from "./commands/map-capture.js";
import { niagaraCommand } from "./commands/niagara.js";
import { pluginsCommand } from "./commands/plugins.js";
import { projectIndexCommand } from "./commands/project-index.js";
import { codeCommand } from "./commands/code.js";
import { reviewCommand } from "./commands/review.js";
import { cameraCommand } from "./commands/camera-render.js";
import { sceneCommand } from "./commands/scene.js";
import { worldCommand } from "./commands/world.js";
import { scenarioCommand } from "./commands/scenario.js";
import { localizationCommand } from "./commands/localization.js";
import { guideCommand } from "./commands/guide.js";

export const CliCommand = CliCommandSchema;
export type CliCommand = CliCommandType;

const version = `0.0.0 (protocol ${CURRENT_PROTOCOL_VERSION.major}.${CURRENT_PROTOCOL_VERSION.minor})`;

export const cliCommand = Command.make("ue-shed").pipe(
	Command.withDescription("UE Shed — External tools for Unreal Engine development."),
	Command.withSubcommands([
		versionCommand,
		doctorCommand,
		guideCommand,
		custodianCommand,
		configCommand,
		editorCommand,
		scenarioCommand,
		auditCommand,
		investigationsCommand,
		authoringCommand,
		assetsCommand,
		textCommand,
		localizationCommand,
		inputCommand,
		mapCommand,
		mapCaptureCommand,
		niagaraCommand,
		projectIndexCommand,
		codeCommand,
		reviewCommand,
		cameraCommand,
		sceneCommand,
		worldCommand,
		pluginsCommand
	])
);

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
	return args.length === 0 || args[0] === "help" ? ["--help"] : args;
}

export const runCli = Effect.fn("Cli.run")(function* (
	args: readonly string[]
): Effect.fn.Return<void, CliCommandError, CliRuntime> {
	const runtime = yield* CliRuntime;
	const help: string[] = [];
	const errors: string[] = [];
	const consoleLayer = Layer.succeed(Console.Console, makeBufferedConsole(help, errors));
	const result = yield* Effect.exit(
		Command.runWith(cliCommand, { version })(normalizeArgs(args)).pipe(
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
