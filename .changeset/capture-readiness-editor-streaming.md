---
"@ue-shed/cameras": patch
"@ue-shed/plugin-distribution": patch
---

Lit map capture no longer waits forever on a map with a dynamically streamed sublevel. Readiness
judged editor sublevels by the game's rule, so a `LevelStreamingDynamic` level that is not initially
loaded, which the editor loads anyway, stayed "pending" for good. In the editor a sublevel now blocks
only while it loads or changes visibility, or while the world still has work queued to bring it to
what the Levels panel shows. Rendered frames wait by the same rule, so a capture that is ready also
draws its tiles. `level_streaming_pending` names the levels it waits for.
