import { spawnSync } from "node:child_process";
import { enableCompileCache } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { cliBundleCompileCache, ensureCliBundle, repositoryRoot } from "./cli-bundle.ts";

const args = process.argv.slice(2);

/** Help and version never read assets, so they skip the Cargo freshness check (about 0.25 s). */
function readsNoAssets(args: readonly string[]) {
	return (
		args.length === 0 ||
		args.some((arg) => arg === "--help" || arg === "-h") ||
		["help", "version", "--version"].includes(args[0] ?? "")
	);
}

if (
	process.env.UE_SHED_UASSET_EXECUTABLE === undefined &&
	process.env.UE_SHED_UASSET_AUTO_BUILD !== "0" &&
	!readsNoAssets(args)
) {
	const { ensureUassetExecutable } = await import("./native-tools.ts");
	process.env.UE_SHED_UASSET_EXECUTABLE = ensureUassetExecutable(process.env);
}

const bundle = await ensureCliBundle();
if (bundle === undefined) {
	const cli = join(repositoryRoot, "apps", "cli", "src", "index.ts");
	const result = spawnSync(process.execPath, ["--import", "tsx", cli, ...args], {
		cwd: repositoryRoot,
		stdio: "inherit",
		windowsHide: true
	});
	if (result.error) throw result.error;
	process.exit(result.status ?? 1);
}

// The bundle runs in this process, as the CLI would from `node apps/cli/dist/<build>/index.js`:
// it reads the same `process.argv.slice(2)`, from the repository root, and sets the exit code.
enableCompileCache(cliBundleCompileCache());
process.chdir(repositoryRoot);
await import(pathToFileURL(bundle).href);
