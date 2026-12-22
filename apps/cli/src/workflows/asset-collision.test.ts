import { it } from "@effect/vitest";
import { Effect } from "effect";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect } from "vitest";
import { resolveCollisionProject } from "./asset-collision.js";

const descriptor = JSON.stringify({ FileVersion: 3, EngineAssociation: "4.27" });

/** A project root with `descriptors` `.uproject` files and one saved map under `Content`. */
const project = (descriptors: ReadonlyArray<string>) =>
	Effect.acquireRelease(
		Effect.promise(async () => {
			const root = await mkdtemp(join(tmpdir(), "ue-shed-collision-project-"));
			await mkdir(join(root, "Content", "Maps"), { recursive: true });
			await writeFile(join(root, "Content", "Maps", "L_Test.umap"), "");
			for (const name of descriptors) await writeFile(join(root, name), descriptor);
			return root;
		}),
		(root) => Effect.promise(() => rm(root, { recursive: true, force: true }))
	);

describe("collision project", () => {
	it.effect("reads a folder with two .uproject files through the one --project names", () =>
		Effect.gen(function* () {
			const root = yield* project(["Coral.uproject", "CoralGDK.uproject"]);
			const resolved = yield* resolveCollisionProject({
				path: join(root, "Content", "Maps", "L_Test.umap"),
				project: join(root, "Coral.uproject")
			});
			expect(resolved).toEqual({
				projectRoot: root,
				projectDescriptor: join(root, "Coral.uproject")
			});
		})
	);

	it.effect("asks for the .uproject when the folder holds several", () =>
		Effect.gen(function* () {
			const root = yield* project(["Coral.uproject", "CoralGDK.uproject"]);
			for (const input of [
				{ path: join(root, "Content", "Maps", "L_Test.umap") },
				{ path: join(root, "Content", "Maps", "L_Test.umap"), project: root }
			]) {
				const error = yield* Effect.flip(resolveCollisionProject(input));
				expect(error.message).toContain("more than one .uproject");
				expect(error.recovery).toContain(".uproject file");
			}
		})
	);

	it.effect("finds the only .uproject of a folder or of the asset's project", () =>
		Effect.gen(function* () {
			const root = yield* project(["Coral.uproject"]);
			const expected = { projectRoot: root, projectDescriptor: join(root, "Coral.uproject") };
			expect(
				yield* resolveCollisionProject({
					path: join(root, "Content", "Maps", "L_Test.umap")
				})
			).toEqual(expected);
			expect(
				yield* resolveCollisionProject({
					path: join(root, "Content", "Maps", "L_Test.umap"),
					project: root
				})
			).toEqual(expected);
		})
	);

	it.effect("rejects a .uproject that does not exist", () =>
		Effect.gen(function* () {
			const root = yield* project(["Coral.uproject"]);
			const error = yield* Effect.flip(
				resolveCollisionProject({
					path: join(root, "Content", "Maps", "L_Test.umap"),
					project: join(root, "Missing.uproject")
				})
			);
			expect(error.message).toContain("is not a readable .uproject file");
		})
	);
});
