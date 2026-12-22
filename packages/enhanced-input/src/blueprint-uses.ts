import { contextIdentity } from "./coactivation.js";
import type { EnhancedInputReport } from "./schema.js";

export const ENHANCED_INPUT_ACTION_EVENT_NODE = "K2Node_EnhancedInputAction";
export const GET_INPUT_ACTION_VALUE_NODE = "K2Node_GetInputActionValue";

/** One saved reference from a Blueprint to an action. */
export interface BlueprintInputActionUse {
	readonly action: string;
	readonly blueprint: string;
	readonly ownerPath: string;
	readonly propertyPath: string;
	/** An action event node, a get-value node, or any other saved reference. */
	readonly kind: "event_node" | "value_node" | "reference";
}

/** A saved reference as `blueprintReferences` produces it. */
export interface SavedReferenceLike {
	readonly ownerPath: string;
	readonly propertyPath: string;
	readonly targetPath: string;
}

function nodeKind(classPath: string | undefined): BlueprintInputActionUse["kind"] {
	const name = classPath?.split(".").at(-1);
	if (name === ENHANCED_INPUT_ACTION_EVENT_NODE) return "event_node";
	if (name === GET_INPUT_ACTION_VALUE_NODE) return "value_node";
	return "reference";
}

/** Resolve action paths once per scan. Only the node classes belong to each Blueprint. */
export function indexBlueprintActions(actions: ReadonlySet<string>) {
	const byPackage = new Map<string, string>();
	for (const action of actions) byPackage.set(contextIdentity(action), action);

	function uses(
		blueprint: string,
		references: readonly SavedReferenceLike[]
	): readonly BlueprintInputActionUse[] {
		const ownerClass = new Map<string, string>();
		for (const reference of references) {
			if (reference.propertyPath === "class")
				ownerClass.set(reference.ownerPath, reference.targetPath);
		}
		const result: BlueprintInputActionUse[] = [];
		for (const { ownerPath, propertyPath, targetPath } of references) {
			if (propertyPath === "class") continue;
			const action = actions.has(targetPath)
				? targetPath
				: byPackage.get(contextIdentity(targetPath));
			if (action !== undefined)
				result.push({
					action,
					blueprint,
					ownerPath,
					propertyPath,
					kind: nodeKind(ownerClass.get(ownerPath))
				});
		}
		return result;
	}

	return { uses, packageNames: () => [...byPackage.keys()].sort((a, b) => a.localeCompare(b)) };
}

export function reportBlueprintActions(report: EnhancedInputReport) {
	return indexBlueprintActions(
		new Set(report.actions.map((action) => String(action.objectPath)))
	);
}

/** Keeps the references of one decoded Blueprint that point to a known action. */
export function blueprintInputActionUses(
	blueprint: string,
	references: readonly SavedReferenceLike[],
	actions: ReadonlySet<string>
): readonly BlueprintInputActionUse[] {
	return indexBlueprintActions(actions).uses(blueprint, references);
}

/** Package names of the scanned actions: the names a referencing Blueprint saves in its name map. */
export function inputActionPackageNames(report: EnhancedInputReport): readonly string[] {
	return reportBlueprintActions(report).packageNames();
}
