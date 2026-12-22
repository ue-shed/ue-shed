import { Layer, Effect, FileSystem } from "effect";
import { CliCommandError, printJson } from "../cli-runtime.js";
import { observeCliOperation, readerLayer } from "../cli-operation.js";
import type { CliCommand } from "../command-model.js";

type AuditTexturesCommand = Extract<CliCommand, { readonly _tag: "AuditTextures" }>;
type AuditCookedTexturesCommand = Extract<CliCommand, { readonly _tag: "AuditCookedTextures" }>;
type AuditSpritesCommand = Extract<CliCommand, { readonly _tag: "AuditSprites" }>;
type AuditTextureLogCommand = Extract<CliCommand, { readonly _tag: "AuditTextureLog" }>;

export const runAuditTextures = Effect.fn("Cli.workflow.audit_textures")(
	(command: AuditTexturesCommand) =>
		observeCliOperation(
			command._tag,
			Effect.gen(function* () {
				const { TextureAudit, TextureAuditLive } = yield* Effect.promise(
					() => import("@ue-shed/asset-audits")
				);
				const report = yield* Effect.gen(function* () {
					const audit = yield* TextureAudit;
					return yield* audit.scan({
						projectRoot: command.projectRoot,
						ruleFile: command.ruleFile
					});
				}).pipe(
					Effect.provide(
						Layer.provideMerge(TextureAuditLive, readerLayer(command.reader))
					)
				);
				return yield* printJson(report);
			})
		)
);

export const runAuditCookedTextures = Effect.fn("Cli.workflow.audit_cooked_textures")(
	(command: AuditCookedTexturesCommand) =>
		observeCliOperation(
			command._tag,
			Effect.gen(function* () {
				const { auditCookedTextures, readCookedTexturePolicy } = yield* Effect.promise(
					() => import("@ue-shed/asset-audits")
				);
				const policy = yield* readCookedTexturePolicy(command.policyFile);
				const report = yield* auditCookedTextures({
					projectRoot: command.projectRoot,
					policy
				}).pipe(Effect.provide(readerLayer(command.reader)));
				return yield* printJson(report);
			})
		)
);

export const runAuditSprites = Effect.fn("Cli.workflow.audit_sprites")(
	(command: AuditSpritesCommand) =>
		observeCliOperation(
			command._tag,
			Effect.gen(function* () {
				const { auditPaperSprites } = yield* Effect.promise(
					() => import("@ue-shed/asset-audits")
				);
				const report = yield* auditPaperSprites({
					projectRoot: command.projectRoot,
					resizeSpriteData: !command.noSpriteResize
				}).pipe(Effect.provide(readerLayer(command.reader)));
				return yield* printJson(report);
			})
		)
);

export const runAuditTextureLog = Effect.fn("Cli.workflow.audit_texture_log")(
	(command: AuditTextureLogCommand) =>
		observeCliOperation(
			command._tag,
			Effect.gen(function* () {
				const fs = yield* FileSystem.FileSystem;
				const log = yield* fs.readFileString(command.logFile).pipe(
					Effect.mapError(
						(cause) =>
							new CliCommandError({
								cause,
								recovery: "Pass the path of an Unreal log file this user can read.",
								retrySafe: false,
								nextStep: "fix_input",
								code: "cli_command_failed",
								message: `The log file ${command.logFile} could not be read.`
							})
					)
				);
				const { summarizeTextureMemoryLog } = yield* Effect.promise(
					() => import("@ue-shed/asset-audits")
				);
				return yield* printJson(summarizeTextureMemoryLog(log, command.top));
			})
		)
);
