import {
	ConfigExplorer,
	ConfigExplorerNodeLive,
	ConfigFamily,
	ConfigKey,
	ConfigPlatform,
	ConfigSection
} from "@ue-shed/config-explorer";
import { EngineInstallationDiscovery, EngineInstallationDiscoveryLive } from "@ue-shed/engine";
import {
	COLLISION_CONFIG_KEYS,
	COLLISION_PROFILE_SECTION,
	collisionChannelCount,
	collisionConfigFromExplanations,
	collisionSettingsFromConfig,
	readEffectiveProperties,
	resolveComponentCollision,
	resolveScanTarget,
	type CollisionAnswer,
	type CollisionAnswerSource,
	type CollisionConfigExplanation,
	type CollisionConfigKey,
	type CollisionSettings,
	type ComponentCollision
} from "@ue-shed/unreal-assets";
import { Effect, Layer } from "effect";
import { readdir, stat } from "node:fs/promises";
import { dirname, extname, join, resolve } from "node:path";
import { observeCliOperation } from "../cli-observe.js";
import { CliCommandError, CliRuntime, printJson } from "../cli-runtime.js";
import type { CliCommand } from "../command-model.js";

export type AssetsCollisionCommand = Extract<CliCommand, { readonly _tag: "AssetsCollision" }>;

/** The platform whose config the editor reads on a Windows host. */
const DEFAULT_PLATFORM = "Windows";

function commandError(
	message: string,
	recovery: string,
	cause?: unknown,
	nextStep: CliCommandError["nextStep"] = "fix_input"
): CliCommandError {
	return new CliCommandError({
		message,
		recovery,
		retrySafe: false,
		nextStep,
		code: "cli_command_failed",
		...(cause === undefined ? undefined : { cause })
	});
}

function guided(error: {
	readonly message: string;
	readonly recovery: string;
	readonly nextStep: CliCommandError["nextStep"];
}): CliCommandError {
	return commandError(error.message, error.recovery, error, error.nextStep);
}

/** The project a collision read is for: its root and the `.uproject` that names it. */
export interface CollisionProject {
	readonly projectRoot: string;
	readonly projectDescriptor: string;
}

const MULTIPLE_DESCRIPTORS_RECOVERY =
	"Pass --project with the project's .uproject file, which names one project in a folder that holds several.";

function isDescriptor(path: string): boolean {
	return extname(path).toLowerCase() === ".uproject";
}

/**
 * Finds the project of a collision read. `--project` may be the project's `.uproject` or its
 * folder; without it, the folders above the asset are searched. A folder must hold exactly one
 * `.uproject`, so a project root with several descriptors is read through `--project <file>`.
 */
export const resolveCollisionProject = Effect.fn("Cli.collision.project")(function* (input: {
	readonly path: string;
	readonly project?: string;
}): Effect.fn.Return<CollisionProject, CliCommandError> {
	if (input.project !== undefined && isDescriptor(input.project)) {
		const projectDescriptor = resolve(input.project);
		const isFile = yield* Effect.promise(() =>
			stat(projectDescriptor).then(
				(details) => details.isFile(),
				() => false
			)
		);
		if (!isFile) {
			return yield* Effect.fail(
				commandError(
					`--project ${projectDescriptor} is not a readable .uproject file.`,
					"Pass the project's .uproject file, or the folder that holds it."
				)
			);
		}
		return { projectRoot: dirname(projectDescriptor), projectDescriptor };
	}
	const target = yield* resolveScanTarget(input.project ?? input.path).pipe(
		Effect.mapError((error) =>
			commandError(error.message, MULTIPLE_DESCRIPTORS_RECOVERY, error)
		)
	);
	const descriptors = yield* Effect.promise(() =>
		readdir(target.projectRoot, { withFileTypes: true }).then(
			(entries) =>
				entries
					.filter((entry) => entry.isFile() && isDescriptor(entry.name))
					.map((entry) => entry.name),
			() => []
		)
	);
	const [descriptor, ...others] = descriptors;
	if (descriptor === undefined || others.length > 0) {
		return yield* Effect.fail(
			commandError(
				`${target.projectRoot} holds ${descriptors.length} .uproject files, not one.`,
				MULTIPLE_DESCRIPTORS_RECOVERY
			)
		);
	}
	return {
		projectRoot: target.projectRoot,
		projectDescriptor: join(target.projectRoot, descriptor)
	};
});

/**
 * The project's collision channels and profiles: the merged `[/Script/Engine.CollisionProfile]`
 * arrays of the engine's Base config and the project's Default config, read by Config Explorer
 * for one platform, sized to the engine's channel count.
 */
export const readProjectCollisionSettings = Effect.fn("Cli.collision.settings")(function* (input: {
	/** The project's `.uproject`, which names the project even beside other descriptors. */
	readonly projectDescriptor: string;
	readonly engineRoot: string;
	readonly platform: string;
}) {
	const engine = yield* (yield* EngineInstallationDiscovery)
		.resolve({ projectDescriptor: input.projectDescriptor, explicitRoot: input.engineRoot })
		.pipe(Effect.mapError(guided));
	const explorer = yield* ConfigExplorer;
	const explain = (key: CollisionConfigKey) =>
		explorer
			.explain({
				project: input.projectDescriptor,
				engineRoot: engine.root,
				platform: ConfigPlatform.make(input.platform),
				family: ConfigFamily.make("Engine"),
				section: ConfigSection.make(COLLISION_PROFILE_SECTION),
				key: ConfigKey.make(key)
			})
			.pipe(
				Effect.mapError((error) =>
					commandError(error.message, error.recovery, error, error.nextStep)
				)
			);
	const explanations = {
		Profiles: yield* explain("Profiles"),
		DefaultChannelResponses: yield* explain("DefaultChannelResponses"),
		EditProfiles: yield* explain("EditProfiles"),
		ProfileRedirects: yield* explain("ProfileRedirects"),
		CollisionChannelRedirects: yield* explain("CollisionChannelRedirects")
	} satisfies Record<CollisionConfigKey, CollisionConfigExplanation>;
	const config = collisionConfigFromExplanations(explanations);
	return {
		engine: { root: engine.root, version: engine.version },
		config,
		settings: collisionSettingsFromConfig(config, collisionChannelCount(engine.version)),
		// Config Explorer reads engine and project layers only; a plugin's config can add
		// profiles or channels too.
		notRead: explanations.Profiles.authorities
			.filter((authority) => authority.status === "unsupported")
			.map((authority) => authority.detail)
	};
});

function nativeProfiles(entries: ReadonlyArray<string>) {
	const profiles: Record<string, string> = {};
	for (const entry of entries) {
		const equals = entry.indexOf("=");
		if (equals <= 0 || equals === entry.length - 1) {
			return Effect.fail(
				commandError(
					`--native-profile ${entry} is not <class path>=<profile>.`,
					"Pass, for example, --native-profile /Script/Engine.BoxComponent=OverlapAllDynamic."
				)
			);
		}
		profiles[entry.slice(0, equals)] = entry.slice(equals + 1);
	}
	return Effect.succeed(profiles);
}

/**
 * Whether saved packages say anything about this export's body instance, or an object it
 * inherits from could not be read, which is never hidden.
 */
function hasBodyInstance(
	collision: ComponentCollision,
	savedBody: boolean,
	unreadableBody: boolean
): boolean {
	return savedBody || unreadableBody || collision.profile.known;
}

function sourceText(source: CollisionAnswerSource): string {
	switch (source.kind) {
		case "saved":
			return source.depth === 0 ? "saved" : `saved <${source.depth}>`;
		case "native_profile":
			return `native default of ${source.classPath}`;
		case "profile": {
			const origin =
				source.origin === undefined ? "" : ` ${source.origin.path}:${source.origin.line}`;
			const redirect =
				source.redirectedFrom === undefined
					? ""
					: ` (redirected from ${source.redirectedFrom})`;
			return `profile ${source.profile}${redirect}${origin}`;
		}
	}
}

function answerText<T>(answer: CollisionAnswer<T>, value: (value: T) => string): string {
	return answer.known
		? `${value(answer.value)}  [${sourceText(answer.source)}]`
		: `unknown: ${answer.detail}`;
}

function componentText(collision: ComponentCollision): string {
	const lines = [`${collision.objectPath} (${collision.classPath})  ${collision.status}`];
	lines.push(
		`  profile    ${answerText(collision.profile, (use) =>
			use.savedName === use.name ? use.name : `${use.name} (saved ${use.savedName})`
		)}`
	);
	lines.push(`  enabled    ${answerText(collision.collisionEnabled, (value) => value)}`);
	lines.push(`  object     ${answerText(collision.objectType, (value) => value.channel)}`);
	if (collision.responses.known) {
		const named = collision.responses.value.filter((entry) => entry.kind !== "reserved");
		for (const response of ["Block", "Overlap", "Ignore"] as const) {
			const channels = named
				.filter((entry) => entry.response === response)
				.map((entry) => entry.channel);
			if (channels.length > 0)
				lines.push(`  ${response.toLowerCase().padEnd(10)} ${channels.join(", ")}`);
		}
	} else {
		lines.push(`  responses  unknown: ${collision.responses.detail}`);
	}
	for (const note of collision.notes) lines.push(`  note: ${note.message}`);
	return lines.join("\n");
}

function settingsText(settings: CollisionSettings): string {
	const project = settings.channels.filter((channel) => channel.kind === "project");
	const lines = [
		`${settings.profiles.length} profiles; project channels: ${
			project.length === 0
				? "none"
				: project
						.map((channel) => `${channel.name} (${channel.trace ? "trace" : "object"})`)
						.join(", ")
		}`
	];
	for (const diagnostic of settings.diagnostics)
		lines.push(`config: ${diagnostic.key} ${diagnostic.text}: ${diagnostic.message}`);
	for (const gap of settings.gaps) lines.push(`config gap: ${gap}`);
	return lines.join("\n");
}

export const runAssetsCollision = Effect.fn("Cli.workflow.assets_collision")(
	(command: AssetsCollisionCommand) =>
		observeCliOperation(
			command._tag,
			Effect.gen(function* () {
				const runtime = yield* CliRuntime;
				const profiles = yield* nativeProfiles(command.nativeProfiles ?? []);
				const target = yield* resolveCollisionProject({
					path: command.path,
					...(command.projectRoot === undefined
						? undefined
						: { project: command.projectRoot })
				});
				const { engine, settings, notRead } = yield* readProjectCollisionSettings({
					projectDescriptor: target.projectDescriptor,
					engineRoot: command.engineRoot,
					platform: command.platform ?? DEFAULT_PLATFORM
				});
				const effective = yield* readEffectiveProperties(command.path, {
					fields: ["BodyInstance", "bUseDefaultCollision"],
					classPattern: command.classPattern ?? "Component$",
					...(command.namePattern === undefined
						? undefined
						: { namePattern: command.namePattern }),
					project: target.projectRoot,
					engine: engine.root,
					...(command.reader === undefined ? undefined : { reader: command.reader })
				}).pipe(Effect.mapError(guided));
				const components: ComponentCollision[] = [];
				let skipped = 0;
				for (const entry of effective.exports) {
					const collision = resolveComponentCollision(entry, settings, {
						nativeProfiles: profiles
					});
					const savedBody = entry.fields.some(
						(field) => field.source === "saved" && field.path.startsWith("BodyInstance")
					);
					const unreadableBody = entry.fields.some(
						(field) =>
							field.source === "unresolved" && field.path.startsWith("BodyInstance")
					);
					// Without --class, a component that saves nothing of a body instance may not have
					// one: saved packages do not record the native class hierarchy.
					if (
						command.classPattern === undefined &&
						!hasBodyInstance(collision, savedBody, unreadableBody)
					) {
						skipped++;
						continue;
					}
					components.push(collision);
				}
				if (command.format === "json") {
					return yield* printJson({
						schemaVersion: 1,
						path: effective.path,
						packageName: effective.package_name,
						engine,
						platform: command.platform ?? DEFAULT_PLATFORM,
						settings,
						notRead,
						components,
						skipped
					});
				}
				const sections = [
					[
						settingsText(settings),
						...notRead.map((detail) => `not read: ${detail}`)
					].join("\n"),
					...components.map(componentText)
				];
				if (skipped > 0)
					sections.push(
						`${skipped} component(s) save no body instance value and have no --native-profile; pass --class to list them.`
					);
				yield* runtime.print(`${sections.join("\n\n")}\n`);
			}).pipe(
				Effect.provide(
					Layer.mergeAll(ConfigExplorerNodeLive, EngineInstallationDiscoveryLive)
				)
			)
		)
);
