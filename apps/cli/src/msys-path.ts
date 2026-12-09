const MSYS_VIRTUAL_MARKERS = [
	"/git/game/",
	"/git/engine/",
	"/git/script/",
	"/git/temp/",
	"/msys64/game/",
	"/msys64/engine/",
	"/msys64/script/",
	"/msys64/temp/",
	"/msys32/game/",
	"/msys32/engine/",
	"/msys32/script/",
	"/msys32/temp/",
	"/mingw64/game/",
	"/mingw64/engine/",
	"/mingw64/script/",
	"/mingw64/temp/"
] as const;

const MSYS_BARE_SUFFIXES: ReadonlyArray<readonly [string, string]> = [
	["/git/game", "/Game"],
	["/git/engine", "/Engine"],
	["/git/script", "/Script"],
	["/msys64/game", "/Game"],
	["/msys64/engine", "/Engine"],
	["/msys64/script", "/Script"]
];

/**
 * Reverses Windows Git Bash / MSYS path rewriting on Unreal virtual paths
 * (for example `C:/Program Files/Git/Game/Maps/L_Town` -> `/Game/Maps/L_Town`).
 * Ordinary filesystem paths are returned unchanged.
 */
export function normalizeMsysUnrealPath(input: string): string {
	const normalized = input.replaceAll("\\", "/");
	if (normalized.length < 4 || !/^[A-Za-z]:\//.test(normalized)) {
		return input;
	}
	const lower = normalized.toLowerCase();
	for (const marker of MSYS_VIRTUAL_MARKERS) {
		const pos = lower.indexOf(marker);
		if (pos !== -1) {
			const lastSlash = marker.lastIndexOf("/");
			const prevSlash = marker.lastIndexOf("/", lastSlash - 1);
			return normalized.slice(pos + prevSlash);
		}
	}
	for (const [suffix, replacement] of MSYS_BARE_SUFFIXES) {
		if (lower.endsWith(suffix)) return replacement;
	}
	return input;
}

/**
 * Normalizes a CLI argv token, reversing MSYS Unreal path rewriting on both positional arguments
 * and `--flag=value` tokens.
 */
export function normalizeCliArg(arg: string): string {
	if (arg.startsWith("--")) {
		const eq = arg.indexOf("=");
		if (eq > 2) {
			const key = arg.slice(0, eq + 1);
			const value = arg.slice(eq + 1);
			const fixed = normalizeMsysUnrealPath(value);
			return fixed === value ? arg : `${key}${fixed}`;
		}
		return arg;
	}
	return normalizeMsysUnrealPath(arg);
}

/** Reverses MSYS Unreal path rewriting across all CLI arguments. */
export function normalizeCliArgs(args: readonly string[]): ReadonlyArray<string> {
	return args.map(normalizeCliArg);
}
