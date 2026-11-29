/* oxlint-disable anti-slop/no-unknown-parameters, anti-slop/no-runtime-typeof, anti-slop/no-unsafe-dictionary-type -- Boundary fast-path validator for decoded JSON inspection payloads; any rejected input falls back to the Effect Schema so error trees and defaults remain identical. */
import type { SavedAssetInspection } from "./uasset-inspection.js";

type Record_ = { readonly [key: string]: unknown };

const isRecord = (value: unknown): value is Record_ =>
	typeof value === "object" && value !== null && !Array.isArray(value);

const isFiniteNumber = (value: unknown): value is number =>
	typeof value === "number" && Number.isFinite(value);

const isSafeInt = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value);

const isNonNegInt = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

const isNullableNumber = (value: unknown): boolean => value === null || isFiniteNumber(value);

const isNullableString = (value: unknown): boolean => value === null || typeof value === "string";

function checkKeys(
	record: Record_,
	allowed: ReadonlySet<string>,
	minRequired: number,
	strict: boolean
): boolean {
	if (!strict) return true;
	let count = 0;
	for (const key in record) {
		if (!Object.hasOwn(record, key) || !allowed.has(key)) return false;
		if (record[key] === undefined) return false;
		count += 1;
	}
	return count >= minRequired;
}

function isStringRecord(value: unknown): boolean {
	if (!isRecord(value)) return false;
	for (const key in value) {
		if (Object.hasOwn(value, key) && typeof value[key] !== "string") return false;
	}
	return true;
}

function isNestedStringRecord(value: unknown): boolean {
	if (!isRecord(value)) return false;
	for (const key in value) {
		if (Object.hasOwn(value, key) && !isStringRecord(value[key])) return false;
	}
	return true;
}

const VALUE_KEYS_VALUE = new Set(["value_kind", "value"]);
const PROP_KEYS_VALUE = new Set(["name", "type", "value_kind", "value"]);
const VALUE_KEYS_NATIVE_STRUCT = new Set(["value_kind", "fields"]);
const PROP_KEYS_NATIVE_STRUCT = new Set(["name", "type", "value_kind", "fields"]);
const NATIVE_FIELD_KEYS = new Set(["name", "value"]);
const VALUE_KEYS_INSTANCED_STRUCT = new Set(["value_kind", "struct_type", "size", "value"]);
const PROP_KEYS_INSTANCED_STRUCT = new Set([
	"name",
	"type",
	"value_kind",
	"struct_type",
	"size",
	"value"
]);
const VALUE_KEYS_TEXT_NONE = new Set(["value_kind", "value", "history"]);
const PROP_KEYS_TEXT_NONE = new Set(["name", "type", "value_kind", "value", "history"]);
const VALUE_KEYS_TEXT_BASE = new Set([
	"value_kind",
	"value",
	"history",
	"namespace",
	"key",
	"dev_notes"
]);
const PROP_KEYS_TEXT_BASE = new Set([
	"name",
	"type",
	"value_kind",
	"value",
	"history",
	"namespace",
	"key",
	"dev_notes"
]);
const VALUE_KEYS_TEXT_TABLE = new Set(["value_kind", "value", "history", "table_id", "key"]);
const PROP_KEYS_TEXT_TABLE = new Set([
	"name",
	"type",
	"value_kind",
	"value",
	"history",
	"table_id",
	"key"
]);
const VALUE_KEYS_ROW_HANDLE = new Set(["value_kind", "table_object_path", "row_name"]);
const PROP_KEYS_ROW_HANDLE = new Set([
	"name",
	"type",
	"value_kind",
	"table_object_path",
	"row_name"
]);
const VALUE_KEYS_VECTOR = new Set(["value_kind", "x", "y", "z"]);
const PROP_KEYS_VECTOR = new Set(["name", "type", "value_kind", "x", "y", "z"]);
const VALUE_KEYS_INT_POINT = new Set(["value_kind", "x", "y"]);
const PROP_KEYS_INT_POINT = new Set(["name", "type", "value_kind", "x", "y"]);
const VALUE_KEYS_ROTATOR = new Set(["value_kind", "pitch", "yaw", "roll"]);
const PROP_KEYS_ROTATOR = new Set(["name", "type", "value_kind", "pitch", "yaw", "roll"]);
const VALUE_KEYS_COLOR = new Set(["value_kind", "r", "g", "b", "a"]);
const PROP_KEYS_COLOR = new Set(["name", "type", "value_kind", "r", "g", "b", "a"]);
const VALUE_KEYS_VALUES = new Set(["value_kind", "values"]);
const PROP_KEYS_VALUES = new Set(["name", "type", "value_kind", "values"]);
const VALUE_KEYS_MAP = new Set(["value_kind", "entries"]);
const PROP_KEYS_MAP = new Set(["name", "type", "value_kind", "entries"]);
const MAP_ENTRY_KEYS = new Set(["key", "value"]);
const VALUE_KEYS_STRUCT = new Set(["value_kind", "properties"]);
const PROP_KEYS_STRUCT = new Set(["name", "type", "value_kind", "properties"]);
const VALUE_KEYS_RAW = new Set(["value_kind", "reason", "size"]);
const PROP_KEYS_RAW = new Set(["name", "type", "value_kind", "reason", "size"]);

function isSavedPropertyOrValue(value: unknown, isProp: boolean, strict: boolean): boolean {
	if (!isRecord(value)) return false;
	if (isProp && (typeof value.name !== "string" || typeof value.type !== "string")) return false;
	const extra = isProp ? 2 : 0;
	switch (value.value_kind) {
		case "bool":
			return (
				typeof value.value === "boolean" &&
				checkKeys(value, isProp ? PROP_KEYS_VALUE : VALUE_KEYS_VALUE, 2 + extra, strict)
			);
		case "int":
		case "uint":
			return (
				isFiniteNumber(value.value) &&
				checkKeys(value, isProp ? PROP_KEYS_VALUE : VALUE_KEYS_VALUE, 2 + extra, strict)
			);
		case "float":
		case "double":
			return (
				isNullableNumber(value.value) &&
				checkKeys(value, isProp ? PROP_KEYS_VALUE : VALUE_KEYS_VALUE, 2 + extra, strict)
			);
		case "name":
		case "enum":
		case "string":
		case "guid":
		case "soft_object_path":
			return (
				typeof value.value === "string" &&
				checkKeys(value, isProp ? PROP_KEYS_VALUE : VALUE_KEYS_VALUE, 2 + extra, strict)
			);
		case "object_ref":
			return (
				isNullableString(value.value) &&
				checkKeys(value, isProp ? PROP_KEYS_VALUE : VALUE_KEYS_VALUE, 2 + extra, strict)
			);
		case "text": {
			if (typeof value.value !== "string") return false;
			switch (value.history) {
				case "none":
					return checkKeys(
						value,
						isProp ? PROP_KEYS_TEXT_NONE : VALUE_KEYS_TEXT_NONE,
						3 + extra,
						strict
					);
				case "base":
					return (
						typeof value.namespace === "string" &&
						typeof value.key === "string" &&
						(!("dev_notes" in value) || typeof value.dev_notes === "string") &&
						checkKeys(
							value,
							isProp ? PROP_KEYS_TEXT_BASE : VALUE_KEYS_TEXT_BASE,
							5 + extra,
							strict
						)
					);
				case "string_table":
					return (
						typeof value.table_id === "string" &&
						typeof value.key === "string" &&
						checkKeys(
							value,
							isProp ? PROP_KEYS_TEXT_TABLE : VALUE_KEYS_TEXT_TABLE,
							5 + extra,
							strict
						)
					);
				default:
					return false;
			}
		}
		case "data_table_row_handle":
			return (
				isNullableString(value.table_object_path) &&
				typeof value.row_name === "string" &&
				checkKeys(
					value,
					isProp ? PROP_KEYS_ROW_HANDLE : VALUE_KEYS_ROW_HANDLE,
					3 + extra,
					strict
				)
			);
		case "vector":
			return (
				isNullableNumber(value.x) &&
				isNullableNumber(value.y) &&
				isNullableNumber(value.z) &&
				checkKeys(value, isProp ? PROP_KEYS_VECTOR : VALUE_KEYS_VECTOR, 4 + extra, strict)
			);
		case "int_point":
			return (
				isFiniteNumber(value.x) &&
				isFiniteNumber(value.y) &&
				checkKeys(
					value,
					isProp ? PROP_KEYS_INT_POINT : VALUE_KEYS_INT_POINT,
					3 + extra,
					strict
				)
			);
		case "rotator":
			return (
				isNullableNumber(value.pitch) &&
				isNullableNumber(value.yaw) &&
				isNullableNumber(value.roll) &&
				checkKeys(value, isProp ? PROP_KEYS_ROTATOR : VALUE_KEYS_ROTATOR, 4 + extra, strict)
			);
		case "color":
			return (
				isFiniteNumber(value.r) &&
				isFiniteNumber(value.g) &&
				isFiniteNumber(value.b) &&
				isFiniteNumber(value.a) &&
				checkKeys(value, isProp ? PROP_KEYS_COLOR : VALUE_KEYS_COLOR, 5 + extra, strict)
			);
		case "linear_color":
			return (
				isNullableNumber(value.r) &&
				isNullableNumber(value.g) &&
				isNullableNumber(value.b) &&
				isNullableNumber(value.a) &&
				checkKeys(value, isProp ? PROP_KEYS_COLOR : VALUE_KEYS_COLOR, 5 + extra, strict)
			);
		case "array":
		case "set": {
			if (
				!Array.isArray(value.values) ||
				!checkKeys(value, isProp ? PROP_KEYS_VALUES : VALUE_KEYS_VALUES, 2 + extra, strict)
			) {
				return false;
			}
			for (let i = 0; i < value.values.length; i += 1) {
				if (!isSavedPropertyOrValue(value.values[i], false, strict)) return false;
			}
			return true;
		}
		case "map": {
			if (
				!Array.isArray(value.entries) ||
				!checkKeys(value, isProp ? PROP_KEYS_MAP : VALUE_KEYS_MAP, 2 + extra, strict)
			) {
				return false;
			}
			for (let i = 0; i < value.entries.length; i += 1) {
				const entry = value.entries[i];
				if (
					!isRecord(entry) ||
					!checkKeys(entry, MAP_ENTRY_KEYS, 2, strict) ||
					!isSavedPropertyOrValue(entry.key, false, strict) ||
					!isSavedPropertyOrValue(entry.value, false, strict)
				) {
					return false;
				}
			}
			return true;
		}
		case "struct": {
			if (
				!Array.isArray(value.properties) ||
				!checkKeys(value, isProp ? PROP_KEYS_STRUCT : VALUE_KEYS_STRUCT, 2 + extra, strict)
			) {
				return false;
			}
			for (let i = 0; i < value.properties.length; i += 1) {
				if (!isSavedPropertyOrValue(value.properties[i], true, strict)) return false;
			}
			return true;
		}
		case "native_struct": {
			if (
				!Array.isArray(value.fields) ||
				!checkKeys(
					value,
					isProp ? PROP_KEYS_NATIVE_STRUCT : VALUE_KEYS_NATIVE_STRUCT,
					2 + extra,
					strict
				)
			) {
				return false;
			}
			for (let i = 0; i < value.fields.length; i += 1) {
				const field = value.fields[i];
				if (
					!isRecord(field) ||
					typeof field.name !== "string" ||
					!checkKeys(field, NATIVE_FIELD_KEYS, 2, strict) ||
					!isSavedPropertyOrValue(field.value, false, strict)
				) {
					return false;
				}
			}
			return true;
		}
		case "instanced_struct":
			return (
				isNullableString(value.struct_type) &&
				isNonNegInt(value.size) &&
				(value.value === null || isSavedPropertyOrValue(value.value, false, strict)) &&
				checkKeys(
					value,
					isProp ? PROP_KEYS_INSTANCED_STRUCT : VALUE_KEYS_INSTANCED_STRUCT,
					4 + extra,
					strict
				)
			);
		case "raw":
			return (
				typeof value.reason === "string" &&
				isNonNegInt(value.size) &&
				checkKeys(value, isProp ? PROP_KEYS_RAW : VALUE_KEYS_RAW, 3 + extra, strict)
			);
		default:
			return false;
	}
}

function isPropertiesArray(value: unknown, strict: boolean): boolean {
	if (!Array.isArray(value)) return false;
	for (let i = 0; i < value.length; i += 1) {
		if (!isSavedPropertyOrValue(value[i], true, strict)) return false;
	}
	return true;
}

const UOBJECT_KEYS = new Set([
	"kind",
	"object_guid",
	"object_path",
	"class_path",
	"properties",
	"native_data",
	"tail_bytes"
]);
const DATA_ASSET_KEYS = new Set(["kind", "object_path", "class_path", "object_guid", "properties"]);
const DATA_TABLE_KEYS = new Set([
	"kind",
	"object_path",
	"row_struct",
	"parent_tables",
	"row_count",
	"rows"
]);
const TABLE_ROW_KEYS = new Set(["name", "properties"]);
const STRING_TABLE_KEYS = new Set([
	"kind",
	"object_path",
	"string_table_namespace",
	"string_table_metadata",
	"string_table_entries"
]);
const STRING_TABLE_ENTRY_KEYS = new Set(["key", "source", "dev_notes"]);
const CURVE_TABLE_KEYS = new Set([
	"kind",
	"object_path",
	"class_path",
	"properties",
	"row_count",
	"curve_rows"
]);
const CURVE_ROW_KEYS = new Set(["name", "keys"]);
const CURVE_KEY_KEYS = new Set(["time", "value"]);
const SKELETON_KEYS = new Set([
	"kind",
	"reference_pose",
	"tail_bytes",
	"object_path",
	"class_path",
	"object_guid",
	"properties",
	"bones"
]);
const BONE_KEYS = new Set(["name", "parent_index"]);
const ENUM_KEYS = new Set([
	"kind",
	"object_path",
	"class_path",
	"enum_cpp_form",
	"enum_entries",
	"row_count"
]);
const ENUM_ENTRY_KEYS = new Set(["name", "value", "display_name"]);
const STRUCT_KEYS = new Set([
	"kind",
	"object_path",
	"class_path",
	"struct_flags",
	"struct_fields",
	"properties",
	"row_count"
]);
const STRUCT_FIELD_KEYS = new Set(["name", "type", "referenced_path", "display_name"]);

function isSavedAsset(asset: unknown, strict: boolean): boolean {
	if (!isRecord(asset) || typeof asset.object_path !== "string") return false;
	switch (asset.kind) {
		case "UObject":
			return (
				typeof asset.class_path === "string" &&
				isPropertiesArray(asset.properties, strict) &&
				(!("object_guid" in asset) || typeof asset.object_guid === "string") &&
				(!("native_data" in asset) ||
					isSavedPropertyOrValue(asset.native_data, false, strict)) &&
				(!("tail_bytes" in asset) || isNonNegInt(asset.tail_bytes)) &&
				checkKeys(asset, UOBJECT_KEYS, 4, strict)
			);
		case "DataAsset":
		case "PrimaryDataAsset":
			return (
				typeof asset.class_path === "string" &&
				isPropertiesArray(asset.properties, strict) &&
				(!("object_guid" in asset) || typeof asset.object_guid === "string") &&
				checkKeys(asset, DATA_ASSET_KEYS, 4, strict)
			);
		case "DataTable":
		case "CompositeDataTable": {
			if (
				!isNonNegInt(asset.row_count) ||
				!Array.isArray(asset.rows) ||
				("row_struct" in asset && typeof asset.row_struct !== "string") ||
				!checkKeys(asset, DATA_TABLE_KEYS, 4, strict)
			) {
				return false;
			}
			if ("parent_tables" in asset) {
				if (!Array.isArray(asset.parent_tables)) return false;
				for (let i = 0; i < asset.parent_tables.length; i += 1) {
					if (typeof asset.parent_tables[i] !== "string") return false;
				}
			}
			for (let i = 0; i < asset.rows.length; i += 1) {
				const row = asset.rows[i];
				if (
					!isRecord(row) ||
					typeof row.name !== "string" ||
					!isPropertiesArray(row.properties, strict) ||
					!checkKeys(row, TABLE_ROW_KEYS, 2, strict)
				) {
					return false;
				}
			}
			return true;
		}
		case "StringTable": {
			if (
				typeof asset.string_table_namespace !== "string" ||
				!Array.isArray(asset.string_table_entries) ||
				("string_table_metadata" in asset &&
					!isNestedStringRecord(asset.string_table_metadata)) ||
				!checkKeys(asset, STRING_TABLE_KEYS, 4, strict)
			) {
				return false;
			}
			for (let i = 0; i < asset.string_table_entries.length; i += 1) {
				const entry = asset.string_table_entries[i];
				if (
					!isRecord(entry) ||
					typeof entry.key !== "string" ||
					typeof entry.source !== "string" ||
					typeof entry.dev_notes !== "string" ||
					!checkKeys(entry, STRING_TABLE_ENTRY_KEYS, 3, strict)
				) {
					return false;
				}
			}
			return true;
		}
		case "CurveTable": {
			if (
				typeof asset.class_path !== "string" ||
				!isPropertiesArray(asset.properties, strict) ||
				!isNonNegInt(asset.row_count) ||
				!Array.isArray(asset.curve_rows) ||
				!checkKeys(asset, CURVE_TABLE_KEYS, 6, strict)
			) {
				return false;
			}
			for (let i = 0; i < asset.curve_rows.length; i += 1) {
				const row = asset.curve_rows[i];
				if (
					!isRecord(row) ||
					typeof row.name !== "string" ||
					!Array.isArray(row.keys) ||
					!checkKeys(row, CURVE_ROW_KEYS, 2, strict)
				) {
					return false;
				}
				for (let j = 0; j < row.keys.length; j += 1) {
					const key = row.keys[j];
					if (
						!isRecord(key) ||
						!isNullableNumber(key.time) ||
						!isNullableNumber(key.value) ||
						!checkKeys(key, CURVE_KEY_KEYS, 2, strict)
					) {
						return false;
					}
				}
			}
			return true;
		}
		case "Skeleton": {
			if (
				typeof asset.class_path !== "string" ||
				!isPropertiesArray(asset.properties, strict) ||
				!Array.isArray(asset.bones) ||
				("object_guid" in asset && typeof asset.object_guid !== "string") ||
				("reference_pose" in asset &&
					!isSavedPropertyOrValue(asset.reference_pose, false, strict)) ||
				("tail_bytes" in asset && !isNonNegInt(asset.tail_bytes)) ||
				!checkKeys(asset, SKELETON_KEYS, 5, strict)
			) {
				return false;
			}
			for (let i = 0; i < asset.bones.length; i += 1) {
				const bone = asset.bones[i];
				if (
					!isRecord(bone) ||
					typeof bone.name !== "string" ||
					!isSafeInt(bone.parent_index) ||
					!checkKeys(bone, BONE_KEYS, 2, strict)
				) {
					return false;
				}
			}
			return true;
		}
		case "Enum": {
			if (
				typeof asset.class_path !== "string" ||
				typeof asset.enum_cpp_form !== "string" ||
				!isNonNegInt(asset.row_count) ||
				!Array.isArray(asset.enum_entries) ||
				!checkKeys(asset, ENUM_KEYS, 6, strict)
			) {
				return false;
			}
			for (let i = 0; i < asset.enum_entries.length; i += 1) {
				const entry = asset.enum_entries[i];
				if (
					!isRecord(entry) ||
					typeof entry.name !== "string" ||
					!isSafeInt(entry.value) ||
					("display_name" in entry && !isNullableString(entry.display_name)) ||
					!checkKeys(entry, ENUM_ENTRY_KEYS, 2, strict)
				) {
					return false;
				}
			}
			return true;
		}
		case "Struct": {
			if (
				typeof asset.class_path !== "string" ||
				!isNonNegInt(asset.struct_flags) ||
				!isNonNegInt(asset.row_count) ||
				!isPropertiesArray(asset.properties, strict) ||
				!Array.isArray(asset.struct_fields) ||
				!checkKeys(asset, STRUCT_KEYS, 7, strict)
			) {
				return false;
			}
			for (let i = 0; i < asset.struct_fields.length; i += 1) {
				const field = asset.struct_fields[i];
				if (
					!isRecord(field) ||
					typeof field.name !== "string" ||
					typeof field.type !== "string" ||
					("referenced_path" in field && !isNullableString(field.referenced_path)) ||
					("display_name" in field && !isNullableString(field.display_name)) ||
					!checkKeys(field, STRUCT_FIELD_KEYS, 2, strict)
				) {
					return false;
				}
			}
			return true;
		}
		default:
			return false;
	}
}

const DECODE_ERROR_KEYS = new Set([
	"object_path",
	"class_path",
	"kind",
	"message",
	"field",
	"offset"
]);
const DECODE_ERROR_KINDS = new Set([
	"malformed_data",
	"resource_limit",
	"unsupported_format",
	"unsupported_version",
	"unsupported_capability"
]);

function isDecodeError(value: unknown, strict: boolean): boolean {
	return (
		isRecord(value) &&
		typeof value.object_path === "string" &&
		typeof value.kind === "string" &&
		DECODE_ERROR_KINDS.has(value.kind) &&
		typeof value.message === "string" &&
		(!("class_path" in value) || typeof value.class_path === "string") &&
		(!("field" in value) || typeof value.field === "string") &&
		(!("offset" in value) || isNonNegInt(value.offset)) &&
		checkKeys(value, DECODE_ERROR_KEYS, 3, strict)
	);
}

const PACKAGE_KEYS = new Set([
	"name",
	"version",
	"package_flags",
	"summary_size",
	"total_header_size"
]);
const VERSION_KEYS = new Set(["legacy_file", "legacy_ue3", "ue4", "ue5", "licensee"]);
const METADATA_KEYS = new Set(["root", "objects"]);
const INSPECTION_KEYS = new Set([
	"metadata",
	"schema_version",
	"status",
	"path",
	"package",
	"assets",
	"decode_errors"
]);

/**
 * Single-walk validator for {@link SavedAssetInspection}. Returns `true` only when every required
 * field (including defaulted arrays) is already present and valid; returning `false` delegates to
 * the Effect Schema for default materialization or detailed error reporting.
 */
export function isValidSavedAssetInspection(
	value: unknown,
	strictExcessKeys: boolean
): value is SavedAssetInspection {
	if (
		!isRecord(value) ||
		value.schema_version !== 8 ||
		(value.status !== "ok" && value.status !== "partial") ||
		typeof value.path !== "string" ||
		!Array.isArray(value.assets) ||
		!Array.isArray(value.decode_errors) ||
		!checkKeys(value, INSPECTION_KEYS, 6, strictExcessKeys)
	) {
		return false;
	}
	const pkg = value.package;
	if (
		!isRecord(pkg) ||
		typeof pkg.name !== "string" ||
		!isNonNegInt(pkg.package_flags) ||
		!isNonNegInt(pkg.summary_size) ||
		!isNonNegInt(pkg.total_header_size) ||
		!checkKeys(pkg, PACKAGE_KEYS, 5, strictExcessKeys)
	) {
		return false;
	}
	const ver = pkg.version;
	if (
		!isRecord(ver) ||
		!isFiniteNumber(ver.legacy_file) ||
		!isFiniteNumber(ver.legacy_ue3) ||
		!isFiniteNumber(ver.ue4) ||
		!isFiniteNumber(ver.ue5) ||
		!isFiniteNumber(ver.licensee) ||
		!checkKeys(ver, VERSION_KEYS, 5, strictExcessKeys)
	) {
		return false;
	}
	if ("metadata" in value) {
		const meta = value.metadata;
		if (
			!isRecord(meta) ||
			!isStringRecord(meta.root) ||
			!isNestedStringRecord(meta.objects) ||
			!checkKeys(meta, METADATA_KEYS, 2, strictExcessKeys)
		) {
			return false;
		}
	}
	for (let i = 0; i < value.assets.length; i += 1) {
		if (!isSavedAsset(value.assets[i], strictExcessKeys)) return false;
	}
	for (let i = 0; i < value.decode_errors.length; i += 1) {
		if (!isDecodeError(value.decode_errors[i], strictExcessKeys)) return false;
	}
	return true;
}
