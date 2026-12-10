import { copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect, ManagedRuntime, Stream } from "effect";
import { afterAll, describe, expect, it } from "vitest";
import { useSavedFixtureProject } from "../../../fixtures/unreal-project/saved-project.test-support.js";
import {
	AssetReader,
	assetReaderLayer,
	compareBlueprintRevisions,
	discoverSavedAssets,
	discoverSavedTables,
	extractProjectText,
	extractProjectTextures,
	isFullScanEntry,
	isHeaderScanEntry,
	type AssetReaderError,
	type SavedAssetScan,
	readSavedAsset,
	readSavedBlueprint,
	readSavedPackageHeader,
	readSavedTable,
	scanSavedProject
} from "./index.js";

const executable = process.env.UE_SHED_UASSET_EXECUTABLE;
const fixture = useSavedFixtureProject();
const runtime = ManagedRuntime.make(assetReaderLayer({ executable: executable! }));
afterAll(() => runtime.dispose());
const runReader = <A, E>(effect: Effect.Effect<A, E, AssetReader>) => runtime.runPromise(effect);

describe.skipIf(!executable)("batched project scan", () => {
	it("reuses one scoped worker and serializes concurrent single-package reads", async () => {
		const assetPath = join(fixture.root, "Content/Fixture/Input/IMC_Fixture.uasset");
		const workerPids: number[] = [];
		const layer = assetReaderLayer({
			executable: executable!,
			protocolObserver: (event) => {
				if (event.kind === "worker_started") workerPids.push(event.pid);
			}
		});
		const [first, second, third] = await Effect.runPromise(
			Effect.gen(function* () {
				const first = yield* readSavedAsset({ assetPath });
				const [second, third] = yield* Effect.all(
					[readSavedAsset({ assetPath }), readSavedAsset({ assetPath })],
					{ concurrency: "unbounded" }
				);
				return [first, second, third] as const;
			}).pipe(Effect.provide(layer))
		);

		expect(second).toEqual(first);
		expect(third).toEqual(first);
		expect(workerPids).toHaveLength(3);
		expect(new Set(workerPids)).toHaveProperty("size", 1);
	});

	it("inspects every fixture package in one reader process", async () => {
		const scan = await runReader(scanSavedProject({ projectRoot: fixture.root }));
		// 118 = 81 `.uasset` packages (World Partition actors, Blueprints, animations, Level
		// Sequences, Enhanced Input, native coverage, Game Text) + 3 maps incl. Movement Gym + 10
		// Game Text problem + 12 identity packages + identity slice 2's nine + the composed-state
		// map and its two Blueprints. Levels use the same classic package container, so
		// enumeration selects them too.
		expect(scan.summary.scannedAssets).toBe(118);
		expect(scan.summary.emittedAssets).toBe(118);
		expect(scan.summary.skippedAssets).toBe(0);
		expect(scan.failures).toEqual([]);
		expect(scan.assets).toHaveLength(118);
		expect(scan.assets.every((entry) => entry.fileBytes > 0)).toBe(true);
	}, 15_000);

	it("emits the same payload as a single-package inspect", async () => {
		const assetPath = join(fixture.root, "Content/Fixture/Input/IMC_Fixture.uasset");
		const [scan, direct] = await Promise.all([
			runReader(scanSavedProject({ paths: [assetPath], projectRoot: fixture.root })),
			runReader(readSavedAsset({ assetPath }))
		]);
		expect(scan.assets).toHaveLength(1);
		const entry = scan.assets[0];
		expect(entry && isFullScanEntry(entry) ? entry.inspection : undefined).toEqual(direct);
	});

	it("reads the UE 5.7 animation fixture without an undecoded AnimSequence tail", async () => {
		const assetPath = join(fixture.root, "Content/Fixture/Animation/A_FixtureMotion.uasset");
		const inspection = await runReader(readSavedAsset({ assetPath }));
		const sequence = inspection.assets.find(
			(asset) =>
				asset.kind === "UObject" && asset.class_path === "/Script/Engine.AnimSequence"
		);

		expect(inspection.status).toBe("ok");
		expect(sequence).toBeDefined();
		if (sequence?.kind === "UObject") {
			expect(sequence.tail_bytes).toBeUndefined();
			expect(sequence.properties).toContainEqual(
				expect.objectContaining({
					name: "DataModelInterface",
					value_kind: "object_ref",
					value: expect.stringMatching(/AnimationSequencerDataModel$/u)
				})
			);
		}
	});

	it("reads the UE 5.7 Blueprint fixture through the versioned process boundary", async () => {
		const assetPath = join(fixture.root, "Content/Fixture/Blueprints/BP_GraphFixture.uasset");
		const read = await runReader(readSavedBlueprint({ assetPath }));
		const blueprint = read.blueprint;
		const nodes = blueprint.graphs.flatMap((graph) => graph.nodes);

		expect(read.outcome).toBe("complete");
		expect(read.diagnostics).toEqual([]);
		expect(blueprint.object_path).toBe(
			"/Game/Fixture/Blueprints/BP_GraphFixture.BP_GraphFixture"
		);
		expect(blueprint.graphs).toHaveLength(2);
		expect(nodes).toHaveLength(6);
		expect(nodes.flatMap((node) => node.pins)).toHaveLength(15);
		expect(blueprint.graphs.flatMap((graph) => graph.links)).toHaveLength(1);
		expect(blueprint.coverage_gaps).toEqual([]);
	});

	it("compares Blueprint revisions natively, a page at a time", async () => {
		const assetPath = join(fixture.root, "Content/Fixture/Blueprints/BP_GraphFixture.uasset");
		const same = await runReader(
			compareBlueprintRevisions({ before: assetPath, after: assetPath })
		);
		expect(same.outcome).toBe("complete");
		expect(same.comparison.page.total).toBe(0);
		expect(same.comparison.page.counts.nodes_unchanged).toBe(6);

		// A Blueprint the change adds: its component and every node read as added.
		const added = await runReader(compareBlueprintRevisions({ after: assetPath, limit: 3 }));
		const page = added.comparison.page;
		expect(page.counts).toMatchObject({
			graphs_added: 2,
			nodes_added: 6,
			components_changed: 1
		});
		expect(page.total).toBe(7);
		expect(page.components.map((component) => component.name)).toEqual(["DefaultSceneRoot"]);
		expect(page.graphs.flatMap((graph) => graph.nodes)).toHaveLength(2);
		const rest = await runReader(
			compareBlueprintRevisions({ after: assetPath, offset: 3, limit: 3 })
		);
		expect(rest.comparison.page.graphs.flatMap((graph) => graph.nodes)).toHaveLength(3);
		expect(added.comparison.not_compared).toEqual([]);
	});

	it("decodes only packages a header filter selects", async () => {
		const scan = await runReader(
			scanSavedProject({ classes: ["Texture2D"], projectRoot: fixture.root })
		);
		expect(scan.summary.scannedAssets).toBe(118);
		expect(scan.summary.emittedAssets).toBe(17);
		// The levels, Level Sequences, saved World Partition actor packages, and every Enhanced Input
		// asset carry no Texture2D export, so they are ruled out before any decode.
		expect(scan.summary.skippedAssets).toBe(101);
		expect(
			scan.assets
				.filter(isFullScanEntry)
				.every((entry) =>
					entry.inspection.assets.some(
						(asset) =>
							asset.kind === "UObject" &&
							asset.class_path === "/Script/Engine.Texture2D"
					)
				)
		).toBe(true);
	});

	it("selects text-bearing packages by class or name-table entry", async () => {
		const scan = await runReader(
			scanSavedProject({
				classes: ["/Script/Engine.StringTable"],
				names: ["TextProperty"],
				projectRoot: fixture.root
			})
		);
		// TextProperty holders: every InputAction and InputMappingContext (description), the
		// LevelSequence and Blueprint fixtures (native graph/channel values), the user-defined
		// enum (display names), all ten Game Text problem and twelve identity packages, and eight
		// of slice 2's nine (its World Partition map's text is in the external actor), and the two
		// composed-state Blueprints.
		expect(scan.summary.emittedAssets).toBe(67);
		expect(
			scan.assets
				.filter(isFullScanEntry)
				.some((entry) =>
					entry.inspection.assets.some((asset) => asset.kind === "StringTable")
				)
		).toBe(true);
	});

	it("streams compact text occurrences rather than generic inspections", async () => {
		const events = Array.from(
			await runReader(Stream.runCollect(extractProjectText({ projectRoot: fixture.root })))
		);
		const occurrences = events.filter((event) => event.event === "text_occurrence");
		expect(occurrences.length).toBeGreaterThan(0);
		expect(occurrences.every((event) => "occurrence" in event)).toBe(true);
		expect(events.some((event) => event.event === "text_summary")).toBe(true);
	});

	it("streams compact Texture2D records for explicit index candidates", async () => {
		const assetPath = join(
			fixture.root,
			"Content/Fixture/Audits/Textures/T_Audit_NonPowerOfTwo_300x180.uasset"
		);
		const events = Array.from(
			await runReader(
				Stream.runCollect(
					extractProjectTextures({ paths: [assetPath], projectRoot: fixture.root })
				)
			)
		);
		const records = events.filter((event) => event.event === "texture_record");
		expect(records).toHaveLength(1);
		expect(records[0]?.record.object_path).toContain("T_Audit_NonPowerOfTwo_300x180");
		expect(events.some((event) => event.event === "texture_summary")).toBe(true);
	});

	it("does not fall back to Content for an explicit empty compact candidate list", async () => {
		const events = Array.from(
			await runReader(
				Stream.runCollect(extractProjectText({ paths: [], projectRoot: fixture.root }))
			)
		);
		expect(events).toEqual([]);
	});

	it("narrows enumeration to a requested subdirectory", async () => {
		const scan = await runReader(
			scanSavedProject({ paths: ["Content/Fixture/Input"], projectRoot: fixture.root })
		);
		expect(scan.summary.scannedAssets).toBe(25);
		expect(
			scan.assets
				.filter(isFullScanEntry)
				.every((entry) => entry.inspection.path.includes("Input"))
		).toBe(true);
	});

	it("passes a large explicit package list without expanding the process command line", async () => {
		const assetPath = join(fixture.root, "Content/Fixture/Input/IMC_Fixture.uasset");
		const paths = Array.from({ length: 512 }, () => assetPath);
		const scan = await runReader(
			scanSavedProject({ maximumAssets: 1, paths, projectRoot: fixture.root })
		);
		// Repeated roots are deduplicated after the path list is read, so one package is decoded.
		expect(scan.summary.scannedAssets).toBe(1);
		expect(scan.summary.roots).toHaveLength(paths.length);
	});

	it("refuses a scan above the requested asset limit before decoding", async () => {
		const error = await Effect.runPromise(
			scanSavedProject({ maximumAssets: 2, projectRoot: fixture.root }).pipe(
				Effect.flip,
				Effect.provide(assetReaderLayer({ executable: executable! }))
			)
		);
		expect(error.kind).toBe("resource_limit");
		expect(error.message).toContain("above the limit of 2");
	});

	it("reports a missing project root as a discovery failure", async () => {
		const error = await Effect.runPromise(
			scanSavedProject({ projectRoot: join(fixture.root, "Missing") }).pipe(
				Effect.flip,
				Effect.provide(assetReaderLayer({ executable: executable! }))
			)
		);
		expect(error.kind).toBe("discovery");
		expect(error.retrySafe).toBe(true);
	});

	it("reports export class identity at header depth without decoding rows", async () => {
		const scan = await runReader(
			scanSavedProject({
				classes: ["/Script/Engine.DataTable", "/Script/Engine.CompositeDataTable"],
				depth: "header",
				projectRoot: fixture.root
			})
		);
		expect(scan.summary.depth).toBe("header");
		expect(scan.summary.scannedAssets).toBe(118);
		// The twelve authoring tables, the localization table, the two Game Text problem tables and
		// the three Game Text identity tables, each exporting exactly one table.
		expect(scan.summary.emittedAssets).toBe(18);
		const headers = scan.assets.filter(isHeaderScanEntry);
		expect(headers).toHaveLength(18);
		// Only the exports the filter selected are emitted, so the AssetImportData export that
		// accompanies every imported table is absent.
		expect(headers.flatMap((entry) => entry.header.exports)).toHaveLength(18);
		expect(
			headers.every((entry) =>
				entry.header.exports.every(
					(exported) =>
						exported.class_name === "DataTable" ||
						exported.class_name === "CompositeDataTable"
				)
			)
		).toBe(true);
	});

	it("emits a complete package-and-sidecar inventory from the same header scan", async () => {
		const projectRoot = await mkdtemp(join(tmpdir(), "ue-shed-inventory-"));
		try {
			const content = join(projectRoot, "Content");
			await mkdir(content);
			await copyFile(
				join(fixture.root, "Content/Fixture/Authoring/DT_Scalars.uasset"),
				join(content, "DT_Scalars.uasset")
			);
			await writeFile(join(content, "DT_Scalars.UEXP"), "sidecar evidence");

			const scan = await runReader(
				scanSavedProject({ depth: "header", inventory: true, projectRoot })
			);
			expect(scan.summary.inventoryComplete).toBe(true);
			expect(scan.summary.inventoryFiles).toBe(2);
			expect(scan.inventory).toHaveLength(2);
			expect(scan.inventory?.find((entry) => entry.kind === "sidecar")).toMatchObject({
				kind: "sidecar",
				path: join(content, "DT_Scalars.UEXP"),
				size: 16
			});
			expect(scan.inventory?.find((entry) => entry.kind === "package")).toMatchObject({
				kind: "package",
				path: join(content, "DT_Scalars.uasset"),
				size: scan.assets[0]?.fileBytes
			});
		} finally {
			await rm(projectRoot, { force: true, recursive: true });
		}
	});

	it("reads a header from a package's leading bytes and its size, as a scan reads the file", async () => {
		const relative = "Content/Fixture/Authoring/DT_Scalars.uasset";
		const bytes = await readFile(join(fixture.root, relative));
		const scan = await runReader(
			scanSavedProject({
				depth: "header",
				headerData: true,
				paths: [relative],
				projectRoot: fixture.root
			})
		);
		const [scanned] = scan.assets.filter(isHeaderScanEntry).map((entry) => entry.header);
		expect(scanned?.exports.map((exported) => exported.class_path)).toEqual([
			"/Script/Engine.AssetImportData",
			"/Script/Engine.DataTable"
		]);
		const headerBytes = (
			await runReader(readSavedAsset({ assetPath: join(fixture.root, relative) }))
		).package.total_header_size;
		const directory = await mkdtemp(join(tmpdir(), "ue-shed-leading-header-"));
		const read = (assetPath: string, fileBytes: number, packagePath?: string) =>
			runReader(
				readSavedPackageHeader({
					assetPath,
					fileBytes,
					...(packagePath === undefined ? undefined : { packagePath })
				}).pipe(
					Effect.match({
						onFailure: (failure) => ({ failure }),
						onSuccess: (header) => ({ header })
					})
				)
			);
		try {
			const leading = join(directory, "leading.bin");
			// Too few bytes for the summary, then for the header: each names what to supply.
			await writeFile(leading, bytes.subarray(0, 100));
			expect(await read(leading, 300_000_000)).toMatchObject({
				failure: {
					_tag: "PackageHeaderNeedsBytes",
					fileBytes: 300_000_000,
					nextStep: "fix_input",
					path: leading,
					requiredBytes: 65_536
				}
			});
			await writeFile(leading, bytes.subarray(0, headerBytes - 1));
			expect(await read(leading, bytes.length)).toMatchObject({
				failure: { _tag: "PackageHeaderNeedsBytes", requiredBytes: headerBytes }
			});

			// The header alone, with the package's size, gives the scan's header.
			await writeFile(leading, bytes.subarray(0, headerBytes));
			expect(await read(leading, bytes.length, scanned!.path)).toEqual({ header: scanned });
			expect(await read(leading, bytes.length)).toEqual({
				header: { ...scanned, path: leading }
			});

			// A size the bytes cannot have is the caller's input, not malformed data.
			for (const fileBytes of [0, 1.5, headerBytes - 1]) {
				expect(await read(leading, fileBytes)).toMatchObject({
					failure: {
						_tag: "AssetReaderError",
						kind: "invalid_input",
						nextStep: "fix_input",
						operation: "package_header"
					}
				});
			}

			// The same bytes as a file on disk are still a truncated, malformed package.
			const projectRoot = join(directory, "Project");
			await mkdir(join(projectRoot, "Content"), { recursive: true });
			await writeFile(
				join(projectRoot, "Content/DT_Scalars.uasset"),
				bytes.subarray(0, headerBytes)
			);
			const truncated = await runReader(scanSavedProject({ depth: "header", projectRoot }));
			expect(truncated.assets).toEqual([]);
			expect(truncated.failures.map((failure) => failure.code)).toEqual([
				"asset_malformed_data"
			]);
		} finally {
			await rm(directory, { force: true, recursive: true });
		}
	});

	it("answers an unchanged project from the header cache", async () => {
		const cacheDirectory = await mkdtemp(join(tmpdir(), "ue-shed-scan-cache-"));
		try {
			const cachePath = join(cacheDirectory, "index.json");
			const options = {
				classes: ["/Script/Engine.DataTable"],
				cachePath,
				depth: "header" as const,
				projectRoot: fixture.root
			};

			// Workers emit concurrently, so line order is unspecified; compare by path.
			const byPath = (scan: SavedAssetScan) =>
				scan.assets
					.filter(isHeaderScanEntry)
					.map((entry) => entry.header)
					.sort((left, right) => left.path.localeCompare(right.path));

			const cold = await runReader(scanSavedProject(options));
			expect(cold.summary.cacheHits).toBe(0);

			const warm = await runReader(scanSavedProject(options));
			expect(warm.summary.cacheHits).toBe(warm.summary.scannedAssets);
			expect(warm.summary.emittedAssets).toBe(cold.summary.emittedAssets);
			expect(byPath(warm)).toEqual(byPath(cold));
		} finally {
			await rm(cacheDirectory, { force: true, recursive: true });
		}
	});

	it("ignores a cache written for a different filter set", async () => {
		const cacheDirectory = await mkdtemp(join(tmpdir(), "ue-shed-scan-cache-"));
		try {
			const cachePath = join(cacheDirectory, "index.json");
			await runReader(
				scanSavedProject({
					classes: ["/Script/Engine.DataTable"],
					cachePath,
					depth: "header",
					projectRoot: fixture.root
				})
			);
			// A cache holds only the exports its filters selected, so reusing it for wider filters
			// would silently under-report. The fingerprint must force a fresh read.
			const wider = await runReader(
				scanSavedProject({
					classes: ["/Script/Engine.DataTable", "/Script/Engine.CompositeDataTable"],
					cachePath,
					depth: "header",
					projectRoot: fixture.root
				})
			);
			expect(wider.summary.cacheHits).toBe(0);
			expect(wider.summary.emittedAssets).toBe(18);
		} finally {
			await rm(cacheDirectory, { force: true, recursive: true });
		}
	});

	it("refuses a cache at full depth and projects matching names at header depth", async () => {
		const usage = <A>(effect: Effect.Effect<A, AssetReaderError, AssetReader>) =>
			Effect.runPromise(
				effect.pipe(
					Effect.flip,
					Effect.provide(assetReaderLayer({ executable: executable! }))
				)
			);
		expect(
			(await usage(scanSavedProject({ cachePath: "index.json", projectRoot: fixture.root })))
				.kind
		).toBe("process");
		const header = await runReader(
			scanSavedProject({
				depth: "header",
				names: ["TextProperty"],
				projectRoot: fixture.root
			})
		);
		expect(header.summary.depth).toBe("header");
		expect(
			header.assets
				.filter(isHeaderScanEntry)
				.every((entry) => entry.header.matched_names?.includes("TextProperty") === true)
		).toBe(true);
	});
});

describe.skipIf(!executable)("saved authoring fixture", () => {
	it("discovers DataTables without requiring their paths in advance", async () => {
		const catalog = await runReader(discoverSavedTables({ projectRoot: fixture.root }));
		expect(catalog.tables).toHaveLength(18);
		expect(catalog.tables[0]?.objectPath).toBe(
			"/Game/Fixture/Authoring/CDT_Scalars.CDT_Scalars"
		);
		expect(catalog.tables.every((table) => table.authority.kind === "project_files")).toBe(
			true
		);
	});

	it("reads every fixture DataTable through the shared contract", async () => {
		const assets = await runReader(discoverSavedAssets(fixture.root));
		const tableAssets = assets.filter((assetPath) => assetPath.includes("Authoring"));
		const snapshots = await Promise.all(
			tableAssets.map((assetPath) => runReader(readSavedTable({ assetPath })))
		);
		expect(snapshots).toHaveLength(12);
		expect(snapshots.map((snapshot) => snapshot.table.kind)).toContain("composite_data_table");
		expect(
			snapshots.some(
				(snapshot) =>
					snapshot.table.objectPath === "/Game/Fixture/Authoring/DT_Opaque.DT_Opaque"
			)
		).toBe(true);

		const byObjectPath = new Map(
			snapshots.map((snapshot) => [snapshot.table.objectPath, snapshot] as const)
		);
		const largeTable = byObjectPath.get(
			"/Game/Fixture/Authoring/DT_LargeScalars.DT_LargeScalars"
		)?.table;
		expect(largeTable?.rows).toHaveLength(10000);
		expect(largeTable?.rows[0]?.name).toBe("Load_00000");
		expect(largeTable?.rows.at(-1)?.name).toBe("Load_09999");
		// Count 7 is authored in FixtureSource/Authoring/DT_Scalars.json and must match the
		// engine-regenerated uasset (pnpm fixture:generate / fixture:evidence), not a live edit.
		expect(
			byObjectPath.get("/Game/Fixture/Authoring/DT_Scalars.DT_Scalars")?.table.rows[0]
		).toMatchObject({
			name: "Scalar_Alpha",
			fields: [
				{ name: "Enabled", value: { kind: "bool", value: true } },
				{ name: "Count", value: { kind: "int", value: "7" } },
				{ name: "Ratio", value: { kind: "float", value: 0.25 } },
				{ name: "Key", value: { kind: "name", value: "Alpha" } },
				{
					name: "Notes",
					value: { kind: "string", value: "First deterministic scalar row." }
				}
			]
		});
		expect(
			byObjectPath.get("/Game/Fixture/Authoring/DT_Structs.DT_Structs")?.table.rows[0]
		).toMatchObject({
			name: "Struct_One",
			fields: [
				{
					name: "Nested",
					value: {
						kind: "struct",
						fields: [
							{ name: "Count", value: { kind: "int", value: "3" } },
							{ name: "Label", value: { kind: "string", value: "One" } },
							{
								name: "Offset",
								value: { kind: "vector", x: 10, y: 20, z: 30 }
							}
						]
					}
				},
				{
					name: "Label",
					value: { kind: "string", value: "First nested row" }
				}
			]
		});
		expect(
			byObjectPath.get("/Game/Fixture/Authoring/DT_Containers.DT_Containers")?.table.rows[0]
		).toMatchObject({
			name: "Container_Mixed",
			fields: [
				{
					name: "Sequence",
					value: {
						kind: "array",
						values: [
							{ kind: "int", value: "1" },
							{ kind: "int", value: "2" },
							{ kind: "int", value: "3" }
						]
					}
				},
				{
					name: "Labels",
					value: {
						kind: "set",
						values: [
							{ kind: "name", value: "North" },
							{ kind: "name", value: "South" }
						]
					}
				},
				{
					name: "Weights",
					value: {
						kind: "map",
						entries: [
							{
								key: { kind: "name", value: "Light" },
								value: { kind: "int", value: "1" }
							},
							{
								key: { kind: "name", value: "Heavy" },
								value: { kind: "int", value: "10" }
							}
						]
					}
				}
			]
		});
		expect(
			byObjectPath.get("/Game/Fixture/Authoring/DT_LeftReferences.DT_LeftReferences")?.table
				.rows[0]
		).toMatchObject({
			name: "Left_Alpha",
			fields: [
				{
					name: "Target",
					value: {
						kind: "row_reference",
						rowName: "Right_Alpha",
						tableObjectPath:
							"/Game/Fixture/Authoring/DT_RightReferences.DT_RightReferences"
					}
				}
			]
		});
		expect(
			byObjectPath.get("/Game/Fixture/Authoring/DT_Opaque.DT_Opaque")?.table.rows[0]
		).toMatchObject({
			fields: [
				{
					name: "OpaqueValue",
					value: {
						kind: "struct",
						fields: [
							{ name: "X", value: { kind: "int", value: "17" } },
							{ name: "Y", value: { kind: "int", value: "29" } }
						]
					}
				}
			]
		});
	});

	it("inspects all fixture textures with serialized source dimensions", async () => {
		const assets = (await runReader(discoverSavedAssets(fixture.root))).filter(
			(path) => path.includes("Audits\\Textures") || path.includes("Audits/Textures")
		);
		const inspections = await Promise.all(
			assets.map((assetPath) => runReader(readSavedAsset({ assetPath })))
		);
		expect(inspections).toHaveLength(17);
		for (const inspection of inspections) {
			expect(inspection.schema_version).toBe(8);
			const texture = inspection.assets.find(
				(asset) =>
					asset.kind === "UObject" && asset.class_path === "/Script/Engine.Texture2D"
			);
			expect(texture).toBeDefined();
			const source =
				texture?.kind === "UObject"
					? texture.properties.find(
							(property) =>
								property.name === "Source" && property.value_kind === "struct"
						)
					: undefined;
			expect(source?.value_kind).toBe("struct");
			if (source?.value_kind === "struct") {
				expect(
					source.properties.some(
						(property) => property.name === "SizeX" && property.value_kind === "int"
					)
				).toBe(true);
				expect(
					source.properties.some(
						(property) => property.name === "SizeY" && property.value_kind === "int"
					)
				).toBe(true);
			}
		}
	});
});
