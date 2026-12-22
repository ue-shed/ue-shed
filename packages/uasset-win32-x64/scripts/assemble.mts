import { execFileSync } from "node:child_process";
import {
	closeSync,
	copyFileSync,
	mkdirSync,
	openSync,
	readFileSync,
	readSync,
	rmSync
} from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repositoryRoot = resolve(packageRoot, "..", "..");
const cargoTargetDirectory = process.env.CARGO_TARGET_DIR
	? resolve(repositoryRoot, process.env.CARGO_TARGET_DIR)
	: resolve(repositoryRoot, "target");
const defaultSource = resolve(cargoTargetDirectory, "release", "uasset.exe");
const defaultDestination = resolve(packageRoot, "bin", "uasset.exe");
const packageVersion = JSON.parse(
	readFileSync(resolve(packageRoot, "package.json"), "utf8")
).version;

interface AssembleOptions {
	readonly source?: string | undefined;
	readonly destination?: string | undefined;
	readonly engineSource?: string | undefined;
	readonly engineDestination?: string | undefined;
	readonly verifyVersion?: boolean | undefined;
}

function readPeMagic(path: string) {
	const descriptor = openSync(path, "r");
	try {
		const bytes = Buffer.alloc(2);
		if (readSync(descriptor, bytes, 0, bytes.length, 0) !== bytes.length) return "";
		return bytes.toString("ascii");
	} finally {
		closeSync(descriptor);
	}
}

function copyVerifiedPe(
	source: string,
	destination: string,
	expectedVersionLine: string,
	verifyVersion: boolean
) {
	if (readPeMagic(source) !== "MZ") {
		throw new Error(`Expected a Windows PE executable at ${source}`);
	}
	if (verifyVersion) {
		const version = execFileSync(source, ["--version"], {
			encoding: "utf8",
			windowsHide: true
		}).trim();
		if (version !== expectedVersionLine) {
			throw new Error(`Expected ${expectedVersionLine}, received ${JSON.stringify(version)}`);
		}
	}
	mkdirSync(dirname(destination), { recursive: true });
	rmSync(destination, { force: true });
	copyFileSync(source, destination);
	return destination;
}

export function assemble(options: AssembleOptions = {}) {
	const source = resolve(options.source ?? defaultSource);
	const destination = resolve(options.destination ?? defaultDestination);
	const engineSource = resolve(
		options.engineSource ?? resolve(dirname(source), "game-text-engine.exe")
	);
	const engineDestination = resolve(
		options.engineDestination ?? resolve(dirname(destination), "game-text-engine.exe")
	);
	const verifyVersion = options.verifyVersion !== false;
	copyVerifiedPe(source, destination, `uasset ${packageVersion}`, verifyVersion);
	copyVerifiedPe(
		engineSource,
		engineDestination,
		`game-text-engine ${packageVersion}`,
		verifyVersion
	);
	return destination;
}

function valueAfter(flag: string) {
	const index = process.argv.indexOf(flag);
	return index === -1 ? undefined : process.argv[index + 1];
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	const destination = assemble({
		source: valueAfter("--source"),
		destination: valueAfter("--destination"),
		engineSource: valueAfter("--engine-source"),
		engineDestination: valueAfter("--engine-destination"),
		verifyVersion: !process.argv.includes("--skip-version-check")
	});
	process.stdout.write(`${destination}\n`);
}
