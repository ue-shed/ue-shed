# @ue-shed/scene

## 0.35.0

### Minor Changes

- bc28f99: Add World Partition spatial loading (`ue-shed-world-preparation` 1.1 / `world.preparation.spatial.v1`) with `describeDetailed` bounds and Data Layers, `world_bounds`, `loaderMode: "spatial"` (`FLoaderAdapterShape` with nested Level Instance/Packed Level Actor containers), `detail: "summary"`, `persistence: "editor_region"`, and chunked async loading. Introduce `@ue-shed/scene` and the `UEShedScene` Runtime + Editor plugin (`ue-shed-scene-overrides` 1.0 / `scene.overrides.v1` and `scene.overrides.editor.v1`) for non-destructive, lease-scoped scene overrides, explicit flushes, and CLI commands (`ue-shed scene describe` / `ue-shed scene request`).

### Patch Changes

- Updated dependencies [bc28f99]
- Updated dependencies [ad5deaa]
- Updated dependencies [bc28f99]
    - @ue-shed/protocol@0.35.0
    - @ue-shed/unreal-connection@0.35.0
