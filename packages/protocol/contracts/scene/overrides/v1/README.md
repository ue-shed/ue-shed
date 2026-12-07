# Scene overrides wire contract (v1.0)

`ue-shed-scene-overrides` version `1.0` defines the language-neutral JSON contract between external
clients (`@ue-shed/scene`, CLI, hosts) and `UEShedScene` (`ExecuteSceneOverrides`).

- **Runtime capability**: `scene.overrides.v1` at `/Script/UEShedScene.Default__UEShedSceneLibrary`
- **Editor capability**: `scene.overrides.editor.v1` (enables `assetCompilation` flush,
  `editorPreviews`, and `editorViewport`)

## Actions

- `describe`: read-only snapshot of target world identity, runtime/RHI info, available show flags,
  `Scalability::FQualityLevels` + hash, display/frame-pacing state, streaming/PSO/compile
  readiness, loaded atmosphere/lighting/post-process contributors, and active leases.
- `flush`: opt-in bounded resource flushing (content streaming, PSO precompile drain/pause,
  editor asset/shader/distance-field compilation, SkyLight recapture).
- `acquire` / `replace` / `poll` / `release`: lease-scoped, restorable overrides (`showFlags`,
  `postProcess`, `visibility`, `lodDistanceFactor`, `time`, `worldRendering`, `screenMessages`,
  `scalability`, `display`, `cvars`, `psoBatching`, plus editor-only `editorPreviews` and
  `editorViewport`).

## Invariants

- All requests reject unknown/excess fields (`additionalProperties: false`).
- View-extension overrides never call `FEditorViewportClient::EnableOverrideEngineShowFlags`, so
  they compose alongside `UEShedCameras` without triggering `viewport_locked`.
- No action dirties map or actor packages.
- External changes to process-global state (`scalability`, `display`, `cvars`, `screenMessages`,
  `worldRendering`, `psoBatching`, `editorViewport`) are preserved and reported as
  `restoration_conflict` on release.
