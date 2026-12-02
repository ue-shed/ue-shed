# Capture inspection v1

`InspectMapCaptureSelection` requires `cameras.capture-selection.v1`. It reads selection in the
current editor world, rejects PIE and selections outside 1–1024 actors, and combines finite component
bounds. `skippedActorPaths` identifies actors without usable bounds or in another world. Ready bounds
must satisfy min <= max on every axis; planar/point selections are valid. Host plan fitting supplies
positive XY extent. The operation neither modifies selection nor loads additional regions.

`InspectMapCaptureReadiness(ExpectedMapPath)` requires `cameras.capture-readiness.v1` and applies to
Lit capture. `ready` is true exactly when `blockers` is empty. It checks map identity, rendering,
streaming, viewport locking/overrides, screenshot use, PIE and capture ownership. It does not reserve
resources, load regions, or guarantee visual completeness. Capture execution repeats shared checks.
In the editor world a sublevel blocks (`level_streaming_pending`) only while it loads or changes
visibility, or while the world still has work queued to reach the Levels panel's state; a game-only
rule such as a dynamic level not being initially loaded does not count. The message names up to
three pending levels by package short name.

The running operation's optional phase/elapsed/count/current-tile fields are telemetry for the current
batch. `currentTile` is absent during whole-map exposure warmup. Existing responses without these
fields remain valid. Terminal responses and publication rules are unchanged.
