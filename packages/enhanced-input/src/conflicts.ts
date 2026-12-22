// Classifies contested keys against co-activation sets. "Contested" (two contexts name one key)
// stays the base evidence. A class is only claimed when a co-activation source says the two
// contexts can be active together, and priorities only come from that source.

import { buildInputAtlas, type AtlasClaim, type AtlasDevice } from "./atlas.js";
import { contextIdentity, type CoActivationSet } from "./coactivation.js";
import type { EnhancedInputReport, InputActionRecord } from "./schema.js";

export const INPUT_CONFLICT_CLASSES = [
	"shadowed",
	"may_shadow",
	"both_fire",
	"ambiguous_priority",
	"qualified",
	"cross_context"
] as const;
export type InputConflictClass = (typeof INPUT_CONFLICT_CLASSES)[number];

/** Whether the higher-priority action consumes the key, as saved on the action. */
export type InputConsumption = "consumes" | "passes_through" | "not_serialized";

export interface InputConflict {
	readonly key: string;
	readonly classification: InputConflictClass;
	/** The co-activation set that makes the pair co-active; null for `cross_context`. */
	readonly setId: string | null;
	/** When the set states two different priorities, the higher-priority claim comes first. */
	readonly claims: readonly [AtlasClaim, AtlasClaim];
	readonly priorities: readonly [number | null, number | null];
	/** Present when the priorities differ: what the higher action's saved `bConsumeInput` says. */
	readonly consumption?: InputConsumption;
	readonly reason: string;
}

export interface InputConflictKey {
	readonly key: string;
	readonly device: AtlasDevice;
	readonly contested: boolean;
	readonly classes: readonly InputConflictClass[];
	readonly conflicts: readonly InputConflict[];
}

export interface InputConflictAnalysis {
	/** False when no co-activation set was supplied, so only `contested` is claimed. */
	readonly classified: boolean;
	readonly coActivationSets: readonly CoActivationSet[];
	readonly keys: readonly InputConflictKey[];
	/** Keys per class, plus `contested` keys. */
	readonly counts: Readonly<Record<InputConflictClass | "contested", number>>;
}

function className(classPath: string | null): string | undefined {
	return classPath === null ? undefined : (classPath.split(".").at(-1) ?? classPath);
}

/**
 * Unreal tests chords with `Cast<UInputTriggerChordAction>`, so any subclass counts, and a chorded
 * mapping never consumes its key (UE 5.7/5.8 `RebuildControlMappings`). Engine chord classes are
 * known by name and other plugin triggers aren't chords; saved data does not record a project
 * class's ancestry, so a project trigger is unknown.
 */
function chordEvidence(classPath: string | null): "chord" | "not_chord" | "unknown" {
	const name = className(classPath);
	if (name === "InputTriggerChordAction" || name === "InputTriggerChordBlocker") return "chord";
	return classPath?.startsWith("/Script/EnhancedInput.") ? "not_chord" : "unknown";
}

function claimChordEvidence(claim: AtlasClaim, action: InputActionRecord | undefined) {
	return [
		...claim.triggerDetails.map((detail) => chordEvidence(detail.classPath)),
		...(action?.triggers ?? []).map((trigger) => chordEvidence(trigger.classPath ?? null))
	];
}

/** Trigger classes whose saved reference ties a mapping to another action. */
function isChordLike(classPath: string | null): boolean {
	const name = className(classPath);
	return name !== undefined && (name.includes("Chord") || name.includes("Combo"));
}

function claimTriggerClasses(
	claim: AtlasClaim,
	action: InputActionRecord | undefined
): readonly (string | null)[] {
	return [
		...claim.triggerDetails.map((detail) => detail.classPath),
		...(action?.triggers ?? []).map((trigger) => trigger.classPath ?? null)
	];
}

function triggerClasses(claim: AtlasClaim, action: InputActionRecord | undefined): string[] {
	return [
		...claim.triggerDetails.map((detail) => detail.classPath ?? detail.label),
		...(action?.triggers ?? []).map((trigger) => trigger.classPath ?? trigger.objectPath)
	].sort((left, right) => left.localeCompare(right));
}

function actionOf(
	claim: AtlasClaim,
	actions: ReadonlyMap<string, InputActionRecord>
): InputActionRecord | undefined {
	return claim.actionPath === null ? undefined : actions.get(claim.actionPath);
}

function qualification(
	left: AtlasClaim,
	right: AtlasClaim,
	actions: ReadonlyMap<string, InputActionRecord>
): string | undefined {
	const leftAction = actionOf(left, actions);
	const rightAction = actionOf(right, actions);
	const chord =
		claimTriggerClasses(left, leftAction).some(isChordLike) ||
		claimTriggerClasses(right, rightAction).some(isChordLike);
	if (chord) return "A chord or combo trigger qualifies one of the claims.";
	const leftTriggers = triggerClasses(left, leftAction);
	const rightTriggers = triggerClasses(right, rightAction);
	if (leftTriggers.join("\n") !== rightTriggers.join("\n")) {
		return "The claims fire on different triggers.";
	}
	return undefined;
}

function consumptionOf(action: InputActionRecord | undefined): InputConsumption {
	if (action === undefined || action.consumeInput.status !== "available") return "not_serialized";
	return action.consumeInput.value ? "consumes" : "passes_through";
}

/**
 * Two stated, different priorities. Unreal applies the higher context first and, unless that
 * mapping is chorded, a higher action with `bConsumeInput` keeps the key from every lower context,
 * whatever either mapping's triggers are.
 */
function classifyOrdered(options: {
	readonly key: string;
	readonly setId: string;
	readonly higher: AtlasClaim;
	readonly lower: AtlasClaim;
	readonly priorities: readonly [number, number];
	readonly actions: ReadonlyMap<string, InputActionRecord>;
}): InputConflict {
	const { key, setId, higher, lower, priorities, actions } = options;
	const higherAction = actionOf(higher, actions);
	const consumption = consumptionOf(higherAction);
	const claims: readonly [AtlasClaim, AtlasClaim] = [higher, lower];
	const base = { key, setId, claims, priorities, consumption };
	const chords = claimChordEvidence(higher, higherAction);
	if (chords.includes("chord")) {
		return {
			...base,
			classification: "qualified",
			reason: `The ${higher.contextName} mapping is chorded, so it never consumes the key, and Unreal blocks same-key mappings while the chord holds.`
		};
	}
	if (consumption === "consumes" && chords.includes("unknown")) {
		return {
			...base,
			classification: "may_shadow",
			reason: `${higher.contextName} has the higher priority and its action consumes input, so it hides ${lower.contextName} unless one of its project trigger classes derives from Unreal's chord trigger, which the saved data does not show.`
		};
	}
	if (consumption === "consumes") {
		return {
			...base,
			classification: "shadowed",
			reason: `${higher.contextName} has the higher priority and its action consumes input, so the ${lower.contextName} mapping never receives the key, whatever its triggers.`
		};
	}
	if (consumption === "not_serialized") {
		return {
			...base,
			classification: "may_shadow",
			reason: `${higher.contextName} has the higher priority. It hides ${lower.contextName} only if its action consumes input, and bConsumeInput is not saved for it.`
		};
	}
	const qualified = qualification(higher, lower, actions);
	return qualified === undefined
		? {
				...base,
				classification: "both_fire",
				reason: `${higher.contextName} has the higher priority but its action passes input through, so both actions fire.`
			}
		: {
				...base,
				classification: "qualified",
				reason: `The ${higher.contextName} action passes input through. ${qualified}`
			};
}

/** Index by set position so repeated IDs remain distinct and results follow source order. */
function indexMemberships(sets: readonly CoActivationSet[]) {
	const byContext = new Map<string, Map<number, number | null>>();
	for (const [index, set] of sets.entries()) {
		for (const member of set.contexts) {
			const identity = contextIdentity(member.context);
			const priorities = byContext.get(identity) ?? new Map<number, number | null>();
			// First occurrence wins, including an explicitly unknown priority.
			if (!priorities.has(index)) priorities.set(index, member.priority);
			byContext.set(identity, priorities);
		}
	}
	return (claim: AtlasClaim) => ({
		claim,
		priorities: byContext.get(contextIdentity(claim.contextPath))
	});
}

function classifySharedKey(
	pair: Pick<InputConflict, "key" | "claims" | "priorities"> & { readonly setId: string },
	actions: ReadonlyMap<string, InputActionRecord>
): InputConflict {
	const [left, right] = pair.claims;
	const [leftPriority, rightPriority] = pair.priorities;
	if (leftPriority !== null && rightPriority !== null && leftPriority !== rightPriority) {
		const leftHigher = leftPriority > rightPriority;
		return classifyOrdered({
			key: pair.key,
			setId: pair.setId,
			higher: leftHigher ? left : right,
			lower: leftHigher ? right : left,
			priorities: leftHigher ? [leftPriority, rightPriority] : [rightPriority, leftPriority],
			actions
		});
	}
	const qualified = qualification(left, right, actions);
	return {
		key: pair.key,
		classification: qualified === undefined ? "ambiguous_priority" : "qualified",
		setId: pair.setId,
		claims: pair.claims,
		priorities: pair.priorities,
		reason:
			qualified ??
			(leftPriority === null || rightPriority === null
				? "The set does not state a priority for both contexts."
				: "Both contexts share one priority.")
	};
}

function conflictsForKey(
	key: string,
	claims: readonly AtlasClaim[],
	sets: readonly CoActivationSet[],
	membership: ReturnType<typeof indexMemberships>,
	actions: ReadonlyMap<string, InputActionRecord>
): InputConflict[] {
	const conflicts: InputConflict[] = [];
	const indexed = claims.map(membership);
	for (const [i, left] of indexed.entries()) {
		for (let j = i + 1; j < indexed.length; j++) {
			const right = indexed[j]!;
			if (left.claim.contextPath === right.claim.contextPath) continue;
			let shared = false;
			for (const [index, leftPriority] of left.priorities ?? []) {
				const rightPriority = right.priorities?.get(index);
				if (rightPriority === undefined) continue;
				shared = true;
				conflicts.push(
					classifySharedKey(
						{
							key,
							setId: sets[index]!.id,
							claims: [left.claim, right.claim],
							priorities: [leftPriority, rightPriority]
						},
						actions
					)
				);
			}
			if (!shared) {
				conflicts.push({
					key,
					classification: "cross_context",
					setId: null,
					claims: [left.claim, right.claim],
					priorities: [null, null],
					reason: "No co-activation set holds both contexts."
				});
			}
		}
	}
	return conflicts;
}

/**
 * Classifies every contested key. Pass no sets to get the honest base: contested keys, no classes.
 * Sets are matched to contexts by package path, so object and package paths both work.
 */
export function classifyInputConflicts(
	report: EnhancedInputReport,
	sets: readonly CoActivationSet[],
	options?: { readonly contexts?: readonly string[] }
): InputConflictAnalysis {
	const atlas = buildInputAtlas(report, options);
	const classified = sets.length > 0;
	const index =
		classified && atlas.contestedKeys.length > 0
			? {
					membership: indexMemberships(sets),
					actions: new Map(
						report.actions.map((action) => [String(action.objectPath), action])
					)
				}
			: undefined;
	const keys = atlas.keys
		.filter((entry) => entry.contested)
		.map((entry): InputConflictKey => {
			const conflicts = index
				? conflictsForKey(entry.key, entry.claims, sets, index.membership, index.actions)
				: [];
			const classes = INPUT_CONFLICT_CLASSES.filter((name) =>
				conflicts.some((conflict) => conflict.classification === name)
			);
			return { key: entry.key, device: entry.device, contested: true, classes, conflicts };
		});
	const counts = {
		contested: keys.length,
		shadowed: 0,
		may_shadow: 0,
		both_fire: 0,
		ambiguous_priority: 0,
		qualified: 0,
		cross_context: 0
	};
	for (const entry of keys) for (const name of entry.classes) counts[name] += 1;
	return { classified, coActivationSets: sets, keys, counts };
}
