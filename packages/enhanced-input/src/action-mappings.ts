import type {
	EnhancedInputReport,
	InputInstancedObjectRef,
	InputMappingContextRecord,
	InputMappingRecord
} from "./schema.js";

/** One saved mapping with where it lives: the defaults (`profileId` null) or a profile override. */
export interface SavedInputMapping {
	readonly context: InputMappingContextRecord;
	readonly profileId: string | null;
	readonly index: number;
	readonly mapping: InputMappingRecord;
}

/**
 * Every mapping a report saves: each context's default mappings, then each
 * `MappingProfileOverrides` entry's mappings, which replace the defaults for that key profile.
 */
export function savedMappings(report: EnhancedInputReport): readonly SavedInputMapping[] {
	return report.mappingContexts.flatMap((context) => [
		...context.mappings.map((mapping, index) => ({ context, profileId: null, index, mapping })),
		...(context.profileOverrides ?? []).flatMap((override) =>
			override.mappings.map((mapping, index) => ({
				context,
				profileId: override.profileId,
				index,
				mapping
			}))
		)
	]);
}

/**
 * An action-to-action edge a trigger saves: a chord names the action that must also be active, a
 * combo names its steps. `from` is the action the trigger guards; `to` is the saved reference.
 */
export interface InputActionEdge {
	readonly from: string;
	readonly to: string;
	readonly triggerClass: string | null;
	readonly parameter: string;
	/** The mapping context and key when the trigger is on a mapping; null for an action trigger. */
	readonly contextPath: string | null;
	readonly key: string | null;
	/** The key profile whose `MappingProfileOverrides` mapping saves the trigger; null otherwise. */
	readonly profileId: string | null;
}

/** `ComboActions[0].ComboStepAction` → `ComboStepAction`. */
function leafName(parameter: string): string {
	return (
		parameter
			.split(".")
			.at(-1)
			?.replace(/\[\d+\]$/, "") ?? parameter
	);
}

/** Usage needs the same paths and profile mappings as trigger resolution. Collect them once. */
export function indexActionMappings(report: EnhancedInputReport) {
	const actionPaths = new Set(report.actions.map((action) => String(action.objectPath)));
	const mappings = savedMappings(report);
	const edges: InputActionEdge[] = [];

	function addEdges(
		from: string,
		triggers: readonly InputInstancedObjectRef[],
		where: Pick<InputActionEdge, "contextPath" | "key" | "profileId">
	) {
		for (const trigger of triggers) {
			for (const parameter of trigger.parameters ?? []) {
				if (parameter.kind !== "object" || parameter.value === null) continue;
				// A named action property can point outside the scanned roots.
				if (
					!actionPaths.has(parameter.value) &&
					!leafName(parameter.name).endsWith("Action")
				)
					continue;
				edges.push({
					from,
					to: parameter.value,
					triggerClass: trigger.classPath ?? null,
					parameter: parameter.name,
					...where
				});
			}
		}
	}

	for (const action of report.actions) {
		if (action.triggers?.length)
			addEdges(action.objectPath, action.triggers, {
				contextPath: null,
				key: null,
				profileId: null
			});
	}
	for (const { context, profileId, mapping } of mappings) {
		if (mapping.action === null || mapping.triggers.length === 0) continue;
		addEdges(mapping.action, mapping.triggers, {
			contextPath: context.objectPath,
			key: mapping.keyName.status === "available" ? mapping.keyName.value : null,
			profileId
		});
	}
	return { actionPaths, mappings, edges };
}

/** Every action-to-action edge saved in trigger parameters, on mappings and on actions. */
export function inputActionEdges(report: EnhancedInputReport): readonly InputActionEdge[] {
	return indexActionMappings(report).edges;
}
