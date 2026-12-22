# Scene overrides

`@ue-shed/scene` provides non-destructive, lease-scoped Unreal scene overrides for both Editor
visual captures and Runtime (Test/PIE/Game) performance testing. The separately enabled
`UEShedScene` plugin splits cleanly into two modules:

- **`UEShedScene` (Runtime)** — works in packaged Test/Development builds, PIE, and Editor worlds.
  Advertises `scene.overrides.v1`.
- **`UEShedSceneEditor` (Editor)** — adds editor-only preview reveal, active Level Editor viewport
  overrides, and shader/asset/distance-field compilation draining. Advertises
  `scene.overrides.editor.v1`.

Consistent with UE Shed's [base, not constraints](../vision-and-architecture.md#base-not-constraints)
rule, `@ue-shed/scene` ships zero built-in capture presets or benchmark profiles. Hosts compose the
primitives they need for each workflow.

## Capabilities and wire contract

The wire contract is `ue-shed-scene-overrides/1.0`, checked by canonical JSON Schemas and shared
fixtures under `packages/protocol/contracts/scene/overrides/v1/`.

### `describe`

Inspects an active `editor`, `game`, or `pie` world (`targetWorld`: `active_editor`, `active_game`,
or `active_pie`) and reports:

- World identity (`worldId`, `worldType`, `mapPath`, `projectName`, `mapPackageDirty`)
- Runtime identity (`producerKind`, `engineVersion`, `rhiName`, `featureLevel`)
- Capabilities (`editorModule`, engine-specific `availableShowFlags`,
  `supportsWorldRenderingToggle`, `supportsPsoCache`, `supportsAssetCompilation`)
- Current `Scalability::FQualityLevels` and `hash`, display settings (`UGameUserSettings` +
  `r.ScreenPercentage`), readiness counters (`IStreamingManager`, `FShaderPipelineCache`, and in
  editor builds `FAssetCompilingManager`, `GShaderCompilingManager`, `GDistanceFieldAsyncQueue`),
  atmosphere/lighting/post-process contributor counts, and active lease ownership.

### `flush`

Explicit, bounded synchronization on demand without baking settle heuristics into overrides:

- `streaming`: `stream_all` or `block_pending` via `IStreamingManager`
- `pso`: `drain`, `drain_then_pause`, `pause`, or `resume` via `FShaderPipelineCache`
- `assetCompilation` (Editor only): `FAssetCompilingManager::FinishAllCompilation`
- `recaptureSky`: `UWorld::UpdateAllSkyCaptures()`

### `acquire` / `replace` / `poll` / `release`

Leased, non-destructive override categories:

- **View-local (concurrent across leases, zero map dirtying)** via `FWorldSceneViewExtension`:
    - `showFlags`: arbitrary engine show flags validated against `FEngineShowFlags::FindIndexByName`
      (for example `Fog`, `Cloud`, `Atmosphere`, `VolumetricFog`, `MotionBlur`, `Bloom`) without
      calling `EnableOverrideEngineShowFlags` (so `UEShedCameras` never sees `viewport_locked`).
    - `postProcess`: `fixedEV100`, `autoExposureBias`, `bloomIntensity`, `vignetteIntensity`,
      `ambientOcclusionIntensity`, `motionBlurAmount`, `depthOfFieldFstop`,
      `localExposureContrastScale`.
    - `visibility`: view-local `hide` or `show_only` rules (`actor_guid`, `actor_path`, `class_path`,
      `actor_tag`) with `protect` exemptions applied to `View.HiddenPrimitives` /
      `View.ShowOnlyPrimitives` (including Nanite meshes).
    - `lodDistanceFactor`: per-view LOD distance scaling.
    - `time`: `live`, `freeze_materials`, `freeze_materials_and_ticks`, or `fixed`
      (`fixedWorldTimeSeconds`).
- **Global (serialized to one active global owner at a time; returns `global_conflict` on
  contention)**:
    - `worldRendering` (Game/PIE runtime): toggles `UGameViewportClient::bDisableWorldRendering` for
      isolated CPU/simulation benchmarking.
    - `screenMessages`: toggles `GAreScreenMessagesEnabled`.
    - `scalability`: applies `Scalability::FQualityLevels` (`overall` and per-group overrides).
    - `display`: `resolution`, `windowMode`, `vsync`, `frameRateLimit`, `dynamicResolution`, and
      `screenPercentage`.
    - `cvars`: arbitrary writable console variables with saved value and priority restoration
      (rejects unknown and `ECVF_ReadOnly` variables up front).
    - `psoBatching`: `unchanged`, `fast`, or `paused`.
    - `editorPreviews` (Editor only): reveals editor-only preview child actors transiently without
      dirtying map packages (suspends around package saves).
    - `editorViewport` (Editor only): temporary `viewMode`, `fixedEV100`, and `gameView` overrides.

## Ownership, restoration, and safety

- Every lease requires the current `worldId` returned by `describe` and renews for 1–120 seconds.
  Abandoned leases expire automatically, and world teardown or module shutdown releases active
  leases.
- Restoration verifies that externally modified state (CVars, scalability levels, world rendering
  flag, screen messages, or editor viewport settings) is preserved rather than clobbered and
  reported as `restoration_conflict`.
- `withSceneOverrides(overrides, use, options)` runs guarded work with scoped renewal and reports
  expected restoration failures as typed `SceneOverrideError` values without hiding caller defects,
  cleanup defects, or interruption.

## SDK and CLI usage

```ts
import { Effect, Layer } from "effect";
import { RemoteControlClientLive } from "@ue-shed/unreal-connection";
import { describeScene, flushScene, sceneOverridesLayer, withSceneOverrides } from "@ue-shed/scene";

const live = sceneOverridesLayer(endpoint).pipe(Layer.provide(RemoteControlClientLive));

const program = Effect.gen(function* () {
	const scene = yield* describeScene("active_editor");
	return yield* withSceneOverrides(
		{
			world: scene.world,
			showFlags: [
				{ name: "Fog", enabled: false },
				{ name: "Cloud", enabled: false }
			],
			postProcess: { fixedEV100: 0, vignetteIntensity: 0 }
		},
		() =>
			flushScene({
				world: scene.world,
				streaming: { mode: "stream_all", timeLimitMs: 10000 }
			})
	);
}).pipe(Effect.provide(live));
```

From the CLI:

```bash
ue-shed scene describe --endpoint http://127.0.0.1:30010 --target-world active_editor
ue-shed scene request ./overrides.json --endpoint http://127.0.0.1:30010
```

## Verification

Portable tests cover schema conformance, capability gating (`scene.overrides.v1` and
`scene.overrides.editor.v1`), lost-response idempotent retry, `TestClock` lease renewal, defect and
interruption preservation, and CLI E2E execution. Native automation tests (`UEShed.Scene.Contract`,
`UEShed.Scene.DescribeAndFlush`, `UEShed.Scene.OverridesAndLifecycle`,
`UEShed.Scene.EditorComposition`) are verified on both UE 5.7 and UE 5.8.
