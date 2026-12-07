import { SceneRequest, sceneOverridesContract } from "@ue-shed/scene";
import { Schema } from "effect";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, it } from "vitest";
import { parseRecord, runInProcessCli } from "./cli-in-process.test-support.js";

const isString = Schema.is(Schema.String);
const decodeSceneRequest = Schema.decodeUnknownSync(SceneRequest);

const RemoteControlCall = Schema.Struct({
	functionName: Schema.String,
	parameters: Schema.Record(Schema.String, Schema.Json)
});
const ServerAddress = Schema.Struct({ port: Schema.Int });
const decodeRemoteControlCall = Schema.decodeUnknownSync(RemoteControlCall);
const decodeServerAddress = Schema.decodeUnknownSync(ServerAddress);

const describedPayload = {
	status: "described",
	world: {
		worldId: "world",
		worldType: "editor",
		mapPath: "/Game/Test",
		projectName: "Test",
		mapPackageDirty: false
	},
	runtime: {
		producerKind: "unreal_editor",
		engineVersion: "5.7.0",
		rhiName: "D3D12",
		featureLevel: "SM6"
	},
	capabilities: {
		editorModule: true,
		availableShowFlags: ["Fog", "Cloud"],
		supportsWorldRenderingToggle: false,
		supportsPsoCache: true,
		supportsAssetCompilation: true
	},
	scalability: {
		levels: {
			resolutionQuality: 100,
			viewDistanceQuality: 3,
			antiAliasingQuality: 3,
			shadowQuality: 3,
			globalIlluminationQuality: 3,
			reflectionQuality: 3,
			postProcessQuality: 3,
			textureQuality: 3,
			effectsQuality: 3,
			foliageQuality: 3,
			shadingQuality: 3,
			landscapeQuality: 3
		},
		hash: 42
	},
	display: {
		resolution: { width: 1920, height: 1080 },
		windowMode: "windowed",
		vsync: false,
		frameRateLimit: 0,
		dynamicResolution: false,
		screenPercentage: 100
	},
	readiness: {
		wantingStreamingResources: 0,
		psoPrecompilesRemaining: 0,
		psoBatchingPaused: false
	},
	contributors: {
		directionalLights: 1,
		skyLights: 1,
		realTimeSkyLights: 0,
		skyAtmospheres: 1,
		volumetricClouds: 0,
		exponentialHeightFogs: 1,
		localFogVolumes: 0,
		postProcessVolumes: 1
	},
	activeLeases: {
		total: 0,
		viewOnly: 0,
		globalOwner: null
	}
};

it("negotiates scene overrides and prints native output through CLI describe and request commands", async () => {
	const calls: string[] = [];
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
					capabilities: ["scene.overrides.v1", "scene.overrides.editor.v1"],
					sceneOverridesObjectPath: "/Script/UEShedScene.Default__UEShedSceneLibrary"
				};
			else {
				const raw = call.parameters.RequestJson;
				if (!isString(raw)) throw new Error("RequestJson must be a JSON string");
				const operation = decodeSceneRequest(JSON.parse(raw));
				expect(operation.action).toBe("describe");
				result = describedPayload;
			}
			response.writeHead(200, { "content-type": "application/json" });
			response.end(JSON.stringify({ ResultJson: JSON.stringify(result) }));
		} catch (error) {
			response.writeHead(400);
			response.end(String(error));
		}
	});
	const root = await mkdtemp(join(tmpdir(), "ue-shed-scene-cli-"));
	try {
		await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
		const address = decodeServerAddress(server.address());
		const endpoint = `http://127.0.0.1:${address.port}`;

		const described = await runInProcessCli([
			"scene",
			"describe",
			"--endpoint",
			endpoint,
			"--target-world",
			"active_editor"
		]);
		expect(described.status, described.stderr).toBe(0);
		expect(parseRecord(described.stdout)).toEqual(describedPayload);

		const path = join(root, "describe.json");
		await writeFile(
			path,
			JSON.stringify({ contract: sceneOverridesContract, action: "describe" })
		);
		const requested = await runInProcessCli(["scene", "request", path, "--endpoint", endpoint]);
		expect(requested.status, requested.stderr).toBe(0);
		expect(parseRecord(requested.stdout)).toEqual(describedPayload);
		expect(calls).toEqual([
			"GetCapabilityManifest",
			"ExecuteSceneOverrides",
			"GetCapabilityManifest",
			"ExecuteSceneOverrides"
		]);
	} finally {
		server.closeAllConnections();
		await new Promise<void>((resolve) => server.close(() => resolve()));
		await rm(root, { recursive: true, force: true });
	}
}, 20000);
