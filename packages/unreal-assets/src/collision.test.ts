import { describe, expect, it } from "vitest";
import {
	collisionChannelCount,
	collisionConfigFromExplanations,
	collisionSettingsFromConfig,
	findCollisionProfile,
	resolveComponentCollision,
	type CollisionConfig,
	type CollisionConfigExplanation,
	type CollisionConfigKey,
	type CollisionResponse
} from "./collision.js";
import type { EffectiveExport, EffectiveField } from "./package-query.js";

// A small stand-in for the engine's base config: two engine profiles, one profile redirect and one
// channel redirect, plus a project that adds channels, a profile and an edit.
const engineProfiles = [
	'(Name="BlockAllDynamic",CollisionEnabled=QueryAndPhysics,ObjectTypeName="WorldDynamic",CustomResponses=)',
	'(Name="OverlapAllDynamic",CollisionEnabled=QueryOnly,ObjectTypeName="WorldDynamic",CustomResponses=((Channel="WorldStatic",Response=ECR_Overlap),(Channel="Pawn",Response=ECR_Overlap)))',
	'(Name="Trigger",CollisionEnabled=QueryOnly,ObjectTypeName="WorldDynamic",CustomResponses=((Channel="Pawn",Response=ECR_Overlap),(Channel="Visibility",Response=ECR_Ignore)))'
];

function config(
	values: Partial<Record<CollisionConfigKey, ReadonlyArray<string>>>
): CollisionConfig {
	const entries = (key: CollisionConfigKey) => (values[key] ?? []).map((text) => ({ text }));
	return {
		values: {
			Profiles: entries("Profiles"),
			DefaultChannelResponses: entries("DefaultChannelResponses"),
			EditProfiles: entries("EditProfiles"),
			ProfileRedirects: entries("ProfileRedirects"),
			CollisionChannelRedirects: entries("CollisionChannelRedirects")
		}
	};
}

const project = config({
	Profiles: [
		...engineProfiles,
		'(Name="Sensor",CollisionEnabled=QueryOnly,ObjectTypeName="Probe",CustomResponses=((Channel="PawnMovement",Response=ECR_Ignore),(Channel="OldSight",Response=ECR_Block)))'
	],
	DefaultChannelResponses: [
		'(Channel=ECC_GameTraceChannel2,DefaultResponse=ECR_Ignore,bTraceType=True,bStaticObject=False,Name="Sight")',
		'(Channel=ECC_GameTraceChannel1,DefaultResponse=ECR_Overlap,bTraceType=False,bStaticObject=False,Name="Probe")'
	],
	EditProfiles: [
		'(Name="Trigger",CustomResponses=((Channel="Probe",Response=ECR_Block)))',
		'(Name="Trigger",CustomResponses=((Channel="Pawn",Response=ECR_Ignore)))'
	],
	ProfileRedirects: [
		'(OldName="OldSensor",NewName="Sensor")',
		'(OldName="Gone",NewName="NoSuchProfile")'
	],
	CollisionChannelRedirects: [
		'(OldName="PawnMovement",NewName="Pawn")',
		'(OldName="OldSight",NewName="Sight")'
	]
});
const settings = collisionSettingsFromConfig(project, 32);
const PROBE = 14;
const SIGHT = 15;

function responses(answer: ReturnType<typeof resolveComponentCollision>["responses"]) {
	if (!answer.known) throw new Error(answer.detail);
	return answer.value;
}

function response(
	answer: ReturnType<typeof resolveComponentCollision>["responses"],
	index: number
): CollisionResponse {
	return responses(answer)[index]!.response;
}

function component(
	fields: ReadonlyArray<EffectiveField>,
	end: EffectiveExport["chain_end"] = {
		kind: "native_default",
		class_path: "/Script/Engine.BoxComponent"
	},
	chainLength = 1
): EffectiveExport {
	return {
		index: 1,
		name: "Box",
		object_path: "/Game/Maps/L_Test.L_Test.PersistentLevel.Actor.Box",
		class_path: "/Script/Engine.BoxComponent",
		class_name: "BoxComponent",
		chain: Array.from({ length: chainLength }, (_, index) => ({
			object_path: `/Game/BP_Test.BP_Test_C.Box_GEN_VARIABLE${index}`,
			package_name: "/Game/BP_Test",
			via: "construction_script_template" as const,
			class_proven: true
		})),
		chain_end: end,
		fields
	};
}

function saved(path: string, value: string, depth = 1): EffectiveField {
	return { path, source: "saved", value, depth, owner: `/Game/BP_Test.Owner${depth}` };
}

describe("collision settings", () => {
	it("counts 32 channels before UE 5.8 and 64 from it", () => {
		expect(collisionChannelCount({ major: 5, minor: 7 })).toBe(32);
		expect(collisionChannelCount({ major: 5, minor: 8 })).toBe(64);
		expect(collisionSettingsFromConfig(project, 64).channels).toHaveLength(64);
	});

	it("names project channels and gives each its configured default", () => {
		const probe = settings.channels[PROBE]!;
		expect(probe).toMatchObject({ name: "Probe", kind: "project", trace: false });
		expect(probe.defaultResponse).toBe("Overlap");
		expect(settings.channels[SIGHT]).toMatchObject({ name: "Sight", trace: true });
		expect(settings.channels[SIGHT]!.defaultResponse).toBe("Ignore");
		// The gizmo channel is Ignore and every other engine default is Block.
		expect(settings.channels[8]!.defaultResponse).toBe("Ignore");
		expect(settings.channels[16]).toMatchObject({
			name: "GameTraceChannel3",
			kind: "reserved",
			defaultResponse: "Block"
		});
	});

	it("starts a profile from the channel defaults and applies its responses by channel name", () => {
		const sensor = findCollisionProfile(settings, "Sensor")!.profile;
		expect(sensor.objectType).toBe(PROBE);
		expect(sensor.responses[2]!.response).toBe("Ignore"); // PawnMovement -> Pawn
		expect(sensor.responses[SIGHT]!.response).toBe("Block"); // OldSight -> Sight
		expect(sensor.responses[PROBE]!.response).toBe("Overlap"); // channel default
		expect(sensor.responses[PROBE]!.source).toEqual({ kind: "channel_default" });
	});

	it("applies only the first edit of an engine profile", () => {
		const trigger = findCollisionProfile(settings, "Trigger")!.profile;
		expect(trigger.responses[PROBE]).toMatchObject({
			response: "Block",
			source: { kind: "edit_profile", profile: "Trigger" }
		});
		expect(trigger.responses[2]).toMatchObject({
			response: "Overlap",
			source: { kind: "profile", profile: "Trigger" }
		});
	});

	it("lets a later profile replace an earlier one of the same name", () => {
		const replaced = collisionSettingsFromConfig(
			config({
				Profiles: [
					...engineProfiles,
					'(Name="Trigger",CollisionEnabled=NoCollision,ObjectTypeName="WorldStatic")'
				]
			}),
			32
		);
		expect(replaced.profiles.filter((profile) => profile.name === "Trigger")).toHaveLength(1);
		expect(findCollisionProfile(replaced, "trigger")!.profile.collisionEnabled).toBe(
			"NoCollision"
		);
	});

	it("drops profiles Unreal rejects and redirects to profiles that do not exist", () => {
		const rejected = collisionSettingsFromConfig(
			config({
				Profiles: [
					'(Name="Custom",CollisionEnabled=QueryOnly)',
					'(Name="TraceType",CollisionEnabled=QueryOnly,ObjectTypeName="Visibility")',
					'(Name="Missing",CollisionEnabled=QueryOnly,ObjectTypeName="NoChannel")',
					'(Name="Unnamed",CollisionEnabled=QueryOnly,ObjectTypeName="")'
				],
				ProfileRedirects: ['(OldName="Old",NewName="TraceType")']
			}),
			32
		);
		expect(rejected.profiles.map((profile) => profile.name)).toEqual(["Unnamed"]);
		expect(rejected.profiles[0]!.objectType).toBe(0);
		expect(rejected.profileRedirects).toEqual([]);
		expect(rejected.diagnostics.map((diagnostic) => diagnostic.key)).toEqual([
			"Profiles",
			"Profiles",
			"Profiles",
			"ProfileRedirects"
		]);
		expect(settings.profileRedirects.map((redirect) => redirect.from)).toEqual(["OldSensor"]);
	});
});

describe("component collision", () => {
	it("takes everything from a named profile and ignores the saved members", () => {
		const result = resolveComponentCollision(
			component([
				saved("BodyInstance.CollisionProfileName", "Trigger"),
				saved("BodyInstance.CollisionEnabled", "ECollisionEnabled::NoCollision", 0),
				saved("BodyInstance.CollisionResponses.ResponseArray[0].Channel", "Pawn", 0),
				saved("BodyInstance.CollisionResponses.ResponseArray[0].Response", "ECR_Block", 0)
			]),
			settings
		);
		expect(result.status).toBe("complete");
		expect(result.collisionEnabled).toMatchObject({ known: true, value: "QueryOnly" });
		expect(result.objectType).toMatchObject({ value: { index: 1, channel: "WorldDynamic" } });
		expect(response(result.responses, 2)).toBe("Overlap");
		expect(response(result.responses, PROBE)).toBe("Block");
		expect(result.profile).toMatchObject({
			value: { savedName: "Trigger", name: "Trigger", applied: true },
			source: { kind: "saved", depth: 1 }
		});
	});

	it("follows a profile redirect", () => {
		const result = resolveComponentCollision(
			component([saved("BodyInstance.CollisionProfileName", "OldSensor", 0)]),
			settings
		);
		expect(result.profile).toMatchObject({ value: { name: "Sensor", applied: true } });
		expect(result.objectType).toMatchObject({
			value: { index: PROBE, channel: "Probe" },
			source: { kind: "profile", profile: "Sensor", redirectedFrom: "OldSensor" }
		});
	});

	it("uses the saved members over channel defaults for Custom", () => {
		const result = resolveComponentCollision(
			component([
				saved("BodyInstance.CollisionEnabled", "PhysicsOnly"),
				saved("BodyInstance.ObjectType", "ECC_Vehicle"),
				saved("BodyInstance.CollisionProfileName", "Custom"),
				saved("BodyInstance.CollisionResponses.ResponseArray[0].Channel", "Probe"),
				saved("BodyInstance.CollisionResponses.ResponseArray[0].Response", "ECR_Block"),
				saved("BodyInstance.CollisionResponses.ResponseArray[1].Channel", "PawnMovement"),
				saved("BodyInstance.CollisionResponses.ResponseArray[1].Response", "ECR_Ignore")
			]),
			settings
		);
		expect(result.status).toBe("complete");
		expect(result.profile).toMatchObject({ value: { name: "Custom", applied: false } });
		expect(result.collisionEnabled).toMatchObject({ value: "PhysicsOnly" });
		expect(result.objectType).toMatchObject({ value: { index: 6, channel: "Vehicle" } });
		expect(response(result.responses, PROBE)).toBe("Block");
		expect(response(result.responses, 2)).toBe("Ignore");
		expect(response(result.responses, SIGHT)).toBe("Ignore"); // channel default
		expect(response(result.responses, 0)).toBe("Block"); // engine default
	});

	it("treats a saved empty response array as all channel defaults", () => {
		const result = resolveComponentCollision(
			component([
				saved("BodyInstance.CollisionProfileName", "Custom", 0),
				saved("BodyInstance.CollisionEnabled", "QueryOnly", 0),
				saved("BodyInstance.ObjectType", "ECC_WorldStatic", 0),
				saved("BodyInstance.CollisionResponses.ResponseArray", "[]", 0)
			]),
			settings
		);
		expect(result.status).toBe("complete");
		expect(responses(result.responses).map((entry) => entry.response)).toEqual(
			settings.channels.map((channel) => channel.defaultResponse)
		);
	});

	it("reports a saved profile the config lacks and answers as Unreal does, as Custom", () => {
		const result = resolveComponentCollision(
			component([
				saved("BodyInstance.CollisionProfileName", "PluginProfile", 0),
				saved("BodyInstance.CollisionEnabled", "QueryOnly", 0),
				saved("BodyInstance.ObjectType", "ECC_Pawn", 0),
				saved("BodyInstance.CollisionResponses.ResponseArray[0].Channel", "Nowhere", 0),
				saved("BodyInstance.CollisionResponses.ResponseArray[0].Response", "ECR_Ignore", 0)
			]),
			settings
		);
		expect(result.status).toBe("partial");
		expect(result.profile).toMatchObject({
			value: { savedName: "PluginProfile", name: "Custom" }
		});
		expect(result.notes.map((note) => note.code)).toEqual([
			"unknown_profile",
			"unknown_channel"
		]);
		expect(result.objectType).toMatchObject({ value: { index: 2 } });
	});

	it("leaves a profile set only in native code unknown unless the host names it", () => {
		const atDefault = component([{ path: "BodyInstance", source: "class_default" }]);
		const unknown = resolveComponentCollision(atDefault, settings);
		expect(unknown.status).toBe("unknown");
		expect(unknown.collisionEnabled).toMatchObject({ known: false, reason: "native_default" });

		const known = resolveComponentCollision(atDefault, settings, {
			nativeProfiles: { "/Script/Engine.BoxComponent": "OverlapAllDynamic" }
		});
		expect(known.status).toBe("complete");
		expect(known.profile).toMatchObject({
			source: { kind: "native_profile", profile: "OverlapAllDynamic" }
		});
		expect(known.collisionEnabled).toMatchObject({ value: "QueryOnly" });
	});

	it("never guesses for a component a native constructor created", () => {
		const result = resolveComponentCollision(
			component(
				[{ path: "BodyInstance", source: "native_constructor" }],
				{
					kind: "native_default",
					class_path: "/Script/Engine.BoxComponent",
					native_constructor: true
				},
				0
			),
			settings,
			{ nativeProfiles: { "/Script/Engine.BoxComponent": "OverlapAllDynamic" } }
		);
		expect(result.status).toBe("unknown");
		expect(result.profile).toMatchObject({ known: false, reason: "native_constructor" });
	});

	it("fills Custom members no package saves from the host-named native profile", () => {
		const custom = component([
			saved("BodyInstance.CollisionProfileName", "Custom"),
			saved("BodyInstance.ObjectType", "ECC_GameTraceChannel1")
		]);
		const withoutHost = resolveComponentCollision(custom, settings);
		expect(withoutHost.status).toBe("partial");
		expect(withoutHost.objectType).toMatchObject({ value: { index: PROBE, channel: "Probe" } });
		expect(withoutHost.collisionEnabled).toMatchObject({ known: false });

		const withHost = resolveComponentCollision(custom, settings, {
			nativeProfiles: { "/Script/Engine.BoxComponent": "OverlapAllDynamic" }
		});
		expect(withHost.status).toBe("complete");
		expect(withHost.collisionEnabled).toMatchObject({
			value: "QueryOnly",
			source: { kind: "native_profile" }
		});
		expect(response(withHost.responses, 0)).toBe("Overlap");
	});

	it("notes a Custom value inherited from below the link that saved Custom", () => {
		const result = resolveComponentCollision(
			component(
				[
					saved("BodyInstance.CollisionProfileName", "Custom", 0),
					saved("BodyInstance.CollisionEnabled", "QueryOnly", 0),
					saved("BodyInstance.ObjectType", "ECC_Pawn", 2),
					saved("BodyInstance.CollisionResponses.ResponseArray", "[]", 0)
				],
				undefined,
				2
			),
			settings
		);
		expect(result.status).toBe("partial");
		expect(result.notes.map((note) => note.code)).toEqual(["inherited_across_profile"]);
	});

	it("defers to the mesh for a static mesh component using default collision", () => {
		const result = resolveComponentCollision(
			component([
				saved("bUseDefaultCollision", "true", 0),
				saved("BodyInstance.CollisionProfileName", "Trigger")
			]),
			settings
		);
		expect(result.collisionEnabled).toMatchObject({ reason: "mesh_default_collision" });
	});

	it("never takes a default past an archetype that could not be read", () => {
		// The placed box saved its profile; the template below it was saved before UE 4.27, so
		// what it saved of the body instance is unknown, though the chain ends at a native class.
		const result = resolveComponentCollision(
			component([
				saved("BodyInstance.CollisionProfileName", "Custom", 0),
				{
					path: "BodyInstance",
					source: "unresolved",
					reason: "unsupported_version",
					unresolved_path: "/Game/BP_Test.BP_Test_C.Box_GEN_VARIABLE0"
				}
			]),
			settings,
			{ nativeProfiles: { "/Script/Engine.BoxComponent": "OverlapAllDynamic" } }
		);
		expect(result.status).not.toBe("complete");
		expect(result.collisionEnabled).toMatchObject({ known: false, reason: "unresolved" });
		expect(result.objectType).toMatchObject({ known: false, reason: "unresolved" });
		expect(result.responses).toMatchObject({ known: false, reason: "unresolved" });
		if (!result.objectType.known)
			expect(result.objectType.detail).toContain("unsupported_version");
	});

	it("reports a broken archetype chain", () => {
		const result = resolveComponentCollision(
			component([{ path: "BodyInstance", source: "unresolved" }], {
				kind: "unresolved",
				reason: "missing_package",
				path: "/Game/Missing"
			}),
			settings
		);
		expect(result.status).toBe("unknown");
		expect(result.objectType).toMatchObject({ reason: "unresolved" });
	});
});

describe("collision config from Config Explorer", () => {
	it("keeps the effective values with the line that wrote each one", () => {
		const explanation = (values: ReadonlyArray<string>): CollisionConfigExplanation => ({
			status: "complete",
			effectiveValue: values.length === 0 ? { kind: "missing" } : { kind: "array", values },
			contributions: values.map((value, index) => ({
				source: { scope: "project", path: "Config/DefaultEngine.ini" },
				location: { line: index + 10 },
				inputValue: value,
				remainsEffective: true
			})),
			layers: [
				{
					layer: "Base",
					source: { scope: "engine", path: "Config/BaseEngine.ini" },
					status: "unreadable"
				}
			]
		});
		const result = collisionConfigFromExplanations({
			Profiles: explanation(['(Name="A")', '(Name="B")']),
			DefaultChannelResponses: explanation([]),
			EditProfiles: explanation([]),
			ProfileRedirects: explanation([]),
			CollisionChannelRedirects: explanation([])
		});
		expect(result.values.Profiles).toEqual([
			{
				text: '(Name="A")',
				origin: { scope: "project", path: "Config/DefaultEngine.ini", line: 10 }
			},
			{
				text: '(Name="B")',
				origin: { scope: "project", path: "Config/DefaultEngine.ini", line: 11 }
			}
		]);
		expect(result.gaps).toEqual(["engine:Config/BaseEngine.ini is unreadable"]);
	});
});
