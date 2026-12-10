import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
	garbageCollectionResidency,
	parseListTextures,
	parseReferenceChains,
	parseVirtualTexturePools,
	peakVirtualTexturePoolUsage,
	referenceChainCommands,
	referenceHolders
} from "./texture-memory-log.js";

// Lines follow the engine's format strings; uncategorised console output carries only the stamp.
const stamp = (frame: number) => `[2026.12.10-08.00.00:000][${String(frame).padStart(3)}]`;
const header =
	"MaxAllowedSize: Width x Height (Size in KB, Authored Bias), Current/InMem: Width x Height " +
	"(Size in KB), Format, LODGroup, Name, Streaming, UnknownRef, VT, Usage Count, NumMips, " +
	"Uncompressed";
const listing = (frame: number, rows: readonly string[], total: string) =>
	[
		`${stamp(frame)}Listing all textures.`,
		`${stamp(frame)}${header}`,
		...rows.map((row) => `${stamp(frame)}${row}`),
		`${stamp(frame)}Total size: InMem= ${total} MB  OnDisk= 4.00 MB  Count=${rows.length}, CountApplicableToMin=1`,
		`${stamp(frame)}Total PF_DXT1 size: InMem= 0.50 MB  OnDisk= 0.50 MB `
	].join("\n");

const hero =
	"1024x1024 (683 KB, 0), 1024x1024 (683 KB), PF_DXT1, TEXTUREGROUP_World, " +
	"/Game/Hero/T_Hero.T_Hero, YES, NO, NO, 3, 11, NO";
const icon =
	"256x256 (256 KB, 0), 256x256 (256 KB), PF_B8G8R8A8, TEXTUREGROUP_UI, " +
	"/Game/UI/T_Icon.T_Icon, NO, NO, NO, 1, 1, YES";
const old =
	"512x512 (171 KB, ?), 512x512 (171 KB), PF_DXT1, TEXTUREGROUP_World, " +
	"/Game/Old/T_Old.T_Old, NO, NO, NO, 0, 10, NO";

describe("parseListTextures", () => {
	it("reads text and CSV rows with their totals", () => {
		const log = [
			listing(10, [hero, icon], "0.92"),
			`${stamp(11)}Listing all textures.`,
			"Max Width,Max Height,Max Size (KB),Bias Authored,Current Width,Current Height,Current Size (KB),Format,LODGroup,Name,Streaming,UnknownRef,VT,Usage Count,NumMips,Uncompressed",
			"256,256,256,0,256,256,256,PF_B8G8R8A8,TEXTUREGROUP_UI,/Game/UI/T_Icon.T_Icon,NO,NO,NO,1,1,YES",
			"Total size: InMem= 0.25 MB  OnDisk= 0.25 MB  Count=1, CountApplicableToMin=0"
		].join("\n");
		const [text, csv] = parseListTextures(log);
		expect(text?.textures[0]).toEqual({
			maxWidth: 1024,
			maxHeight: 1024,
			maxKB: 683,
			authoredBias: 0,
			currentWidth: 1024,
			currentHeight: 1024,
			currentKB: 683,
			pixelFormat: "PF_DXT1",
			lodGroup: "TEXTUREGROUP_World",
			objectPath: "/Game/Hero/T_Hero.T_Hero",
			streaming: true,
			unknownRef: false,
			virtualTexture: false,
			usageCount: 3,
			mipCount: 11,
			uncompressed: false
		});
		expect(text?.totals).toEqual({
			inMemoryMB: 0.92,
			onDiskMB: 4,
			count: 2,
			countApplicableToMin: 1
		});
		expect(csv?.textures).toHaveLength(1);
		expect(csv?.textures[0]).toMatchObject({
			objectPath: "/Game/UI/T_Icon.T_Icon",
			uncompressed: true
		});
	});

	it("leaves a cooked build's unknown authored bias out", () => {
		expect(parseListTextures(listing(1, [old], "0.17"))[0]?.textures[0]?.authoredBias).toBe(
			undefined
		);
	});
});

describe("garbageCollectionResidency", () => {
	it("splits garbage the collection freed from textures something still holds", () => {
		const log = [
			listing(10, [hero, icon, old], "1.09"),
			`${stamp(11)}Cmd: obj gc`,
			listing(12, [hero, icon], "0.92")
		].join("\n");
		const residency = garbageCollectionResidency(log);
		expect(residency).toMatchObject({
			garbageCollectedBetween: true,
			beforeKB: 1110,
			afterKB: 939,
			freed: [{ objectPath: "/Game/Old/T_Old.T_Old", freedKB: 171 }]
		});
		expect(residency?.heldNonStreaming.map((texture) => texture.objectPath)).toEqual([
			"/Game/UI/T_Icon.T_Icon"
		]);
		expect(referenceChainCommands(residency!.heldNonStreaming)).toEqual([
			"obj refs name=/Game/UI/T_Icon.T_Icon"
		]);
	});
});

describe("parseReferenceChains", () => {
	it("reads property, AddReferencedObjects and rooted chains", () => {
		const log = [
			`${stamp(20)}Cmd: obj refs name=/Game/UI/T_Icon.T_Icon`,
			`${stamp(20)} (root) GameEngine /Engine/Transient.GameEngine_0`,
			`${stamp(20)}  -> TObjectPtr<UGameInstance> UGameEngine::GameInstance = (Garbage) GameInstance /Engine/Transient.GameEngine_0:GameInstance_0`,
			`${stamp(20)}   -> TArray<TObjectPtr<UTexture2D>> UGameInstance::Icons = (standalone) Texture2D /Game/UI/T_Icon.T_Icon`,
			`${stamp(20)}  `,
			`${stamp(20)} (root) GCObjectReferencer /Script/CoreUObject.Default__GCObjectReferencer`,
			`${stamp(20)}  -> FIconCache::AddReferencedObjects((standalone) Texture2D /Game/UI/T_Icon.T_Icon)`,
			`${stamp(20)}     ^ UnrealEditor-Game.dll!FIconCache::AddReferencedObjects()`,
			`${stamp(20)}  `,
			`${stamp(21)} (root) (standalone) Texture2D /Engine/EngineResources/DefaultTexture.DefaultTexture`,
			`${stamp(21)}  `
		].join("\n");
		const chains = parseReferenceChains(log);
		expect(chains).toHaveLength(3);
		expect(chains[0]).toEqual({
			root: {
				flags: ["root"],
				className: "GameEngine",
				path: "/Engine/Transient.GameEngine_0"
			},
			links: [
				{
					via: "TObjectPtr<UGameInstance> UGameEngine::GameInstance",
					object: {
						flags: ["Garbage"],
						className: "GameInstance",
						path: "/Engine/Transient.GameEngine_0:GameInstance_0"
					}
				},
				{
					via: "TArray<TObjectPtr<UTexture2D>> UGameInstance::Icons",
					object: {
						flags: ["standalone"],
						className: "Texture2D",
						path: "/Game/UI/T_Icon.T_Icon"
					}
				}
			]
		});
		expect(chains[1]?.links[0]?.via).toBe("FIconCache::AddReferencedObjects");
		const holders = referenceHolders(chains);
		expect(holders.map((entry) => entry.objectPath)).toEqual([
			"/Game/UI/T_Icon.T_Icon",
			"/Engine/EngineResources/DefaultTexture.DefaultTexture"
		]);
		expect(
			holders[0]?.holders.map((entry) => `${entry.holder.className} ${entry.via}`)
		).toEqual([
			"GameInstance TArray<TObjectPtr<UTexture2D>> UGameInstance::Icons",
			"GCObjectReferencer FIconCache::AddReferencedObjects"
		]);
		expect(holders[1]?.holders[0]?.via).toBe("(rooted)");
	});
});

describe("virtual texture pools", () => {
	const sample = (frame: number, allocated: number) =>
		[
			`PhysicalPool: [0] DXT1 (sRGB), BC5 (Linear) (136x136):`,
			"  SizeInMegabyte= 64.000000",
			"  Dimensions= 4352x4352",
			"  Tiles= 1024",
			`  Tiles Allocated= ${allocated} (${(allocated / 16).toFixed(6)}MB)`,
			"  Tiles Locked= 4 (0.250000MB)",
			`  Tiles Mapped= ${allocated - 10}`,
			"PhysicalPool: [1] BC4 (136x136):",
			"  SizeInMegabyte= 16.000000",
			"  Dimensions= 4352x4352",
			"  Tiles= 1024",
			"  Tiles Allocated= 12 (0.187500MB)",
			"  Tiles Locked= 0 (0.000000MB)",
			"  Tiles Mapped= 12",
			"Pool: [0] UInt16 (136x136) x 2:",
			"  PageTableSize= 256x256",
			"  Allocations= 3, 12% (0.120000MB)",
			"TotalPageTableMemory: 1.000000MB",
			"TotalPhysicalMemory: 80.000000MB",
			"TotalLockedMemory: 0.250000MB"
		]
			.map((line) => `${stamp(frame)}LogVirtualTexturing: Display: ${line}`)
			.join("\n");

	it("reads each sample and the peak use per pool", () => {
		const samples = parseVirtualTexturePools([sample(30, 400), sample(31, 1024)].join("\n"));
		expect(samples).toHaveLength(2);
		expect(samples[0]?.[0]).toEqual({
			index: 0,
			formats: ["DXT1", "BC5"],
			tileSize: 136,
			sizeMB: 64,
			dimensions: 4352,
			tiles: 1024,
			allocatedTiles: 400,
			lockedTiles: 4,
			mappedTiles: 390
		});
		expect(peakVirtualTexturePoolUsage(samples)).toEqual([
			{
				formats: ["DXT1", "BC5"],
				tileSize: 136,
				sizeMB: 64,
				tiles: 1024,
				samples: 2,
				peakAllocatedTiles: 1024,
				peakLockedTiles: 4,
				peakMappedTiles: 1014,
				peakAllocatedFraction: 1
			},
			{
				formats: ["BC4"],
				tileSize: 136,
				sizeMB: 16,
				tiles: 1024,
				samples: 2,
				peakAllocatedTiles: 12,
				peakLockedTiles: 0,
				peakMappedTiles: 12,
				peakAllocatedFraction: 12 / 1024
			}
		]);
	});
});

describe("console output captured from Unreal", () => {
	// ListTextures, obj gc, ListTextures, ListTextures -csv, obj refs on DefaultTexture and
	// r.VT.ListPhysicalPools, from a -game -NullRHI session of the fixture project.
	it.each(["5.7", "5.8"])("parses Unreal %s's output", async (engine) => {
		const log = await readFile(
			fileURLToPath(
				new URL(
					`../../../fixtures/unreal-project/FixtureExpected/texture-audit/console.ue${engine}.log`,
					import.meta.url
				)
			),
			"utf8"
		);
		const listings = parseListTextures(log);
		expect(listings.map((listing) => listing.format)).toEqual(["text", "text", "csv"]);
		for (const listing of listings) {
			expect(listing.textures.length).toBeGreaterThan(0);
			expect(listing.textures).toHaveLength(listing.totals!.count);
		}
		expect(listings[2]!.textures).toEqual(listings[1]!.textures);
		const residency = garbageCollectionResidency(log);
		expect(residency).toMatchObject({
			garbageCollectedBetween: true,
			beforeLine: listings[0]!.line,
			afterLine: listings[1]!.line
		});
		const holders = referenceHolders(parseReferenceChains(log));
		expect(holders.map((entry) => entry.objectPath)).toEqual([
			"/Engine/EngineResources/DefaultTexture.DefaultTexture"
		]);
		expect(holders[0]!.holders.map((entry) => entry.via)).toContain(
			"FObjectFinder::AddReferencedObjects"
		);
		expect(holders[0]!.holders.every((entry) => entry.root.flags.includes("root"))).toBe(true);
		// NullRHI creates no physical pools; only the totals print.
		expect(parseVirtualTexturePools(log)).toEqual([]);
	});
});
