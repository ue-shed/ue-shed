/* oxlint-disable anti-slop/no-unknown-parameters, anti-slop/no-runtime-typeof, anti-slop/no-unsafe-dictionary-type -- Protocol boundary validator for decoded inspect/authoring JSON frames; any rejected frame falls back to the Effect Schema so error trees and defaults remain identical. */
import {
	isValidAuthoringTableSnapshotV2,
	isValidSavedAssetInspection,
	type AuthoringTableSnapshot,
	type SavedAssetInspection,
	type UAssetIoEvent
} from "@ue-shed/protocol";

type InspectResultEvent = Extract<UAssetIoEvent, { readonly kind: "result" }> & {
	readonly result:
		| { readonly kind: "inspect"; readonly inspection: SavedAssetInspection }
		| { readonly kind: "authoring"; readonly snapshot: AuthoringTableSnapshot }
		| {
				readonly kind: "extract_assets";
				readonly event: {
					readonly event: "asset_package";
					readonly fileBytes: number;
					readonly inspection: SavedAssetInspection;
				};
		  };
};

type Record_ = { readonly [key: string]: unknown };

const isRecord = (value: unknown): value is Record_ =>
	typeof value === "object" && value !== null && !Array.isArray(value);

const isNonEmptyTrimmed = (value: unknown): boolean =>
	typeof value === "string" && value.length > 0 && value.trim() === value;

const isNonNegInt = (value: unknown): boolean =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

function hasExactKeys(value: Record_, allowed: ReadonlySet<string>, exactCount: number): boolean {
	let count = 0;
	for (const key in value) {
		if (!Object.hasOwn(value, key) || !allowed.has(key)) return false;
		if (value[key] === undefined) return false;
		count += 1;
	}
	return count === exactCount;
}

const EVENT_KEYS = new Set(["contract", "kind", "requestId", "sequence", "result"]);
const CONTRACT_KEYS = new Set(["name", "version"]);
const CONTRACT_VERSION_KEYS = new Set(["major", "minor"]);
const INSPECT_RESULT_KEYS = new Set(["kind", "inspection"]);
const AUTHORING_RESULT_KEYS = new Set(["kind", "snapshot"]);
const EXTRACT_ASSETS_RESULT_KEYS = new Set(["kind", "event"]);
const ASSET_PACKAGE_KEYS = new Set(["event", "fileBytes", "inspection"]);

/**
 * Single-walk strict validator for `inspect`, `authoring` and `extract_assets` package frames.
 * Checks the exact `onExcessProperty: "error"` rules in one pass; any frame it does not accept
 * falls back to `UAssetIoEvent` schema decoding.
 */
export function isValidInspectOrAuthoringEvent(input: unknown): input is InspectResultEvent {
	if (!isRecord(input) || input.kind !== "result") return false;
	const result = input.result;
	if (!isRecord(result)) return false;
	const resultKind = result.kind;
	if (resultKind !== "inspect" && resultKind !== "authoring" && resultKind !== "extract_assets") {
		return false;
	}
	if (
		!hasExactKeys(input, EVENT_KEYS, 5) ||
		!isNonEmptyTrimmed(input.requestId) ||
		!isNonNegInt(input.sequence)
	) {
		return false;
	}
	const contract = input.contract;
	if (
		!isRecord(contract) ||
		!hasExactKeys(contract, CONTRACT_KEYS, 2) ||
		contract.name !== "uasset-io" ||
		!isRecord(contract.version) ||
		!hasExactKeys(contract.version, CONTRACT_VERSION_KEYS, 2) ||
		contract.version.major !== 1 ||
		!isNonNegInt(contract.version.minor)
	) {
		return false;
	}
	if (resultKind === "inspect") {
		return (
			hasExactKeys(result, INSPECT_RESULT_KEYS, 2) &&
			isValidSavedAssetInspection(result.inspection, true)
		);
	}
	if (resultKind === "extract_assets") return isValidAssetPackageResult(result);
	return (
		hasExactKeys(result, AUTHORING_RESULT_KEYS, 2) &&
		isValidAuthoringTableSnapshotV2(result.snapshot, true)
	);
}

function isValidAssetPackageResult(result: Record_): boolean {
	const event = result.event;
	return (
		hasExactKeys(result, EXTRACT_ASSETS_RESULT_KEYS, 2) &&
		isRecord(event) &&
		event.event === "asset_package" &&
		hasExactKeys(event, ASSET_PACKAGE_KEYS, 3) &&
		isNonNegInt(event.fileBytes) &&
		isValidSavedAssetInspection(event.inspection, true)
	);
}
