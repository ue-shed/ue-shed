import { assertJsonSchemaEquivalent } from "../../../scripts/canonical-json-schema.ts";
import { makeWireJsonSchemaDocument } from "@ue-shed/protocol";
import { MapCaptureSelection, MapCaptureReadiness } from "../src/map-capture-tools-schema.js";
import "./check-render-contract.js";
import "./check-authoring-contract.js";
import { deepStrictEqual } from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Schema } from "effect";
import {
	ReviewAssessmentCapabilities,
	ReviewCaptureRequest,
	ReviewCaptureResponse,
	ReviewSelectionResponse,
	ReviewSubjectInspectionResponse
} from "../src/review-schema.js";
import {
	MapCapturePlan,
	MapTileCaptureRequest,
	MapTileCaptureOperation,
	MapTileCaptureResponse,
	MapTilePyramidManifest
} from "../src/map-tile-schema.js";
import { ProvisionedCameraRequest } from "../src/provisioned-cameras-live.js";

const decodeJson = Schema.decodeUnknownSync(Schema.Json);
const fixturesDirectory = fileURLToPath(
	new URL("../../protocol/contracts/cameras/review/v1/fixtures/", import.meta.url)
);
const provisioningFixturesDirectory = fileURLToPath(
	new URL("../../protocol/contracts/cameras/provisioning/v1/fixtures/", import.meta.url)
);
const mapTileFixturesDirectory = fileURLToPath(
	new URL("../../protocol/contracts/cameras/map-tile/v1/fixtures/", import.meta.url)
);

type WireSchema = Schema.Top;

const validFixtures: ReadonlyArray<{
	readonly file: string;
	readonly schema: WireSchema;
}> = [
	{ file: "capture-authored.json", schema: ReviewCaptureResponse },
	{ file: "capture-request-area-valid.json", schema: ReviewCaptureRequest },
	{ file: "capture-request-relative-valid.json", schema: ReviewCaptureRequest },
	{ file: "capture-request-clear-valid.json", schema: ReviewCaptureRequest },
	{ file: "capture-request-guid-valid.json", schema: ReviewCaptureRequest },
	{ file: "capture-request-valid.json", schema: ReviewCaptureRequest },
	{ file: "assessment-capabilities.json", schema: ReviewAssessmentCapabilities },
	{ file: "capture-area.json", schema: ReviewCaptureResponse },
	{ file: "capture-clear.json", schema: ReviewCaptureResponse },
	{ file: "capture-clear-failed.json", schema: ReviewCaptureResponse },
	{ file: "capture-guid.json", schema: ReviewCaptureResponse },
	{ file: "capture-assessed.json", schema: ReviewCaptureResponse },
	{ file: "capture-assessed-v2.json", schema: ReviewCaptureResponse },
	{ file: "capture-projected.json", schema: ReviewCaptureResponse },
	{ file: "capture-unprojectable.json", schema: ReviewCaptureResponse },
	{ file: "capture-legacy.json", schema: ReviewCaptureResponse },
	{ file: "capture-failure.json", schema: ReviewCaptureResponse },
	{ file: "selection-selected.json", schema: ReviewSelectionResponse },
	{ file: "selection-subject-not-found.json", schema: ReviewSubjectInspectionResponse },
	{ file: "selection-subject-unloaded.json", schema: ReviewSubjectInspectionResponse }
];

const invalidFixtures: ReadonlyArray<{
	readonly file: string;
	readonly schema: WireSchema;
}> = [
	{
		file: "invalid-assessment-capabilities-supported-without-effective-method.json",
		schema: ReviewAssessmentCapabilities
	},
	{ file: "invalid-capture-request-bad-fov.json", schema: ReviewCaptureRequest },
	{
		file: "invalid-capture-request-clear-before-minor-4.json",
		schema: ReviewCaptureRequest
	},
	{
		file: "invalid-capture-request-alternate-actor-guid.json",
		schema: ReviewCaptureRequest
	},
	{
		file: "invalid-capture-request-empty-diagnostic-label.json",
		schema: ReviewCaptureRequest
	},
	{
		file: "invalid-capture-request-future-minor.json",
		schema: ReviewCaptureRequest
	},
	{
		file: "invalid-capture-request-guid-before-minor-5.json",
		schema: ReviewCaptureRequest
	},
	{
		file: "invalid-capture-request-malformed-last-known-path.json",
		schema: ReviewCaptureRequest
	},
	{
		file: "invalid-capture-request-nil-operation-id.json",
		schema: ReviewCaptureRequest
	},
	{
		file: "invalid-capture-request-nil-actor-guid.json",
		schema: ReviewCaptureRequest
	},
	{
		file: "invalid-capture-response-projected-without-margins.json",
		schema: ReviewCaptureResponse
	},
	{ file: "invalid-selection-unknown-code.json", schema: ReviewSubjectInspectionResponse }
];

function readJson(file: string): Schema.Json {
	return decodeJson(JSON.parse(readFileSync(join(fixturesDirectory, file), "utf8")));
}

function roundTrip(schema: WireSchema, input: Schema.Json): Schema.Json {
	const decoded = Schema.decodeSync(schema)(input, { onExcessProperty: "error" });
	return decodeJson(Schema.encodeUnknownSync(schema)(decoded));
}

for (const { file, schema } of validFixtures) {
	const fixture = readJson(file);
	try {
		deepStrictEqual(roundTrip(schema, fixture), fixture);
	} catch (cause) {
		throw new Error(`valid fixture ${file} failed JSON/Effect decode-encode parity`, {
			cause
		});
	}
}

for (const { file, schema } of invalidFixtures) {
	const fixture = readJson(file);
	const result = Schema.decodeResult(schema)(fixture, { onExcessProperty: "error" });
	if (result._tag !== "Failure") {
		throw new Error(`invalid fixture ${file} was accepted by Effect schema`);
	}
}

// SAFETY: this repository fixture is decoded by the matching protocol schema below.
const provisioningDocument = makeWireJsonSchemaDocument(ProvisionedCameraRequest);
assertJsonSchemaEquivalent(
	JSON.parse(
		readFileSync(
			join(provisioningFixturesDirectory, "../provision-request.schema.json"),
			"utf8"
		)
	),
	{
		$schema: "https://json-schema.org/draft/2020-12/schema",
		$id: "https://ue-shed.dev/contracts/cameras/provisioning/v1/provision-request.schema.json",
		...provisioningDocument.schema,
		$defs: provisioningDocument.definitions
	},
	"provisioned camera request decoder differs from its wire authority"
);
const provisioningFixtures = [
	"provision-request-valid.json",
	"provision-request-editor-previews.json"
];
for (const file of provisioningFixtures) {
	const provisioningFixture = decodeJson(
		JSON.parse(readFileSync(join(provisioningFixturesDirectory, file), "utf8"))
	);
	try {
		deepStrictEqual(
			roundTrip(ProvisionedCameraRequest, provisioningFixture),
			provisioningFixture
		);
	} catch (cause) {
		throw new Error(`provisioned camera request ${file} failed JSON/Effect compatibility`, {
			cause
		});
	}
}

const mapTileFixtures: ReadonlyArray<{
	readonly file: string;
	readonly schema: WireSchema;
}> = [
	{ file: "selection-ready.json", schema: MapCaptureSelection },
	{ file: "selection-unavailable.json", schema: MapCaptureSelection },
	{ file: "readiness-ready.json", schema: MapCaptureReadiness },
	{ file: "readiness-blocked.json", schema: MapCaptureReadiness },
	{ file: "capture-operation-progress-valid.json", schema: MapTileCaptureOperation },
	{ file: "plan-valid.json", schema: MapCapturePlan },
	{ file: "plan-clouds-valid.json", schema: MapCapturePlan },
	{ file: "plan-timing-valid.json", schema: MapCapturePlan },
	{ file: "capture-request-valid.json", schema: MapTileCaptureRequest },
	{ file: "capture-request-lit-valid.json", schema: MapTileCaptureRequest },
	{ file: "capture-operation-running-valid.json", schema: MapTileCaptureOperation },
	{ file: "capture-operation-finished-valid.json", schema: MapTileCaptureOperation },
	{ file: "capture-response-valid.json", schema: MapTileCaptureResponse },
	{ file: "manifest-valid.json", schema: MapTilePyramidManifest }
];
for (const { file, schema } of mapTileFixtures) {
	// SAFETY: this repository fixture is decoded by the matching review schema below.
	const fixture = JSON.parse(
		readFileSync(join(mapTileFixturesDirectory, file), "utf8")
	) as unknown;
	try {
		deepStrictEqual(roundTrip(schema, fixture), fixture);
	} catch (cause) {
		throw new Error(`map tile fixture ${file} failed JSON/Effect decode-encode parity`, {
			cause
		});
	}
}
for (const file of ["invalid-plan-clouds-before-1-3.json", "invalid-plan-timing-before-1-3.json"]) {
	// SAFETY: this repository fixture is decoded by the matching plan schema below.
	const fixture = JSON.parse(
		readFileSync(join(mapTileFixturesDirectory, file), "utf8")
	) as unknown;
	if (Schema.decodeUnknownResult(MapCapturePlan)(fixture)._tag !== "Failure")
		throw new Error(
			`${file}: a 1.3 field before map capture 1.3 was accepted by Effect schema`
		);
}
for (const file of ["manifest-invalid-grid.json", "manifest-invalid-complete.json"]) {
	// SAFETY: this repository fixture is decoded by the matching review schema below.
	const fixture = JSON.parse(
		readFileSync(join(mapTileFixturesDirectory, file), "utf8")
	) as unknown;
	if (Schema.decodeUnknownResult(MapTilePyramidManifest)(fixture)._tag !== "Failure") {
		throw new Error(`invalid map tile fixture ${file} was accepted by Effect schema`);
	}
}

const known = new Set([...validFixtures, ...invalidFixtures].map((entry) => entry.file));
const present = readdirSync(fixturesDirectory);
for (const file of present) {
	if (!file.endsWith(".json")) continue;
	if (!known.has(basename(file))) {
		throw new Error(
			`fixture ${file} is not registered in check-review-contract.ts (valid or invalid)`
		);
	}
}

console.log(
	`review contract parity: ${validFixtures.length} valid, ${invalidFixtures.length} invalid; provisioned v3-v5 (${provisioningFixtures.length} valid); map-tile v1 (${mapTileFixtures.length} valid, 4 invalid)`
);
