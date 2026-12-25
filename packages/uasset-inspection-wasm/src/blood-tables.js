// @ts-check

/** @typedef {(ticket: bigint, output: number, outputBytes: number) => void} Take */
/** @typedef {(input: number, inputBytes: number, path: number, pathBytes: number, maxInputBytes: number, maxOutputBytes: number) => bigint} Read */
/** @typedef {{ memory: WebAssembly.Memory, __wasm_call_ctors?: () => void, blood_alloc: (bytes: number, align: number) => number, blood_free: (address: number, bytes: number) => void, tables_read: Read, tables_len: (ticket: bigint) => number, tables_take: Take }} BloodTables */

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/**
 * Reads DataTables with the Blood parser in place of the Rust one. `module` is the compiled
 * `blood/tables` library; the answers are the same JSON that `extract_authoring_table` returns.
 *
 * @param {WebAssembly.Module} module
 */
export function createBloodTableReader(module) {
	/** @type {BloodTables | undefined} */
	let library;

	function load() {
		const exports = /** @type {BloodTables} */ (
			/** @type {unknown} */ (new WebAssembly.Instance(module, {}).exports)
		);
		exports.__wasm_call_ctors?.();
		return exports;
	}

	/**
	 * @param {BloodTables} tables
	 * @param {Uint8Array} bytes
	 */
	function place(tables, bytes) {
		if (bytes.byteLength === 0) return 0;
		const address = reserve(tables, bytes.byteLength);
		new Uint8Array(tables.memory.buffer).set(bytes, address);
		return address;
	}

	return Object.freeze({
		/**
		 * @param {string} path
		 * @param {Uint8Array} input
		 * @param {import("./types.d.ts").RuntimeLimits} limits
		 */
		read(path, input, limits) {
			const tables = (library ??= load());
			try {
				const name = encoder.encode(path);
				const inputAt = place(tables, input);
				const nameAt = place(tables, name);
				const ticket = tables.tables_read(
					inputAt,
					input.byteLength,
					nameAt,
					name.byteLength,
					limits.maxInputBytes,
					limits.maxOutputBytes
				);
				if (inputAt !== 0) tables.blood_free(inputAt, input.byteLength);
				if (nameAt !== 0) tables.blood_free(nameAt, name.byteLength);
				const length = tables.tables_len(ticket) >>> 0;
				const outputAt = reserve(tables, length);
				tables.tables_take(ticket, outputAt, length);
				const text = decoder.decode(new Uint8Array(tables.memory.buffer, outputAt, length));
				tables.blood_free(outputAt, length);
				return text;
			} catch (error) {
				// A library that stopped halfway cannot be trusted again; the next read starts another.
				library = undefined;
				throw error;
			}
		}
	});
}

/**
 * @param {BloodTables} tables
 * @param {number} bytes
 */
function reserve(tables, bytes) {
	const address = tables.blood_alloc(bytes, 16) >>> 0;
	if (address === 0) throw new RangeError(`WebAssembly has no room for ${bytes} bytes.`);
	return address;
}
