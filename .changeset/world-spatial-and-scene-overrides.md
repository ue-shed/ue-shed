---
"@ue-shed/world": minor
"@ue-shed/scene": minor
"@ue-shed/protocol": minor
"@ue-shed/cameras": minor
---

Add World Partition spatial loading (`ue-shed-world-preparation` 1.1 / `world.preparation.spatial.v1`) with `describeDetailed` bounds and Data Layers, `world_bounds`, `loaderMode: "spatial"` (`FLoaderAdapterShape` with nested Level Instance/Packed Level Actor containers), `detail: "summary"`, `persistence: "editor_region"`, and chunked async loading. Introduce `@ue-shed/scene` and the `UEShedScene` Runtime + Editor plugin (`ue-shed-scene-overrides` 1.0 / `scene.overrides.v1` and `scene.overrides.editor.v1`) for non-destructive, lease-scoped scene overrides, explicit flushes, and CLI commands (`ue-shed scene describe` / `ue-shed scene request`).
