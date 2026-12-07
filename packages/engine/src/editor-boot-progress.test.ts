import { spawn } from "node:child_process";
import { appendFile, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect, Layer, Ref } from "effect";
import { afterEach, expect, it } from "vitest";
import {
	makeRemoteControlClientTestLayer,
	RemoteControlClientError
} from "@ue-shed/unreal-connection";
import {
	editorBootPhaseOf,
	readAppendedLogLines,
	type EditorBootProgress
} from "./editor-boot-progress.js";
import {
	EditorConnection,
	EditorConnectionLive,
	type EditorReadinessRequest
} from "./editor-connection.js";
import { unrealCleanWorldPartitionStartupArgument } from "./editor-launch-options.js";
import { unrealProjectLaunchArguments } from "./project-launcher.js";

const manifest = {
	capabilities: ["editor.play-session.v1"],
	producerKind: "unreal_editor" as const,
	projectName: "Fixture",
	schemaVersion: 1 as const
};

const folders: string[] = [];
afterEach(async () => {
	await Promise.all(
		folders.splice(0).map((folder) => rm(folder, { force: true, recursive: true }))
	);
});
async function logFile(): Promise<string> {
	const folder = await mkdtemp(join(tmpdir(), "ue-shed-boot-progress-"));
	folders.push(folder);
	return join(folder, "editor.log");
}

const notListening = (endpoint: string) =>
	new RemoteControlClientError({
		code: "connection_failed",
		endpoint,
		functionName: "GetCapabilityManifest",
		operation: "editor.connection.connect",
		message: "Nothing is listening yet.",
		recovery: "Wait for the editor.",
		retrySafe: true,
		nextStep: "retry"
	});

/** Readiness against a Remote Control port that refuses until `answer` returns true. */
function readiness(request: EditorReadinessRequest, answer: () => boolean = () => false) {
	return Effect.flatMap(EditorConnection, (connection) =>
		connection.waitUntilReady(request)
	).pipe(
		Effect.provide(
			EditorConnectionLive.pipe(
				Layer.provide(
					makeRemoteControlClientTestLayer(({ endpoint }) =>
						answer() ? Effect.succeed(manifest) : Effect.fail(notListening(endpoint))
					)
				)
			)
		)
	);
}

it("reads boot phases from the lines Unreal writes", () => {
	expect(
		editorBootPhaseOf("[2026.12.07-10.00.00:000][  0]LogInit: Display: Starting Game.")
	).toBe(undefined);
	expect(
		editorBootPhaseOf(
			"[2026.12.07-10.00.01:000][  0]LogShaderCompilers: Display: Using 16 local workers for shader compilation"
		)
	).toBe("compiling_shaders");
	expect(editorBootPhaseOf("LogShaderCompilers: Display: Shaders left to compile 0")).toBe(
		"compiling_shaders"
	);
	expect(
		editorBootPhaseOf("LogWorldPartition: Display: WorldPartition initialize started...")
	).toBe("loading_map");
	expect(editorBootPhaseOf("LogLoad: Took 3.2 seconds to LoadMap(/Game/Maps/Open)")).toBe(
		"loading_map"
	);
	expect(
		editorBootPhaseOf("LogInit: Display: Engine is initialized. Leaving FEngineLoop::Init()")
	).toBe("waiting_remote_control");
	expect(editorBootPhaseOf("LogHttpListener: Created new HttpListener on 127.0.0.1:30010")).toBe(
		"waiting_remote_control"
	);
});

it("reads appended whole lines and starts over when the log is replaced", async () => {
	const path = await logFile();
	const state = { offset: 0, pending: Buffer.alloc(0) };
	const read = () => Effect.runPromise(readAppendedLogLines(path, state));
	expect(await read()).toEqual([]);
	await writeFile(path, "\uFEFFfirst\r\nsecond\nthi");
	expect(await read()).toEqual(["\uFEFFfirst", "second"]);
	await appendFile(path, "rd\n");
	expect(await read()).toEqual(["third"]);
	await writeFile(path, "new\n");
	expect(await read()).toEqual(["new"]);
});

/** `count` numbered 100-byte log lines starting at `first`. */
function fillerLines(first: number, count: number): string {
	return Array.from({ length: count }, (_, index) =>
		`LogFiller: line ${String(first + index).padStart(8, "0")} `.padEnd(99, "x")
	)
		.map((line) => `${line}\n`)
		.join("");
}
const fillerLine = /^LogFiller: line \d{8} x+$/u;

it("starts a large existing log at the first whole line of its last 4 MiB", async () => {
	const path = await logFile();
	await writeFile(path, `${fillerLines(0, 60000)}LogLoad: LoadMap: /Game/Large\n`);
	const state = { offset: 0, pending: Buffer.alloc(0) };
	const lines = await Effect.runPromise(readAppendedLogLines(path, state));
	expect(state.offset).toBe(60000 * 100 + 30);
	expect(lines.at(-1)).toBe("LogLoad: LoadMap: /Game/Large");
	expect(lines.slice(0, -1).every((line) => fillerLine.test(line) && line.length === 99)).toBe(
		true
	);
	expect(lines.length).toBe(Math.floor((4 * 1024 * 1024 - 30) / 100) + 1);
	expect(lines[0]).toContain(`line ${String(60000 - lines.length + 1).padStart(8, "0")} `);
});

it("keeps the first line when the attach window starts on a line boundary", async () => {
	const path = await logFile();
	const window = 4 * 1024 * 1024;
	const line = `${"y".repeat(window / 4 - 1)}\n`;
	await writeFile(path, `${"z".repeat(1023)}\n${line.repeat(4)}`);
	const lines = await Effect.runPromise(
		readAppendedLogLines(path, { offset: 0, pending: Buffer.alloc(0) })
	);
	expect(lines).toHaveLength(4);
});

it("catches up on more than 4 MiB appended between reads", async () => {
	const path = await logFile();
	await writeFile(path, "LogInit: Display: Starting Game.\n");
	const state = { offset: 0, pending: Buffer.alloc(0) };
	const read = () => Effect.runPromise(readAppendedLogLines(path, state));
	expect(await read()).toEqual(["LogInit: Display: Starting Game."]);
	await appendFile(path, `${fillerLines(0, 100000)}LogLoad: LoadMap: /Game/Burst\n`);
	const lines = await read();
	expect(lines).toHaveLength(100001);
	expect(lines[0]).toContain("line 00000000 ");
	expect(lines.at(-1)).toBe("LogLoad: LoadMap: /Game/Burst");
	await appendFile(path, fillerLines(0, 200000));
	expect(await read()).toHaveLength(Math.floor((16 * 1024 * 1024) / 100));
	expect(await read()).toHaveLength(200000 - Math.floor((16 * 1024 * 1024) / 100));
});

it("reports each boot phase from the log until the editor answers", async () => {
	const path = await logFile();
	await writeFile(path, "LogInit: Display: Starting\n");
	const seen: EditorBootProgress[] = [];
	let answers = false;
	const steps = [
		"LogShaderCompilers: Display: Using 8 local workers for shader compilation\n",
		"LogWorldPartition: Display: WorldPartition initialize started...\n",
		"LogInit: Display: Engine is initialized. Leaving FEngineLoop::Init()\n"
	];
	const result = await Effect.runPromise(
		readiness(
			{
				endpoint: "http://127.0.0.1:30001",
				logPath: path,
				onProgress: (progress) =>
					Effect.promise(async () => {
						seen.push(progress);
						const next = steps.shift();
						if (next === undefined) answers = true;
						else await appendFile(path, next);
					}),
				pollInterval: "5 millis",
				progressInterval: "5 millis",
				timeout: "10 seconds"
			},
			() => answers
		)
	);
	expect(result).toEqual(manifest);
	expect(seen.map(({ phase }) => phase)).toEqual([
		"booting_engine",
		"compiling_shaders",
		"loading_map",
		"waiting_remote_control"
	]);
	expect(seen[0]).not.toHaveProperty("logLine");
	expect(seen[2]?.logLine).toContain("WorldPartition initialize");
	expect(seen.every(({ elapsedMs }) => elapsedMs >= 0)).toBe(true);
});

it("names the last boot phase when the deadline passes", async () => {
	const path = await logFile();
	await writeFile(path, "LogShaderCompilers: Display: Shaders left to compile 4120\n");
	const error = await Effect.runPromise(
		Effect.flip(
			readiness({
				endpoint: "http://127.0.0.1:30001",
				logPath: path,
				pollInterval: "5 millis",
				progressInterval: "5 millis",
				timeout: "300 millis"
			})
		)
	);
	expect(error.code).toBe("readiness_timeout");
	expect(error.bootProgress?.phase).toBe("compiling_shaders");
	expect(error.message).toContain("compiling shaders");
	expect(error.recovery).toContain("raise the readiness timeout");
});

it("keeps the plain timeout when nothing is watched", async () => {
	const error = await Effect.runPromise(
		Effect.flip(
			readiness({
				endpoint: "http://127.0.0.1:30001",
				pollInterval: "5 millis",
				timeout: "50 millis"
			})
		)
	);
	expect(error).toMatchObject({
		code: "readiness_timeout",
		message: "Unreal Editor did not become ready before the deadline.",
		recovery: "Inspect the editor log, Remote Control port, and enabled UEShedCore plugin."
	});
	expect(error).not.toHaveProperty("bootProgress");
});

it("fails fast when the editor process exits before readiness", async () => {
	const child = spawn(process.execPath, ["-e", "setTimeout(() => {}, 100)"], {
		stdio: "ignore",
		windowsHide: true
	});
	const pid = child.pid;
	if (pid === undefined) throw new Error("The fixture process did not start.");
	const exited = new Promise<void>((resolve) => child.once("exit", () => resolve()));
	const startedAt = Date.now();
	const error = await Effect.runPromise(
		Effect.flip(
			readiness({
				endpoint: "http://127.0.0.1:30001",
				pollInterval: "10 millis",
				processId: pid,
				progressInterval: "20 millis",
				timeout: "60 seconds"
			})
		)
	);
	await exited;
	expect(error.code).toBe("process_exited");
	expect(error.message).toContain(`process ${pid}`);
	expect(error.message).toContain("booting engine");
	expect(error.bootProgress?.phase).toBe("booting_engine");
	expect(Date.now() - startedAt).toBeLessThan(15_000);
});

it("reports progress through the caller's effect without changing the result", async () => {
	const calls = await Effect.runPromise(
		Effect.gen(function* () {
			const count = yield* Ref.make(0);
			yield* readiness(
				{
					endpoint: "http://127.0.0.1:30001",
					onProgress: () => Ref.update(count, (value) => value + 1),
					timeout: "1 second"
				},
				() => true
			);
			return yield* Ref.get(count);
		})
	);
	expect(calls).toBe(1);
});

it("passes the clean World Partition startup switch only when asked", () => {
	const request = {
		mode: { kind: "normal" as const },
		projectDescriptor: "C:/Fixture/Fixture.uproject"
	};
	expect(unrealProjectLaunchArguments({ ...request, worldPartitionRegions: "none" })).toContain(
		unrealCleanWorldPartitionStartupArgument
	);
	expect(unrealCleanWorldPartitionStartupArgument).toBe(
		"-ini:EditorPerProjectUserSettings:[/Script/Engine.WorldPartitionEditorPerProjectUserSettings]:bDisableLoadingOfLastLoadedRegions=True"
	);
	for (const worldPartitionRegions of ["restore", undefined] as const)
		expect(
			unrealProjectLaunchArguments({
				...request,
				...(worldPartitionRegions === undefined ? undefined : { worldPartitionRegions })
			})
		).not.toContain(unrealCleanWorldPartitionStartupArgument);
});
