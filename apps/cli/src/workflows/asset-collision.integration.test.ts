// Config Explorer layers the engine's Base config and the project's Default config itself. The
// editor wrote the same arrays as it merged them; both must give the same collision settings.
// The engine matrix runs this per engine with its own fixture evidence.

import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { it } from "@effect/vitest";
import { ConfigExplorerNodeLive } from "@ue-shed/config-explorer";
import { EngineInstallationDiscoveryLive } from "@ue-shed/engine";
import {
	COLLISION_CONFIG_KEYS,
	collisionSettingsFromConfig,
	type CollisionConfigKey,
	type CollisionSettings
} from "@ue-shed/unreal-assets";
import { Effect, Layer } from "effect";
import { describe, expect } from "vitest";
import { readProjectCollisionSettings } from "./asset-collision.js";

const engineRoot = process.env.UE_SHED_UNREAL_ENGINE_ROOT;
const fixtureRoot = resolve(
	process.env.UE_SHED_UASSET_FIXTURE_ROOT ??
		join(import.meta.dirname, "../../../../fixtures/unreal-project")
);
const evidenceDirectory =
	process.env.UE_SHED_NATIVE_EVIDENCE_DIR ?? join(fixtureRoot, "FixtureExpected/parser-targets");

interface Evidence {
	readonly producer: string;
	readonly collision_config: {
		readonly values: Readonly<Record<CollisionConfigKey, ReadonlyArray<string>>>;
	};
}

/** Settings without config line origins, which only Config Explorer knows. */
function withoutOrigins(settings: CollisionSettings): string {
	return JSON.stringify(settings, undefined, "\t")
		.replaceAll(/,\s*"origin": \{[^{}]*\}/g, "")
		.replaceAll(/\{\s*"origin": \{[^{}]*\},?/g, "{");
}

describe.skipIf(engineRoot === undefined)("collision settings from Config Explorer", () => {
	it.effect("match the collision config the editor merged", () =>
		Effect.gen(function* () {
			// SAFETY: the fixture editor's WriteComposedStateEvidence writes this file.
			const evidence = JSON.parse(
				readFileSync(join(evidenceDirectory, "composed-state.json"), "utf8")
			) as Evidence;
			const read = yield* readProjectCollisionSettings({
				projectDescriptor: join(fixtureRoot, "UEShedFixture.uproject"),
				engineRoot: engineRoot!,
				platform: "Windows"
			});
			expect(evidence.producer).toContain(
				`Unreal ${read.engine.version.major}.${read.engine.version.minor}.`
			);
			for (const key of COLLISION_CONFIG_KEYS) {
				expect(
					read.config.values[key].map((entry) => entry.text),
					key
				).toEqual(evidence.collision_config.values[key]);
			}
			expect(read.config.gaps).toEqual([]);
			const fromEditor = collisionSettingsFromConfig(
				{
					values: {
						Profiles: evidence.collision_config.values.Profiles.map((text) => ({
							text
						})),
						DefaultChannelResponses:
							evidence.collision_config.values.DefaultChannelResponses.map(
								(text) => ({ text })
							),
						EditProfiles: evidence.collision_config.values.EditProfiles.map((text) => ({
							text
						})),
						ProfileRedirects: evidence.collision_config.values.ProfileRedirects.map(
							(text) => ({
								text
							})
						),
						CollisionChannelRedirects:
							evidence.collision_config.values.CollisionChannelRedirects.map(
								(text) => ({ text })
							)
					}
				},
				read.settings.channels.length
			);
			expect(withoutOrigins(read.settings)).toEqual(withoutOrigins(fromEditor));
		}).pipe(
			Effect.provide(Layer.mergeAll(ConfigExplorerNodeLive, EngineInstallationDiscoveryLive))
		)
	);

	it.effect("read a project folder with two .uproject files through the one named", () =>
		Effect.gen(function* () {
			// A project root beside a second descriptor, as a game and its tools project can be.
			const root = mkdtempSync(join(tmpdir(), "ue-shed-collision-two-descriptors-"));
			try {
				cpSync(join(fixtureRoot, "Config"), join(root, "Config"), { recursive: true });
				cpSync(
					join(fixtureRoot, "UEShedFixture.uproject"),
					join(root, "UEShedFixture.uproject")
				);
				cpSync(
					join(fixtureRoot, "UEShedFixture.uproject"),
					join(root, "UEShedTools.uproject")
				);
				const fromCopy = yield* readProjectCollisionSettings({
					projectDescriptor: join(root, "UEShedFixture.uproject"),
					engineRoot: engineRoot!,
					platform: "Windows"
				});
				const fromFixture = yield* readProjectCollisionSettings({
					projectDescriptor: join(fixtureRoot, "UEShedFixture.uproject"),
					engineRoot: engineRoot!,
					platform: "Windows"
				});
				expect(withoutOrigins(fromCopy.settings)).toEqual(
					withoutOrigins(fromFixture.settings)
				);
				expect(fromCopy.settings.profiles.length).toBeGreaterThan(0);
			} finally {
				rmSync(root, { recursive: true, force: true });
			}
		}).pipe(
			Effect.provide(Layer.mergeAll(ConfigExplorerNodeLive, EngineInstallationDiscoveryLive))
		)
	);
});
