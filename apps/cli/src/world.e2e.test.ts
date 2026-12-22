import { WorldRequest, worldPreparationContract, worldPreparationContract11 } from "@ue-shed/world";
import { Schema } from "effect";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, it } from "vitest";
import { parseRecord, runInProcessCli } from "./cli-in-process.test-support.js";
const isString = Schema.is(Schema.String);
const decodeWorldRequest = Schema.decodeUnknownSync(WorldRequest);

const RemoteControlCall = Schema.Struct({
	functionName: Schema.String,
	parameters: Schema.Record(Schema.String, Schema.Json)
});
const ServerAddress = Schema.Struct({ port: Schema.Int });
const decodeRemoteControlCall = Schema.decodeUnknownSync(RemoteControlCall);
const decodeServerAddress = Schema.decodeUnknownSync(ServerAddress);

it("negotiates world preparation and prints native evidence through the CLI commands", async () => {
	const calls: string[] = [];
	const world = {
		worldId: "world",
		mapPath: "/Game/Test",
		projectName: "Test",
		partitioned: true,
		streamingEnabled: true
	};
	const server = createServer(async (request, response) => {
		try {
			let body = "";
			for await (const chunk of request) body += String(chunk);
			const call = decodeRemoteControlCall(JSON.parse(body));
			calls.push(call.functionName);
			let result: Schema.Json;
			if (call.functionName === "GetCapabilityManifest")
				result = {
					schemaVersion: 1,
					producerKind: "unreal_editor",
					capabilities: ["world.preparation.v1", "world.preparation.spatial.v1"],
					worldPreparationObjectPath:
						"/Script/UEShedWorldEditor.Default__UEShedWorldLibrary"
				};
			else {
				const raw = call.parameters.RequestJson;
				if (!isString(raw)) throw new Error("RequestJson must be a JSON string");
				const operation = decodeWorldRequest(JSON.parse(raw));
				expect(operation.action).toBe("describe");
				result =
					operation.contract.version.minor === 1
						? {
								status: "described",
								world,
								editorWorldBounds: {
									center: { x: 0, y: 0, z: 0 },
									extent: { x: 10000, y: 10000, z: 2000 }
								},
								dataLayers: [],
								dataLayersTruncated: false
							}
						: { status: "described", world };
			}
			response.writeHead(200, { "content-type": "application/json" });
			response.end(JSON.stringify({ ResultJson: JSON.stringify(result) }));
		} catch (error) {
			response.writeHead(400);
			response.end(String(error));
		}
	});
	const root = await mkdtemp(join(tmpdir(), "ue-shed-world-cli-"));
	try {
		await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
		const address = decodeServerAddress(server.address());
		const path = join(root, "describe.json");
		await writeFile(
			path,
			JSON.stringify({ contract: worldPreparationContract, action: "describe" })
		);
		const result = await runInProcessCli([
			"world",
			"request",
			path,
			"--endpoint",
			`http://127.0.0.1:${address.port}`
		]);
		expect(result.status, result.stderr).toBe(0);
		expect(parseRecord(result.stdout)).toEqual({ status: "described", world });
		const path11 = join(root, "describe-11.json");
		await writeFile(
			path11,
			JSON.stringify({ contract: worldPreparationContract11, action: "describe" })
		);
		const result11 = await runInProcessCli([
			"world",
			"request",
			path11,
			"--endpoint",
			`http://127.0.0.1:${address.port}`
		]);
		expect(result11.status, result11.stderr).toBe(0);
		expect(parseRecord(result11.stdout)).toMatchObject({
			status: "described",
			world,
			editorWorldBounds: { extent: { x: 10000, y: 10000, z: 2000 } },
			dataLayers: [],
			dataLayersTruncated: false
		});
		expect(calls).toEqual([
			"GetCapabilityManifest",
			"ExecuteWorldPreparation",
			"GetCapabilityManifest",
			"ExecuteWorldPreparation"
		]);
	} finally {
		server.closeAllConnections();
		await new Promise<void>((resolve) => server.close(() => resolve()));
		await rm(root, { recursive: true, force: true });
	}
}, 20000);
