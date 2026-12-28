// Compares the answers of the Rust (wasm-pack nodejs folder) and Blood (inspection.wasm)
// readers, byte for byte. `--damage` reads that many damaged copies of every package too, and
// `--keep` saves those that the readers disagree on.
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { createBloodReader } from "../../../packages/uasset-inspection-wasm/src/blood-reader.js";
import {
	createRuntime,
	DEFAULT_LIMITS
} from "../../../packages/uasset-inspection-wasm/src/runtime.js";

const { values: options } = parseArgs({
	options: {
		rust: { type: "string" },
		blood: { type: "string" },
		list: { type: "string" },
		keep: { type: "string" },
		damage: { type: "string", default: "0" },
		seed: { type: "string", default: "1" },
		operation: { type: "string" },
		seconds: { type: "string", default: "60" }
	}
});
const rust = createRequire(import.meta.url)(resolve(options.rust, "uasset_inspection_wasm.js"));
const library = new WebAssembly.Module(readFileSync(options.blood));
const blood = createBloodReader(library);

let state = Number(options.seed) >>> 0;
function random(below) {
	state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
	return Math.floor((state / 2 ** 32) * below);
}
function damaged(bytes) {
	if (random(4) === 0) return bytes.slice(0, random(bytes.length));
	const copy = bytes.slice();
	if (random(8) === 0) {
		// Names and texts full of quotes, which JSON has to escape.
		const letter = "aeinorst".charCodeAt(random(8));
		return copy.map((byte) => (byte === letter ? 0x22 : byte));
	}
	if (random(3) === 0) {
		// References that point at something else, mostly in the tables at the start.
		const end = Math.max(8, Math.floor(copy.length / (1 + random(4)))) - 4;
		for (let left = 1 + random(12); left > 0; left -= 1) {
			const [from, to] = [random(end), random(end)].map((at) => at - (at % 4));
			copy.copyWithin(to, from, from + 4);
		}
		return copy;
	}
	if (random(2) === 0) {
		for (let left = 1 + random(40); left > 0; left -= 1) {
			const at = random(Math.max(1, copy.length - 8));
			for (let i = 0; i < 8 && at + i < copy.length; i += 1) copy[at + i] = random(256);
		}
		return copy;
	}
	for (let left = 1 + random(4); left > 0; left -= 1) {
		copy[random(copy.length)] = [0, 1, 0x7f, 0x80, 0xff, random(256)][random(6)];
	}
	return copy;
}

const operations = [
	{ name: "inspect", rust: rust.inspect, blood: blood.inspect },
	{ name: "table", rust: rust.extract_authoring_table, blood: blood.readTable },
	{ name: "blueprints", rust: rust.extract_blueprints, blood: blood.readBlueprints },
	{ name: "sequences", rust: rust.extract_level_sequences, blood: blood.readSequences }
]
	.filter(({ name }) => options.operation === undefined || options.operation === name)
	.map((it) => ({
		...it,
		counts: { ok: 0, complete: 0, partial: 0, error: 0 },
		kinds: {},
		characters: 0
	}));
let differ = 0;
let reordered = 0;
let asHandle = 0;
/** Unlike Rust's plain call, its package handle refuses too many exports before it reads them, as Blood does. */
function handleAnswer(operation, name, bytes) {
	const handle = new rust.ParsedPackage(name, bytes);
	const answer =
		operation === "sequences" ? handle.extractLevelSequences() : handle.extractBlueprints();
	handle.free();
	return answer;
}
/** Rust lists the nodes that it cannot read in the order of a hash set, which changes from call to call. */
function sorted(answer) {
	const value = JSON.parse(answer);
	value.diagnostics?.sort((a, b) => (JSON.stringify(a) < JSON.stringify(b) ? -1 : 1));
	return JSON.stringify(value);
}
let crashed = 0;
function answer(read) {
	try {
		return read();
	} catch (error) {
		return `threw ${error}`;
	}
}
function compare(name, bytes, limits = DEFAULT_LIMITS) {
	for (const operation of operations) compareOne(operation, name, bytes, limits);
}
function compareOne(operation, name, bytes, limits) {
	const { counts, kinds } = operation;
	rust.set_limits(limits.maxInputBytes, limits.maxOutputBytes);
	const expected = answer(() => operation.rust(name, bytes));
	const actual = answer(() => operation.blood(name, bytes, limits));
	if (actual.startsWith("threw")) crashed += 1;
	if (expected.startsWith("threw")) throw new Error(`Rust ${expected} on ${name}`);
	const { status, kind } = JSON.parse(expected);
	counts[status] += 1;
	operation.characters += expected.length;
	if (kind !== undefined) kinds[kind] = (kinds[kind] ?? 0) + 1;
	if (expected === actual) return;
	if (
		operation.name === "blueprints" &&
		!actual.startsWith("threw") &&
		sorted(expected) === sorted(actual)
	) {
		reordered += 1;
		return;
	}
	if (
		(operation.name === "blueprints" || operation.name === "sequences") &&
		actual === handleAnswer(operation.name, name, bytes)
	) {
		asHandle += 1;
		return;
	}
	differ += 1;
	if (options.keep !== undefined)
		writeFileSync(join(options.keep, `differs-${differ}.uasset`), bytes);
	if (differ > 8) return;
	let at = 0;
	while (expected[at] === actual[at]) at += 1;
	const from = Math.max(0, at - 90);
	console.log(
		`${operation.name} of ${name} differs at ${at}\n  rust  ${expected.slice(from, at + 90)}`
	);
	console.log(`  blood ${actual.slice(from, at + 90)}`);
}

const until = Date.now() + Number(options.seconds) * 1000;
const paths = readFileSync(options.list, "utf8").split(/\r?\n/).filter(Boolean);
let read = 0;

/** The switch of the package's runtime, and limits that only some answers fit in. */
function compareRuntime(path, bytes) {
	for (const maxOutputBytes of [1, 60, 400, 1000, 5000]) {
		compare(path, bytes, { ...DEFAULT_LIMITS, maxOutputBytes });
	}
	// Around the lengths of the errors, which have shorter forms for when they do not fit.
	for (let maxOutputBytes = 100; maxOutputBytes < 300; maxOutputBytes += 5) {
		compare("T.uasset", bytes, { ...DEFAULT_LIMITS, maxOutputBytes });
		compare("T.uasset", bytes.slice(0, 40), { ...DEFAULT_LIMITS, maxOutputBytes });
	}
	compare(path, bytes, { ...DEFAULT_LIMITS, maxInputBytes: bytes.length - 1 });
	compare(path, bytes.slice(0, 0));
	compare("", bytes);
	compare('quote " and \u{1f600}\u0001\u007f.uasset', bytes);
	const usual = createRuntime(rust);
	const switched = createRuntime(rust, { blood: library });
	assert.deepEqual(
		switched.extractAuthoringTable(path, bytes),
		usual.extractAuthoringTable(path, bytes)
	);
	assert.deepEqual(switched.inspect(path, bytes), usual.inspect(path, bytes));
	assert.deepEqual(switched.extractBlueprints(path, bytes), usual.extractBlueprints(path, bytes));
	assert.deepEqual(
		switched.extractLevelSequences(path, bytes),
		usual.extractLevelSequences(path, bytes)
	);
	const [handle, usualHandle] = [switched, usual].map((it) => it.openPackage(path, bytes));
	assert.deepEqual(handle.extractAuthoringTable(), usualHandle.extractAuthoringTable());
	assert.deepEqual(handle.inspect(), usualHandle.inspect());
	assert.deepEqual(handle.extractBlueprints(), usualHandle.extractBlueprints());
	assert.deepEqual(handle.extractLevelSequences(), usualHandle.extractLevelSequences());
	// Blood does not answer this one, so the handle has to open the package in Rust now.
	assert.deepEqual(handle.extractText(), usualHandle.extractText());
	handle.free();
	usualHandle.free();
	assert.throws(() => handle.extractAuthoringTable(), /has been freed/);
}
for (const path of paths) {
	if (Date.now() > until) break;
	const bytes = new Uint8Array(readFileSync(path));
	compare(path, bytes);
	if (read < 20) compareRuntime(path, bytes);
	for (let i = 0; i < Number(options.damage); i += 1) compare(`${path}#${i}`, damaged(bytes));
	read += 1;
}
for (const { name, counts, kinds, characters } of operations) {
	console.log(JSON.stringify({ name, ...counts, kinds, characters }));
}
console.log(JSON.stringify({ packages: paths.length, read, differ, reordered, asHandle, crashed }));
process.exitCode = differ === 0 && read === paths.length ? 0 : 1;
