import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { packagePathFromFile } from "./saved-assets.js";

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
