// Effective collision of a saved primitive component: its `FBodyInstance` combined with the
// project's `[/Script/Engine.CollisionProfile]` config, by the rules of
// `UCollisionProfile::LoadProfileConfig` and `FBodyInstance::LoadProfileData`. Reads no files.

import type { EffectiveExport, EffectiveField } from "./package-query.js";

/** The config section `UCollisionProfile` loads from the Engine config family. */
export const COLLISION_PROFILE_SECTION = "/Script/Engine.CollisionProfile";

/** The `UCollisionProfile` config arrays that decide a component's collision. */
export const COLLISION_CONFIG_KEYS = [
	"Profiles",
	"DefaultChannelResponses",
	"EditProfiles",
	"ProfileRedirects",
	"CollisionChannelRedirects"
] as const;
/** One of the `UCollisionProfile` config arrays. */
export type CollisionConfigKey = (typeof COLLISION_CONFIG_KEYS)[number];

/** `ECollisionResponse`, without its `ECR_` prefix. */
export type CollisionResponse = "Ignore" | "Overlap" | "Block";

/** `ECollisionEnabled::Type`. */
export type CollisionEnabled =
	| "NoCollision"
	| "QueryOnly"
	| "PhysicsOnly"
	| "QueryAndPhysics"
	| "ProbeOnly"
	| "QueryAndProbe";

const COLLISION_ENABLED: ReadonlyArray<CollisionEnabled> = [
	"NoCollision",
	"QueryOnly",
	"PhysicsOnly",
	"QueryAndPhysics",
	"ProbeOnly",
	"QueryAndProbe"
];

/** Where one config value was written. */
export interface CollisionConfigOrigin {
	readonly scope: "engine" | "project";
	/** Path relative to the engine or project root, such as `Config/DefaultEngine.ini`. */
	readonly path: string;
	readonly line: number;
}

/** One effective value of a config array, as Unreal merged it across the config layers. */
export interface CollisionConfigEntry {
	readonly text: string;
	readonly origin?: CollisionConfigOrigin;
}

/** The merged `[/Script/Engine.CollisionProfile]` arrays the engine reads. */
export interface CollisionConfig {
	readonly values: Readonly<Record<CollisionConfigKey, ReadonlyArray<CollisionConfigEntry>>>;
	/** Config the values may be missing: unreadable layers, unsupported syntax, plugin layers. */
	readonly gaps?: ReadonlyArray<string>;
}

/** `ECollisionChannel` count for an engine version: UE 5.8 added `ECC_GameTraceChannel19-50`. */
export function collisionChannelCount(version: {
	readonly major: number;
	readonly minor: number;
}): number {
	return version.major > 5 || (version.major === 5 && version.minor >= 8) ? 64 : 32;
}

/** Engine channels have fixed names; project channels are named by `DefaultChannelResponses`. */
export type CollisionChannelKind = "engine" | "project" | "reserved";

/** Where a response or a default came from. */
export type CollisionResponseSource =
	| { readonly kind: "engine_default" }
	| { readonly kind: "channel_default"; readonly origin?: CollisionConfigOrigin }
	| {
			readonly kind: "profile";
			readonly profile: string;
			readonly origin?: CollisionConfigOrigin;
	  }
	| {
			readonly kind: "edit_profile";
			readonly profile: string;
			readonly origin?: CollisionConfigOrigin;
	  }
	| { readonly kind: "saved"; readonly owner: string; readonly depth: number };

/** One `ECollisionChannel` and the response a body has when nothing names it. */
export interface CollisionChannel {
	readonly index: number;
	/** The display name: the `ECC_` name for engine and unused channels, else the config name. */
	readonly name: string;
	readonly kind: CollisionChannelKind;
	/** Trace channels cannot be an object type. */
	readonly trace: boolean;
	readonly defaultResponse: CollisionResponse;
	readonly defaultSource: CollisionResponseSource;
}

/** A body's response to one channel. */
export interface ChannelResponse {
	readonly index: number;
	readonly channel: string;
	readonly kind: CollisionChannelKind;
	readonly response: CollisionResponse;
	readonly source: CollisionResponseSource;
}

/** A collision profile after the engine filled it in from config. */
export interface CollisionProfile {
	readonly name: string;
	readonly collisionEnabled: CollisionEnabled;
	readonly objectType: number;
	readonly responses: ReadonlyArray<ChannelResponse>;
	readonly origin?: CollisionConfigOrigin;
}

/** A config value the engine rejects or ignores while loading collision settings. */
export interface CollisionConfigDiagnostic {
	readonly key: CollisionConfigKey;
	readonly text: string;
	readonly message: string;
	readonly origin?: CollisionConfigOrigin;
}

/** The project's collision channels, profiles and redirects as the engine loads them. */
export interface CollisionSettings {
	readonly channels: ReadonlyArray<CollisionChannel>;
	readonly profiles: ReadonlyArray<CollisionProfile>;
	/** `CollisionChannelRedirects`, consulted when no channel has a name. */
	readonly channelRedirects: ReadonlyArray<{
		readonly from: string;
		readonly to: string;
		readonly origin?: CollisionConfigOrigin;
	}>;
	/** `ProfileRedirects` whose new name exists, by old name. */
	readonly profileRedirects: ReadonlyArray<{
		readonly from: string;
		readonly to: string;
		readonly origin?: CollisionConfigOrigin;
	}>;
	readonly diagnostics: ReadonlyArray<CollisionConfigDiagnostic>;
	readonly gaps: ReadonlyArray<string>;
}

function splitTopLevel(text: string): string[] {
	const parts: string[] = [];
	let depth = 0;
	let quoted = false;
	let start = 0;
	for (let index = 0; index < text.length; index++) {
		const character = text[index];
		if (quoted) {
			if (character === "\\") index++;
			else if (character === '"') quoted = false;
			continue;
		}
		if (character === '"') quoted = true;
		else if (character === "(") depth++;
		else if (character === ")") depth--;
		else if (character === "," && depth === 0) {
			parts.push(text.slice(start, index));
			start = index + 1;
		}
	}
	parts.push(text.slice(start));
	return parts.map((part) => part.trim()).filter((part) => part.length > 0);
}

function parenthesized(text: string): string | undefined {
	const trimmed = text.trim();
	return trimmed.startsWith("(") && trimmed.endsWith(")") ? trimmed.slice(1, -1) : undefined;
}

/** `(A=1,B="x,y",C=((D=2)))` as members keyed by lower-case name, the way `ImportText` matches. */
function parseStructText(text: string): ReadonlyMap<string, string> | undefined {
	const body = parenthesized(text);
	if (body === undefined) return undefined;
	const members = new Map<string, string>();
	for (const part of splitTopLevel(body)) {
		const equals = part.indexOf("=");
		if (equals <= 0) continue;
		members.set(part.slice(0, equals).trim().toLowerCase(), part.slice(equals + 1).trim());
	}
	return members;
}

/** `((A=1),(A=2))`, or nothing for `CustomResponses=`. */
function parseStructArrayText(text: string | undefined): ReadonlyArray<string> {
	if (text === undefined || text.trim() === "") return [];
	const body = parenthesized(text);
	return body === undefined ? [] : splitTopLevel(body);
}

function unquote(value: string): string {
	if (value.length < 2 || !value.startsWith('"') || !value.endsWith('"')) return value;
	return value.slice(1, -1).replaceAll(/\\(.)/gu, "$1");
}

function sameName(left: string, right: string): boolean {
	return left.toLowerCase() === right.toLowerCase();
}

/** An `FName` member; `None` and empty text are `NAME_None`. */
function nameValue(value: string | undefined): string | undefined {
	if (value === undefined) return undefined;
	const name = unquote(value).trim();
	return name === "" || sameName(name, "None") ? undefined : name;
}

function enumText(value: string, prefix: string): string {
	const text = unquote(value).trim();
	const separator = text.lastIndexOf("::");
	const name = separator === -1 ? text : text.slice(separator + 2);
	return name.startsWith(prefix) ? name.slice(prefix.length) : name;
}

function responseValue(value: string | undefined): CollisionResponse | undefined {
	if (value === undefined) return undefined;
	const name = enumText(value, "ECR_");
	return (["Ignore", "Overlap", "Block"] as const).find((response) => sameName(response, name));
}

function collisionEnabledValue(value: string | undefined): CollisionEnabled | undefined {
	if (value === undefined) return undefined;
	const name = enumText(value, "");
	return COLLISION_ENABLED.find((candidate) => sameName(candidate, name));
}

function booleanValue(value: string | undefined): boolean {
	return value !== undefined && ["true", "1", "yes"].includes(unquote(value).toLowerCase());
}

/** `ECollisionChannel` names without the `ECC_` prefix, up to and including `MAX`. */
function channelEnumNames(count: number): string[] {
	const names = ["WorldStatic", "WorldDynamic", "Pawn", "Visibility", "Camera"];
	names.push("PhysicsBody", "Vehicle", "Destructible");
	for (let index = 1; index <= 6; index++) names.push(`EngineTraceChannel${index}`);
	for (let index = 1; names.length < count; index++) names.push(`GameTraceChannel${index}`);
	names.push("OverlapAll_Deprecated", "MAX");
	return names;
}

const ENGINE_CHANNEL_COUNT = 8;
const VISIBILITY = 3;
const CAMERA = 4;
/** `COLLISION_GIZMO`, the one channel the engine defaults to Ignore. */
const GIZMO = ENGINE_CHANNEL_COUNT;

interface ChannelTable {
	readonly count: number;
	/** Display names of every enum entry, `MAX` included, as `ChannelDisplayNames`. */
	readonly names: string[];
	readonly channels: CollisionChannel[];
	readonly redirects: Map<string, string>;
}

/** `UCollisionProfile::ReturnContainerIndexFromChannelName`: display names, then a redirect. */
function channelIndex(table: ChannelTable, name: string): number | undefined {
	let index = table.names.findIndex((candidate) => sameName(candidate, name));
	if (index === -1) {
		const redirected = table.redirects.get(name.toLowerCase());
		if (redirected !== undefined) {
			index = table.names.findIndex((candidate) => sameName(candidate, redirected));
		}
	}
	return index === -1 || index >= table.count ? undefined : index;
}

function channelResponses(table: ChannelTable): ChannelResponse[] {
	return table.channels.map((channel) => ({
		index: channel.index,
		channel: channel.name,
		kind: channel.kind,
		response: channel.defaultResponse,
		source: channel.defaultSource
	}));
}

/** One `CustomResponses` array applied over `responses`, by channel display name. */
function applyCustomResponses(
	table: ChannelTable,
	responses: ChannelResponse[],
	text: string | undefined,
	source: CollisionResponseSource,
	report: (message: string) => void
) {
	for (const item of parseStructArrayText(text)) {
		const members = parseStructText(item);
		const channel = nameValue(members?.get("channel"));
		const index = channel === undefined ? undefined : channelIndex(table, channel);
		if (index === undefined) {
			report(`Channel ${channel ?? "None"} is not a collision channel; Unreal skips it.`);
			continue;
		}
		// `FResponseChannel` defaults its response to Block.
		const response = responseValue(members?.get("response")) ?? "Block";
		responses[index] = { ...responses[index]!, response, source };
	}
}

/**
 * The collision channels, profiles and redirects the engine builds from config in
 * `UCollisionProfile::LoadProfileConfig`, for an engine with `channelCount` channels (see
 * {@link collisionChannelCount}).
 */
export function collisionSettingsFromConfig(
	config: CollisionConfig,
	channelCount: number
): CollisionSettings {
	const diagnostics: CollisionConfigDiagnostic[] = [];
	const diagnose = (key: CollisionConfigKey, entry: CollisionConfigEntry, message: string) =>
		diagnostics.push({
			key,
			text: entry.text,
			message,
			...(entry.origin === undefined ? undefined : { origin: entry.origin })
		});

	// Channels: engine names, everything Block except the gizmo channel, then the project's
	// channels in channel order.
	const names = channelEnumNames(channelCount);
	const channels: CollisionChannel[] = names.slice(0, channelCount).map((name, index) => ({
		index,
		name,
		kind: index < ENGINE_CHANNEL_COUNT ? "engine" : "reserved",
		trace: index === VISIBILITY || index === CAMERA || index >= ENGINE_CHANNEL_COUNT,
		defaultResponse: index === GIZMO ? "Ignore" : "Block",
		defaultSource: { kind: "engine_default" }
	}));
	const setups = config.values.DefaultChannelResponses.map((entry) => {
		const members = parseStructText(entry.text);
		const channel = members?.get("channel");
		const index = channel === undefined ? -1 : names.indexOf(enumText(channel, "ECC_"));
		return { entry, members, index };
	});
	// Sorted by channel, as the engine does before it assigns them.
	const sorted = [...setups].sort((left, right) => left.index - right.index);
	const named = new Set<number>();
	for (const setup of sorted) {
		if (setup.members === undefined) {
			diagnose("DefaultChannelResponses", setup.entry, "Not a channel setup struct.");
			continue;
		}
		// IS_VALID_COLLISIONCHANNEL: only channels after Destructible and before OverlapAll.
		if (setup.index <= 7 || setup.index >= channelCount) {
			diagnose(
				"DefaultChannelResponses",
				setup.entry,
				"Only engine and game trace channels can be set up; Unreal ignores this one."
			);
			continue;
		}
		const name = nameValue(setup.members.get("name"));
		if (name !== undefined) {
			if (named.has(setup.index)) {
				diagnose(
					"DefaultChannelResponses",
					setup.entry,
					"Another setup already names this channel; Unreal keeps one of them, in an order its sort does not define."
				);
				continue;
			}
			named.add(setup.index);
			names[setup.index] = name;
		} else {
			diagnose("DefaultChannelResponses", setup.entry, "The channel has no name.");
		}
		const response = responseValue(setup.members.get("defaultresponse")) ?? "Block";
		channels[setup.index] = {
			index: setup.index,
			name: names[setup.index]!,
			kind: name === undefined ? channels[setup.index]!.kind : "project",
			trace: name === undefined || booleanValue(setup.members.get("btracetype")),
			defaultResponse: response,
			defaultSource: {
				kind: "channel_default",
				...(setup.entry.origin === undefined ? undefined : { origin: setup.entry.origin })
			}
		};
	}

	const redirects = new Map<string, string>();
	const channelRedirects: Array<CollisionSettings["channelRedirects"][number]> = [];
	for (const entry of config.values.CollisionChannelRedirects) {
		const members = parseStructText(entry.text);
		const from = nameValue(members?.get("oldname"));
		const to = nameValue(members?.get("newname"));
		if (from === undefined || to === undefined) {
			diagnose("CollisionChannelRedirects", entry, "A channel redirect needs both names.");
			continue;
		}
		// A later redirect of the same name replaces the earlier one, as in the engine's map.
		redirects.set(from.toLowerCase(), to);
		const redirect = {
			from,
			to,
			...(entry.origin === undefined ? undefined : { origin: entry.origin })
		};
		const existing = channelRedirects.findIndex((candidate) => sameName(candidate.from, from));
		if (existing === -1) channelRedirects.push(redirect);
		else channelRedirects[existing] = redirect;
	}
	const table: ChannelTable = { count: channelCount, names, channels, redirects };

	// Profiles: `Custom` is reserved, a later profile of the same name replaces an earlier one,
	// and a profile whose object type is not an object channel is dropped.
	const parsed = config.values.Profiles.flatMap((entry) => {
		const members = parseStructText(entry.text);
		if (members === undefined) {
			diagnose("Profiles", entry, "Not a profile struct.");
			return [];
		}
		const name = nameValue(members.get("name"));
		if (name !== undefined && sameName(name, "Custom")) {
			diagnose("Profiles", entry, "Custom is reserved for bodies without a profile.");
			return [];
		}
		return [{ entry, members, name }];
	});
	const kept = parsed.filter(
		(profile, index) =>
			profile.name === undefined ||
			!parsed
				.slice(index + 1)
				.some((later) => later.name !== undefined && sameName(later.name, profile.name!))
	);
	for (const dropped of parsed.filter((profile) => !kept.includes(profile))) {
		diagnose(
			"Profiles",
			dropped.entry,
			"A later profile with the same name replaces this one."
		);
	}
	const profiles: CollisionProfile[] = [];
	for (const { entry, members, name } of kept) {
		const report = (message: string) => diagnose("Profiles", entry, message);
		let objectType = 0;
		const objectTypeName = nameValue(members.get("objecttypename"));
		if (objectTypeName !== undefined) {
			const index = channelIndex(table, objectTypeName);
			if (index === undefined || channels[index]!.trace) {
				report(
					index === undefined
						? `Object type ${objectTypeName} is not a channel; Unreal drops the profile.`
						: `Object type ${objectTypeName} is a trace channel; Unreal drops the profile.`
				);
				continue;
			}
			objectType = index;
		}
		const collisionEnabledText = members.get("collisionenabled");
		const collisionEnabled = collisionEnabledValue(collisionEnabledText) ?? "NoCollision";
		if (
			collisionEnabledText !== undefined &&
			collisionEnabledValue(collisionEnabledText) === undefined
		)
			report(`CollisionEnabled ${collisionEnabledText} is not a value Unreal knows.`);
		const profileName = name ?? "None";
		const responses = channelResponses(table);
		applyCustomResponses(
			table,
			responses,
			members.get("customresponses"),
			{
				kind: "profile",
				profile: profileName,
				...(entry.origin === undefined ? undefined : { origin: entry.origin })
			},
			report
		);
		// Only the first edit of a profile applies.
		const edit = config.values.EditProfiles.find((candidate) => {
			const editName = nameValue(parseStructText(candidate.text)?.get("name"));
			return editName !== undefined && name !== undefined && sameName(editName, name);
		});
		if (edit !== undefined) {
			applyCustomResponses(
				table,
				responses,
				parseStructText(edit.text)?.get("customresponses"),
				{
					kind: "edit_profile",
					profile: profileName,
					...(edit.origin === undefined ? undefined : { origin: edit.origin })
				},
				(message) => diagnose("EditProfiles", edit, message)
			);
		}
		profiles.push({
			name: profileName,
			collisionEnabled,
			objectType,
			responses,
			...(entry.origin === undefined ? undefined : { origin: entry.origin })
		});
	}

	const profileRedirects: Array<CollisionSettings["profileRedirects"][number]> = [];
	for (const entry of config.values.ProfileRedirects) {
		const members = parseStructText(entry.text);
		const from = nameValue(members?.get("oldname"));
		const to = nameValue(members?.get("newname"));
		if (from === undefined || to === undefined) continue;
		const target = profiles.find((profile) => sameName(profile.name, to));
		if (target === undefined) {
			diagnose(
				"ProfileRedirects",
				entry,
				`Profile ${to} does not exist; Unreal ignores the redirect.`
			);
			continue;
		}
		const existing = profileRedirects.findIndex((redirect) => sameName(redirect.from, from));
		const redirect = {
			from,
			to: target.name,
			...(entry.origin === undefined ? undefined : { origin: entry.origin })
		};
		if (existing === -1) profileRedirects.push(redirect);
		else profileRedirects[existing] = redirect;
	}

	return {
		channels,
		channelRedirects,
		profiles,
		profileRedirects,
		diagnostics,
		gaps: config.gaps ?? []
	};
}

/** The effective profile `name`, following a profile redirect first as `ReadConfig` does. */
export function findCollisionProfile(
	settings: CollisionSettings,
	name: string
): { readonly profile: CollisionProfile; readonly redirectedFrom?: string } | undefined {
	const redirect = settings.profileRedirects.find((candidate) => sameName(candidate.from, name));
	if (redirect !== undefined) {
		const profile = settings.profiles.find((candidate) =>
			sameName(candidate.name, redirect.to)
		);
		if (profile !== undefined) return { profile, redirectedFrom: name };
	}
	const profile = settings.profiles.find((candidate) => sameName(candidate.name, name));
	return profile === undefined ? undefined : { profile };
}

/** The parts of a Config Explorer explanation the collision settings read. */
export interface CollisionConfigExplanation {
	readonly status: "complete" | "partial";
	readonly effectiveValue:
		| { readonly kind: "missing" }
		| { readonly kind: "empty_array" }
		| { readonly kind: "scalar"; readonly value: string }
		| { readonly kind: "array"; readonly values: ReadonlyArray<string> };
	readonly contributions: ReadonlyArray<{
		readonly source: { readonly scope: "engine" | "project"; readonly path: string };
		readonly location: { readonly line: number };
		readonly inputValue?: string;
		readonly remainsEffective: boolean;
	}>;
	readonly layers: ReadonlyArray<{
		readonly layer: string;
		readonly source: { readonly scope: "engine" | "project"; readonly path: string };
		readonly status: string;
	}>;
}

/**
 * Collision config from one Config Explorer explanation per key of
 * {@link COLLISION_CONFIG_KEYS}, each value with the line that wrote it.
 */
export function collisionConfigFromExplanations(
	explanations: Readonly<Record<CollisionConfigKey, CollisionConfigExplanation>>
): CollisionConfig {
	const gaps = new Set<string>();
	const entries = (key: CollisionConfigKey): ReadonlyArray<CollisionConfigEntry> => {
		const explanation = explanations[key];
		for (const layer of explanation.layers) {
			if (layer.status === "unreadable" || layer.status === "unsupported")
				gaps.add(`${layer.source.scope}:${layer.source.path} is ${layer.status}`);
		}
		const effective = explanation.effectiveValue;
		const texts =
			effective.kind === "array"
				? effective.values
				: effective.kind === "scalar"
					? [effective.value]
					: [];
		const effectiveContributions = explanation.contributions.filter(
			(contribution) => contribution.remainsEffective
		);
		return texts.map((text): CollisionConfigEntry => {
			const contribution = effectiveContributions.findLast(
				(candidate) => candidate.inputValue === text
			);
			return contribution === undefined
				? { text }
				: {
						text,
						origin: {
							scope: contribution.source.scope,
							path: contribution.source.path,
							line: contribution.location.line
						}
					};
		});
	};
	const values = {
		Profiles: entries("Profiles"),
		DefaultChannelResponses: entries("DefaultChannelResponses"),
		EditProfiles: entries("EditProfiles"),
		ProfileRedirects: entries("ProfileRedirects"),
		CollisionChannelRedirects: entries("CollisionChannelRedirects")
	};
	return { values, gaps: [...gaps] };
}

/** Why an answer cannot be known from saved packages and config. */
export type CollisionUnknownReason =
	/** A native constructor created the component and may have set it. */
	| "native_constructor"
	/** At the native class default, which only engine or project code knows. */
	| "native_default"
	/**
	 * The archetype chain broke (missing package or export), or an object on it could not be read
	 * (saved before UE 4.27) and may have saved the value.
	 */
	| "unresolved"
	/** A static mesh component using its mesh's default collision. */
	| "mesh_default_collision";

/** Where a body instance answer came from. */
export type CollisionAnswerSource =
	| {
			readonly kind: "profile";
			readonly profile: string;
			readonly redirectedFrom?: string;
			readonly origin?: CollisionConfigOrigin;
	  }
	| { readonly kind: "saved"; readonly owner: string; readonly depth: number }
	| {
			/** A host-supplied profile of the component's native class default. */
			readonly kind: "native_profile";
			readonly classPath: string;
			readonly profile: string;
	  };

/** A collision value with where it came from, or why it cannot be known offline. */
export type CollisionAnswer<T> =
	| { readonly known: true; readonly value: T; readonly source: CollisionAnswerSource }
	| { readonly known: false; readonly reason: CollisionUnknownReason; readonly detail: string };

/** The profile a body names and whether its config supplied the answers. */
export interface CollisionProfileUse {
	/** The name as saved, or as the host-supplied native default. */
	readonly savedName: string;
	/** The name the loaded body reports: a redirect's target, `Custom` when no profile applies. */
	readonly name: string;
	readonly applied: boolean;
}

/** Why a component's answer is less certain than its status alone says. */
export type CollisionNoteCode =
	/** The saved profile is not in the config read; Unreal treats the body as Custom. */
	| "unknown_profile"
	/** A Custom body inherits a value from an archetype that may have used a named profile. */
	| "inherited_across_profile"
	/** A saved response names a channel the config does not define; Unreal drops it. */
	| "unknown_channel"
	/** Some config could not be read, so a profile or channel may be missing. */
	| "config_incomplete";

/** A caveat on one component's collision answer. */
export interface CollisionNote {
	readonly code: CollisionNoteCode;
	readonly message: string;
}

/** The effective collision of one component. */
export interface ComponentCollision {
	readonly objectPath: string;
	readonly classPath: string;
	/** `complete` when every answer is known and no note qualifies one. */
	readonly status: "complete" | "partial" | "unknown";
	readonly profile: CollisionAnswer<CollisionProfileUse>;
	readonly collisionEnabled: CollisionAnswer<CollisionEnabled>;
	readonly objectType: CollisionAnswer<{ readonly index: number; readonly channel: string }>;
	readonly responses: CollisionAnswer<ReadonlyArray<ChannelResponse>>;
	readonly notes: ReadonlyArray<CollisionNote>;
}

/** Host knowledge saved packages cannot supply. */
export interface ComponentCollisionOptions {
	/**
	 * The profile each native component class's constructor sets on its default object, by class
	 * path (`/Script/Engine.BoxComponent` -> `OverlapAllDynamic`). Used for body values no package
	 * saves. Components created by a native constructor stay unknown: their owner's constructor may
	 * have set anything.
	 */
	readonly nativeProfiles?: Readonly<Record<string, string>>;
}

const BODY = "BodyInstance";
const PROFILE_PATH = `${BODY}.CollisionProfileName`;
const ENABLED_PATH = `${BODY}.CollisionEnabled`;
const OBJECT_TYPE_PATH = `${BODY}.ObjectType`;
const RESPONSE_ARRAY_PATH = `${BODY}.CollisionResponses.ResponseArray`;
const USE_DEFAULT_COLLISION_PATH = "bUseDefaultCollision";

type Member<T> =
	| { readonly kind: "saved"; readonly value: T; readonly owner: string; readonly depth: number }
	| { readonly kind: "native_default"; readonly classPath: string }
	| {
			readonly kind: "unknown";
			readonly reason: CollisionUnknownReason;
			readonly detail: string;
	  };

/** Whether an `unresolved` field at `fieldPath` covers `path`: the same path or a parent of it. */
function covers(fieldPath: string, path: string): boolean {
	return (
		fieldPath === path || path.startsWith(`${fieldPath}.`) || path.startsWith(`${fieldPath}[`)
	);
}

/** A member no link saved: the native class default, or why it cannot be known. */
function unsavedMember<T>(component: EffectiveExport, path: string): Member<T> {
	// An object the search stopped at may have saved it: it could not be read.
	const unreadable = component.fields.find(
		(field) => field.source === "unresolved" && covers(field.path, path)
	);
	if (unreadable !== undefined) {
		return {
			kind: "unknown",
			reason: "unresolved",
			detail: `${unreadable.unresolved_path ?? "An archetype"} could not be read (${unreadable.reason ?? "unresolved"}) and may have saved it.`
		};
	}
	const end = component.chain_end;
	if (end.kind === "unresolved") {
		return {
			kind: "unknown",
			reason: "unresolved",
			detail: `The archetype chain stops at ${end.path ?? "an unreadable object"} (${end.reason ?? "unresolved"}).`
		};
	}
	const classPath = end.class_path ?? component.class_path;
	if (end.native_constructor) {
		return {
			kind: "unknown",
			reason: "native_constructor",
			detail: `A native constructor created this ${classPath} and may have set it.`
		};
	}
	return { kind: "native_default", classPath };
}

function savedField(component: EffectiveExport, path: string): EffectiveField | undefined {
	return component.fields.find((field) => field.path === path && field.source === "saved");
}

function scalarMember(component: EffectiveExport, path: string): Member<string> {
	const field = savedField(component, path);
	return field?.value !== undefined
		? { kind: "saved", value: field.value, owner: field.owner ?? "", depth: field.depth ?? 0 }
		: unsavedMember(component, path);
}

interface SavedResponse {
	readonly channel: string;
	readonly response: CollisionResponse;
}

/** `ResponseArray`, which packages save as a whole: `[]`, or `[i].Channel` and `[i].Response`. */
function responseArrayMember(component: EffectiveExport): Member<ReadonlyArray<SavedResponse>> {
	const fields = component.fields.filter(
		(field) =>
			field.source === "saved" &&
			(field.path === RESPONSE_ARRAY_PATH || field.path.startsWith(`${RESPONSE_ARRAY_PATH}[`))
	);
	if (fields.length === 0) return unsavedMember(component, RESPONSE_ARRAY_PATH);
	const items = new Map<number, { channel?: string; response?: CollisionResponse }>();
	for (const field of fields) {
		const match = /^\[(\d+)\]\.(Channel|Response)$/u.exec(
			field.path.slice(RESPONSE_ARRAY_PATH.length)
		);
		if (match === null) continue;
		const item = items.get(Number(match[1])) ?? {};
		if (match[2] === "Channel") item.channel = field.value ?? "None";
		else item.response = responseValue(field.value) ?? "Block";
		items.set(Number(match[1]), item);
	}
	const value = [...items.entries()]
		.sort(([left], [right]) => left - right)
		.map(([, item]) => ({
			channel: item.channel ?? "None",
			response: item.response ?? "Block"
		}));
	return { kind: "saved", value, owner: fields[0]!.owner ?? "", depth: fields[0]!.depth ?? 0 };
}

function unknownAnswer<T>(reason: CollisionUnknownReason, detail: string): CollisionAnswer<T> {
	return { known: false, reason, detail };
}

function channelOf(settings: CollisionSettings, index: number) {
	return { index, channel: settings.channels[index]?.name ?? `Channel${index}` };
}

function objectTypeIndex(settings: CollisionSettings, text: string): number | undefined {
	const name = enumText(text, "ECC_");
	const names = channelEnumNames(settings.channels.length);
	const index = names.findIndex((candidate) => sameName(candidate, name));
	return index === -1 || index >= settings.channels.length ? undefined : index;
}

/**
 * As `FBodyInstance::LoadProfileData`: a found profile (after redirects) answers everything and
 * the saved members are ignored; `Custom`, `None` or an unknown profile keeps the saved members,
 * with responses the channel defaults overlaid by the saved `ResponseArray`.
 */
export function resolveComponentCollision(
	component: EffectiveExport,
	settings: CollisionSettings,
	options: ComponentCollisionOptions = {}
): ComponentCollision {
	const notes: CollisionNote[] = [];
	if (settings.gaps.length > 0) {
		notes.push({
			code: "config_incomplete",
			message: `Collision config is incomplete: ${settings.gaps.join("; ")}.`
		});
	}
	const finish = (
		profile: ComponentCollision["profile"],
		collisionEnabled: ComponentCollision["collisionEnabled"],
		objectType: ComponentCollision["objectType"],
		responses: ComponentCollision["responses"]
	): ComponentCollision => {
		const answers = [collisionEnabled, objectType, responses];
		const known = answers.filter((answer) => answer.known).length;
		return {
			objectPath: component.object_path,
			classPath: component.class_path,
			status:
				known === 0
					? "unknown"
					: known === answers.length && notes.length === 0
						? "complete"
						: "partial",
			profile,
			collisionEnabled,
			objectType,
			responses,
			notes
		};
	};
	const allUnknown = (reason: CollisionUnknownReason, detail: string) =>
		finish(
			unknownAnswer(reason, detail),
			unknownAnswer(reason, detail),
			unknownAnswer(reason, detail),
			unknownAnswer(reason, detail)
		);

	const useDefaultCollision = savedField(component, USE_DEFAULT_COLLISION_PATH);
	if (useDefaultCollision?.value !== undefined && booleanValue(useDefaultCollision.value)) {
		return allUnknown(
			"mesh_default_collision",
			"The component uses its static mesh's default collision, which the mesh asset decides."
		);
	}

	// The profile name: saved, or the native class default the host names.
	const savedProfile = scalarMember(component, PROFILE_PATH);
	let profileName: string;
	let profileSource: CollisionAnswerSource;
	let profileDepth: number;
	switch (savedProfile.kind) {
		case "saved":
			profileName = savedProfile.value;
			profileSource = { kind: "saved", owner: savedProfile.owner, depth: savedProfile.depth };
			profileDepth = savedProfile.depth;
			break;
		case "native_default": {
			const nativeProfile = options.nativeProfiles?.[savedProfile.classPath];
			if (nativeProfile === undefined) {
				return allUnknown(
					"native_default",
					`No package saves the collision profile; it is the default of ${savedProfile.classPath}, set in native code.`
				);
			}
			profileName = nativeProfile;
			profileSource = {
				kind: "native_profile",
				classPath: savedProfile.classPath,
				profile: nativeProfile
			};
			profileDepth = component.chain.length + 1;
			break;
		}
		case "unknown":
			return allUnknown(savedProfile.reason, savedProfile.detail);
	}

	// A named profile from config decides everything.
	const named =
		profileName !== "" && !sameName(profileName, "None") && !sameName(profileName, "Custom");
	const found = named ? findCollisionProfile(settings, profileName) : undefined;
	if (found !== undefined) {
		const source: CollisionAnswerSource = {
			kind: "profile",
			profile: found.profile.name,
			...(found.redirectedFrom === undefined
				? undefined
				: { redirectedFrom: found.redirectedFrom }),
			...(found.profile.origin === undefined ? undefined : { origin: found.profile.origin })
		};
		return finish(
			{
				known: true,
				value: { savedName: profileName, name: found.profile.name, applied: true },
				source: profileSource
			},
			{ known: true, value: found.profile.collisionEnabled, source },
			{ known: true, value: channelOf(settings, found.profile.objectType), source },
			{ known: true, value: found.profile.responses, source }
		);
	}
	if (named) {
		notes.push({
			code: "unknown_profile",
			message: `Profile ${profileName} is not in the collision config read; Unreal treats the body as Custom, which is what is shown.`
		});
	}

	// Custom: each member is the body's own, or inherited from its archetypes.
	const nativeProfile = (classPath: string) => {
		const name = options.nativeProfiles?.[classPath];
		const profile =
			name === undefined ? undefined : findCollisionProfile(settings, name)?.profile;
		return profile === undefined || name === undefined ? undefined : { name, profile };
	};
	// Each archetype ran `LoadProfileData` too. A value from deeper than the link that saved
	// Custom passed through links whose own profile name no package query here reads.
	const inherited = (depth: number | "native", what: string) => {
		const deeper =
			depth === "native" ? profileDepth < component.chain.length : depth > profileDepth;
		if (deeper) {
			notes.push({
				code: "inherited_across_profile",
				message: `${what} comes from deeper in the archetype chain than the Custom profile name. Unreal re-derives it from that archetype's own profile if it used one; this assumes it did not, or that the profile is unchanged since the archetype was saved.`
			});
		}
	};
	const answerFrom = <T>(
		member: Member<string>,
		what: string,
		fromSaved: (text: string) => T | undefined,
		fromProfile: (profile: CollisionProfile) => T
	): CollisionAnswer<T> => {
		switch (member.kind) {
			case "saved": {
				const value = fromSaved(member.value);
				if (value === undefined) {
					return unknownAnswer(
						"unresolved",
						`${what} is saved as ${member.value}, which is not a value Unreal knows.`
					);
				}
				inherited(member.depth, what);
				return {
					known: true,
					value,
					source: { kind: "saved", owner: member.owner, depth: member.depth }
				};
			}
			case "native_default":
				return nativeAnswer(member.classPath, what, fromProfile);
			case "unknown":
				return unknownAnswer(member.reason, member.detail);
		}
	};
	const nativeAnswer = <T>(
		classPath: string,
		what: string,
		fromProfile: (profile: CollisionProfile) => T
	): CollisionAnswer<T> => {
		const native = nativeProfile(classPath);
		if (native === undefined) {
			return unknownAnswer(
				"native_default",
				`No package saves ${what.toLowerCase()}; it is the default of ${classPath}, set in native code.`
			);
		}
		inherited("native", what);
		return {
			known: true,
			value: fromProfile(native.profile),
			source: { kind: "native_profile", classPath, profile: native.name }
		};
	};

	const collisionEnabled = answerFrom(
		scalarMember(component, ENABLED_PATH),
		"Collision enabled",
		collisionEnabledValue,
		(profile) => profile.collisionEnabled
	);
	const objectType = answerFrom(
		scalarMember(component, OBJECT_TYPE_PATH),
		"Object type",
		(text) => {
			const index = objectTypeIndex(settings, text);
			return index === undefined ? undefined : channelOf(settings, index);
		},
		(profile) => channelOf(settings, profile.objectType)
	);
	const responses = responsesFrom(
		responseArrayMember(component),
		settings,
		notes,
		(depth) => inherited(depth, "The response array"),
		(classPath) => nativeAnswer(classPath, "The response array", (profile) => profile.responses)
	);
	return finish(
		{
			known: true,
			value: { savedName: profileName, name: named ? "Custom" : profileName, applied: false },
			source: profileSource
		},
		collisionEnabled,
		objectType,
		responses
	);
}

/**
 * `FCollisionResponse::UpdateResponseContainerFromArray`: the channel defaults, then the saved
 * entries by channel name. An entry naming no channel is dropped, as Unreal drops it.
 */
function responsesFrom(
	member: Member<ReadonlyArray<SavedResponse>>,
	settings: CollisionSettings,
	notes: CollisionNote[],
	inherited: (depth: number) => void,
	native: (classPath: string) => CollisionAnswer<ReadonlyArray<ChannelResponse>>
): CollisionAnswer<ReadonlyArray<ChannelResponse>> {
	switch (member.kind) {
		case "native_default":
			return native(member.classPath);
		case "unknown":
			return unknownAnswer(member.reason, member.detail);
		case "saved": {
			const source: CollisionResponseSource = {
				kind: "saved",
				owner: member.owner,
				depth: member.depth
			};
			const values: ChannelResponse[] = settings.channels.map((channel) => ({
				index: channel.index,
				channel: channel.name,
				kind: channel.kind,
				response: channel.defaultResponse,
				source: channel.defaultSource
			}));
			for (const entry of member.value) {
				const index = channelIndexWithRedirects(settings, entry.channel);
				if (index === undefined) {
					notes.push({
						code: "unknown_channel",
						message: `A saved response names channel ${entry.channel}, which the config does not define; Unreal drops it.`
					});
					continue;
				}
				values[index] = { ...values[index]!, response: entry.response, source };
			}
			inherited(member.depth);
			return {
				known: true,
				value: values,
				source: { kind: "saved", owner: member.owner, depth: member.depth }
			};
		}
	}
}

/** Channel lookup by display name, then `CollisionChannelRedirects`, over loaded settings. */
function channelIndexWithRedirects(settings: CollisionSettings, name: string): number | undefined {
	const direct = settings.channels.findIndex((channel) => sameName(channel.name, name));
	if (direct !== -1) return direct;
	const redirect = settings.channelRedirects.find((candidate) => sameName(candidate.from, name));
	if (redirect === undefined) return undefined;
	const index = settings.channels.findIndex((channel) => sameName(channel.name, redirect.to));
	return index === -1 ? undefined : index;
}
