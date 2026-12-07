---
"@ue-shed/scene": patch
"@ue-shed/plugin-distribution": patch
---

Include `UEShedScene` in the `editor-host` plugin bundle preset (`EDITOR_HOST_PLUGIN_IDS`) so editor hosts that install a single UE 5.6+ source bundle receive both `UEShedScene` and `UEShedSceneEditor`.
