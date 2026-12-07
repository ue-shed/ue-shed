---
"@ue-shed/engine": minor
"@ue-shed/cameras": minor
"@ue-shed/protocol": minor
---

Editor readiness can watch the editor log and process: `waitUntilReady` reports boot phases (`booting_engine`, `compiling_shaders`, `loading_map`, `waiting_remote_control`) through `onProgress`, names the last phase when the deadline passes, and fails with `process_exited` as soon as the editor exits. Launch options gain `worldPartitionRegions: "none"`, which opens a partitioned map without restoring its last loaded regions. Camera review selection reports an unloaded World Partition subject as `subject_unloaded` (selection contract minor 2) with its descriptor (GUID, container, editor bounds, data layers, unloaded reason) and recovery guidance, distinct from a missing subject; authoring resume keeps the session instead of marking it stale. Authored visibility now leaves out Nanite meshes, and offscreen captures no longer draw on-screen debug messages or stats.
