# UEShedScene

Separately enabled UE Shed plugin providing non-destructive, lease-scoped scene overrides,
graphics baseline locking, and render-readiness flushing across both Runtime (Test/Standalone/PIE)
and Editor worlds.

- Runtime module `UEShedScene` advertises `scene.overrides.v1` at
  `/Script/UEShedScene.Default__UEShedSceneLibrary`.
- Editor module `UEShedSceneEditor` advertises `scene.overrides.editor.v1` and adds asset/shader
  compilation flushing, editor preview reveal, and non-conflicting editor viewport overrides.
