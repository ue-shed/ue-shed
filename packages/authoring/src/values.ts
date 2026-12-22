import type {
	AuthoringTableSnapshot,
	AuthoringTypeDescriptor,
	AuthoringValue
} from "@ue-shed/protocol";

/** Draft replay and review compare the full recorded value, including localized text identity. */
export function sameAuthoringValue(left: AuthoringValue, right: AuthoringValue): boolean {
	return left === right || JSON.stringify(left) === JSON.stringify(right);
}

/** Preserve the first occurrence, matching field lookup in legacy snapshots. */
function fieldsByName<T extends { readonly name: string }>(fields: readonly T[]) {
	const byName = new Map<string, T>();
	for (const field of fields) {
		if (!byName.has(field.name)) byName.set(field.name, field);
	}
	return byName;
}

export function tableFields({ table }: AuthoringTableSnapshot) {
	if (!("schema" in table) || table.schema.status !== "available") return undefined;
	const { fields } = table.schema;
	return { fields, byName: fieldsByName(fields) };
}

export function authoringValueCompatibility(
	value: AuthoringValue,
	type: AuthoringTypeDescriptor,
	path: string
): string | undefined {
	switch (type.kind) {
		case "scalar":
			if (value.kind !== type.valueKind) return `${path} requires ${type.valueKind}`;
			if (value.kind === "int" && !/^-?\d+$/.test(value.value)) {
				return `${path} requires an exact signed integer`;
			}
			if (value.kind === "uint" && !/^\d+$/.test(value.value)) {
				return `${path} requires an exact unsigned integer`;
			}
			if (
				value.kind === "guid" &&
				!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value.value)
			) {
				return `${path} requires a canonical GUID`;
			}
			return undefined;
		case "enum":
			if (value.kind !== "enum") return `${path} requires an enum value`;
			return type.options.some((option) => option.name === value.value)
				? undefined
				: `${path} is not one of the declared enum options`;
		case "reference":
			return value.kind === type.valueKind ? undefined : `${path} requires ${type.valueKind}`;
		case "vector":
			return value.kind === "vector" ? undefined : `${path} requires a vector`;
		case "array":
		case "set": {
			if (value.kind !== type.kind) return `${path} requires ${type.kind}`;
			for (const [index, item] of value.values.entries()) {
				const mismatch = authoringValueCompatibility(
					item,
					type.element,
					`${path}[${index}]`
				);
				if (mismatch !== undefined) return mismatch;
			}
			return undefined;
		}
		case "map": {
			if (value.kind !== "map") return `${path} requires a map`;
			for (const [index, entry] of value.entries.entries()) {
				const keyMismatch = authoringValueCompatibility(
					entry.key,
					type.key,
					`${path}.key[${index}]`
				);
				if (keyMismatch !== undefined) return keyMismatch;
				const entryMismatch = authoringValueCompatibility(
					entry.value,
					type.value,
					`${path}.value[${index}]`
				);
				if (entryMismatch !== undefined) return entryMismatch;
			}
			return undefined;
		}
		case "struct": {
			if (value.kind !== "struct") return `${path} requires a struct`;
			const fields = fieldsByName(value.fields);
			for (const descriptor of type.fields) {
				const field = fields.get(descriptor.name);
				if (!field) {
					if (descriptor.presence === "required") {
						return `${path}.${descriptor.name} is required`;
					}
					continue;
				}
				const mismatch = authoringValueCompatibility(
					field.value,
					descriptor.type,
					`${path}.${descriptor.name}`
				);
				if (mismatch !== undefined) return mismatch;
			}
			return undefined;
		}
		case "unsupported":
			return `${path} uses unsupported type ${type.typeName}`;
	}
}
