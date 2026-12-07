import { readFile, stat } from "node:fs/promises";
import { Cause, Effect, Layer, Option, Schema } from "effect";
import { Argument, Command, Flag } from "effect/cli";
import { printJson } from "../cli-runtime.js";
import { observeCliOperation } from "../cli-operation.js";

const decodeJson = Schema.decodeUnknownEffect(Schema.Json);
// Schemas arrive through this command's lazy import, so they can't be compiled at module scope.
const decodeLazySchema = <S extends Schema.Top>(schema: S) => Schema.decodeUnknownEffect(schema);

const request = Command.make(
	"request",
	{
		requestPath: Argument.String("request-json"),
		endpoint: Flag.String("endpoint")
	},
	(args) =>
		observeCliOperation(
			"SceneOverrides",
			Effect.gen(function* () {
				const scene = yield* Effect.promise(() => import("@ue-shed/scene"));
				const { RemoteControlClientLive } = yield* Effect.promise(
					() => import("@ue-shed/unreal-connection")
				);
				const input = yield* Effect.tryPromise(async () => {
					if ((await stat(args.requestPath)).size > 1024 * 1024)
						throw new Error("Scene override request exceeds 1 MiB.");
					return JSON.parse(await readFile(args.requestPath, "utf8"));
				}).pipe(
					Effect.flatMap((value) =>
						decodeJson(value).pipe(
							Effect.mapError((cause) => new Cause.UnknownError(cause))
						)
					)
				);
				const decoded = yield* decodeLazySchema(scene.SceneRequest)(input, {
					onExcessProperty: "error"
				});
				const result = yield* Effect.gen(function* () {
					return yield* (yield* scene.SceneOverrides).execute(decoded);
				}).pipe(
					Effect.provide(
						scene
							.sceneOverridesLayer(args.endpoint)
							.pipe(Layer.provide(RemoteControlClientLive))
					)
				);
				yield* printJson(result);
			})
		)
).pipe(
	Command.withDescription(
		"Execute a validated scene overrides request (describe, flush, acquire, replace, poll, release)."
	)
);

const describe = Command.make(
	"describe",
	{
		endpoint: Flag.String("endpoint"),
		targetWorld: Flag.optional(Flag.String("target-world"))
	},
	(args) =>
		observeCliOperation(
			"SceneOverrides.describe",
			Effect.gen(function* () {
				const scene = yield* Effect.promise(() => import("@ue-shed/scene"));
				const { RemoteControlClientLive } = yield* Effect.promise(
					() => import("@ue-shed/unreal-connection")
				);
				const targetWorld = Option.isSome(args.targetWorld)
					? yield* decodeLazySchema(scene.SceneTargetWorld)(args.targetWorld.value)
					: undefined;
				const result = yield* Effect.gen(function* () {
					return yield* (yield* scene.SceneOverrides).describe(targetWorld);
				}).pipe(
					Effect.provide(
						scene
							.sceneOverridesLayer(args.endpoint)
							.pipe(Layer.provide(RemoteControlClientLive))
					)
				);
				yield* printJson(result);
			})
		)
).pipe(
	Command.withDescription(
		"Describe the connected Unreal scene world, capabilities, scalability, display, and readiness."
	)
);

export const sceneCommand = Command.make("scene").pipe(
	Command.withDescription("Inspect and manage non-destructive Unreal scene overrides."),
	Command.withSubcommands([describe, request])
);
