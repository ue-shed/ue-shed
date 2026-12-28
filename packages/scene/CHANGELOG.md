# @ue-shed/scene

## 0.37.0

### Patch Changes

- Updated dependencies [0f044a3]
    - @ue-shed/protocol@0.37.0
    - @ue-shed/unreal-connection@0.37.0

## 0.36.0

### Patch Changes

- Updated dependencies [f6f46c8]
    - @ue-shed/protocol@0.36.0
    - @ue-shed/unreal-connection@0.36.0

## 0.35.3

### Patch Changes

- fb7b076: Add `UEShedScene.UEShedSceneLibrary` to `@ue-shed/engine`'s Remote Control launch allowlist and accept read-side `resolutionQuality: 0` in `SceneScalabilityLevels` (`SceneDescribedResponse`) when stock Unreal editors report auto/default resolution quality.
- Updated dependencies [fb7b076]
    - @ue-shed/protocol@0.35.3
    - @ue-shed/unreal-connection@0.35.3

## 0.35.2

### Patch Changes

- 286398b: Fix `UEShedScene` compilation on Unreal Engine 5.6 by calling the zero-argument `TickRenderingTickables()` overload on UE < 5.7 and `TickRenderingTickables(RHICmdList)` on UE 5.7+.
- @ue-shed/protocol@0.35.2
    - @ue-shed/unreal-connection@0.35.2

## 0.35.1

### Patch Changes

- a3eb66f: Include `UEShedScene` in the `editor-host` plugin bundle preset (`EDITOR_HOST_PLUGIN_IDS`) so editor hosts that install a single UE 5.6+ source bundle receive both `UEShedScene` and `UEShedSceneEditor`.
- @ue-shed/protocol@0.35.1
    - @ue-shed/unreal-connection@0.35.1

## 0.35.0

### Minor Changes

- bc28f99: Add World Partition spatial loading (`ue-shed-world-preparation` 1.1 / `world.preparation.spatial.v1`) with `describeDetailed` bounds and Data Layers, `world_bounds`, `loaderMode: "spatial"` (`FLoaderAdapterShape` with nested Level Instance/Packed Level Actor containers), `detail: "summary"`, `persistence: "editor_region"`, and chunked async loading. Introduce `@ue-shed/scene` and the `UEShedScene` Runtime + Editor plugin (`ue-shed-scene-overrides` 1.0 / `scene.overrides.v1` and `scene.overrides.editor.v1`) for non-destructive, lease-scoped scene overrides, explicit flushes, and CLI commands (`ue-shed scene describe` / `ue-shed scene request`).

### Patch Changes

- Updated dependencies [bc28f99]
- Updated dependencies [ad5deaa]
- Updated dependencies [bc28f99]
    - @ue-shed/protocol@0.35.0
    - @ue-shed/unreal-connection@0.35.0
