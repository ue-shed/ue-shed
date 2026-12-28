export * from "./types.js";

export declare function extractAuthoringTable(
	path: string,
	bytes: Uint8Array
): Promise<import("./types.js").AuthoringTableResult>;

export declare function createBrowserRuntime(
	options?: import("./types.js").BrowserRuntimeOptions
): Promise<import("./types.js").WasmRuntime>;

export declare const initBrowser: typeof createBrowserRuntime;
/** Experimental: a runtime that needs nothing but the Blood library. */
export declare function createBloodRuntime(
	options: import("./types.js").BloodRuntimeOptions
): import("./types.js").BloodRuntime;
/** Default and maximum runtime limits; per-runtime options may only lower them. */
export declare const DEFAULT_LIMITS: import("./types.js").RuntimeLimits;
/** Largest `maxInputBytes` or `maxOutputBytes` a runtime accepts: 512 MiB. */
export declare const LIMIT_CEILING_BYTES: number;
export declare const limits: import("./types.js").RuntimeLimits;
export declare function inspect(
	path: string,
	bytes: Uint8Array
): Promise<import("./types.js").InspectionResult>;
export declare function extractText(
	path: string,
	bytes: Uint8Array
): Promise<import("./types.js").TextResult>;
export declare function extractTextures(
	path: string,
	bytes: Uint8Array
): Promise<import("./types.js").TextureResult>;
export declare function extractLevelSequences(
	path: string,
	bytes: Uint8Array
): Promise<import("./types.js").LevelSequenceResult>;
export declare function extractBlueprints(
	path: string,
	bytes: Uint8Array
): Promise<import("./types.js").BlueprintResult>;
export declare function version(): Promise<string>;
export declare function extractAnimations(
	path: string,
	bytes: Uint8Array
): Promise<import("./types.js").AnimationResult>;
