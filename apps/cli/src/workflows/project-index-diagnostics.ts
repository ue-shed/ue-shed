import { runNativeAssetQueryCommand } from "@ue-shed/unreal-assets";
import { Effect } from "effect";
import { observeCliOperation } from "../cli-observe.js";
import { CliCommandError, CliRuntime } from "../cli-runtime.js";
import type { CliCommand } from "../command-model.js";

type Command<Tag extends CliCommand["_tag"]> = Extract<CliCommand, { readonly _tag: Tag }>;

function appendSharedArgs(
	args: string[],
	command: {
		readonly cacheRoot?: string;
		readonly cached?: boolean;
		readonly plugins?: boolean;
		readonly format?: "text" | "json";
	}
): void {
	if (command.cacheRoot !== undefined) args.push("--cache", command.cacheRoot);
	if (command.cached) args.push("--cached");
	if (command.plugins) args.push("--plugins");
	if (command.format !== undefined) args.push("--format", command.format);
}

const runIndexDiagnostic = Effect.fn("Cli.workflow.project_index_diagnostic")(function* (
	commandTag: string,
	args: ReadonlyArray<string>,
	reader?: string
) {
	return yield* observeCliOperation(
		commandTag,
		Effect.gen(function* () {
			const runtime = yield* CliRuntime;
			const result = yield* runNativeAssetQueryCommand({
				args,
				...(reader === undefined ? undefined : { reader })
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
		})
	);
});

export const runProjectIndexDeps = Effect.fn("Cli.workflow.project_index_deps")((
	command: Command<"ProjectIndexDeps">
) => {
	const args = ["index", "deps", command.projectRoot, command.target];
	if (command.hard) args.push("--hard");
	if (command.soft) args.push("--soft");
	appendSharedArgs(args, command);
	return runIndexDiagnostic(command._tag, args, command.reader);
});

export const runProjectIndexRefs = Effect.fn("Cli.workflow.project_index_refs")((
	command: Command<"ProjectIndexRefs">
) => {
	const args = ["index", "refs", command.projectRoot, ...command.targets];
	if (command.transitive) args.push("--transitive");
	if (command.hard) args.push("--hard");
	if (command.soft) args.push("--soft");
	if (command.classes !== undefined) {
		for (const cls of command.classes) args.push("--class", cls);
	}
	appendSharedArgs(args, command);
	return runIndexDiagnostic(command._tag, args, command.reader);
});

export const runProjectIndexClosure = Effect.fn("Cli.workflow.project_index_closure")((
	command: Command<"ProjectIndexClosure">
) => {
	const args = ["index", "closure", command.projectRoot, ...command.roots];
	if (command.soft) args.push("--soft");
	if (command.minus !== undefined && command.minus.length > 0) {
		args.push("--minus", command.minus.join(","));
	}
	if (command.within !== undefined) args.push("--within", command.within);
	if (command.sizes) args.push("--sizes");
	appendSharedArgs(args, command);
	return runIndexDiagnostic(command._tag, args, command.reader);
});

export const runProjectIndexWhy = Effect.fn("Cli.workflow.project_index_why")((
	command: Command<"ProjectIndexWhy">
) => {
	const args = ["index", "why", command.projectRoot, command.from, command.to];
	if (command.soft) args.push("--soft");
	if (command.all) args.push("--all");
	if (command.slack !== undefined) args.push("--slack", String(command.slack));
	if (command.maxPaths !== undefined) args.push("--max-paths", String(command.maxPaths));
	if (command.noVia) args.push("--no-via");
	appendSharedArgs(args, command);
	return runIndexDiagnostic(command._tag, args, command.reader);
});

export const runProjectIndexNamegrep = Effect.fn("Cli.workflow.project_index_namegrep")((
	command: Command<"ProjectIndexNamegrep">
) => {
	const args = ["index", "namegrep", command.projectRoot, command.pattern];
	appendSharedArgs(args, command);
	return runIndexDiagnostic(command._tag, args, command.reader);
});

export const runProjectIndexCook = Effect.fn("Cli.workflow.project_index_cook")((
	command: Command<"ProjectIndexCook">
) => {
	const args = ["index", "cook", command.projectRoot];
	if (command.noSizes) args.push("--no-sizes");
	appendSharedArgs(args, command);
	return runIndexDiagnostic(command._tag, args, command.reader);
});

export const runProjectIndexSubclasses = Effect.fn("Cli.workflow.project_index_subclasses")((
	command: Command<"ProjectIndexSubclasses">
) => {
	const args = ["index", "subclasses", command.projectRoot, command.baseClass];
	if (command.sourceDirs !== undefined) {
		for (const dir of command.sourceDirs) args.push("--source", dir);
	}
	appendSharedArgs(args, command);
	return runIndexDiagnostic(command._tag, args, command.reader);
});

export const runProjectIndexExport = Effect.fn("Cli.workflow.project_index_export")((
	command: Command<"ProjectIndexExport">
) => {
	const args = ["index", "export", command.projectRoot, command.outputPath];
	if (command.compact || command.compactLevel !== undefined) args.push("--compact");
	if (command.compactLevel !== undefined)
		args.push("--compact-level", String(command.compactLevel));
	appendSharedArgs(args, command);
	return runIndexDiagnostic(command._tag, args, command.reader);
});

export const runProjectIndexSeed = Effect.fn("Cli.workflow.project_index_seed")((
	command: Command<"ProjectIndexSeed">
) => {
	const args = ["index", "seed", command.projectRoot, command.snapshotPath];
	if (command.force) args.push("--force");
	appendSharedArgs(args, command);
	return runIndexDiagnostic(command._tag, args, command.reader);
});

export const runProjectIndexImport = Effect.fn("Cli.workflow.project_index_import")((
	command: Command<"ProjectIndexImport">
) => {
	const args = [
		"index",
		"import",
		command.projectRoot,
		command.snapshotPath,
		"--changed",
		command.changedPathsFile
	];
	if (command.onlyReadOnly) args.push("--read-only-only");
	if (command.force) args.push("--force");
	appendSharedArgs(args, command);
	return runIndexDiagnostic(command._tag, args, command.reader);
});

export const runProjectIndexWarm = Effect.fn("Cli.workflow.project_index_warm")((
	command: Command<"ProjectIndexWarm">
) => {
	const args = ["index", "warm", command.projectRoot];
	if (command.concurrency !== undefined) args.push("--concurrency", String(command.concurrency));
	if (command.filter !== undefined) args.push("--filter", command.filter);
	if (command.limit !== undefined) args.push("--limit", String(command.limit));
	appendSharedArgs(args, command);
	return runIndexDiagnostic(command._tag, args, command.reader);
});
