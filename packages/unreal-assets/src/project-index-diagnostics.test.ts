import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { it as effectIt } from "@effect/vitest";
import { Effect } from "effect";
import { afterAll, describe, expect } from "vitest";
import {
	exportProjectIndexSnapshot,
	indexClosure,
	indexCook,
	indexDeps,
	indexNamegrep,
	indexRefs,
	indexSubclasses,
	indexWhy,
	seedProjectIndexSnapshot,
	warmProjectIndexCache
} from "./project-index-diagnostics.js";

const executable = process.env.UE_SHED_UASSET_EXECUTABLE;
const fixtureProject = resolve(import.meta.dirname, "../../../fixtures/unreal-project");
const cacheDir = mkdtempSync(join(tmpdir(), "ue-shed-tool209-"));
const seedCacheDir = mkdtempSync(join(tmpdir(), "ue-shed-tool234-seed-"));
const snapshotFile = join(seedCacheDir, "portable.catalog");

afterAll(() => {
	rmSync(cacheDir, { recursive: true, force: true });
	rmSync(seedCacheDir, { recursive: true, force: true });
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

				// Export portable snapshot, seed into an empty cache, query immediately with --cached,
				// verify overwrite guard, and run lock-free cache warm-up.
				const exported = yield* exportProjectIndexSnapshot(
					fixtureProject,
					snapshotFile,
					opts
				);
				expect(exported.package_count).toBeGreaterThan(0);
				expect(exported.bytes).toBeGreaterThan(0);
				expect(exported.fingerprint.length).toBe(16);

				const seededOpts = { cacheRoot: seedCacheDir, reader: executable! };
				const seeded = yield* seedProjectIndexSnapshot(
					fixtureProject,
					snapshotFile,
					seededOpts
				);
				expect(seeded.package_count).toBe(exported.package_count);
				expect(seeded.fingerprint).toBe(exported.fingerprint);
				expect(seeded.replaced_existing).toBe(false);

				// Re-seeding without force refuses to overwrite an existing ready catalog.
				const overwriteErr = yield* seedProjectIndexSnapshot(
					fixtureProject,
					snapshotFile,
					seededOpts
				).pipe(Effect.flip);
				expect(overwriteErr.message).toContain("--force");

				// Immediate --cached query against seeded catalog matches live hits.
				const seededHits = yield* indexNamegrep(fixtureProject, "^DataTable$", {
					...seededOpts,
					cached: true
				});
				expect(seededHits.length).toBe(hits.length);

				// Force re-seed succeeds and increments generation.
				const forceSeeded = yield* seedProjectIndexSnapshot(fixtureProject, snapshotFile, {
					...seededOpts,
					force: true
				});
				expect(forceSeeded.replaced_existing).toBe(true);
				expect(forceSeeded.generation).toBeGreaterThan(seeded.generation);

				// Lock-free warm-up reads from the seeded catalog path list and supports --limit/--filter.
				const warmed = yield* warmProjectIndexCache(fixtureProject, {
					...seededOpts,
					concurrency: 4,
					filter: "DT_Scalars",
					limit: 2
				});
				expect(warmed.source).toBe("catalog");
				expect(warmed.files_warmed).toBeGreaterThan(0);
				expect(warmed.files_warmed).toBeLessThanOrEqual(2);
				expect(warmed.errors).toBe(0);
				expect(warmed.bytes_read).toBeGreaterThan(0);
			})
	);
});
