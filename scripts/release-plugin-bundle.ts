import { join } from "node:path";
import {
	buildPluginBundle,
	GAME_TEXT_PLUGIN_IDS,
	GAME_TEXT_UNREAL_RANGE,
	AUTHORING_AUTOMATION_PLUGIN_IDS,
	MAP_REVIEW_PLUGIN_IDS,
	CAMERA_AUTHORING_PLUGIN_IDS,
	EDITOR_HOST_PLUGIN_IDS,
	NIAGARA_PLUGIN_IDS,
	OBSERVATORY_PLUGIN_IDS,
	SCENE_PLUGIN_IDS
} from "./plugin-bundle.ts";
import { validatePublicPluginBundle } from "./plugin-bundle.ts";
import { PUBLIC_VERSION } from "./pack-public-packages.ts";

const repositoryRoot = join(import.meta.dirname, "..");
const preset = process.argv[2];

function releaseArgument(name: string) {
	const index = process.argv.indexOf(`--${name}`);
	const value = index === -1 ? undefined : process.argv[index + 1];
	if (value === undefined) throw new Error(`Public plugin release requires --${name} <value>.`);
	return value;
}
const presets = {
	"game-text": {
		directory: "plugins-game-text",
		plugins: GAME_TEXT_PLUGIN_IDS,
		stem: `ue-shed-plugins-game-text-${PUBLIC_VERSION}`
	},
	full: { directory: "plugins", plugins: undefined, stem: `ue-shed-plugins-${PUBLIC_VERSION}` },
	"map-review": {
		directory: "plugins-map-review",
		plugins: MAP_REVIEW_PLUGIN_IDS,
		stem: `ue-shed-plugins-map-review-${PUBLIC_VERSION}`
	},
	"camera-authoring": {
		directory: "plugins-camera-authoring",
		plugins: CAMERA_AUTHORING_PLUGIN_IDS,
		stem: `ue-shed-plugins-camera-authoring-${PUBLIC_VERSION}`
	},
	"authoring-automation": {
		directory: "plugins-authoring-automation",
		plugins: AUTHORING_AUTOMATION_PLUGIN_IDS,
		stem: `ue-shed-plugins-authoring-automation-${PUBLIC_VERSION}`
	},
	"editor-host": {
		directory: "plugins-editor-host",
		plugins: EDITOR_HOST_PLUGIN_IDS,
		stem: `ue-shed-plugins-editor-host-${PUBLIC_VERSION}`
	},
	niagara: {
		directory: "plugins-niagara",
		plugins: NIAGARA_PLUGIN_IDS,
		stem: `ue-shed-plugins-niagara-${PUBLIC_VERSION}`
	},
	observatory: {
		directory: "plugins-observatory",
		plugins: OBSERVATORY_PLUGIN_IDS,
		stem: `ue-shed-plugins-observatory-${PUBLIC_VERSION}`
	},
	scene: {
		directory: "plugins-scene",
		plugins: SCENE_PLUGIN_IDS,
		stem: `ue-shed-plugins-scene-${PUBLIC_VERSION}`
	}
} as const;

if (
	preset !== "game-text" &&
	preset !== "full" &&
	preset !== "map-review" &&
	preset !== "camera-authoring" &&
	preset !== "authoring-automation" &&
	preset !== "editor-host" &&
	preset !== "niagara" &&
	preset !== "observatory" &&
	preset !== "scene"
) {
	throw new Error(
		"Usage: node scripts/release-plugin-bundle.ts <game-text|full|map-review|camera-authoring|authoring-automation|editor-host|niagara|observatory|scene>"
	);
}

const selected = presets[preset];
const candidateManifest = releaseArgument("candidate-manifest");
const sourceCommit = releaseArgument("commit");
const sourceRef = releaseArgument("ref");
const result = await buildPluginBundle({
	candidateManifest,
	...(preset === "game-text" ? { legacyCore: true, unreal: GAME_TEXT_UNREAL_RANGE } : undefined),
	output: join(repositoryRoot, "out", "releases", PUBLIC_VERSION, selected.directory),
	releaseVersion: PUBLIC_VERSION,
	releaseAssetStem: selected.stem,
	requestedPlugins: selected.plugins,
	sourceCommit,
	sourceRef
});

await validatePublicPluginBundle(result);

console.log(
	`Built ${result.manifest.plugins.length} Unreal plugin sources for suite ${PUBLIC_VERSION}.`
);
