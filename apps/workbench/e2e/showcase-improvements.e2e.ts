import { expect, test } from "./fixtures/workbench-test.js";
import { copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { movementGymScenario } from "@ue-shed/scenarios";

test("virtualizes the saved actor outliner while retaining keyboard access to the last actor", async ({
	workbench
}) => {
	await workbench.openRoute("World Log");
	const page = workbench.page;
	const outliner = page.getByRole("complementary", { name: "Saved actor outliner" });
	// L_CameraLoad hosts the Map Review gallery since e0d3945d (10 subjects plus occluders).
	await expect(outliner).toContainText("4154");
	const list = outliner.getByRole("list", { name: "Saved actors" });
	await expect(list.getByRole("button", { name: /Brush_0/ }).first()).toBeVisible();
	expect(await list.getByRole("listitem").count()).toBeLessThan(80);
	const first = list.getByRole("button", { name: /Brush_0/ }).first();
	await first.click();
	await page.keyboard.press("End");
	await expect(list.getByRole("button", { pressed: true })).toBeFocused();
	expect(await list.evaluate((element) => element.parentElement?.scrollTop ?? 0)).toBeGreaterThan(
		10_000
	);
	expect(await list.getByRole("listitem").count()).toBeLessThan(80);
	await outliner.getByRole("textbox", { name: "Find an actor" }).fill("Brush_0");
	await expect(list.getByRole("button", { name: /Brush_0/ })).toBeVisible();
	await expect(list.getByRole("listitem")).toHaveCount(2);
});

test("selected projects acquire draft storage and catalog refresh discovers added packages", async ({
	workbench,
	application
}) => {
	test.setTimeout(90_000);
	const root = await mkdtemp(join(tmpdir(), "ue-shed-e2e-selected-"));
	try {
		const content = join(root, "Content", "Fixture", "Authoring");
		await mkdir(content, { recursive: true });
		await writeFile(join(root, "SelectedFixture.uproject"), JSON.stringify({ FileVersion: 3 }));
		const fixture = resolve("../../fixtures/unreal-project/Content/Fixture/Authoring");
		await copyFile(join(fixture, "DT_Scalars.uasset"), join(content, "DT_Scalars.uasset"));
		await application.evaluate(({ dialog }, path) => {
			dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [path] });
		}, root);
		const page = workbench.page;
		await page.getByRole("button", { name: "Open your project", exact: true }).click();

		await expect(page.getByRole("button", { name: basename(root), exact: true })).toBeVisible();
		await workbench.openRoute("Data Authoring");
		const catalog = page.getByRole("navigation", { name: "Project DataTables" });
		await catalog.getByRole("button", { name: /^DT_Scalars\b/ }).click();
		await page.getByRole("button", { name: "Duplicate row", exact: true }).click();
		const editor = page.getByRole("form", { name: "Row name editor" });
		await editor.getByLabel("Row name", { exact: true }).fill("SelectedProjectDraft");
		await editor.getByRole("button", { name: "Stage row" }).click();
		await expect(page.getByRole("button", { name: "Review 1", exact: true })).toBeVisible();
		await copyFile(
			join(fixture, "DT_LeftReferences.uasset"),
			join(content, "DT_LeftReferences.uasset")
		);
		await catalog.getByRole("button", { name: "Refresh project DataTables" }).click();
		await expect(catalog.getByRole("button", { name: /^DT_LeftReferences\b/ })).toBeVisible();
		await workbench.openRoute("Showcase");
		await page.getByRole("button", { name: "Try the sample project", exact: true }).click();
		await expect(
			page.getByRole("button", { name: "unreal-project", exact: true })
		).toBeVisible();
	} finally {
		await rm(root, { recursive: true, force: true });
	}
});

test("saves the edited scenario document and reopens it with a matching replay command", async ({
	workbench,
	application
}) => {
	const root = await mkdtemp(join(tmpdir(), "ue-shed-e2e-scenario-"));
	const path = join(root, "draft.json");
	try {
		await application.evaluate(({ dialog }, filePath) => {
			dialog.showSaveDialog = async () => ({ canceled: false, filePath });
			dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [filePath] });
		}, path);
		await workbench.openRoute("Scenario Studio");
		const page = workbench.page;
		await page.getByRole("button", { name: "Nudge later" }).click();
		await page.getByRole("button", { name: "Save draft…" }).click();
		await expect(page.getByRole("status")).toContainText("Saved " + path);
		const saved = await readFile(path, "utf8");
		expect(JSON.parse(saved)).not.toEqual(movementGymScenario);
		await expect(page.getByText(/pnpm ue-shed scenarios run.*--document/)).toContainText(path);
		await page.getByRole("button", { name: "Nudge later" }).click();
		await expect(
			page.getByText("Save the draft to generate its PowerShell replay command.")
		).toBeVisible();
		await page.getByRole("button", { name: "Open draft…" }).click();
		await expect(page.getByRole("status")).toContainText("Opened " + path);
		await expect(page.getByText(/pnpm ue-shed scenarios run.*--document/)).toBeVisible();
		await workbench.openRoute("Showcase");
		await workbench.openRoute("Scenario Studio");
		await expect(page.getByText(/pnpm ue-shed scenarios run.*--document/)).toContainText(path);
	} finally {
		await rm(root, { recursive: true, force: true });
	}
});

test("keeps project drafts and review preferences when the Unreal target port changes", async ({
	workbench,
	application
}) => {
	test.setTimeout(120_000);
	const root = await mkdtemp(join(tmpdir(), "ue-shed-e2e-target-state-"));
	const path = join(root, "draft.json");
	try {
		const page = workbench.page;
		const changePort = async (port: string) => {
			const trigger = page.getByLabel("Change Unreal target port");
			await trigger.click();
			const settings = page.getByRole("region", { name: "Unreal target settings" });
			await settings.getByRole("spinbutton", { name: "Remote Control port" }).fill(port);
			await settings.getByRole("button", { name: "Apply", exact: true }).click();
			await expect(trigger).toHaveText(":" + port);
			await trigger.click();
		};
		await application.evaluate(({ dialog }, filePath) => {
			dialog.showSaveDialog = async () => ({ canceled: false, filePath });
		}, path);
		await workbench.openRoute("Scenario Studio");
		await page.getByRole("button", { name: "Nudge later" }).click();
		await changePort("39992");
		await page.getByRole("button", { name: "Save draft…" }).click();
		await expect(page.getByRole("status")).toContainText("Saved " + path);
		const saved = JSON.parse(await readFile(path, "utf8"));
		expect(
			saved.tracks
				.flatMap((track: { clips: { id: string; startMs: number }[] }) => track.clips)
				.find((clip: { id: string }) => clip.id === "action_jump").startMs
		).toBe(2960);
		await workbench.scanGameText();
		const textSearch = page.getByRole("searchbox", { name: "Search game text", exact: true });
		await textSearch.fill("Look around");
		await changePort("39993");
		await expect(textSearch).toHaveValue("Look around");
		await workbench.openRoute("Texture Audit");
		const textureSearch = page.getByRole("textbox", { name: "Search textures" });
		await textureSearch.fill("NonPowerOfTwo");
		await changePort("39994");
		await expect(textureSearch).toHaveValue("NonPowerOfTwo");
		await workbench.openRoute("Game Text");
		await expect(textSearch).toHaveValue("Look around");
		await workbench.openRoute("Scenario Studio");
		await expect(page.getByText(/pnpm ue-shed scenarios run.*--document/)).toContainText(path);
	} finally {
		await rm(root, { recursive: true, force: true });
	}
});

test("keeps reviewed and saved Game Text rules across tabs, navigation, and preset export", async ({
	workbench,
	application
}) => {
	test.setTimeout(120_000);
	const root = await mkdtemp(join(tmpdir(), "ue-shed-e2e-rule-state-"));
	const rulePath = join(root, "rules.json");
	const presetPath = join(root, "preset.json");
	try {
		await copyFile(
			resolve("../../fixtures/unreal-project/FixtureSource/Text/quality-rules.json"),
			rulePath
		);
		await application.evaluate(
			({ dialog }, paths) => {
				dialog.showOpenDialog = async () => ({
					canceled: false,
					filePaths: [paths.rulePath]
				});
				dialog.showSaveDialog = async () => ({
					canceled: false,
					filePath: paths.presetPath
				});
			},
			{ rulePath, presetPath }
		);
		await workbench.scanGameText();
		const page = workbench.page;
		await page.getByRole("tab", { name: /^Quality checks/ }).click();
		await page.getByRole("button", { name: "Choose a rules file…" }).click();
		await page.getByRole("button", { name: "Edit rules", exact: true }).click();
		const maximum = page.getByRole("spinbutton", {
			name: "Maximum characters for fixture.prompt.characters"
		});
		await maximum.fill("64");
		await page.getByRole("button", { name: "Preview", exact: true }).click();
		await expect(page.getByText(/Changes are not saved yet/)).toBeVisible();
		await page.getByRole("button", { name: "Close rules", exact: true }).click();
		await page.getByRole("button", { name: "Edit rules", exact: true }).click();
		await expect(maximum).toHaveValue("64");
		await expect(page.getByText("Unsaved changes", { exact: true })).toBeVisible();
		const promptBudget = (maximumCharacters: number) =>
			expect.objectContaining({
				kind: "character_budget",
				id: "fixture.prompt.characters",
				maximumCharacters
			});
		expect(JSON.parse(await readFile(rulePath, "utf8")).rules).toContainEqual(promptBudget(10));
		const toolbar = page.getByRole("region", { name: "Investigation files" });
		await workbench.gameTextPreset("Save preset");
		await expect(toolbar.getByRole("status")).toContainText("Saved preset:");
		expect(JSON.parse(await readFile(presetPath, "utf8")).rules.rules).toContainEqual(
			promptBudget(64)
		);
		await page.getByRole("button", { name: "Save", exact: true }).click();
		await expect(page.getByText("Rule file saved.", { exact: true })).toBeVisible();
		expect(JSON.parse(await readFile(rulePath, "utf8")).rules).toContainEqual(promptBudget(64));
		await page.getByRole("button", { name: "Close rules", exact: true }).click();
		await page.getByRole("button", { name: "Edit rules", exact: true }).click();
		await expect(maximum).toHaveValue("64");
		await expect(page.getByRole("button", { name: "Save", exact: true })).toBeDisabled();
		await workbench.openRoute("Showcase");
		await workbench.openRoute("Game Text");
		await page.getByRole("button", { name: "Edit rules", exact: true }).click();
		await expect(maximum).toHaveValue("64");
		await expect(page.getByRole("button", { name: "Save", exact: true })).toBeDisabled();
	} finally {
		await rm(root, { recursive: true, force: true });
	}
});

test("restores Game Text and Texture Audit searches after navigating away", async ({
	workbench,
	application
}) => {
	test.setTimeout(90_000);
	const page = workbench.page;
	await workbench.scanGameText();
	const textSearch = page.getByRole("searchbox", { name: "Search game text", exact: true });
	await textSearch.fill("Look around");
	await page
		.getByRole("region", { name: "Results" })
		.locator("button[data-row]")
		.filter({ hasText: "Look around" })
		.first()
		.click();
	await expect(page.getByRole("complementary", { name: "Text focus" })).toContainText(
		"Look around"
	);
	await workbench.openRoute("Texture Audit");
	const textureSearch = page.getByRole("textbox", { name: "Search textures" });
	await textureSearch.pressSequentially("NonPowerOfTwo", { delay: 20 });
	await expect(textureSearch).toHaveValue("NonPowerOfTwo");
	await expect(textureSearch).toBeFocused();
	await workbench.openRoute("Game Text");
	await expect(textSearch).toHaveValue("Look around");
	await expect(page.getByRole("complementary", { name: "Text focus" })).toContainText(
		"Look around"
	);
	await workbench.openRoute("Texture Audit");
	await expect(textureSearch).toHaveValue("NonPowerOfTwo");
	await workbench.openRoute("Game Text");
	await application.evaluate(({ dialog }, path) => {
		dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [path] });
	}, resolve("../../fixtures/unreal-project/FixtureSource/Text/quality-rules.json"));
	await page.getByRole("tab", { name: /^Quality checks/ }).click();
	await page.getByRole("button", { name: "Choose a rules file…", exact: true }).click();
	await expect(page.getByRole("button", { name: /^All findings/, pressed: true })).toBeVisible();
	await workbench.openRoute("Showcase");
	await workbench.openRoute("Game Text");
	await expect(page.getByRole("tab", { name: /^Quality checks/ })).toHaveAttribute(
		"aria-selected",
		"true"
	);
	await expect(page.getByRole("button", { name: /^All findings/, pressed: true })).toBeVisible();
});

for (const route of ["Game Text", "Texture Audit"] as const) {
	test(
		"exports and restores a " + route + " investigation",
		async ({ workbench, application }) => {
			test.setTimeout(90_000);
			const root = await mkdtemp(join(tmpdir(), "ue-shed-e2e-investigation-"));
			const exportPath = join(root, "export.json");
			const presetPath = join(root, "preset.json");
			try {
				if (route === "Game Text") await workbench.scanGameText();
				else await workbench.openRoute(route);
				const page = workbench.page;
				const toolbar = page.getByRole("region", { name: "Investigation files" });
				const exportButton = toolbar.getByRole("button", {
					name: route === "Game Text" ? "Export" : "Export JSON",
					exact: true
				});
				const exportResult = async (format: "JSON" | "CSV") => {
					if (route === "Game Text") await workbench.exportGameText(format);
					else
						await toolbar
							.getByRole("button", { name: `Export ${format}`, exact: true })
							.click();
				};
				const presetAction = async (
					action: "Save preset" | "Open preset" | "Copy CLI replay"
				) => {
					if (route === "Game Text") await workbench.gameTextPreset(action);
					else await toolbar.getByRole("button", { name: action, exact: true }).click();
				};
				await expect(exportButton).toBeEnabled();
				await application.evaluate(({ dialog }, path) => {
					dialog.showSaveDialog = async () => ({ canceled: false, filePath: path });
				}, exportPath);
				await exportResult("JSON");
				await expect(toolbar.getByRole("status")).toContainText("Exported ");
				const exported = JSON.parse(await readFile(exportPath, "utf8"));
				expect(exported.source.generation).toBeGreaterThanOrEqual(1);
				const rows =
					route === "Game Text" ? exported.result.corpus.units : exported.result.records;
				expect(rows.length).toBeGreaterThan(0);
				const search = page.getByRole(route === "Game Text" ? "searchbox" : "textbox", {
					name: route === "Game Text" ? "Search game text" : "Search textures",
					exact: true
				});
				await search.fill(route === "Game Text" ? "Press" : "UI");
				await application.evaluate(({ dialog }, path) => {
					dialog.showSaveDialog = async () => ({ canceled: false, filePath: path });
					dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [path] });
				}, presetPath);
				await presetAction("Save preset");
				await expect(toolbar.getByRole("status")).toContainText("Saved preset:");
				const preset = JSON.parse(await readFile(presetPath, "utf8"));
				expect(preset.query.query).toBe(route === "Game Text" ? "Press" : "UI");
				if (route === "Texture Audit") expect(preset.rules.rules.length).toBeGreaterThan(0);
				await presetAction("Copy CLI replay");
				await expect(toolbar.getByRole("status")).toHaveText(
					"PowerShell replay command copied."
				);
				const copied = await application.evaluate(({ clipboard }) => clipboard.readText());
				expect(copied).toContain("pnpm ue-shed investigations run");
				expect(copied).toContain(presetPath);
				await search.fill("different settings");
				if (route === "Game Text")
					await toolbar.getByRole("button", { name: "Presets", exact: true }).click();
				const replay =
					route === "Game Text"
						? page
								.getByRole("dialog", { name: "Investigation presets" })
								.getByRole("button", { name: "Copy CLI replay" })
						: toolbar.getByRole("button", { name: "Copy CLI replay" });
				await expect(replay).toHaveCount(0);
				if (route === "Game Text")
					await toolbar.getByRole("button", { name: "Presets", exact: true }).click();
				await presetAction("Open preset");
				await expect(search).toHaveValue(preset.query.query);
				await expect(exportButton).toBeEnabled();
				const csvPath = join(root, "export.csv");
				await application.evaluate(({ dialog }, path) => {
					dialog.showSaveDialog = async () => ({ canceled: false, filePath: path });
				}, csvPath);
				await exportResult("CSV");
				await expect(toolbar.getByRole("status")).toContainText("Exported ");
				const csv = await readFile(csvPath, "utf8");
				if (route === "Game Text") {
					expect(csv).toContain('"Source","Translator notes"');
					expect(csv).toContain('"Package file"');
					expect(csv).toContain("Press ");
				} else expect(csv).toContain('"metadata"');
				if (route === "Game Text") {
					const rulePath = resolve(
						"../../fixtures/unreal-project/FixtureSource/Text/quality-rules.json"
					);
					await application.evaluate(({ dialog }, path) => {
						dialog.showOpenDialog = async () => ({
							canceled: false,
							filePaths: [path]
						});
					}, rulePath);
					await page.getByRole("tab", { name: /^Quality checks/ }).click();
					await page.getByRole("button", { name: "Choose a rules file…" }).click();
					await page.getByRole("button", { name: /^Character limits/ }).click();
					await application.evaluate(({ dialog }, path) => {
						dialog.showSaveDialog = async () => ({ canceled: false, filePath: path });
						dialog.showOpenDialog = async () => ({
							canceled: false,
							filePaths: [path]
						});
					}, presetPath);
					await presetAction("Save preset");
					await expect(toolbar.getByRole("status")).toContainText("Saved preset:");
					await page.getByRole("button", { name: /^All findings/ }).click();
					await expect(
						page.getByRole("button", { name: /^All findings/, pressed: true })
					).toBeVisible();
					await presetAction("Open preset");
					await expect(
						page.getByRole("button", { name: /^Character limits/, pressed: true })
					).toBeVisible();
					await application.evaluate(({ dialog }, path) => {
						dialog.showSaveDialog = async () => ({ canceled: false, filePath: path });
					}, exportPath);
					await exportResult("JSON");
					await expect(toolbar.getByRole("status")).toContainText("Exported ");
					const quality = JSON.parse(await readFile(exportPath, "utf8"));
					expect(quality.result.mode).toBe("localization_quality");
					expect(quality.result.report.target).toBe("FixtureGame");
					expect(quality.result.report.filter).toBe("character_budget");
					expect(quality.result.report.findings.length).toBeGreaterThan(0);
					expect(
						quality.result.report.findings.every(
							(finding: { filter: string }) => finding.filter === "character_budget"
						)
					).toBe(true);
				}
			} finally {
				await rm(root, { recursive: true, force: true });
			}
		}
	);
}
