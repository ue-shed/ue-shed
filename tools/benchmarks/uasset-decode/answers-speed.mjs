// Times both WebAssembly readers from a package's bytes to JSON as a string. Packages that Rust
// refuses are left out. `--operation` is `inspect`, `table`, `blueprints` or
// `sequences`.
//   node answers-speed.mjs --rust <wasm-pack nodejs folder> --list <file> name=<inspection.wasm> ...
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { parseArgs } from "node:util";
import { createBloodReader } from "../../../packages/uasset-inspection-wasm/src/blood-reader.js";
import { DEFAULT_LIMITS } from "../../../packages/uasset-inspection-wasm/src/runtime.js";

const { values: options, positionals } = parseArgs({
	allowPositionals: true,
	options: {
		rust: { type: "string" },
		list: { type: "string" },
		operation: { type: "string", default: "inspect" },
		rounds: { type: "string", default: "9" },
		"batch-ms": { type: "string", default: "300" }
	}
});
const rust = createRequire(import.meta.url)(resolve(options.rust, "uasset_inspection_wasm.js"));
const functions = {
	inspect: { rust: rust.inspect, blood: "inspect" },
	table: { rust: rust.extract_authoring_table, blood: "readTable" },
	blueprints: { rust: rust.extract_blueprints, blood: "readBlueprints" },
	sequences: { rust: rust.extract_level_sequences, blood: "readSequences" }
};
const operation = functions[options.operation];
const readers = [
	{
		name: "rust",
		read: operation.rust
	},
	...positionals.map((word) => {
		const split = word.indexOf("=");
		const reader = createBloodReader(
			new WebAssembly.Module(readFileSync(word.slice(split + 1)))
		);
		return {
			name: word.slice(0, split),
			read: (path, bytes) => reader[operation.blood](path, bytes, DEFAULT_LIMITS)
		};
	})
].map((reader) => ({ ...reader, samples: [], times: 1 }));

const packages = readFileSync(options.list, "utf8")
	.split(/\r?\n/)
	.filter(Boolean)
	.map((path) => ({ path, bytes: new Uint8Array(readFileSync(path)) }))
	.filter(({ path, bytes }) => JSON.parse(readers[0].read(path, bytes)).status !== "error");
let input = 0;
let output = 0;
for (const { path, bytes } of packages) {
	const answers = readers.map((reader) => reader.read(path, bytes));
	if (answers.some((answer) => answer !== answers[0])) throw new Error(`answers differ: ${path}`);
	input += bytes.length;
	output += answers[0].length;
}

function pass(reader) {
	const started = performance.now();
	for (let i = 0; i < reader.times; i += 1) {
		for (const { path, bytes } of packages) reader.read(path, bytes);
	}
	return (performance.now() - started) / reader.times;
}
for (const reader of readers) {
	for (let i = 0; i < 3; i += 1) pass(reader);
	reader.times = Math.max(1, Math.ceil(Number(options["batch-ms"]) / pass(reader)));
}
for (let round = 0; round < Number(options.rounds); round += 1) {
	for (const reader of round % 2 === 0 ? readers : readers.toReversed()) {
		reader.samples.push(pass(reader));
	}
}
console.log(`${packages.length} packages, ${input} bytes in, ${output} characters out`);
console.table(
	readers.map(({ name, samples }) => {
		const sorted = samples.toSorted((a, b) => a - b);
		return {
			name,
			minMs: sorted[0],
			medianMs: sorted[sorted.length >> 1],
			maxMs: sorted.at(-1)
		};
	})
);
