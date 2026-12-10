import { Argument, Command, Flag } from "effect/cli";
import { optionalFlag, optionalValue, readerFields } from "./options.js";
import { lazyWorkflow } from "../lazy-workflows.js";

const runAuditTextures = lazyWorkflow(
	() => import("../workflows/audit.js"),
	(module) => module.runAuditTextures
);

const runAuditCookedTextures = lazyWorkflow(
	() => import("../workflows/audit.js"),
	(module) => module.runAuditCookedTextures
);

const runAuditSprites = lazyWorkflow(
	() => import("../workflows/audit.js"),
	(module) => module.runAuditSprites
);

const auditTexturesCommand = Command.make(
	"textures",
	{
		projectRoot: Argument.String("project-root"),
		ruleFile: Flag.String("rules"),
		reader: optionalFlag("reader")
	},
	({ projectRoot, ruleFile, reader }) =>
		runAuditTextures({
			_tag: "AuditTextures",
			projectRoot,
			ruleFile,
			...readerFields(reader)
		})
).pipe(Command.withDescription("Audit saved Texture2D assets against rule definitions."));

const auditCookedTexturesCommand = Command.make(
	"cooked-textures",
	{
		projectRoot: Argument.String("project-root"),
		policyFile: Flag.String("policy"),
		reader: optionalFlag("reader")
	},
	({ projectRoot, policyFile, reader }) =>
		runAuditCookedTextures({
			_tag: "AuditCookedTextures",
			projectRoot,
			policyFile,
			...readerFields(reader)
		})
).pipe(
	Command.withDescription(
		"Estimate each saved Texture2D's Windows cook (format, mips, memory) and check a project policy."
	)
);

const auditSpritesCommand = Command.make(
	"sprites",
	{
		projectRoot: Argument.String("project-root"),
		noSpriteResize: Flag.Boolean("no-sprite-resize").pipe(
			Flag.withDescription(
				"The project sets bResizeSpriteDataToMatchTextures=False, so Unreal keeps old rectangles."
			),
			Flag.optional
		),
		reader: optionalFlag("reader")
	},
	({ projectRoot, noSpriteResize, reader }) =>
		runAuditSprites({
			_tag: "AuditSprites",
			projectRoot,
			noSpriteResize: optionalValue(noSpriteResize) ?? false,
			...readerFields(reader)
		})
).pipe(
	Command.withDescription(
		"Find Paper2D sprites whose texture changed size since their rectangle was set."
	)
);

export const auditCommand = Command.make("audit").pipe(
	Command.withDescription("Run saved-asset audits."),
	Command.withSubcommands([auditTexturesCommand, auditCookedTexturesCommand, auditSpritesCommand])
);
