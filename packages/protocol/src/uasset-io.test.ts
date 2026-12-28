import { canonicalJsonSchemaReferences } from "./json-schema.js";
import { deepStrictEqual } from "node:assert";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { Effect, Schema } from "effect";
import { describe, expect, it } from "vitest";
import {
	decodeUAssetIoEvent,
	decodeUAssetIoRequest,
	makeUAssetIoJsonSchema,
	UAssetIoEvent,
	UAssetIoRequest
} from "./uasset-io.js";

const decodeJson = Schema.decodeUnknownSync(Schema.Json);

const fixture = async (path: string): Promise<Schema.Json> =>
	decodeJson(
		JSON.parse(
			await readFile(
				fileURLToPath(
					new URL("../contracts/uasset-io/v1/fixtures/" + path, import.meta.url)
				),
				"utf8"
			)
		)
	);

describe("uasset IO protocol v1", () => {
	it("keeps Effect schemas conformant with the language-neutral JSON Schema", async () => {
		for (const [name, contract] of [
			["request", UAssetIoRequest],
			["event", UAssetIoEvent]
		] as const) {
			const checkedIn = JSON.parse(
				await readFile(
					fileURLToPath(
						new URL(
							"../contracts/uasset-io/v1/" + name + ".schema.json",
							import.meta.url
						)
					),
					"utf8"
				)
			);
			deepStrictEqual(
				canonicalJsonSchemaReferences(checkedIn),
				canonicalJsonSchemaReferences(makeUAssetIoJsonSchema(contract))
			);
		}
	});

	it("accepts valid request, lifecycle, and typed result fixtures", async () => {
		await Effect.runPromise(
			Effect.gen(function* () {
				for (const name of [
					"valid/scan-request.json",
					"valid/extract-text-packages-request.json",
					"valid/extract-text-packages-staged-request.json",
					"valid/extract-text-packages-staged-result-event.json",
					"valid/extract-text-packages-result-event.json",
					"valid/extract-text-packages-gather-coverage-result-event.json",
					"valid/extract-text-packages-gather-audience-result-event.json",
					"valid/extract-text-packages-blueprint-classes-result-event.json",
					"valid/extract-text-packages-package-name-result-event.json",
					"valid/extract-text-packages-text-capability-result-event.json",
					"valid/blueprint-request.json",
					"valid/compare-blueprints-request.json",
					"valid/game-text-package-delta-request.json",
					"valid/game-text-package-delta-rows-file-request.json",
					"valid/level-sequence-request.json",
					"valid/accepted-event.json",
					"valid/inspect-result-event.json",
					"valid/inspect-native-result-event.json",
					"valid/blueprint-result-event.json",
					"valid/compare-blueprints-result-event.json",
					"valid/package-header-request.json",
					"valid/package-header-result-event.json",
					"valid/package-header-needs-bytes-result-event.json",
					"valid/extract-assets-request.json",
					"valid/extract-assets-request-properties.json",
					"valid/extract-assets-package-result-event.json",
					"valid/extract-assets-summary-result-event.json",
					"valid/level-sequence-result-event.json",
					"valid/authoring-result-event.json",
					"valid/scan-asset-result-event.json",
					"valid/scan-inventory-result-event.json",
					"valid/scan-summary-result-event.json",
					"valid/extract-text-result-event.json",
					"valid/extract-text-occurrence-result-event.json",
					"valid/extract-text-summary-result-event.json",
					"valid/extract-texture-record-result-event.json",
					"valid/saved-world-result-event.json",
					"valid/saved-world-2-0-result-event.json",
					"valid/partial-completed-event.json",
					"valid/project-index-status-request.json",
					"valid/project-index-refresh-request.json",
					"valid/project-index-rebuild-request.json",
					"valid/project-index-query-request.json",
					"valid/project-index-dictionary-query-request.json",
					"valid/project-index-count-request.json",
					"valid/project-index-count-result-event.json",
					"valid/project-index-dictionary-page-result-event.json",
					"valid/project-index-accepted-event.json",
					"valid/project-index-progress-event.json",
					"valid/project-index-status-result-event.json",
					"valid/project-index-summary-result-event.json",
					"valid/project-index-page-result-event.json",
					"valid/project-index-stale-generation-failed-event.json",
					"valid/project-index-dependencies-request.json",
					"valid/project-index-dependents-request.json",
					"valid/project-index-plugins-refresh-request.json",
					"valid/project-index-changes-summary-result-event.json",
					"valid/project-index-change-limit-refresh-request.json",
					"valid/project-index-changed-paths-refresh-request.json",
					"valid/project-index-import-request.json",
					"valid/project-index-inventory-digest-summary-result-event.json",
					"valid/project-index-incomplete-changes-summary-result-event.json",
					"valid/project-index-package-page-result-event.json",
					"valid/project-index-package-dictionary-page-result-event.json",
					"valid/project-index-union-query-request.json",
					"valid/project-index-projected-query-request.json",
					"valid/project-index-projected-dictionary-page-result-event.json",
					"valid/game-text-disk-changes-request.json"
				]) {
					const value = yield* Effect.promise(() => fixture(name));
					if (name.includes("request")) yield* decodeUAssetIoRequest(value);
					else yield* decodeUAssetIoEvent(value);
				}
			})
		);
	});

	it("rejects invalid request and lifecycle fixtures", async () => {
		await Effect.runPromise(
			Effect.gen(function* () {
				for (const name of [
					"invalid/request-wrong-major.json",
					"invalid/extract-text-packages-request-old-minor.json",
					"invalid/compare-blueprints-request-old-minor.json",
					"invalid/compare-blueprints-request-zero-limit.json",
					"invalid/package-header-request-old-minor.json",
					"invalid/package-header-request-zero-size.json",
					"invalid/package-header-needs-zero-bytes.json",
					"invalid/extract-assets-request-old-minor.json",
					"invalid/extract-assets-request-no-classes.json",
					"invalid/extract-assets-request-empty-properties.json",
					"invalid/extract-text-packages-staged-request-old-minor.json",
					"invalid/extract-text-packages-staged-request-zero-budget.json",
					"invalid/extract-text-packages-staged-request-group-limit.json",
					"invalid/extract-text-packages-unbounded-samples.json",
					"invalid/extract-text-packages-text-capability-type.json",
					"invalid/extract-text-packages-negative-text-gap-count.json",
					"invalid/extract-text-packages-unbounded-missing-samples.json",
					"invalid/event-unknown-kind.json",
					"invalid/level-sequence-version.json",
					"invalid/negative-instanced-size.json",
					"invalid/non-string-metadata.json",
					"invalid/unknown-native-value.json",
					"invalid/event-result-unknown-kind.json",
					"invalid/project-index-query-oversize-limit.json",
					"invalid/project-index-page-unbounded.json",
					"invalid/project-index-count-empty-filters.json",
					"invalid/project-index-dictionary-page-negative-index.json",
					"invalid/project-index-dependencies-request-old-minor.json",
					"invalid/project-index-dependencies-request-no-paths.json",
					"invalid/project-index-plugins-refresh-request-old-minor.json",
					"invalid/project-index-change-limit-request-old-minor.json",
					"invalid/project-index-change-limit-request-over-bound.json",
					"invalid/project-index-changed-paths-request-old-minor.json",
					"invalid/project-index-changed-paths-rebuild-request.json",
					"invalid/project-index-import-request-old-minor.json",
					"invalid/project-index-import-request-changed-paths.json",
					"invalid/project-index-import-request-no-changed-paths-file.json",
					"invalid/project-index-union-query-request-old-minor.json",
					"invalid/project-index-projected-query-request-old-minor.json",
					"invalid/project-index-union-query-request-maps-filter.json",
					"invalid/project-index-union-query-request-no-filters.json",
					"invalid/project-index-projected-query-request-repeated-field.json",
					"invalid/saved-world-unknown-actor-decode.json",
					"invalid/saved-world-unsupported-minor.json",
					"invalid/saved-world-unsupported-major.json",
					"invalid/saved-world-negative-minor.json"
				]) {
					const value = yield* Effect.promise(() => fixture(name));
					const decoded =
						name.includes("-request") ||
						name.includes("oversize-limit") ||
						name.includes("count-empty-filters")
							? yield* Effect.result(decodeUAssetIoRequest(value))
							: yield* Effect.result(decodeUAssetIoEvent(value));
					expect(decoded._tag).toBe("Failure");
				}
			})
		);
	});
});
