import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { packageFiles, packagePathFromFile } from "./saved-assets.js";

describe("packagePathFromFile", () => {
	const root = join("C:", "Projects", "Example");

	it("names game and plugin content by its mount", () => {
		expect(packagePathFromFile(root, join(root, "Content", "UI", "T_Icon.uasset"))).toBe(
			"/Game/UI/T_Icon"
		);
		expect(
			packagePathFromFile(
				root,
				join(root, "Plugins", "Tools", "Kit", "Content", "M_Map.umap")
			)
		).toBe("/Kit/M_Map");
	});

	it("leaves files outside a content folder unnamed", () => {
		expect(packagePathFromFile(root, join(root, "Saved", "T_Icon.uasset"))).toBeUndefined();
		expect(
			packagePathFromFile(root, join(root, "Mods", "Kit", "Content", "A.uasset"))
		).toBeUndefined();
		expect(packagePathFromFile(root, join(root, "Content"))).toBeUndefined();
	});
});

describe("packageFiles", () => {
	it("finds game and plugin packages whatever the case of their names", async () => {
		const root = await mkdtemp(join(tmpdir(), "ue-shed-package-files-"));
		try {
			const files = {
				texture: join(root, "Content", "UI", "Taco_Drawing.uasset"),
				map: join(root, "Content", "Maps", "Level.umap"),
				plugin: join(root, "Plugins", "Tools", "Kit", "Content", "T_Kit.uasset")
			};
			for (const file of Object.values(files)) {
				await mkdir(join(file, ".."), { recursive: true });
				await writeFile(file, "");
			}
			await writeFile(join(root, "Plugins", "Tools", "Kit", "Kit.uplugin"), "{}");
			const found = await Effect.runPromise(
				packageFiles(root, [
					"/Game/ui/taco_drawing",
					"/Game/UI/Taco_Drawing",
					"/Game/Maps/Level",
					"/kit/t_kit",
					"/Game/UI/Missing",
					"/Other/T_Kit",
					"/Game"
				])
			);
			expect(found).toEqual([files.map, files.texture, files.plugin].sort());
		} finally {
			await rm(root, { recursive: true, force: true });
		}
	});
});
