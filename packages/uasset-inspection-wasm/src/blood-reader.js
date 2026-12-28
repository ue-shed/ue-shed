// @ts-check

/** @typedef {(ticket: bigint, output: number, outputBytes: number) => void} Take */
/** @typedef {(input: number, inputBytes: number, path: number, pathBytes: number, maxInputBytes: number, maxOutputBytes: number) => bigint} Read */
/** @typedef {{ memory: WebAssembly.Memory, __wasm_call_ctors?: () => void, blood_alloc: (bytes: number, align: number) => number, blood_free: (address: number, bytes: number) => void, inspection_table: Read, inspection_package: Read, inspection_blueprints: Read, inspection_sequences: Read, inspection_len: (ticket: bigint) => number, inspection_take: Take }} BloodLibrary */
/** @typedef {(path: string, input: Uint8Array, limits: import("./types.d.ts").RuntimeLimits) => string} BloodCall */

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/**
 * Answers `inspect`, `extract_authoring_table`, `extract_blueprints` and
 * `extract_level_sequences` with the Blood parser in place of the Rust one. `module` is the compiled
 * `blood/inspection` library; the JSON is the same, except for a few damaged packages that the README
 * lists.
 *
 * @param {WebAssembly.Module} module
 */
export function createBloodReader(module) {
	/** @type {BloodLibrary | undefined} */
	let library;

	function load() {
		const exports = /** @type {BloodLibrary} */ (
			/** @type {unknown} */ (new WebAssembly.Instance(module, {}).exports)
		);
		exports.__wasm_call_ctors?.();
		return exports;
	}

	/**
	 * @param {BloodLibrary} reader
	 * @param {Uint8Array} bytes
	 */
	function place(reader, bytes) {
		if (bytes.byteLength === 0) return 0;
		const address = reserve(reader, bytes.byteLength);
		new Uint8Array(reader.memory.buffer).set(bytes, address);
		return address;
	}

	/** @type {(operation: "inspection_table" | "inspection_package" | "inspection_blueprints" | "inspection_sequences") => BloodCall} */
	const call = (operation) => (path, input, limits) => {
		const reader = (library ??= load());
		try {
			const name = encoder.encode(path);
			const inputAt = place(reader, input);
			const nameAt = place(reader, name);
			const ticket = reader[operation](
				inputAt,
				input.byteLength,
				nameAt,
				name.byteLength,
				limits.maxInputBytes,
				limits.maxOutputBytes
			);
			if (inputAt !== 0) reader.blood_free(inputAt, input.byteLength);
			if (nameAt !== 0) reader.blood_free(nameAt, name.byteLength);
			const length = reader.inspection_len(ticket) >>> 0;
			const outputAt = reserve(reader, length);
			reader.inspection_take(ticket, outputAt, length);
			const text = decoder.decode(new Uint8Array(reader.memory.buffer, outputAt, length));
			reader.blood_free(outputAt, length);
			return text;
		} catch (error) {
			// A library that stopped halfway cannot be trusted again; the next read starts another.
			library = undefined;
			throw error;
		}
	};

	return Object.freeze({
		inspect: call("inspection_package"),
		readTable: call("inspection_table"),
		readBlueprints: call("inspection_blueprints"),
		readSequences: call("inspection_sequences")
	});
}

/**
 * @param {BloodLibrary} reader
 * @param {number} bytes
 */
function reserve(reader, bytes) {
	const address = reader.blood_alloc(bytes, 16) >>> 0;
	if (address === 0) throw new RangeError(`WebAssembly has no room for ${bytes} bytes.`);
	return address;
}
