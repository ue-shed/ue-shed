// Parsers for the texture-memory console commands as Unreal 5.7 and 5.8 print them:
// ListTextures (UnrealEngine.cpp HandleListTexturesCommand), obj refs reference chains
// (ReferenceChainSearch.cpp DumpChain) and r.VT.ListPhysicalPools (VirtualTextureSystem.cpp).

/** Removes the log file's time and frame stamp, category and verbosity, keeping indentation. */
export function logMessage(line: string): string {
	return line
		.replace(/\r$/u, "")
		.replace(/^\[[^\]]*\](?:\[[^\]]*\])?/u, "")
		.replace(/^Log\w+: /u, "")
		.replace(/^(?:Display|Warning|Error|Verbose|VeryVerbose|Fatal): /u, "");
}

export interface ListedTexture {
	/** Size after LOD bias: what the platform can load (MaxAllowedSize, or Cooked/OnDisk). */
	readonly maxWidth: number;
	readonly maxHeight: number;
	readonly maxKB: number;
	/** The texture's own LODBias; `?` (undefined) in cooked builds. */
	readonly authoredBias: number | undefined;
	readonly currentWidth: number;
	readonly currentHeight: number;
	readonly currentKB: number;
	readonly pixelFormat: string;
	readonly lodGroup: string;
	readonly objectPath: string;
	readonly streaming: boolean;
	readonly unknownRef: boolean;
	readonly virtualTexture: boolean;
	readonly usageCount: number;
	readonly mipCount: number;
	readonly uncompressed: boolean;
}

export interface TextureListing {
	/** Zero-based line of the `Listing ... textures.` header. */
	readonly line: number;
	/** `all`, `streaming`, `non streaming`, `forced`, `uncompressed` or `NONVT`, plus options. */
	readonly filter: string;
	/** `csv` when run as `ListTextures -csv`. */
	readonly format: "text" | "csv";
	readonly textures: readonly ListedTexture[];
	readonly totals?: {
		readonly inMemoryMB: number;
		readonly onDiskMB: number;
		readonly count: number;
		readonly countApplicableToMin: number;
	};
}

const ROW =
	/^(\d+)x(\d+) \((\d+) KB, ([^)]*)\), (\d+)x(\d+) \((\d+) KB\), (\w+), (\S+), (.+), (YES|NO), (YES|NO), (YES|NO), (-?\d+), (\d+), (YES|NO)$/u;
const TOTALS =
	/^Total size: InMem= ([\d.]+) MB {2}OnDisk= ([\d.]+) MB {2}Count=(\d+), CountApplicableToMin=(\d+)/u;

function listedTexture(fields: readonly string[]): ListedTexture | undefined {
	if (fields.length !== 16) return undefined;
	const [maxW, maxH, maxKB, bias, curW, curH, curKB, format, group, name, ...flags] = fields;
	const numbers = [maxW, maxH, maxKB, curW, curH, curKB, flags[3], flags[4]].map(Number);
	if (numbers.some((value) => !Number.isInteger(value))) return undefined;
	const yes = (value: string | undefined) => value === "YES";
	return {
		maxWidth: numbers[0]!,
		maxHeight: numbers[1]!,
		maxKB: numbers[2]!,
		authoredBias: bias === "?" || bias === undefined ? undefined : Number(bias),
		currentWidth: numbers[3]!,
		currentHeight: numbers[4]!,
		currentKB: numbers[5]!,
		pixelFormat: format!,
		lodGroup: group!,
		objectPath: name!,
		streaming: yes(flags[0]),
		unknownRef: yes(flags[1]),
		virtualTexture: yes(flags[2]),
		usageCount: numbers[6]!,
		mipCount: numbers[7]!,
		uncompressed: yes(flags[5])
	};
}

/** Every ListTextures dump in a log, in either its text or `-csv` form. */
export function parseListTextures(log: string): readonly TextureListing[] {
	const listings: TextureListing[] = [];
	let current:
		| { line: number; filter: string; format: "text" | "csv"; textures: ListedTexture[] }
		| undefined;
	for (const [index, raw] of log.split("\n").entries()) {
		const line = logMessage(raw).trimEnd();
		const header = /^Listing (.+) textures\.$/u.exec(line);
		if (header) {
			current = { line: index, filter: header[1]!, format: "text", textures: [] };
			listings.push(current);
			continue;
		}
		if (!current) continue;
		const totals = TOTALS.exec(line);
		if (totals) {
			listings[listings.length - 1] = {
				...current,
				totals: {
					inMemoryMB: Number(totals[1]),
					onDiskMB: Number(totals[2]),
					count: Number(totals[3]),
					countApplicableToMin: Number(totals[4])
				}
			};
			current = undefined;
			continue;
		}
		const row = ROW.exec(line);
		if (line.startsWith("Max Width,Max Height,")) current.format = "csv";
		const texture = row
			? listedTexture(row.slice(1))
			: /^\d+,\d+,/u.test(line)
				? listedTexture(line.split(","))
				: undefined;
		if (texture) current.textures.push(texture);
	}
	return listings;
}

export interface GarbageCollectionResidency {
	readonly beforeLine: number;
	readonly afterLine: number;
	/** False when no `obj gc` was found between the two listings compared. */
	readonly garbageCollectedBetween: boolean;
	readonly beforeKB: number;
	readonly afterKB: number;
	/** Textures the collection removed or shrank: garbage that was still resident. */
	readonly freed: readonly { readonly objectPath: string; readonly freedKB: number }[];
	/** Non-streaming textures that survived it, largest first: something holds them. */
	readonly heldNonStreaming: readonly ListedTexture[];
}

/**
 * Compares the last two full listings of one format with a garbage collection between them (or
 * the last two at all), as from `ListTextures`, `obj gc`, `ListTextures`.
 */
export function garbageCollectionResidency(log: string): GarbageCollectionResidency | undefined {
	const lines = log.split("\n");
	const listings = parseListTextures(log).filter((listing) => listing.filter === "all");
	if (listings.length < 2) return undefined;
	let pair: readonly [TextureListing, TextureListing, boolean] | undefined;
	for (let index = listings.length - 1; index > 0 && !pair; index--) {
		const before = listings[index - 1]!;
		const after = listings[index]!;
		if (before.format !== after.format) continue;
		// `obj gc` prints this (UnrealEngine.cpp); `-ExecCmds` does not echo the command itself.
		const between = lines.slice(before.line, after.line).map(logMessage);
		if (
			between.some((line) =>
				/\bobj gc\b|^Collecting garbage and resetting GC timer\./iu.test(line)
			)
		) {
			pair = [before, after, true];
		}
	}
	pair ??= [listings[listings.length - 2]!, listings[listings.length - 1]!, false];
	const [before, after, collected] = pair;
	const remaining = new Map(after.textures.map((texture) => [texture.objectPath, texture]));
	const freed = before.textures
		.map((texture) => ({
			objectPath: texture.objectPath,
			freedKB: texture.currentKB - (remaining.get(texture.objectPath)?.currentKB ?? 0)
		}))
		.filter((entry) => entry.freedKB > 0)
		.sort((left, right) => right.freedKB - left.freedKB);
	const sum = (listing: TextureListing) =>
		listing.textures.reduce((total, texture) => total + texture.currentKB, 0);
	return {
		beforeLine: before.line,
		afterLine: after.line,
		garbageCollectedBetween: collected,
		beforeKB: sum(before),
		afterKB: sum(after),
		freed,
		heldNonStreaming: after.textures
			.filter((texture) => !texture.streaming)
			.sort((left, right) => right.currentKB - left.currentKB)
	};
}

/** Console commands that print the reference chains holding each texture. */
export function referenceChainCommands(textures: readonly ListedTexture[]): readonly string[] {
	return textures.map((texture) => `obj refs name=${texture.objectPath}`);
}

export interface ChainObject {
	/** GC flags such as `root`, `standalone` or `Garbage`, without parentheses. */
	readonly flags: readonly string[];
	readonly className: string;
	readonly path: string;
}

export interface ReferenceChain {
	readonly root: ChainObject;
	/** Each step from the root towards the object searched for; empty when it is the root. */
	readonly links: readonly { readonly via: string; readonly object: ChainObject }[];
}

function chainObject(text: string): ChainObject | undefined {
	const flags: string[] = [];
	let rest = text.trim();
	for (let flag = /^\(([^()]*)\)\s*/u.exec(rest); flag; flag = /^\(([^()]*)\)\s*/u.exec(rest)) {
		flags.push(flag[1]!);
		rest = rest.slice(flag[0].length);
	}
	const space = rest.indexOf(" ");
	if (space <= 0) return undefined;
	return { flags, className: rest.slice(0, space), path: rest.slice(space + 1) };
}

/** Every reference chain `obj refs` printed, rooted first. */
export function parseReferenceChains(log: string): readonly ReferenceChain[] {
	const chains: ReferenceChain[] = [];
	let current: { root: ChainObject; links: ReferenceChain["links"][number][] } | undefined;
	// DumpChain ends every chain with a blank line; a lone flagged line is a rooted object.
	const finish = (blankLine: boolean) => {
		const rooted = blankLine && current !== undefined && current.root.flags.length > 0;
		if (current && (current.links.length > 0 || rooted)) chains.push(current);
		current = undefined;
	};
	for (const raw of log.split("\n")) {
		const line = logMessage(raw);
		const trimmed = line.trim();
		if (trimmed.length === 0 || !/^ /u.test(line)) {
			finish(trimmed.length === 0);
			continue;
		}
		if (trimmed.startsWith("^ ")) continue;
		if (trimmed.startsWith("-> ")) {
			if (!current) continue;
			const body = trimmed.slice(3);
			const added = /^(.+::AddReferencedObjects)\((.*)\)$/u.exec(body);
			const assigned = body.indexOf(" = ");
			const via = added ? added[1]! : assigned > 0 ? body.slice(0, assigned) : undefined;
			const object = chainObject(
				added ? added[2]! : assigned > 0 ? body.slice(assigned + 3) : ""
			);
			if (via && object) current.links.push({ via, object });
			continue;
		}
		finish(false);
		const root = chainObject(trimmed);
		if (root) current = { root, links: [] };
	}
	finish(false);
	return chains;
}

export interface TextureHolders {
	readonly objectPath: string;
	readonly holders: readonly {
		/** The object whose reference keeps the texture alive. */
		readonly holder: ChainObject;
		readonly via: string;
		readonly root: ChainObject;
	}[];
}

/** Groups chains by the object they end at, keeping each distinct direct holder once. */
export function referenceHolders(chains: readonly ReferenceChain[]): readonly TextureHolders[] {
	const byTarget = new Map<string, Map<string, TextureHolders["holders"][number]>>();
	for (const chain of chains) {
		const last = chain.links[chain.links.length - 1];
		const target = last?.object ?? chain.root;
		const via = last?.via ?? "(rooted)";
		const holder =
			chain.links.length > 1 ? chain.links[chain.links.length - 2]!.object : chain.root;
		const holders = byTarget.get(target.path) ?? new Map();
		const key = `${holder.path}\u0000${via}`;
		if (!holders.has(key)) holders.set(key, { holder, via, root: chain.root });
		byTarget.set(target.path, holders);
	}
	return [...byTarget].map(([objectPath, holders]) => ({
		objectPath,
		holders: [...holders.values()]
	}));
}

export interface VirtualTexturePool {
	readonly index: number;
	/** Pixel format per layer, such as `DXT1` or `BC5`, without any sRGB/Linear suffix. */
	readonly formats: readonly string[];
	readonly tileSize: number;
	readonly sizeMB: number;
	readonly dimensions: number;
	readonly tiles: number;
	readonly allocatedTiles: number;
	readonly lockedTiles: number;
	readonly mappedTiles: number;
}

/** Every `r.VT.ListPhysicalPools` sample in a log, one list of pools per sample. */
export function parseVirtualTexturePools(log: string): readonly (readonly VirtualTexturePool[])[] {
	const samples: VirtualTexturePool[][] = [];
	let header: { index: number; formats: string[]; tileSize: number } | undefined;
	let fields = new Map<string, number>();
	for (const raw of log.split("\n")) {
		const line = logMessage(raw).trimEnd();
		const pool = /^PhysicalPool: \[(\d+)\] (.*) \((\d+)x\d+\):$/u.exec(line);
		if (pool) {
			header = {
				index: Number(pool[1]),
				formats: pool[2]!
					.split(", ")
					.map((format) => format.replace(/ \((?:sRGB|Linear)\)$/u, "")),
				tileSize: Number(pool[3])
			};
			fields = new Map();
			continue;
		}
		if (!header) continue;
		const field =
			/^ {2}(SizeInMegabyte|Dimensions|Tiles|Tiles Allocated|Tiles Locked|Tiles Mapped)= ([\d.]+)/u.exec(
				line
			);
		if (!field) {
			header = undefined;
			continue;
		}
		fields.set(field[1]!, Number(field[2]));
		if (field[1] !== "Tiles Mapped") continue;
		if (header.index === 0 || samples.length === 0) samples.push([]);
		samples[samples.length - 1]!.push({
			index: header.index,
			formats: header.formats,
			tileSize: header.tileSize,
			sizeMB: fields.get("SizeInMegabyte") ?? 0,
			dimensions: fields.get("Dimensions") ?? 0,
			tiles: fields.get("Tiles") ?? 0,
			allocatedTiles: fields.get("Tiles Allocated") ?? 0,
			lockedTiles: fields.get("Tiles Locked") ?? 0,
			mappedTiles: fields.get("Tiles Mapped") ?? 0
		});
		header = undefined;
	}
	return samples;
}

export interface VirtualTexturePoolPeak {
	/** Pools are matched by layer formats and tile size; their index can change between runs. */
	readonly formats: readonly string[];
	readonly tileSize: number;
	readonly sizeMB: number;
	readonly tiles: number;
	readonly samples: number;
	readonly peakAllocatedTiles: number;
	readonly peakLockedTiles: number;
	readonly peakMappedTiles: number;
	/** Peak allocated tiles over the pool's tiles; 1 means the pool filled at least once. */
	readonly peakAllocatedFraction: number;
}

/** The highest use each physical pool reached across the samples. */
export function peakVirtualTexturePoolUsage(
	samples: readonly (readonly VirtualTexturePool[])[]
): readonly VirtualTexturePoolPeak[] {
	const peaks = new Map<string, VirtualTexturePoolPeak>();
	for (const pool of samples.flat()) {
		const key = `${pool.formats.join(",")}@${pool.tileSize}`;
		const previous = peaks.get(key);
		const peakAllocatedTiles = Math.max(previous?.peakAllocatedTiles ?? 0, pool.allocatedTiles);
		peaks.set(key, {
			formats: pool.formats,
			tileSize: pool.tileSize,
			sizeMB: pool.sizeMB,
			tiles: pool.tiles,
			samples: (previous?.samples ?? 0) + 1,
			peakAllocatedTiles,
			peakLockedTiles: Math.max(previous?.peakLockedTiles ?? 0, pool.lockedTiles),
			peakMappedTiles: Math.max(previous?.peakMappedTiles ?? 0, pool.mappedTiles),
			peakAllocatedFraction: pool.tiles > 0 ? peakAllocatedTiles / pool.tiles : 0
		});
	}
	return [...peaks.values()];
}

export interface TextureMemoryLogSummary {
	readonly schemaVersion: 1;
	readonly listings: readonly {
		readonly line: number;
		readonly filter: string;
		readonly format: "text" | "csv";
		readonly textures: number;
		readonly totals?: TextureListing["totals"];
	}[];
	readonly residency?: {
		readonly garbageCollectedBetween: boolean;
		readonly beforeKB: number;
		readonly afterKB: number;
		readonly freedKB: number;
		readonly freed: GarbageCollectionResidency["freed"];
		readonly heldNonStreaming: readonly ListedTexture[];
		/** Paste these into the console, then pass the new log to see what holds each texture. */
		readonly referenceChainCommands: readonly string[];
	};
	readonly holders: readonly TextureHolders[];
	readonly virtualTexturePools: {
		readonly samples: number;
		readonly peaks: readonly VirtualTexturePoolPeak[];
	};
}

/** Everything the texture-memory commands left in one log, keeping the `top` largest rows. */
export function summarizeTextureMemoryLog(log: string, top: number): TextureMemoryLogSummary {
	const residency = garbageCollectionResidency(log);
	const samples = parseVirtualTexturePools(log);
	const summary: TextureMemoryLogSummary = {
		schemaVersion: 1,
		listings: parseListTextures(log).map(({ textures, ...listing }) => ({
			...listing,
			textures: textures.length
		})),
		holders: referenceHolders(parseReferenceChains(log)),
		virtualTexturePools: {
			samples: samples.length,
			peaks: peakVirtualTexturePoolUsage(samples)
		}
	};
	if (!residency) return summary;
	const held = residency.heldNonStreaming.slice(0, top);
	return {
		...summary,
		residency: {
			garbageCollectedBetween: residency.garbageCollectedBetween,
			beforeKB: residency.beforeKB,
			afterKB: residency.afterKB,
			freedKB: residency.freed.reduce((total, entry) => total + entry.freedKB, 0),
			freed: residency.freed.slice(0, top),
			heldNonStreaming: held,
			referenceChainCommands: referenceChainCommands(held)
		}
	};
}
