// Times the WebAssembly libraries of both parsers on the same packages, taking turns.
//
//   node wasm-speed.mjs --list <file> [--rounds 7] [--batch-ms 200] [--out <file>] rust=<wasm> blood=<wasm>
//
// Each package is read, decoded and visited as in `decode-speed --operation visit`, with its header
// sections before that. The libraries must agree on every package. `memory` is what an instance's
// memory grew to, which holds the largest input and everything the parser needed for any package.
import { readFileSync, writeFileSync } from "node:fs";
import { parseArgs } from "node:util";

const { values: options, positionals } = parseArgs({
	allowPositionals: true,
	options: {
		list: { type: "string" },
		rounds: { type: "string", default: "7" },
		"batch-ms": { type: "string", default: "200" },
		out: { type: "string" }
	}
});
if (options.list === undefined || positionals.length === 0) {
	throw new Error("usage: wasm-speed.mjs --list <file> name=<wasm> ...");
}
const inputs = readFileSync(options.list, "utf8")
	.split(/\r?\n/)
	.filter((path) => path !== "")
	.map((path) => readFileSync(path));
const largest = Math.max(...inputs.map((input) => input.length));

const libraries = await Promise.all(
	positionals.map(async (word) => {
		const split = word.indexOf("=");
		const bytes = readFileSync(word.slice(split + 1));
		const { instance } = await WebAssembly.instantiate(bytes, {});
		const { exports } = instance;
		exports.__wasm_call_ctors?.();
		const address = (exports.blood_alloc?.(largest, 16) ?? exports.uasset_alloc(largest)) >>> 0;
		return {
			name: word.slice(0, split),
			exports,
			address,
			samples: [],
			results: [],
			iterations: 1
		};
	})
);

/** Visits every package `times` times in a row and returns the time inside the library. */
function pass(library, times) {
	let nanoseconds = 0n;
	library.results = inputs.map((input) => {
		new Uint8Array(library.exports.memory.buffer).set(input, library.address);
		const started = process.hrtime.bigint();
		const result = library.exports.uasset_visit(library.address, input.length, times);
		nanoseconds += process.hrtime.bigint() - started;
		return BigInt.asUintN(64, result);
	});
	return Number(nanoseconds) / times;
}

for (const library of libraries) {
	pass(library, 1);
	const took = pass(library, 1);
	library.iterations = Math.max(1, Math.ceil((Number(options["batch-ms"]) * 1e6) / took));
	const other = library.results.findIndex(
		(result, index) => result !== libraries[0].results[index]
	);
	if (other !== -1) {
		throw new Error(`${library.name} and ${libraries[0].name} differ on package ${other}`);
	}
}
for (let round = 0; round < Number(options.rounds); round += 1) {
	const order = round % 2 === 0 ? libraries : libraries.toReversed();
	for (const library of order) library.samples.push(pass(library, library.iterations));
}

const report = libraries.map(({ name, exports, iterations, samples }) => {
	const sorted = samples.toSorted((a, b) => a - b);
	return {
		name,
		iterations,
		medianMs: sorted[Math.floor(sorted.length / 2)] / 1e6,
		minMs: sorted[0] / 1e6,
		maxMs: sorted.at(-1) / 1e6,
		memory: exports.memory.buffer.byteLength
	};
});
if (options.out !== undefined)
	writeFileSync(options.out, `${JSON.stringify(report, null, "\t")}\n`);
console.table(report);
