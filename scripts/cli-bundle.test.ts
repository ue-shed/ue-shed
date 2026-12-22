import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { buildCliBundle, freshCliBundle, repositoryRoot } from "./cli-bundle.ts";

function run(args: readonly string[]) {
	const result = spawnSync(process.execPath, args, {
		cwd: repositoryRoot,
		encoding: "utf8",
		windowsHide: true
	});
	return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

void test("the bundled CLI matches the CLI run from source", async (context) => {
	const directory = mkdtempSync(join(tmpdir(), "ue-shed-cli-bundle-"));
	context.after(() => rmSync(directory, { force: true, recursive: true }));
	const location = { directory };
	const entry = await buildCliBundle(location);
	assert.equal(await freshCliBundle(location), entry);

	const source = join(repositoryRoot, "apps", "cli", "src", "index.ts");
	for (const args of [
		["--help"],
		["version"],
		["guide", "changelist-check"],
		["not-a-command"]
	]) {
		assert.deepEqual(
			run([entry, ...args]),
			run(["--import", "tsx", source, ...args]),
			args.join(" ")
		);
	}

	const manifestPath = join(directory, "manifest.json");
	const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
	manifest.inputs["apps/cli/src/index.ts"] += 1;
	writeFileSync(manifestPath, JSON.stringify(manifest));
	assert.equal(await freshCliBundle(location), undefined, "a changed input makes it stale");
});
