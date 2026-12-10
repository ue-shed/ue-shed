import { runNativeAssetQueryCommand } from "@ue-shed/unreal-assets";
import { Effect } from "effect";
import { observeCliOperation } from "../cli-observe.js";
import { CliCommandError, CliRuntime } from "../cli-runtime.js";
import type { CliCommand } from "../command-model.js";

export type AssetsInfoCommand = Extract<CliCommand, { readonly _tag: "AssetsInfo" }>;
export type AssetsNamesCommand = Extract<CliCommand, { readonly _tag: "AssetsNames" }>;
export type AssetsExpCommand = Extract<CliCommand, { readonly _tag: "AssetsExp" }>;
export type AssetsDtCommand = Extract<CliCommand, { readonly _tag: "AssetsDt" }>;
export type AssetsQueryCommand = Extract<CliCommand, { readonly _tag: "AssetsQuery" }>;
export type AssetsDiffCommand = Extract<CliCommand, { readonly _tag: "AssetsDiff" }>;
export type AssetsEffectiveCommand = Extract<CliCommand, { readonly _tag: "AssetsEffective" }>;
export type AssetsVolumesCommand = Extract<CliCommand, { readonly _tag: "AssetsVolumes" }>;

const runAndPrintNativeQuery = Effect.fn("Cli.workflow.native_asset_query")(function* (
	commandTag: string,
	args: ReadonlyArray<string>,
	reader?: string,
	acceptedExitCodes?: ReadonlyArray<number>
) {
	return yield* observeCliOperation(
		commandTag,
		Effect.gen(function* () {
			const runtime = yield* CliRuntime;
			const result = yield* runNativeAssetQueryCommand({
				args,
				...(reader === undefined ? undefined : { reader }),
				...(acceptedExitCodes === undefined ? undefined : { acceptedExitCodes })
			}).pipe(
				Effect.mapError(
					(error) =>
						new CliCommandError({
							cause: error,
							recovery: error.recovery,
							retrySafe: error.retrySafe,
							nextStep: error.nextStep,
							code: "cli_command_failed",
							message: error.message
						})
				)
			);
			if (result.stdout.length > 0) yield* runtime.print(result.stdout);
			if (result.stderr.length > 0) yield* runtime.printError(result.stderr);
			if (result.exitCode !== 0) yield* runtime.setExitCode(result.exitCode);
		})
	);
});

export const runAssetsInfo = Effect.fn("Cli.workflow.assets_info")((command: AssetsInfoCommand) => {
	const args = ["info", command.path];
	if (command.format !== undefined) args.push("--format", command.format);
	return runAndPrintNativeQuery(command._tag, args, command.reader);
});

export const runAssetsNames = Effect.fn("Cli.workflow.assets_names")((
	command: AssetsNamesCommand
) => {
	const args = ["names", command.path];
	if (command.pattern !== undefined) args.push(command.pattern);
	if (command.format !== undefined) args.push("--format", command.format);
	return runAndPrintNativeQuery(command._tag, args, command.reader);
});

export const runAssetsExp = Effect.fn("Cli.workflow.assets_exp")((command: AssetsExpCommand) => {
	const args = ["exp", command.path];
	if (command.classPattern !== undefined) args.push("--class", command.classPattern);
	if (command.namePattern !== undefined) args.push("--name", command.namePattern);
	if (command.outerPattern !== undefined) args.push("--outer", command.outerPattern);
	if (command.outerClassPattern !== undefined) {
		args.push("--outer-class", command.outerClassPattern);
	}
	if (command.rootOnly) args.push("--root");
	if (command.fields !== undefined && command.fields.length > 0) {
		args.push("--fields", command.fields.join(","));
	}
	if (command.childFields !== undefined && command.childFields.length > 0) {
		args.push("--child-fields", command.childFields.join(","));
	}
	if (command.where !== undefined) {
		for (const clause of command.where) args.push("--where", clause);
	}
	if (command.box !== undefined) args.push("--box", command.box);
	if (command.format !== undefined) args.push("--format", command.format);
	return runAndPrintNativeQuery(command._tag, args, command.reader);
});

export const runAssetsDt = Effect.fn("Cli.workflow.assets_dt")((command: AssetsDtCommand) => {
	const args = ["dt", command.path];
	if (command.rowsPattern !== undefined) args.push("--rows", command.rowsPattern);
	if (command.fields !== undefined && command.fields.length > 0) {
		args.push("--fields", command.fields.join(","));
	}
	if (command.where !== undefined) {
		for (const clause of command.where) args.push("--where", clause);
	}
	if (command.format !== undefined) args.push("--format", command.format);
	return runAndPrintNativeQuery(command._tag, args, command.reader);
});

export const runAssetsQuery = Effect.fn("Cli.workflow.assets_query")((
	command: AssetsQueryCommand
) => {
	const args = ["query", ...command.paths];
	if (command.extensions !== undefined && command.extensions.length > 0) {
		args.push("--ext", command.extensions.join(","));
	}
	if (command.classPattern !== undefined) args.push("--class", command.classPattern);
	if (command.namePattern !== undefined) args.push("--name", command.namePattern);
	if (command.outerPattern !== undefined) args.push("--outer", command.outerPattern);
	if (command.outerClassPattern !== undefined) {
		args.push("--outer-class", command.outerClassPattern);
	}
	if (command.rowsPattern !== undefined) args.push("--rows", command.rowsPattern);
	if (command.rootOnly) args.push("--root");
	if (command.includeAllProperties) args.push("--props");
	if (command.fields !== undefined && command.fields.length > 0) {
		args.push("--fields", command.fields.join(","));
	}
	if (command.childFields !== undefined && command.childFields.length > 0) {
		args.push("--child-fields", command.childFields.join(","));
	}
	if (command.where !== undefined) {
		for (const clause of command.where) args.push("--where", clause);
	}
	if (command.box !== undefined) args.push("--box", command.box);
	if (command.concurrency !== undefined) {
		args.push("--concurrency", String(command.concurrency));
	}
	if (command.quiet) args.push("--quiet");
	if (command.format !== undefined) args.push("--format", command.format);
	return runAndPrintNativeQuery(command._tag, args, command.reader);
});

export const runAssetsDiff = Effect.fn("Cli.workflow.assets_diff")((command: AssetsDiffCommand) => {
	const args = ["diff", command.leftPath, command.rightPath];
	if (command.classPattern !== undefined) args.push("--class", command.classPattern);
	if (command.rowsPattern !== undefined) args.push("--rows", command.rowsPattern);
	if (command.filterPattern !== undefined) args.push("--filter", command.filterPattern);
	if (command.propertiesOnly) {
		args.push("--properties-only");
	} else {
		if (command.noImports) args.push("--no-imports");
		if (command.noExports) args.push("--no-exports");
		if (command.noNames) args.push("--no-names");
		if (command.noFlags) args.push("--no-flags");
	}
	if (command.format !== undefined) args.push("--format", command.format);
	return runAndPrintNativeQuery(command._tag, args, command.reader, [0, 1]);
});

export const runAssetsEffective = Effect.fn("Cli.workflow.assets_effective")((
	command: AssetsEffectiveCommand
) => {
	const args = ["effective", command.path, "--fields", command.fields.join(",")];
	if (command.classPattern !== undefined) args.push("--class", command.classPattern);
	if (command.namePattern !== undefined) args.push("--name", command.namePattern);
	if (command.outerPattern !== undefined) args.push("--outer", command.outerPattern);
	if (command.outerClassPattern !== undefined) {
		args.push("--outer-class", command.outerClassPattern);
	}
	if (command.projectRoot !== undefined) args.push("--project", command.projectRoot);
	if (command.engineRoot !== undefined) args.push("--engine", command.engineRoot);
	if (command.format !== undefined) args.push("--format", command.format);
	return runAndPrintNativeQuery(command._tag, args, command.reader);
});

export const runAssetsVolumes = Effect.fn("Cli.workflow.assets_volumes")((
	command: AssetsVolumesCommand
) => {
	const args = ["volumes", ...command.paths];
	if (command.classPattern !== undefined) args.push("--class", command.classPattern);
	if (command.namePattern !== undefined) args.push("--name", command.namePattern);
	if (command.kindPattern !== undefined) args.push("--shape", command.kindPattern);
	if (command.box !== undefined) args.push("--box", command.box);
	if (command.at !== undefined) args.push("--at", command.at);
	for (const entry of command.nativeVolumeClasses ?? []) args.push("--shape-class", entry);
	if (command.nativeAttachRoot) args.push("--native-attach-root");
	if (command.projectRoot !== undefined) args.push("--project", command.projectRoot);
	if (command.engineRoot !== undefined) args.push("--engine", command.engineRoot);
	if (command.concurrency !== undefined) {
		args.push("--concurrency", String(command.concurrency));
	}
	if (command.quiet) args.push("--quiet");
	if (command.format !== undefined) args.push("--format", command.format);
	return runAndPrintNativeQuery(command._tag, args, command.reader);
});
