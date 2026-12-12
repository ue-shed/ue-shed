import { it } from "@effect/vitest";
import {
	makeProjectIndexTestLayer,
	PROJECT_INDEX_MAX_PAGE_SIZE,
	ProjectIdentity,
	ProjectIndexCursor,
	ProjectIndexGeneration,
	ProjectIndexIncompatibleWorker,
	ProjectIndexPage,
	ProjectIndexSummary,
	type ProjectIndexApi,
	type ProjectIndexHeader,
	type ProjectIndexQuery
} from "@ue-shed/unreal-assets";
import { Effect, Stream } from "effect";
import { expect } from "vitest";
import { projectCandidateScan } from "./project-index-queries.js";

const projectRoot = "C:/Projects/Selected";
const projectId = ProjectIdentity.make(projectRoot);
const generation = ProjectIndexGeneration.make(4);
const summary = ProjectIndexSummary.make({
	changedPackages: 0,
	completeness: "complete",
	diagnostics: [],
	generation,
	mapCount: 0,
	packageCount: 5,
	projectId,
	removedPackages: 0
});
const table = {
	classes: ["/Script/Engine.StringTable"],
	kind: "header",
	packageName: "/Game/Words",
	packagePath: "Content/Words.uasset",
	serializedNames: []
} satisfies ProjectIndexHeader;
const label = {
	...table,
	classes: ["/Script/Engine.Blueprint"],
	packageName: "/Game/Label",
	packagePath: "Content/Label.uasset",
	serializedNames: ["TextProperty"]
} satisfies ProjectIndexHeader;

const scan = (query: ProjectIndexApi["query"]) =>
	projectCandidateScan(projectRoot, summary, "game_text").pipe(
		Effect.provide(
			makeProjectIndexTestLayer({
				query,
				rebuild: () => Stream.empty,
				refresh: () => Stream.empty,
				status: () => Effect.succeed({ status: "ready", summary })
			})
		)
	);

it.effect("pages one projected union and preserves the display order and scan totals", () =>
	Effect.gen(function* () {
		const requests: ProjectIndexQuery[] = [];
		const cursor = ProjectIndexCursor.make("next");
		const result = yield* scan((request) => {
			requests.push(request);
			return Effect.succeed(
				ProjectIndexPage.make({
					generation,
					projectId,
					...(request.cursor === undefined
						? { items: [table], nextCursor: cursor }
						: { items: [label] })
				})
			);
		});
		const first = {
			_tag: "Union",
			projectId,
			expectedGeneration: generation,
			limit: PROJECT_INDEX_MAX_PAGE_SIZE,
			filters: [
				{ _tag: "ExactClasses", values: ["/Script/Engine.StringTable"] },
				{ _tag: "SerializedNames", values: ["TextProperty"] }
			],
			fields: ["classes", "matchedSerializedNames"]
		};
		expect(requests).toEqual([first, { ...first, cursor }]);
		expect(result.assets.map(({ header }) => header.path)).toEqual([
			label.packagePath,
			table.packagePath
		]);
		expect(result.summary).toMatchObject({
			projectRoot,
			scannedAssets: 5,
			emittedAssets: 2,
			skippedAssets: 3
		});
	})
);

it.effect("older workers return the same class and name evidence for overlapping matches", () =>
	Effect.gen(function* () {
		const requests: string[] = [];
		const legacy = yield* scan((request) => {
			requests.push(request._tag);
			if (request._tag === "Union") {
				return Effect.fail(
					new ProjectIndexIncompatibleWorker({
						message: "Unsupported union.",
						recovery: "Use a single filter.",
						retrySafe: false,
						nextStep: "escalate"
					})
				);
			}
			expect(request).not.toHaveProperty("fields");
			const items =
				request._tag === "ExactClasses"
					? [table]
					: [{ ...table, serializedNames: ["Other", "TextProperty"] }, label];
			return Effect.succeed(ProjectIndexPage.make({ generation, projectId, items }));
		});
		expect(requests).toEqual(["Union", "ExactClasses", "SerializedNames"]);
		const projected = yield* scan(() =>
			Effect.succeed(
				ProjectIndexPage.make({
					generation,
					projectId,
					items: [label, { ...table, serializedNames: ["TextProperty"] }]
				})
			)
		);
		expect(legacy).toEqual(projected);
	})
);

it.effect("rejects a page from another project or generation without trying legacy queries", () =>
	Effect.gen(function* () {
		for (const identity of [
			{ projectId: ProjectIdentity.make("C:/Projects/Other"), generation },
			{ projectId, generation: ProjectIndexGeneration.make(5) }
		]) {
			const requests: string[] = [];
			const error = yield* Effect.flip(
				scan((request) => {
					requests.push(request._tag);
					return Effect.succeed(ProjectIndexPage.make({ ...identity, items: [table] }));
				})
			);
			expect(error._tag).toBe("ProjectIndexUnavailable");
			expect(requests).toEqual(["Union"]);
		}
	})
);
