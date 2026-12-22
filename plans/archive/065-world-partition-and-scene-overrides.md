# Plan 065: World Partition Spatial Loading & Composable Scene Overrides

> **Executor instructions**: Follow this plan in order. Before editing, read `AGENTS.md`,
> `docs/README.md`, `docs/vision-and-architecture.md`, `docs/products/world-preparation.md`,
> `docs/products/camera-rendering.md`, `docs/products/unreal-automation.md`,
> `docs/engineering/testing.md`, and `docs/engineering/types-and-errors.md`. Verify every Unreal
> API against both UE 5.7 and UE 5.8 `Engine/Source`. Never copy Epic source text. Never introduce
> studio-project names, paths, assets, schemas, presets, or assumptions. Run targeted checks while
> iterating, then `pnpm run check:precommit` and `pnpm test:unreal-plugins` on both UE 5.7 and
> UE 5.8.
>
> **Drift check (run before each phase)**:
> `git diff origin/main...HEAD -- packages/protocol/contracts/world packages/protocol/contracts/scene packages/world packages/scene unreal/Plugins/UEShedCore unreal/Plugins/UEShedWorld unreal/Plugins/UEShedScene apps/cli/src/commands`

## Status

- **State**: DONE — Core phases 1–6 and all 4 folded companion improvements integrated and verified
  across UE 5.7 and UE 5.8 (13 plugins, 66 native automation tests passing on both engines),
  `pnpm run check:precommit`, `pnpm run test:release`, and targeted Vitest/CLI E2E suites.
- **Priority**: P1
- **Effort**: XL
- **Risk**: MEDIUM. World Partition loading runs heavy synchronous work on the editor game thread
  and unloading can clear undo history / schedule GC. Scene overrides touch renderer view
  extensions, scalability, display settings, and console variables in both Editor and Runtime
  (Test/PIE) worlds; leaked leases or clobbered CVar priorities would corrupt subsequent runs.
  Nothing in v1 writes map or asset packages.
- **Depends on**: `UEShedCore` capability manifest & editor world control, `UEShedWorld` 1.0,
  `UEShedCameras` render sessions, `UEShedAutomation` profiling boundary.
- **Category**: product
- **Planned at**: `main`, 2026-12-07

## Context

External automation hosts compose UE Shed primitives for two distinct classes of workflows:

1. **Unattended editor visual captures** (map overviews, building/asset shots, review sets):
   opening a World Partition map on a fresh machine leaves all spatially loaded actors unloaded
   because Unreal restores editor regions only from local `UWorldPartitionEditorPerProjectUserSettings`.
   Callers also need non-destructive control over rendering & scene state (clouds, fog, atmosphere,
   post-processing, scalability, custom sky/weather actor visibility, material/tick freezing, and
   shader/texture readiness) without dirtying `.umap` or external actor packages.
2. **Runtime CPU & graphics performance testing** (Test builds and PIE, paired with
   `UEShedAutomation` CSV Profiler / Unreal Insights): eliminating GPU bottlenecks and run-to-run
   noise (resolution/screen percentage, VSync, frame cap, DynamicRes, Scalability lock + hash,
   PSO precompile drain/pause, content streaming flush) and isolating GameThread vs. RenderThread
   CPU cost (`bDisableWorldRendering`, per-subsystem show-flag/CVar ablation).

UE Shed follows **base, not constraints**: it ships composable, lease-scoped, restorable engine
primitives and truthful evidence — never hardcoded studio presets or mandatory capture pipelines.

This plan extends **`/world`** (`UEShedWorld` + `@ue-shed/world`) for whole-world and nested
World Partition loading, and introduces **`/scene`** (`UEShedScene` Runtime + `UEShedSceneEditor`
Editor + `@ue-shed/scene`) for non-destructive rendering, visibility, time, scalability, display,
CVar, and render-readiness control.

## Engine facts (verified 2026-12-07 against local UE 5.7 and UE 5.8 `Engine/Source`)

| Fact                                                                                                                                                                                                                                                                                                                       | UE 5.7                                                                                                 | UE 5.8                                                                                                 |
| -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------ |
| `FLoaderAdapterAlwaysLoadedActors` loads non-spatial actors only by default                                                                                                                                                                                                                                                | `WorldPartition.cpp:250`                                                                               | `WorldPartition.cpp:268`                                                                               |
| Editor restores regions from per-machine `UWorldPartitionEditorPerProjectUserSettings::GetEditorLoadedRegions`                                                                                                                                                                                                             | `WorldPartition.cpp:2387`                                                                              | `WorldPartition.cpp:2438`                                                                              |
| `ILoaderAdapterSpatial::HandleIntersectingContainer` recurses into loaded child WP containers (`IsChildContainerInstance()`)                                                                                                                                                                                               | `LoaderAdapterSpatial.cpp:44`                                                                          | `LoaderAdapterSpatial.cpp:44`                                                                          |
| Editor WP minimap creates persistent regions via `CreateEditorLoaderAdapter<FLoaderAdapterShape>` + `SetUserCreated(true)`                                                                                                                                                                                                 | `SWorldPartitionEditorGrid2D.cpp:682`                                                                  | `SWorldPartitionEditorGrid2D.cpp:704`                                                                  |
| `ShouldRenderVolumetricCloud` gates clouds, cloud shadows, cloud Sky AO, and SkyLight cloud capture on `EngineShowFlags.Atmosphere && EngineShowFlags.Cloud && r.VolumetricCloud > 0`                                                                                                                                      | `VolumetricCloudRendering.cpp:299`                                                                     | `VolumetricCloudRendering.cpp:306`                                                                     |
| `ShouldRenderFog` gates height fog on `EngineShowFlags.Fog && r.Fog == 1`                                                                                                                                                                                                                                                  | `FogRendering.cpp:642`                                                                                 | `FogRendering.cpp:948`                                                                                 |
| `ShouldRenderVolumetricFog` gates volumetric fog on `ShouldRenderFog && EngineShowFlags.VolumetricFog && r.VolumetricFog`                                                                                                                                                                                                  | `VolumetricFog.cpp:1200`                                                                               | `VolumetricFog.cpp:1353`                                                                               |
| `ShouldRenderLocalFogVolume` gates local fog volumes on `EngineShowFlags.Fog && r.LocalFogVolume > 0`                                                                                                                                                                                                                      | `LocalFogVolumeRendering.cpp:115`                                                                      | `LocalFogVolumeRendering.cpp:115`                                                                      |
| `ShouldRenderSkyAtmosphere` gates sky atmosphere on `EngineShowFlags.Atmosphere && r.SkyAtmosphere > 0` (UE 5.8 also adds `EngineShowFlags.DeferredAtmospherePass`)                                                                                                                                                        | `SkyAtmosphereRendering.cpp:409`                                                                       | `SkyAtmosphereRendering.cpp:488`                                                                       |
| `FEditorViewportClient::Draw` runs `OverrideShowFlagsFunc` before `ViewExtensions::SetupViewFamily`; `CalcSceneView` runs `SetupView` after `EndFinalPostprocessSettings`                                                                                                                                                  | `EditorViewportClient.cpp:4600, 4643`                                                                  | `EditorViewportClient.cpp:4808, 4854`                                                                  |
| `FEditorViewportClient::Draw` draws `DrawStatsHUD` / `OnGetOnScreenMessages` / `FRendererOnScreenNotification` onto `DebugCanvas` when `GAreScreenMessagesEnabled` is true; `FCanvas::Flush_GameThread(true)` renders queued elements rather than discarding them; `SceneRendering` checks `EngineShowFlags.OnScreenDebug` | `EditorViewportClient.cpp:4848`, `UnrealEngine.cpp:13286`, `Canvas.cpp:870`, `SceneRendering.cpp:4627` | `EditorViewportClient.cpp:5059`, `UnrealEngine.cpp:13286`, `Canvas.cpp:870`, `SceneRendering.cpp:4627` |
| Nanite GPU primitive filter (`FPrimitiveFilter_CS`) natively enforces `View.HiddenPrimitives` and `View.ShowOnlyPrimitives` (`HAS_HIDDEN_PRIMITIVES_LIST`, `HAS_SHOW_ONLY_PRIMITIVES_LIST`)                                                                                                                                | `NaniteCullRaster.cpp:662, 3982`                                                                       | `NaniteCullRaster.cpp:662, 3982`                                                                       |
| `UGameViewportClient::Draw` invokes `ViewExtensions::SetupViewFamily` in Runtime/PIE and skips `FSceneRenderer` when `bDisableWorldRendering` is set                                                                                                                                                                       | `GameViewportClient.cpp:1486, 1967`                                                                    | `GameViewportClient.cpp:1586, 2067`                                                                    |
| `FEngineShowFlags::FindIndexByName` / `SetSingleFlag` / `GetSingleFlag` resolve show flags dynamically by engine name                                                                                                                                                                                                      | `ShowFlags.h:159, 302, 308`                                                                            | `ShowFlags.h:160, 302, 308`                                                                            |
| `Scalability::FQualityLevels` exposes all 12 quality axes + `GetHash()` in Runtime `Engine`                                                                                                                                                                                                                                | `Scalability.h:27`                                                                                     | `Scalability.h:27`                                                                                     |
| `FShaderPipelineCache::NumPrecompilesRemaining`, `SetBatchMode`, `PauseBatching`, `ResumeBatching` live in Runtime `RenderCore`                                                                                                                                                                                            | `ShaderPipelineCache.h:112`                                                                            | `ShaderPipelineCache.h:111`                                                                            |
| `IStreamingManager::StreamAllResources`, `BlockTillAllRequestsFinished`, `GetNumWantingResources` live in Runtime `Engine`                                                                                                                                                                                                 | `ContentStreaming.h:204`                                                                               | `ContentStreaming.h:205`                                                                               |
| `FAssetCompilingManager::GetNumRemainingAssets`, `GetRegisteredManagers`, `FinishAllCompilation` report & drain editor async compilation                                                                                                                                                                                   | `AssetCompilingManager.h:66`                                                                           | `AssetCompilingManager.h:64`                                                                           |

### Critical compatibility & composition invariants

1. **Never use `FEditorViewportClient::EnableOverrideEngineShowFlags()` in `UEShedScene`**:
   `OverrideShowFlagsFunc` is a single-slot delegate, and `UEShedCameras` rejects sessions with
   `viewport_locked` if it is already enabled (`UEShedCameraRenderSession.cpp:1161`). Using
   `FWorldSceneViewExtension` avoids this collision completely and works uniformly across Editor
   Viewport, HighResScreenshot, `offscreen_viewport`, `USceneCaptureComponent2D`, and Runtime/PIE
   `UGameViewportClient`.
2. **Sparse view-extension patches**: `UEShedScene`'s `FWorldSceneViewExtension` writes only the
   exact show flags and post-process fields requested in the active lease, and scopes
   `IsActiveThisFrame` strictly to the target `UWorld` so it never leaks into material/Blueprint
   editors or thumbnails and composes cleanly alongside `UEShedCameras`.
3. **Zero map/asset dirtying**: No action in `/world` 1.1 or `/scene` 1.0 dirties a `.umap` or
   external actor package. `editorPreviews` reuses the reference-counted PreSave/PostSave restore
   pattern proven in `FUEShedEditorPreviews`.
4. **No streaming telemetry in `/scene`**: Per `docs/products/unreal-automation.md`, performance
   measurement stays in Unreal's CSV Profiler and Unreal Insights (`UEShedAutomation`). `/scene`
   controls graphics/readiness state and emits low-volume snapshots/provenance hashes only.

## Architecture & Domain Boundaries

| Domain        | Native Plugin(s)                                       | TS Package                                      | Responsibility                                                                                                                                                                                                      |
| ------------- | ------------------------------------------------------ | ----------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `/core`       | `UEShedCore` + `UEShedCoreEditor`                      | `@ue-shed/engine`, `@ue-shed/unreal-connection` | Capability discovery, world/process identity, `OpenMap`/`BeginOpenMap`, foreground leases                                                                                                                           |
| `/world`      | `UEShedWorld` (Editor)                                 | `@ue-shed/world`                                | World Partition residency (regions, whole-world bounds, actors+context, nested Level Instances), Data Layers                                                                                                        |
| `/scene`      | `UEShedScene` (Runtime) + `UEShedSceneEditor` (Editor) | `@ue-shed/scene`                                | Non-destructive render/scene overrides (show flags, post-process, visibility, time freeze, scalability, display/pacing, CVars, `worldRendering`, PSO/streaming/compile readiness & flush, editor previews/viewport) |
| `/cameras`    | `UEShedCameras` + `UEShedCamerasEditor`                | `@ue-shed/cameras`                              | Camera poses, settling, viewport/offscreen/SceneCapture frame capture, Review sets, map tile pyramids                                                                                                               |
| `/automation` | `UEShedAutomation` (Runtime)                           | `@ue-shed/unreal-connection`                    | Players, Enhanced Input injection, owned CSV profiler / profiling lifecycle                                                                                                                                         |

Intended consumer composition (purely caller-owned; UE Shed prescribes no preset or order):

```ts
// Editor visual automation
yield * openMap(mapPath);
yield *
	withPreparedWorld(worldPolicy, () =>
		withSceneOverrides(scenePolicy, (scene) =>
			Effect.gen(function* () {
				yield* scene.flush(flushPolicy);
				return yield* runCapture();
			})
		)
	);

// Runtime Test/PIE CPU performance benchmark
yield *
	withSceneOverrides(cpuBenchmarkGraphicsPolicy, (scene) =>
		Effect.gen(function* () {
			const provenance = yield* scene.describe;
			yield* scene.flush({
				streaming: { timeLimitMs: 10000 },
				pso: { mode: "drain_then_pause", timeLimitMs: 30000 }
			});
			return yield* runCsvProfiledScenario(provenance);
		})
	);
```

---

## Design

### Track 1: `UEShedWorld` + `@ue-shed/world` (`ue-shed-world-preparation` 1.1)

Existing `1.0` requests and responses stay 100% backward-compatible. `UEShedCore` continues
advertising `world.preparation.v1` and adds `world.preparation.spatial.v1` when the 1.1 surface
is present.

1. **Enriched `describe` (1.1)**:
    - Adds `editorWorldBounds` (`WorldRegion | null`, from `UWorldPartition::GetEditorWorldBounds()`)
      and `dataLayers` (array of `{ assetPath, parentAssetPath, loaded, visible, effectiveLoaded, effectiveVisible }`,
      bounded at 512 entries with explicit `dataLayersTruncated: boolean`).
2. **Spatial & whole-world loading via `FLoaderAdapterShape`**:
    - New target variant: `{ kind: "world_bounds" }` (resolves to `GetEditorWorldBounds()` or
      `FBox(FVector(-HALF_WORLD_MAX), FVector(HALF_WORLD_MAX))` when bounds are invalid on a
      non-empty partitioned world).
    - Optional `loaderMode: "actor_list" | "spatial"` (default `"actor_list"` for 1.0 parity;
      `"spatial"` uses `FLoaderAdapterShape` per target box).
    - Optional `includeNestedContainers: boolean` (default `false` for 1.0 parity; allowed when
      `loaderMode === "spatial"`, leveraging `ILoaderAdapterSpatial::HandleIntersectingContainer`).
    - Optional `detail: "actors" | "summary"` (default `"actors"` for 1.0 parity). `"summary"`
      returns `actors: []` plus a `summary` object (`totalDescriptors`, `loaded`, `registered`,
      `unloaded`, `nestedContainers`, `dataLayerBlocked`) so loading a 200k-actor map does not blow
      up Remote Control payload limits or require a 100k `maximumActors` ceiling.
    - Optional `persistence: "lease" | "editor_region"` (default `"lease"`). `"lease"` owns a
      transient `TUniquePtr<FLoaderAdapterShape>` and unloads cleanly on release/expiry/world
      change/PIE. `"editor_region"` explicitly creates a user-visible
      `UWorldPartitionEditorLoaderAdapter` (`SetUserCreated(true)`) matching the WP minimap UI.
3. **Async whole-world load (`beginAcquire` / `poll` with `status: "loading"`)**:
    - Optional `execution: "sync" | "async"` on `acquire` (default `"sync"`). When `"async"`, the
      plugin slices spatial bounds into bounded grid chunks and advances one chunk per editor tick
      (`FTSTicker`), reporting `status: "loading"` + `{ completedChunks, totalChunks, loadedActors }`
      on `poll` until `status: "ready" | "blocked"`, avoiding Remote Control HTTP timeouts on huge
      maps while keeping cancellation/release responsive between chunks.

### Track 2: `UEShedScene` (Runtime + Editor) + `@ue-shed/scene` (`ue-shed-scene-overrides` 1.0)

#### Capability advertisement (`UEShedCore`)

- When `UEShedScene` (Runtime) is loaded:
    - `sceneOverridesObjectPath`: `"/Script/UEShedScene.Default__UEShedSceneLibrary"`
    - Capability: `scene.overrides.v1`
- When `UEShedSceneEditor` (Editor) is loaded:
    - Capability: `scene.overrides.editor.v1`

#### Wire actions (`ExecuteSceneOverrides(RequestJson, ResultJson)`)

1. **`describe`**:
    - Validates game-thread access and explicit target world (`editor` | `game` | `pie`, or active
      world identity).
    - Returns:
        - `world`: `{ worldId, worldType, mapPath, projectName, mapPackageDirty }`
        - `runtime`: `{ producerKind, engineVersion, rhiName, featureLevel }`
        - `capabilities`: `{ editorModule, availableShowFlags[], supportsWorldRenderingToggle, supportsPsoCache, supportsAssetCompilation }`
        - `scalability`: `{ levels: FQualityLevels, hash: uint32 }`
        - `display`: `{ resolution, windowMode, vsync, frameRateLimit, dynamicResolution, screenPercentage }`
        - `readiness`: `{ wantingStreamingResources, psoPrecompilesRemaining, psoBatchingPaused, remainingCompiledAssets?, remainingShaderJobs?, remainingDistanceFieldTasks? }`
        - `contributors`: bounded summary of loaded atmosphere/lighting/post-process actors
          (`directionalLights`, `skyLights` with `realTimeCapture`, `skyAtmospheres`,
          `volumetricClouds`, `exponentialHeightFogs`, `localFogVolumes`, `postProcessVolumes`)
        - `activeLeases`: count + active scope summary (view-only vs global-owning).
2. **`flush`**:
    - Accepts explicit world identity and opt-in flush steps with per-step time budgets (ms):
        - `streaming`: `{ mode: "stream_all" | "block_pending", timeLimitMs }` (`IStreamingManager`)
        - `pso`: `{ mode: "drain" | "drain_then_pause" | "pause" | "resume", timeLimitMs? }` (`FShaderPipelineCache`)
        - `assetCompilation` _(editor capability)_: `{ finishAll: boolean, timeLimitMs? }` (`FAssetCompilingManager`, `GShaderCompilingManager`, `GDistanceFieldAsyncQueue`)
        - `recaptureSky`: `boolean` (`USkyLightComponent::UpdateSkyCaptureContents`)
    - Returns updated `readiness` evidence plus `{ completed: boolean, elapsedMs, timedOutSteps[] }`. Never fabricates readiness when a budget expires.
3. **`acquire` / `replace` / `poll` / `release`** (same idempotent lease & 120 s retention/recovery
   model proven in `UEShedWorld`):
    - **View-extension overrides (composable across leases; zero map dirtying)**:
        - `showFlags`: sparse `Record<string, boolean>` (max 128 entries; validated against
          `FEngineShowFlags::FindIndexByName`; unknown flags rejected with `unknown_show_flag`).
        - `postProcess`: sparse typed subset of `FPostProcessSettings` (`fixedEV100`, `bloomIntensity`,
          `vignetteIntensity`, `ambientOcclusionIntensity`, `motionBlurAmount`, `depthOfFieldFstop`,
          `autoExposureBias`, `localExposureContrastScale`). Reuses the `ExtendDefaultLuminanceRange`
            - `LensAttenuation` EV100 math proven in `UEShedCameraExposure.h`.
        - `visibility`: `{ mode: "hide" | "show_only", rules: Array<ActorGuidRule | ActorPathRule | ClassPathRule | ActorTagRule>, protect?: Array<...> }`
          (max 256 rules; populates `View.HiddenPrimitives` or `View.ShowOnlyPrimitives` on each view,
          including Nanite-enabled static meshes proven by dual-engine pixel tests; dynamically
          refreshes component IDs when world actor list changes so streamed-in WP actors are covered
          automatically).
        - `lodDistanceFactor`: optional number in `[0.01, 100]` (`View.LODDistanceFactor`).
        - `time`: `{ mode: "live" | "freeze_materials" | "freeze_materials_and_ticks" | "fixed", fixedWorldTimeSeconds?: number }`.
    - **Process-global / viewport overrides (serialized: at most one global-mutating lease active at
      a time; external modifications detected and preserved on restore as `restoration_conflict`)**:
        - `worldRendering`: optional boolean (`UGameViewportClient::bDisableWorldRendering`, runtime/PIE
          worlds only; rejected on editor-only worlds with `unsupported_in_world_type`).
        - `screenMessages`: optional boolean (scoped `GAreScreenMessagesEnabled` guard so engine and
          renderer on-screen warnings such as Lumen/GPU-scene notices never bake into captured frames
          or overlays; pairs with `showFlags: { OnScreenDebug: false }`).
        - `scalability`: partial `Scalability::FQualityLevels` (or `overall: 0..4`).
        - `display`: partial `{ resolution, windowMode, vsync, frameRateLimit, dynamicResolution }`
          applied via `UGameUserSettings` **without** calling `SaveSettings()` so user `.ini` files
          stay untouched, and restored on close.
        - `cvars`: array of up to 128 `{ name, value: string | number | boolean }` pairs applied via
          `IConsoleManager`, rejecting read-only (`ECVF_ReadOnly`) or unknown CVars explicitly before
          applying anything, and saving/restoring original value + `EConsoleVariableFlags` priority.
        - `psoBatching`: optional `"unchanged" | "fast" | "paused"`.
    - **Editor-only overrides (require `scene.overrides.editor.v1`, rejected cleanly in Runtime)**:
        - `editorPreviews`: optional boolean (ref-counted PreSave/PostSave-safe child-actor reveal).
        - `editorViewport`: optional `{ viewMode?, fixedEV100?, gameView? }` (saved/restored with
          external-change check; never touches `EnableOverrideEngineShowFlags`).

#### Ownership, restoration, and lifecycle

- Lease TTL: `1000..120000` ms, renewed on `poll` / `replace`, expired by `FTSTicker` watchdog.
- Auto-closes on `FWorldDelegates::OnWorldCleanup`, `FEditorDelegates::PreBeginPIE` / `EndPIE`
  (for world-scoped leases), and module shutdown.
- Active lease limit: 32; recovery/retention slots: 1,024 (120 s retention for idempotent
  `acquire` / `replace` / `release` reconciliation).
- Restoration conflicts (e.g., an external tool modified an owned CVar, scalability level, or
  viewport setting) preserve the external value and report typed `restoration_conflict` rather
  than silently overwriting or reporting false success.

---

## Phases & Verification Gates

### Phase 1 — Wire Contracts & Shared Fixtures

1. Extend `packages/protocol/contracts/world/preparation/v1` with 1.1 schemas & fixtures
   (preserving all existing 1.0 valid/invalid fixtures untouched).
2. Add `packages/protocol/contracts/scene/overrides/v1` (`request.schema.json`,
   `response.schema.json`, `README.md`, and shared valid/invalid fixtures for `describe`, `flush`,
   `acquire`, `replace`, `poll`, `release`, and invalid inputs).
3. Add Effect Schema definitions and contract-conformance tests in `packages/protocol` /
   `packages/world` / `packages/scene`.

**Gate**: `pnpm vitest run packages/protocol`, `pnpm contract:check`.

### Phase 2 — `UEShedWorld` 1.1 (Native Unreal)

1. Update `unreal/Plugins/UEShedWorld`:
    - Enrich `Describe()` with `editorWorldBounds` and bounded `dataLayers` inventory.
    - Implement `FLoaderAdapterShape` (`world_bounds` + `region` in `spatial` mode with
      `includeNestedContainers`), `"summary"` snapshot mode, `"editor_region"` persistence option,
      and chunked async acquisition (`FTSTicker` stepping).
    - Keep all 1.0 contract behavior and tests passing unchanged.
2. Advertise `world.preparation.spatial.v1` from `UEShedCoreLibrary.cpp`.
3. Add automation tests `UEShed.World.Spatial.*`:
    - Whole-world bounds load & release on a streaming-enabled WP map
    - Nested Level Instance container loading (`includeNestedContainers: true` vs `false`)
    - Summary mode vs actors mode
    - Async chunked load polling (`loading` → `ready`) and mid-load cancellation/release
    - Shared 1.1 contract fixtures.

**Gate**: `pnpm test:unreal-plugins <evidence-dir>` green on **both UE 5.7 and UE 5.8**.

### Phase 3 — `UEShedScene` + `UEShedSceneEditor` (Native Unreal)

1. Create `unreal/Plugins/UEShedScene`:
    - `UEShedScene.uplugin` declaring Runtime module `UEShedScene` and Editor module
      `UEShedSceneEditor` (depends on `UEShedCore`).
    - Runtime `UEShedScene`: `UUEShedSceneLibrary::ExecuteSceneOverrides`, `FUEShedSceneManager`,
      `FUEShedSceneViewExtension` (`FWorldSceneViewExtension`), `showFlags`, `postProcess`,
      `visibility` (`HiddenPrimitives` / `ShowOnlyPrimitives` with actor-list-changed refresh),
      `time` freeze, `worldRendering` (`bDisableWorldRendering`), `scalability`, `display`,
      `cvars` (with priority save/restore & read-only rejection), `psoBatching`, `flush`, and
      `describe`.
    - Editor `UEShedSceneEditor`: registers editor hooks (`FAssetCompilingManager` /
      `GShaderCompilingManager` / `GDistanceFieldAsyncQueue`, `FEditorViewportClient` ViewMode &
      Exposure, and PreSave/PostSave-safe `editorPreviews`).
2. Advertise `scene.overrides.v1` and `scene.overrides.editor.v1` from `UEShedCoreLibrary.cpp`.
3. Add automation tests `UEShed.Scene.*`:
    - Shared contract valid/invalid fixtures
    - `describe` accuracy (including UE 5.7 vs UE 5.8 show-flag detection such as
      `DeferredAtmospherePass`, scalability hash, contributors, readiness counts)
    - Lease lifecycle: idempotency, revisioned replace, expiry watchdog, world cleanup, PIE
      boundary, concurrent global-owner rejection, external CVar/scalability restoration conflict
    - `FWorldSceneViewExtension` isolation (target world only; preview worlds unaffected)
    - Composition with `UEShedCameras`: open a `UEShedScene` lease disabling `Cloud` + `Fog` +
      hiding a class, then open & capture a `UEShedCameras` session (both `offscreen_viewport` and
      `scene_capture`) — prove **no `viewport_locked` failure** and **map dirty state unchanged**
    - Runtime/PIE world test: `bDisableWorldRendering` toggle & restore, `scalability` lock &
      restore, `cvars` priority restore, `flush` streaming/PSO status.

**Gate**: `pnpm test:unreal-plugins <evidence-dir>` green on **both UE 5.7 and UE 5.8**.

### Phase 4 — TypeScript Effect Packages (`@ue-shed/world` 1.1 & `@ue-shed/scene`)

1. Update `packages/world` (`@ue-shed/world`) for 1.1 schemas, `describe` bounds/layers, spatial /
   `world_bounds` targets, summary mode, and async acquire polling helper.
2. Create `packages/scene` (`@ue-shed/scene`, with `./browser` schemas-only entry matching
   `packages/world`):
    - `SceneOverrides` Effect service, `sceneOverridesLayer(endpoint)`, `withSceneOverrides`,
      `describeScene`, `flushScene`, typed `SceneOverrideError`, spans & metrics, scoped lease
      renewal fiber, guarded work interruption on lost ownership, and defect/interruption-safe
      restoration.
3. Portable Vitest + `TestClock` suite covering schema round-trips, capability negotiation
   (editor vs runtime), async world polling, renewal/expiry, lost response reconciliation,
   restoration conflict preservation, and composition with `withPreparedWorld` + `CameraRenderer`.

**Gate**: `pnpm vitest run packages/world packages/scene`, `pnpm run check:precommit`.

### Phase 5 — CLI, Distribution Bundles & Documentation

1. Update `apps/cli/src/commands/world.ts` and add `apps/cli/src/commands/scene.ts` (`ue-shed scene
   request <json> --endpoint <url>` + `describe` / `flush` conveniences) with E2E tests.
2. Register `UEShedScene` in `scripts/plugin-bundle.ts`, `scripts/sync-native-versions.ts`,
   `scripts/unreal-plugin-host.ts`, `scripts/test-unreal-plugins.ts`, and `@ue-shed/scene` in
   `scripts/pack-public-packages.ts` & `scripts/test-public-packages.ts`.
    - Include `UEShedScene` in both editor capture bundles and runtime automation/perf bundles so
      consumers can install only what they enable.
3. Update `docs/products/world-preparation.md`, add `docs/products/scene-overrides.md`, and link
   it from `docs/README.md`.

**Gate**: `pnpm run check:precommit`, `pnpm vitest run apps/cli scripts/plugin-bundle.test.ts`.

### Phase 6 — Dual-Engine End-to-End Composition Proof (UE 5.7 & UE 5.8)

1. Run full plugin & composition matrix on **both UE 5.7 and UE 5.8** with fresh evidence
   directories:
    - Unloaded streaming-enabled WP fixture map → `world` spatial/whole-world load → `scene`
      override (`Cloud: false`, `Fog: false`, class-based hide rule, fixed scalability) → `scene`
      `flush` → `CameraRenderer` capture → verify rendered pixels reflect overrides, map dirty
      state is unchanged, and release restores every actor/show-flag/CVar/scalability value.
    - Runtime/PIE world → `scene` CPU-isolation overrides (`worldRendering: false`, `scalability`,
      `cvars`, `psoBatching`) + `UEShedAutomation` CSV capture → verify clean restore and
      provenance hash.
2. Run `pnpm check` (full local verification) and record evidence for both UE 5.7 and UE 5.8.

## STOP Conditions

- **STOP** before mutating any actor/asset serialized property outside `FUEShedEditorPreviews`'s
  proven PreSave/PostSave ledger. If a requirement appears to need actor property mutation, stop
  and re-evaluate whether a `FSceneViewExtension`, CVar, or v2 opt-in contract is required.
- **STOP** if `UEShedScene` causes `UEShedCameras` to report `viewport_locked` or changes
  `mapPackageDirty` on either UE 5.7 or UE 5.8.
- **STOP** if UE 5.7 and UE 5.8 diverge in `FEngineShowFlags`, `FWorldSceneViewExtension`,
  `Scalability`, `FLoaderAdapterShape`, or `FShaderPipelineCache` without an explicit
  version-gated compatibility seam verified on both engines.
- **STOP** before introducing any studio-specific preset, map name, actor class path, or
  downstream app dependency into UE Shed.

## Companion improvements (parallel worktree track)

Four concrete defects and friction points observed on real World Partition projects run on a
parallel companion track so they can ship without blocking Plan 065:

1. **Offscreen on-screen warning bleed (`UEShedCameras`)**: override
   `FUEShedOffscreenViewport::GetDebugCanvas()` to return `nullptr` (removing the
   `DebugCanvas->Flush_GameThread(true)` call that painted queued warnings onto the offscreen
   target), scope `GAreScreenMessagesEnabled = false` in `DrawOffscreen()`, and add
   `Flags.SetOnScreenDebug(false)` in `EnableOverrideEngineShowFlags`.
2. **Nanite visibility in `UEShedCameraVisibility`**: add dual-engine (UE 5.7 & UE 5.8) pixel
   proof for Nanite-enabled static meshes, remove the Nanite block in `UnsupportedGeometry()`, and
   advertise Nanite support in `UEShedCameraVisibilityCapabilities()`.
3. **Unloaded WP subject diagnostics (`UEShedCameras`)**: distinguish `subject_unloaded` (actor
   present as an unloaded `UWorldPartition` descriptor, returning GUID/container/bounds/layers)
   from `subject_missing` in review subject resolution so callers can compose `UEShedWorld` on
   demand.
4. **Cold-launch WP map readiness (`@ue-shed/engine`)**: add log-tailed boot-phase and process
   liveness diagnostics to `EditorConnection.waitUntilReady`, plus an opt-in clean WP startup flag
   (`bDisableLoadingOfLastLoadedRegions=True`) for fast Remote Control startup before explicit
   map/region loading.

## Explicit Deferrals (not in v1)

- **Transient lighting / sun-angle actor property overrides**: mutating `ADirectionalLight` or
  custom weather actor properties carries package-dirtying and construction-script risks; defer
  to a separate opt-in capability after v1 proves view/renderer/CVar overrides.
- **Classic Editor Layers (`ULayersSubsystem`)**: `SetLayerVisibility` mutates actor flags
  (`bHiddenEdLayer`); per-view `visibility` rules cover hiding without mutating actors.
- **Refactoring `UEShedCameras` internals onto `UEShedScene`**: keep `UEShedCameras` decoupled
  from `UEShedScene` in v1 so existing `UEShedCameras` adopters do not take a new mandatory plugin
  dependency; extract shared helpers only after `UEShedScene` is proven live.
- **HLOD-only loading (`FLoaderAdapterHLOD`)**: leave as an additive target mode in a future
  `/world` minor once whole-world & nested-container spatial loading is proven.
