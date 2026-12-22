// The oracle is the editor: it loaded the composed-state map in a fresh process and wrote what
// every primitive component's body instance resolved to, and the collision config it read. The
// engine matrix reruns this against each engine's own fixture and evidence.

import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { it as effectIt } from "@effect/vitest";
import { Effect } from "effect";
import { describe, expect } from "vitest";
import {
	collisionChannelCount,
	collisionSettingsFromConfig,
	resolveComponentCollision,
	type CollisionConfigKey
} from "./collision.js";
import { readEffectiveProperties } from "./package-query.js";

interface EvidenceCollision {
	readonly profile: string;
	readonly enabled: string;
	readonly object_type: number;
	readonly responses: ReadonlyArray<string>;
}

interface Evidence {
	readonly producer: string;
	readonly components: ReadonlyArray<{
		readonly path: string;
		readonly class: string;
		readonly collision?: EvidenceCollision;
	}>;
	readonly collision_config: {
		readonly values: Readonly<Record<CollisionConfigKey, ReadonlyArray<string>>>;
		readonly channels: ReadonlyArray<string>;
	};
	readonly native_collision_profiles: Readonly<Record<string, string>>;
}

const executable = process.env.UE_SHED_UASSET_EXECUTABLE;
const fixtureRoot = resolve(
	process.env.UE_SHED_UASSET_FIXTURE_ROOT ??
		join(import.meta.dirname, "../../../fixtures/unreal-project")
);
const evidenceDirectory =
	process.env.UE_SHED_NATIVE_EVIDENCE_DIR ?? join(fixtureRoot, "FixtureExpected/parser-targets");

function readEvidence(): Evidence {
	// SAFETY: the fixture editor's WriteComposedStateEvidence writes this file.
	return JSON.parse(
		readFileSync(join(evidenceDirectory, "composed-state.json"), "utf8")
	) as Evidence;
}

function engineVersion(producer: string) {
	const match = /^Unreal (\d+)\.(\d+)\./u.exec(producer);
	if (match === null) throw new Error(`No engine version in ${producer}`);
	return { major: Number(match[1]), minor: Number(match[2]) };
}

const withoutPrefix = (text: string) => text.replace(/^ECR_/u, "");

describe.skipIf(!executable)("collision parity with the editor", () => {
	effectIt.effect("answers every primitive component the way the loaded editor did", () =>
		Effect.gen(function* () {
			const evidence = readEvidence();
			const channelCount = collisionChannelCount(engineVersion(evidence.producer));
			const entries = (key: CollisionConfigKey) =>
				evidence.collision_config.values[key].map((text) => ({ text }));
			const settings = collisionSettingsFromConfig(
				{
					values: {
						Profiles: entries("Profiles"),
						DefaultChannelResponses: entries("DefaultChannelResponses"),
						EditProfiles: entries("EditProfiles"),
						ProfileRedirects: entries("ProfileRedirects"),
						CollisionChannelRedirects: entries("CollisionChannelRedirects")
					}
				},
				channelCount
			);
			expect(settings.diagnostics).toEqual([]);
			expect(settings.channels.map((channel) => channel.name)).toEqual(
				evidence.collision_config.channels
			);

			const effective = yield* readEffectiveProperties(
				join(fixtureRoot, "Content/Fixture/Composed/L_ComposedState.umap"),
				{
					fields: ["BodyInstance", "bUseDefaultCollision"],
					project: fixtureRoot,
					reader: executable!
				}
			);
			const answered: string[] = [];
			const unanswered: string[] = [];
			for (const component of evidence.components) {
				const expected = component.collision;
				if (expected === undefined) continue;
				const objectPath = component.path.replaceAll(":", ".");
				const saved = effective.exports.find((entry) => entry.object_path === objectPath);
				expect(saved, objectPath).toBeDefined();
				const result = resolveComponentCollision(saved!, settings, {
					nativeProfiles: evidence.native_collision_profiles
				});
				const name = objectPath.slice(objectPath.indexOf("PersistentLevel.") + 16);
				if (result.status === "unknown") {
					// Only a native constructor may hide an answer from saved packages.
					expect(result.collisionEnabled, name).toMatchObject({
						known: false,
						reason: "native_constructor"
					});
					unanswered.push(name);
					continue;
				}
				expect(result.status, name).toBe("complete");
				answered.push(name);
				expect(result.profile.known && result.profile.value.name, name).toBe(
					expected.profile
				);
				expect(result.collisionEnabled.known && result.collisionEnabled.value, name).toBe(
					expected.enabled
				);
				expect(result.objectType.known && result.objectType.value.index, name).toBe(
					expected.object_type
				);
				expect(
					result.responses.known && result.responses.value.map((entry) => entry.response),
					name
				).toEqual(expected.responses.map(withoutPrefix));
			}
			// Every Blueprint and placed shape answers; the engine actors' own components are made
			// by native constructors.
			expect(answered.sort()).toEqual(
				[
					"ComposedDerived.ChildSphere",
					...["ComposedPlain", "ComposedMirrored", "ComposedDerived"].flatMap((actor) =>
						[
							"ComposedAbsoluteBox",
							"ComposedBox",
							"ComposedCapsule",
							"ComposedSphere"
						].map((component) => `${actor}.${component}`)
					)
				].sort()
			);
			expect(unanswered.sort()).toEqual(
				[
					"Brush_0.BrushComponent0",
					...["ComposedTrigger", "ComposedSizedTrigger", "ComposedAttached"].flatMap(
						(actor) => [`${actor}.CollisionComp`, `${actor}.Sprite`]
					)
				].sort()
			);
		})
	);
});
