// @ts-check

import { createBloodReader } from "./blood-reader.js";

/** @typedef {import("./types.d.ts").RuntimeLimits} RuntimeLimits */
/** @typedef {import("./types.d.ts").RuntimeOptions} RuntimeOptions */
/** @typedef {import("./types.d.ts").WasmRuntime} WasmRuntime */
/** @typedef {import("./types.d.ts").BloodRuntime} BloodRuntime */
/** @typedef {import("./types.d.ts").BloodRuntimeOptions} BloodRuntimeOptions */
/** @typedef {import("./types.d.ts").InspectionResult} InspectionResult */
/** @typedef {import("./types.d.ts").TextResult} TextResult */
/** @typedef {import("./types.d.ts").TextureResult} TextureResult */
/** @typedef {import("./types.d.ts").LevelSequenceResult} LevelSequenceResult */
/** @typedef {import("./types.d.ts").BlueprintResult} BlueprintResult */
/** @typedef {import("./types.d.ts").AnimationResult} AnimationResult */
/** @typedef {import("./types.d.ts").AuthoringTableResult} AuthoringTableResult */
/** @typedef {import("./types.d.ts").PackageHandle} PackageHandle */

/** @typedef {() => string} PackageCall */
/** @typedef {(path: string, bytes: Uint8Array) => string} BytesCall */
/**
 * @typedef {{ inspect: PackageCall, extractText: PackageCall, extractTextures: PackageCall,
 *   extractLevelSequences: PackageCall, extractBlueprints: PackageCall,
 *   extractAnimations: PackageCall, extractAuthoringTable: PackageCall, free: () => void }}
 *   WasmPackageBinding
 */

/** @typedef {(maxInputBytes: number, maxOutputBytes: number) => boolean} SetLimits */

/**
 * @typedef {{ inspect: BytesCall, extract_text: BytesCall, extract_textures: BytesCall,
 *   extract_level_sequences: BytesCall, extract_blueprints: BytesCall, version: () => string,
 *   extract_animations: BytesCall, extract_authoring_table: BytesCall, set_limits?: SetLimits,
 *   ParsedPackage: new (path: string, bytes: Uint8Array) => WasmPackageBinding }} WasmBinding
 */

export const DEFAULT_LIMITS = Object.freeze({
	maxInputBytes: 64 * 1024 * 1024,
	maxOutputBytes: 64 * 1024 * 1024,
	maxExports: 100_000,
	maxProjectionItems: 1_000_000
});

/** Largest `maxInputBytes` or `maxOutputBytes` a runtime accepts: 512 MiB. */
export const LIMIT_CEILING_BYTES = 512 * 1024 * 1024;

const textEncoder = new TextEncoder();

export class WasmInputLimitError extends Error {
	/** @param {number} actualBytes @param {number} maxBytes */
	constructor(actualBytes, maxBytes) {
		super(
			`WASM input is ${actualBytes} bytes; the configured limit is ${maxBytes} bytes. Raise maxInputBytes (up to 512 MiB) to inspect bigger packages.`
		);
		this.name = "WasmInputLimitError";
		this.code = "UE_SHED_UASSET_WASM_INPUT_LIMIT";
		this.actualBytes = actualBytes;
		this.maxBytes = maxBytes;
	}
}

export class WasmOutputLimitError extends Error {
	/** @param {number} actualBytes @param {number} maxBytes */
	constructor(actualBytes, maxBytes) {
		super(
			`WASM output is ${actualBytes} bytes; the configured limit is ${maxBytes} bytes. Raise maxOutputBytes (up to 512 MiB) for bigger results.`
		);
		this.name = "WasmOutputLimitError";
		this.code = "UE_SHED_UASSET_WASM_OUTPUT_LIMIT";
		this.actualBytes = actualBytes;
		this.maxBytes = maxBytes;
	}
}

export class WasmProtocolError extends Error {
	/** @param {string} operation @param {string} message @param {unknown} [cause] */
	constructor(operation, message, cause) {
		super(`WASM ${operation} returned an invalid result: ${message}`, { cause });
		this.name = "WasmProtocolError";
		this.code = "UE_SHED_UASSET_WASM_PROTOCOL";
		this.operation = operation;
	}
}

export class WasmInitializationError extends Error {
	/** @param {string} message @param {unknown} [cause] */
	constructor(message, cause) {
		super(message, { cause });
		this.name = "WasmInitializationError";
		this.code = "UE_SHED_UASSET_WASM_INITIALIZATION";
	}
}

/**
 * @param {RuntimeOptions | undefined} options
 * @returns {RuntimeLimits}
 */
export function normalizeLimits(options = undefined) {
	return Object.freeze({
		...DEFAULT_LIMITS,
		maxInputBytes: normalizeLimit(
			options?.maxInputBytes,
			DEFAULT_LIMITS.maxInputBytes,
			"maxInputBytes"
		),
		maxOutputBytes: normalizeLimit(
			options?.maxOutputBytes,
			DEFAULT_LIMITS.maxOutputBytes,
			"maxOutputBytes"
		)
	});
}

/**
 * @param {number | undefined} value
 * @param {number} fallback
 * @param {string} name
 */
function normalizeLimit(value, fallback, name) {
	if (value === undefined) return fallback;
	if (!Number.isSafeInteger(value) || value < 1 || value > LIMIT_CEILING_BYTES) {
		throw new RangeError(
			`${name} must be an integer between 1 and ${LIMIT_CEILING_BYTES} (512 MiB).`
		);
	}
	return value;
}

// Runtimes share one module instance and calls are synchronous, so each call sets its limits first.
/** @type {<T>(binding: WasmBinding, limits: RuntimeLimits, call: () => T) => T} */
const withLimits = (binding, limits, call) => {
	binding.set_limits?.(limits.maxInputBytes, limits.maxOutputBytes);
	return call();
};

/**
 * @param {unknown} bytes
 * @param {number} maxInputBytes
 * @returns {Uint8Array}
 */
function assertInputBytes(bytes, maxInputBytes) {
	const isUint8Array =
		bytes instanceof Uint8Array ||
		Object.prototype.toString.call(bytes) === "[object Uint8Array]";
	if (!isUint8Array) {
		throw new TypeError("WASM package operations require a Uint8Array of package bytes.");
	}
	const input = /** @type {Uint8Array} */ (bytes);
	if (input.byteLength > maxInputBytes) {
		throw new WasmInputLimitError(input.byteLength, maxInputBytes);
	}
	return input;
}

/**
 * @param {unknown} value
 * @returns {value is Record<string, unknown>}
 */
function isObject(value) {
	return value instanceof Object;
}

/**
 * @param {unknown} value
 * @returns {value is string}
 */
function isString(value) {
	return Object.prototype.toString.call(value) === "[object String]";
}

/**
 * @param {unknown} value
 * @returns {value is Function}
 */
function isFunction(value) {
	return value instanceof Function;
}

/**
 * @param {string} operation
 * @param {unknown} raw
 * @param {number} schemaVersion
 * @param {number} maxOutputBytes
 */
function decodeResult(operation, raw, schemaVersion, maxOutputBytes) {
	if (!isString(raw)) {
		throw new WasmProtocolError(operation, "the binding did not return a JSON string");
	}
	const actualBytes = textEncoder.encode(raw).byteLength;
	if (actualBytes > maxOutputBytes) {
		throw new WasmOutputLimitError(actualBytes, maxOutputBytes);
	}
	let value;
	try {
		value = JSON.parse(raw);
	} catch (cause) {
		throw new WasmProtocolError(operation, "the result was not valid JSON", cause);
	}
	if (!isObject(value) || value.schema_version !== schemaVersion || !isString(value.status)) {
		throw new WasmProtocolError(
			operation,
			`expected schema ${schemaVersion} with a status, received ${JSON.stringify(value)}`
		);
	}
	return value;
}

/** @typedef {{ inspect: BytesCall, readTable: BytesCall, readBlueprints: BytesCall, readSequences: BytesCall }} Reader */

/** @type {(limits: RuntimeLimits, module: WebAssembly.Module) => Reader} */
const bloodReader = (limits, module) => {
	const blood = createBloodReader(module);
	return {
		inspect: (path, input) => blood.inspect(path, input, limits),
		readTable: (path, input) => blood.readTable(path, input, limits),
		readBlueprints: (path, input) => blood.readBlueprints(path, input, limits),
		readSequences: (path, input) => blood.readSequences(path, input, limits)
	};
};

/**
 * @param {WasmBinding} binding
 * @param {RuntimeLimits} limits
 * @param {Reader | undefined} blood
 * @returns {PackageHandle}
 */
function createPackageHandle(
	binding,
	limits,
	blood,
	/** @type {string} */ path,
	/** @type {Uint8Array} */ bytes
) {
	const input = assertInputBytes(bytes, limits.maxInputBytes);
	if (!isFunction(binding.ParsedPackage)) {
		throw new WasmProtocolError(
			"openPackage",
			"the generated binding is missing the ParsedPackage export"
		);
	}
	const { ParsedPackage } = binding;
	const parse = (/** @type {Uint8Array} */ source) =>
		withLimits(binding, limits, () => new ParsedPackage(path, source));
	// Either reader has its own copy, so the caller may change the bytes after opening. With Blood
	// the binding parses the package only when an operation needs it.
	let kept = blood === undefined ? undefined : input.slice();
	let parsed = kept === undefined ? parse(input) : undefined;
	const raw = () => (parsed ??= parse(kept ?? input));
	let freed = false;
	/** @returns {void} */
	function free() {
		if (freed) return;
		freed = true;
		kept = undefined;
		parsed?.free();
	}
	/**
	 * @template T
	 * @returns {T}
	 */
	function invoke(
		/** @type {string} */ operation,
		/** @type {() => string} */ call,
		/** @type {number} */ schemaVersion
	) {
		if (freed) {
			throw new Error("PackageHandle has been freed.");
		}
		return /** @type {T} */ (
			/** @type {unknown} */ (
				decodeResult(
					operation,
					withLimits(binding, limits, call),
					schemaVersion,
					limits.maxOutputBytes
				)
			)
		);
	}
	return Object.freeze({
		inspect() {
			return invoke(
				"inspect",
				() =>
					blood !== undefined && kept !== undefined
						? blood.inspect(path, kept)
						: raw().inspect(),
				8
			);
		},
		extractText() {
			return invoke("extractText", () => raw().extractText(), 1);
		},
		extractTextures() {
			return invoke("extractTextures", () => raw().extractTextures(), 1);
		},
		extractAuthoringTable() {
			return invoke(
				"extractAuthoringTable",
				() =>
					blood !== undefined && kept !== undefined
						? blood.readTable(path, kept)
						: raw().extractAuthoringTable(),
				1
			);
		},
		extractLevelSequences() {
			return invoke(
				"extractLevelSequences",
				() =>
					blood !== undefined && kept !== undefined
						? blood.readSequences(path, kept)
						: raw().extractLevelSequences(),
				1
			);
		},
		extractBlueprints() {
			return invoke(
				"extractBlueprints",
				() =>
					blood !== undefined && kept !== undefined
						? blood.readBlueprints(path, kept)
						: raw().extractBlueprints(),
				1
			);
		},
		extractAnimations() {
			return invoke("extractAnimations", () => raw().extractAnimations(), 1);
		},
		free
	});
}

/**
 * The calls that either reader answers.
 *
 * @param {Reader} reader
 * @param {RuntimeLimits} limits
 */
function readerCalls(reader, limits) {
	return {
		inspect(/** @type {string} */ path, /** @type {Uint8Array} */ bytes) {
			const input = assertInputBytes(bytes, limits.maxInputBytes);
			return /** @type {InspectionResult} */ (
				/** @type {unknown} */ (
					decodeResult("inspect", reader.inspect(path, input), 8, limits.maxOutputBytes)
				)
			);
		},
		extractAuthoringTable(/** @type {string} */ path, /** @type {Uint8Array} */ bytes) {
			const input = assertInputBytes(bytes, limits.maxInputBytes);
			return /** @type {AuthoringTableResult} */ (
				/** @type {unknown} */ (
					decodeResult(
						"extractAuthoringTable",
						reader.readTable(path, input),
						1,
						limits.maxOutputBytes
					)
				)
			);
		},
		extractLevelSequences(/** @type {string} */ path, /** @type {Uint8Array} */ bytes) {
			const input = assertInputBytes(bytes, limits.maxInputBytes);
			return /** @type {LevelSequenceResult} */ (
				/** @type {unknown} */ (
					decodeResult(
						"extractLevelSequences",
						reader.readSequences(path, input),
						1,
						limits.maxOutputBytes
					)
				)
			);
		},
		extractBlueprints(/** @type {string} */ path, /** @type {Uint8Array} */ bytes) {
			const input = assertInputBytes(bytes, limits.maxInputBytes);
			return /** @type {BlueprintResult} */ (
				/** @type {unknown} */ (
					decodeResult(
						"extractBlueprints",
						reader.readBlueprints(path, input),
						1,
						limits.maxOutputBytes
					)
				)
			);
		}
	};
}

/**
 * A runtime that needs nothing but the Blood library, so the Rust reader is never loaded.
 *
 * @param {BloodRuntimeOptions} options
 * @returns {BloodRuntime}
 */
export function createBloodRuntime(options) {
	const limits = normalizeLimits(options);
	const calls = readerCalls(bloodReader(limits, options.blood), limits);
	return Object.freeze({
		limits,
		...calls,
		openPackage(/** @type {string} */ path, /** @type {Uint8Array} */ bytes) {
			// A copy, so the caller may change the bytes after opening.
			/** @type {Uint8Array | undefined} */
			let kept = assertInputBytes(bytes, limits.maxInputBytes).slice();
			const input = () => {
				if (kept === undefined) throw new Error("PackageHandle has been freed.");
				return kept;
			};
			return Object.freeze({
				inspect: () => calls.inspect(path, input()),
				extractAuthoringTable: () => calls.extractAuthoringTable(path, input()),
				extractLevelSequences: () => calls.extractLevelSequences(path, input()),
				extractBlueprints: () => calls.extractBlueprints(path, input()),
				free: () => {
					kept = undefined;
				}
			});
		}
	});
}

/**
 * @param {WasmBinding} binding
 * @param {RuntimeOptions | undefined} options
 * @returns {WasmRuntime}
 */
export function createRuntime(binding, options = undefined) {
	const limits = normalizeLimits(options);
	if (
		!isFunction(binding.inspect) ||
		!isFunction(binding.extract_text) ||
		!isFunction(binding.extract_textures) ||
		!isFunction(binding.extract_level_sequences) ||
		!isFunction(binding.extract_blueprints) ||
		!isFunction(binding.extract_animations) ||
		!isFunction(binding.extract_authoring_table) ||
		!isFunction(binding.version)
	) {
		throw new WasmProtocolError("initialization", "the generated binding is missing an export");
	}
	const blood = options?.blood === undefined ? undefined : bloodReader(limits, options.blood);
	/** @type {Reader} */
	const reader = blood ?? {
		inspect: (path, input) => withLimits(binding, limits, () => binding.inspect(path, input)),
		readTable: (path, input) =>
			withLimits(binding, limits, () => binding.extract_authoring_table(path, input)),
		readBlueprints: (path, input) =>
			withLimits(binding, limits, () => binding.extract_blueprints(path, input)),
		readSequences: (path, input) =>
			withLimits(binding, limits, () => binding.extract_level_sequences(path, input))
	};
	return Object.freeze({
		limits,
		...readerCalls(reader, limits),
		openPackage(/** @type {string} */ path, /** @type {Uint8Array} */ bytes) {
			return createPackageHandle(binding, limits, blood, path, bytes);
		},
		extractText(/** @type {string} */ path, /** @type {Uint8Array} */ bytes) {
			const input = assertInputBytes(bytes, limits.maxInputBytes);
			return /** @type {TextResult} */ (
				/** @type {unknown} */ (
					decodeResult(
						"extractText",
						withLimits(binding, limits, () => binding.extract_text(path, input)),
						1,
						limits.maxOutputBytes
					)
				)
			);
		},
		extractTextures(/** @type {string} */ path, /** @type {Uint8Array} */ bytes) {
			const input = assertInputBytes(bytes, limits.maxInputBytes);
			return /** @type {TextureResult} */ (
				/** @type {unknown} */ (
					decodeResult(
						"extractTextures",
						withLimits(binding, limits, () => binding.extract_textures(path, input)),
						1,
						limits.maxOutputBytes
					)
				)
			);
		},
		extractAnimations(/** @type {string} */ path, /** @type {Uint8Array} */ bytes) {
			const input = assertInputBytes(bytes, limits.maxInputBytes);
			return /** @type {AnimationResult} */ (
				/** @type {unknown} */ (
					decodeResult(
						"extractAnimations",
						withLimits(binding, limits, () => binding.extract_animations(path, input)),
						1,
						limits.maxOutputBytes
					)
				)
			);
		},
		version() {
			const value = binding.version();
			if (!isString(value) || value.length === 0) {
				throw new WasmProtocolError("version", "the binding returned an empty version");
			}
			return value;
		}
	});
}
