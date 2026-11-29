/* oxlint-disable anti-slop/no-unknown-parameters, anti-slop/no-runtime-typeof, anti-slop/no-unsafe-dictionary-type -- Boundary fast-path validator for decoded JSON authoring snapshots; any rejected input falls back to the Effect Schema so error trees and all union branches remain identical. */
import type { AuthoringTableSnapshotV2 } from "./authoring.js";

type Record_ = { readonly [key: string]: unknown };

const isRecord = (value: unknown): value is Record_ =>
	typeof value === "object" && value !== null && !Array.isArray(value);

const isFiniteNumber = (value: unknown): value is number =>
	typeof value === "number" && Number.isFinite(value);

const isNonNegInt = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

const isNullableString = (value: unknown): boolean => value === null || typeof value === "string";

const isFloatValue = (value: unknown): boolean =>
	isFiniteNumber(value) || value === "nan" || value === "infinity" || value === "-infinity";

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

const VALUE_KEYS = new Set(["kind", "value"]);
const TEXT_VALUE_KEYS = new Set(["kind", "value", "identity"]);
const ROW_REF_KEYS = new Set(["kind", "tableObjectPath", "rowName"]);
const VECTOR_KEYS = new Set(["kind", "x", "y", "z"]);
const VALUES_KEYS = new Set(["kind", "values"]);
const MAP_KEYS = new Set(["kind", "entries"]);
const MAP_ENTRY_KEYS = new Set(["key", "value"]);
const STRUCT_KEYS = new Set(["kind", "fields"]);
const FIELD_KEYS = new Set(["name", "typeName", "value"]);
const UNSUPPORTED_KEYS = new Set(["kind", "reason", "byteSize"]);
const TEXT_ID_LOCALIZED_KEYS = new Set(["kind", "namespace", "sourceString", "key"]);
const TEXT_ID_TABLE_KEYS = new Set(["kind", "tableId", "key"]);
const TEXT_ID_SIMPLE_KEYS = new Set(["kind"]);

function isTextIdentity(value: unknown, strict: boolean): boolean {
	if (!isRecord(value)) return false;
	switch (value.kind) {
		case "localized":
			return (
				typeof value.namespace === "string" &&
				typeof value.sourceString === "string" &&
				(!("key" in value) || typeof value.key === "string") &&
				checkKeys(value, TEXT_ID_LOCALIZED_KEYS, 3, strict)
			);
		case "string_table":
			return (
				typeof value.tableId === "string" &&
				typeof value.key === "string" &&
				checkKeys(value, TEXT_ID_TABLE_KEYS, 3, strict)
			);
		case "culture_invariant":
		case "none":
		case "generated":
			return checkKeys(value, TEXT_ID_SIMPLE_KEYS, 1, strict);
		default:
			return false;
	}
}

function isAuthoringValue(value: unknown, strict: boolean): boolean {
	if (!isRecord(value)) return false;
	switch (value.kind) {
		case "bool":
			return typeof value.value === "boolean" && checkKeys(value, VALUE_KEYS, 2, strict);
		case "int":
		case "uint":
		case "name":
		case "enum":
		case "string":
		case "guid":
		case "soft_object_path":
			return typeof value.value === "string" && checkKeys(value, VALUE_KEYS, 2, strict);
		case "float":
		case "double":
			return isFloatValue(value.value) && checkKeys(value, VALUE_KEYS, 2, strict);
		case "text":
			return (
				typeof value.value === "string" &&
				(!("identity" in value) || isTextIdentity(value.identity, strict)) &&
				checkKeys(value, TEXT_VALUE_KEYS, 2, strict)
			);
		case "object_ref":
			return isNullableString(value.value) && checkKeys(value, VALUE_KEYS, 2, strict);
		case "row_reference":
			return (
				isNullableString(value.tableObjectPath) &&
				typeof value.rowName === "string" &&
				checkKeys(value, ROW_REF_KEYS, 3, strict)
			);
		case "vector":
			return (
				isFiniteNumber(value.x) &&
				isFiniteNumber(value.y) &&
				isFiniteNumber(value.z) &&
				checkKeys(value, VECTOR_KEYS, 4, strict)
			);
		case "array":
		case "set": {
			if (!Array.isArray(value.values) || !checkKeys(value, VALUES_KEYS, 2, strict))
				return false;
			for (let i = 0; i < value.values.length; i += 1) {
				if (!isAuthoringValue(value.values[i], strict)) return false;
			}
			return true;
		}
		case "map": {
			if (!Array.isArray(value.entries) || !checkKeys(value, MAP_KEYS, 2, strict))
				return false;
			for (let i = 0; i < value.entries.length; i += 1) {
				const entry = value.entries[i];
				if (
					!isRecord(entry) ||
					!checkKeys(entry, MAP_ENTRY_KEYS, 2, strict) ||
					!isAuthoringValue(entry.key, strict) ||
					!isAuthoringValue(entry.value, strict)
				) {
					return false;
				}
			}
			return true;
		}
		case "struct": {
			if (!Array.isArray(value.fields) || !checkKeys(value, STRUCT_KEYS, 2, strict))
				return false;
			for (let i = 0; i < value.fields.length; i += 1) {
				if (!isAuthoringField(value.fields[i], strict)) return false;
			}
			return true;
		}
		case "unsupported":
			return (
				typeof value.reason === "string" &&
				isNonNegInt(value.byteSize) &&
				checkKeys(value, UNSUPPORTED_KEYS, 3, strict)
			);
		default:
			return false;
	}
}

function isAuthoringField(field: unknown, strict: boolean): boolean {
	return (
		isRecord(field) &&
		typeof field.name === "string" &&
		typeof field.typeName === "string" &&
		isAuthoringValue(field.value, strict) &&
		checkKeys(field, FIELD_KEYS, 3, strict)
	);
}

const SNAPSHOT_V2_KEYS = new Set([
	"contract",
	"authority",
	"completeness",
	"diagnostics",
	"fingerprint",
	"producer",
	"table"
]);
const CONTRACT_KEYS = new Set(["name", "version"]);
const CONTRACT_VERSION_KEYS = new Set(["major", "minor"]);
const AUTHORITY_FILES_KEYS = new Set(["kind", "packageName"]);
const AUTHORITY_LIVE_KEYS = new Set(["kind", "producerId", "sessionId"]);
const DIAGNOSTIC_KEYS = new Set(["code", "message", "path"]);
const FINGERPRINT_UNAVAILABLE_KEYS = new Set(["status", "reason"]);
const FINGERPRINT_AVAILABLE_KEYS = new Set(["status", "algorithm", "value", "version"]);
const PRODUCER_KEYS = new Set(["name", "version"]);
const TABLE_KEYS = new Set([
	"kind",
	"objectPath",
	"rowStruct",
	"parentTables",
	"rows",
	"packageName",
	"schema"
]);
const SCHEMA_UNAVAILABLE_KEYS = new Set(["status", "reason"]);
const ROW_KEYS = new Set(["id", "name", "fields"]);

/**
 * Single-walk validator for {@link AuthoringTableSnapshotV2} when `table.schema.status === "unavailable"`
 * (the shape produced by saved-package authoring reads). Returns `false` for other shapes (such as
 * live-editor schemas or V1 snapshots) so the Effect Schema handles them identically.
 */
export function isValidAuthoringTableSnapshotV2(
	value: unknown,
	strictExcessKeys: boolean
): value is AuthoringTableSnapshotV2 {
	if (
		!isRecord(value) ||
		(value.completeness !== "complete" && value.completeness !== "partial") ||
		!Array.isArray(value.diagnostics) ||
		!checkKeys(value, SNAPSHOT_V2_KEYS, 7, strictExcessKeys)
	) {
		return false;
	}
	const contract = value.contract;
	if (
		!isRecord(contract) ||
		contract.name !== "unreal-authoring" ||
		!isRecord(contract.version) ||
		contract.version.major !== 2 ||
		!isNonNegInt(contract.version.minor) ||
		!checkKeys(contract, CONTRACT_KEYS, 2, strictExcessKeys) ||
		!checkKeys(contract.version, CONTRACT_VERSION_KEYS, 2, strictExcessKeys)
	) {
		return false;
	}
	const authority = value.authority;
	if (!isRecord(authority)) return false;
	if (authority.kind === "project_files") {
		if (
			typeof authority.packageName !== "string" ||
			!checkKeys(authority, AUTHORITY_FILES_KEYS, 2, strictExcessKeys)
		) {
			return false;
		}
	} else if (authority.kind === "live_editor") {
		if (
			typeof authority.producerId !== "string" ||
			typeof authority.sessionId !== "string" ||
			!checkKeys(authority, AUTHORITY_LIVE_KEYS, 3, strictExcessKeys)
		) {
			return false;
		}
	} else {
		return false;
	}
	const fp = value.fingerprint;
	if (!isRecord(fp)) return false;
	if (fp.status === "unavailable") {
		if (
			typeof fp.reason !== "string" ||
			!checkKeys(fp, FINGERPRINT_UNAVAILABLE_KEYS, 2, strictExcessKeys)
		) {
			return false;
		}
	} else if (fp.status === "available") {
		if (
			fp.algorithm !== "sha256" ||
			typeof fp.value !== "string" ||
			!isNonNegInt(fp.version) ||
			!checkKeys(fp, FINGERPRINT_AVAILABLE_KEYS, 4, strictExcessKeys)
		) {
			return false;
		}
	} else {
		return false;
	}
	const producer = value.producer;
	if (
		!isRecord(producer) ||
		typeof producer.name !== "string" ||
		typeof producer.version !== "string" ||
		!checkKeys(producer, PRODUCER_KEYS, 2, strictExcessKeys)
	) {
		return false;
	}
	for (let i = 0; i < value.diagnostics.length; i += 1) {
		const diag = value.diagnostics[i];
		if (
			!isRecord(diag) ||
			typeof diag.code !== "string" ||
			typeof diag.message !== "string" ||
			("path" in diag && typeof diag.path !== "string") ||
			!checkKeys(diag, DIAGNOSTIC_KEYS, 2, strictExcessKeys)
		) {
			return false;
		}
	}
	const table = value.table;
	if (
		!isRecord(table) ||
		(table.kind !== "data_table" && table.kind !== "composite_data_table") ||
		typeof table.objectPath !== "string" ||
		typeof table.rowStruct !== "string" ||
		typeof table.packageName !== "string" ||
		!Array.isArray(table.parentTables) ||
		!Array.isArray(table.rows) ||
		!isRecord(table.schema) ||
		table.schema.status !== "unavailable" ||
		typeof table.schema.reason !== "string" ||
		!checkKeys(table.schema, SCHEMA_UNAVAILABLE_KEYS, 2, strictExcessKeys) ||
		!checkKeys(table, TABLE_KEYS, 7, strictExcessKeys)
	) {
		return false;
	}
	for (let i = 0; i < table.parentTables.length; i += 1) {
		if (typeof table.parentTables[i] !== "string") return false;
	}
	for (let i = 0; i < table.rows.length; i += 1) {
		const row = table.rows[i];
		if (
			!isRecord(row) ||
			typeof row.id !== "string" ||
			typeof row.name !== "string" ||
			!Array.isArray(row.fields) ||
			!checkKeys(row, ROW_KEYS, 3, strictExcessKeys)
		) {
			return false;
		}
		for (let j = 0; j < row.fields.length; j += 1) {
			if (!isAuthoringField(row.fields[j], strictExcessKeys)) return false;
		}
	}
	return true;
}
