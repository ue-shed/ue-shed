import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { it as effectIt } from "@effect/vitest";
import { Effect } from "effect";
import { afterAll, describe, expect } from "vitest";
import {
	indexClosure,
	indexCook,
	indexDeps,
	indexNamegrep,
	indexRefs,
	indexSubclasses,
	indexWhy
} from "./project-index-diagnostics.js";

const executable = process.env.UE_SHED_UASSET_EXECUTABLE;
const fixtureProject = resolve(import.meta.dirname, "../../../fixtures/unreal-project");
const cacheDir = mkdtempSync(join(tmpdir(), "ue-shed-tool209-"));

afterAll(() => {
	rmSync(cacheDir, { recursive: true, force: true });
});

describe.skipIf(!executable)("Project Index diagnostic commands", () => {
	effectIt.effect(
		"runs namegrep, deps, refs, closure, why, cook, and subclasses on fixture",
		() =>
			Effect.gen(function* () {
				const opts = { cacheRoot: cacheDir, reader: executable! };

				const hits = yield* indexNamegrep(fixtureProject, "^DataTable$", opts);
				expect(hits.length).toBeGreaterThan(0);
				expect(hits.some((h) => h.package_path.includes("DT_Scalars.uasset"))).toBe(true);

				const cachedOpts = { ...opts, cached: true };
				const cameraMap = "/Game/Fixture/Cameras/L_CameraLoad";
				const deps = yield* indexDeps(fixtureProject, cameraMap, cachedOpts);
				expect(deps.target_name).toBe(cameraMap);
				expect(deps.dependencies.length).toBeGreaterThan(0);

				const closure = yield* indexClosure(fixtureProject, [cameraMap], {
					...cachedOpts,
					sizes: true
				});
				expect(closure.total_packages).toBeGreaterThan(0);
				expect(closure.total_bytes).toBeGreaterThan(0);

				// Subtracting the same root yields an empty difference.
				const diffClosure = yield* indexClosure(fixtureProject, [cameraMap], {
					...cachedOpts,
					minus: [cameraMap]
				});
				expect(diffClosure.total_packages).toBe(0);

				const firstResolvedDep = deps.dependencies.find(
					(d) => d.resolved_path !== undefined
				);
				if (firstResolvedDep !== undefined) {
					const refs = yield* indexRefs(
						fixtureProject,
						[firstResolvedDep.package_name],
						cachedOpts
					);
					expect(refs.some((r) => r.package_name === cameraMap)).toBe(true);

					const why = yield* indexWhy(
						fixtureProject,
						cameraMap,
						firstResolvedDep.package_name,
						{ ...cachedOpts, soft: true }
					);
					expect(why.shortest_hops).toBe(1);
					expect(why.paths.length).toBe(1);
				}

				const cook = yield* indexCook(fixtureProject, cachedOpts);
				expect(cook.closure.total_packages).toBeGreaterThanOrEqual(0);

				const subs = yield* indexSubclasses(fixtureProject, "Actor", cachedOpts);
				expect(subs.base_class).toBe("Actor");
			})
	);
});
