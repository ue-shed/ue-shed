export * from "./types.js";

export declare function createNodeRuntime(
	options?: import("./types.js").RuntimeOptions
): import("./types.js").WasmRuntime;

/** Experimental: a runtime that needs nothing but the Blood library. */
export declare function createBloodRuntime(
	options: import("./types.js").BloodRuntimeOptions
): import("./types.js").BloodRuntime;
/** Default and maximum runtime limits; per-runtime options may only lower them. */
export declare const DEFAULT_LIMITS: import("./types.js").RuntimeLimits;
/** Largest `maxInputBytes` or `maxOutputBytes` a runtime accepts: 512 MiB. */
export declare const LIMIT_CEILING_BYTES: number;
export declare const limits: import("./types.js").RuntimeLimits;
export declare const inspect: import("./types.js").WasmRuntime["inspect"];
export declare const extractText: import("./types.js").WasmRuntime["extractText"];
export declare const extractTextures: import("./types.js").WasmRuntime["extractTextures"];
export declare const extractLevelSequences: import("./types.js").WasmRuntime["extractLevelSequences"];
export declare const extractBlueprints: import("./types.js").WasmRuntime["extractBlueprints"];
export declare const extractAnimations: import("./types.js").WasmRuntime["extractAnimations"];
export declare const extractAuthoringTable: import("./types.js").WasmRuntime["extractAuthoringTable"];
export declare const version: import("./types.js").WasmRuntime["version"];
