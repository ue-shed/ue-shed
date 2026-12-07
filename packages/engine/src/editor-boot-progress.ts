import { open } from "node:fs/promises";
import { Effect, Schema } from "effect";

/**
 * Where a starting editor is, read from its log: starting the engine, compiling shaders, loading
 * the startup map, or initialized and waiting for Remote Control to answer. Phases can repeat,
 * since shaders also compile while a map loads.
 */
export const EditorBootPhase = Schema.Literals([
	"booting_engine",
	"compiling_shaders",
	"loading_map",
	"waiting_remote_control"
]);
export type EditorBootPhase = typeof EditorBootPhase.Type;

/**
 * The latest boot phase, milliseconds since readiness waiting began, and the log line that
 * showed it (absent for the first `booting_engine`, which starts with the wait).
 */
export const EditorBootProgress = Schema.Struct({
	phase: EditorBootPhase,
	elapsedMs: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)),
	logLine: Schema.optionalKey(Schema.String.check(Schema.isMaxLength(512)))
});
export type EditorBootProgress = typeof EditorBootProgress.Type;

// Lines Unreal 4.27 and 5.x write as a boot passes each phase (checked against UE 5.7 and 5.8
// sources: LaunchEngineLoop, ShaderCompiler, UnrealEngine, EditorServer, WorldPartition, HttpListener).
const phasePatterns: ReadonlyArray<readonly [EditorBootPhase, RegExp]> = [
	[
		"waiting_remote_control",
		/LogInit: Display: Engine is initialized|LogHttpListener: Created new HttpListener|Web Remote Control/u
	],
	[
		"loading_map",
		/LogLoad: LoadMap:|LogWorldPartition: Display: WorldPartition initialize|LogEditorServer: Finished looking for orphan Actors|seconds to LoadMap\(/u
	],
	[
		"compiling_shaders",
		/LogShaderCompilers: Display: (?:Shaders left to compile|Compiling|Using \d+ local workers)|global shaders|ShaderCompileWorker/u
	]
];

/** The boot phase one editor log line shows, or undefined when it shows none. */
export function editorBootPhaseOf(line: string): EditorBootPhase | undefined {
	return phasePatterns.find(([, pattern]) => pattern.test(line))?.[0];
}

/** The most recent log tail inspected when attaching to a log that already holds more. */
const attachWindowBytes = 4 * 1024 * 1024;
/** The most one read catches up on, so a burst of output reaches the latest lines quickly. */
const maximumReadBytes = 4 * attachWindowBytes;

/**
 * Reads whole lines appended since `offset`, keeping a partial last line; a shrunk file is read
 * from the start. A log over 4 MiB at attach starts at its last 4 MiB's first whole line; later
 * reads catch up on at most 16 MiB. A missing or unreadable file reads as nothing.
 */
export const readAppendedLogLines = Effect.fn("EditorBootProgress.readAppendedLogLines")(function* (
	path: string,
	state: { offset: number; pending: Buffer }
) {
	const chunk = yield* Effect.tryPromise(async () => {
		const file = await open(path, "r");
		try {
			const { size } = await file.stat();
			if (size < state.offset) {
				state.offset = 0;
				state.pending = Buffer.alloc(0);
			}
			// Start one byte early so a window that begins on a line boundary keeps that line.
			const skipToLine = state.offset === 0 && size > attachWindowBytes;
			if (skipToLine) state.offset = size - attachWindowBytes - 1;
			const length = Math.min(size - state.offset, maximumReadBytes);
			if (length <= 0) return Buffer.alloc(0);
			const buffer = Buffer.alloc(length);
			const { bytesRead } = await file.read(buffer, 0, length, state.offset);
			state.offset += bytesRead;
			const read = buffer.subarray(0, bytesRead);
			return skipToLine ? read.subarray(read.indexOf(0x0a) + 1) : read;
		} finally {
			await file.close();
		}
	}).pipe(
		// oxlint-disable-next-line anti-slop/no-effect-catch-all -- An absent or unreadable log has no new lines; the readiness deadline still applies.
		Effect.orElseSucceed(() => Buffer.alloc(0))
	);
	const bytes = Buffer.concat([state.pending, chunk]);
	const end = bytes.lastIndexOf(0x0a);
	if (end < 0) {
		state.pending = bytes;
		return [];
	}
	state.pending = Buffer.from(bytes.subarray(end + 1));
	return bytes
		.subarray(0, end)
		.toString("utf8")
		.split(/\r?\n/u)
		.filter((line) => line.length > 0);
});

/**
 * Whether a process with this PID is running. `kill(pid, 0)` sends nothing; EPERM means it exists
 * under another user. A PID the operating system reuses would read as still running.
 */
export function processIsRunning(pid: number): boolean {
	try {
		process.kill(pid, 0);
		return true;
	} catch (cause) {
		return cause instanceof Error && "code" in cause && cause.code === "EPERM";
	}
}

/** What a caller can do next, given the last phase a boot reached before its deadline. */
export function bootPhaseRecovery(progress: EditorBootProgress | undefined): string {
	switch (progress?.phase) {
		case "compiling_shaders":
			return "The editor was still compiling shaders: a cold shader or DDC cache can take much longer, so raise the readiness timeout.";
		case "loading_map":
			return "The editor was still loading its map: a large World Partition map restoring its last loaded regions can take much longer. Start without them, or raise the readiness timeout.";
		case "waiting_remote_control":
			return "The editor finished starting but Remote Control did not answer: check the Remote Control port and that the UEShedCore plugin is enabled.";
		default:
			return "Inspect the editor log, Remote Control port, and enabled UEShedCore plugin.";
	}
}
