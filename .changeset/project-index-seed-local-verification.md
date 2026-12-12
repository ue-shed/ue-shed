---
"@ue-shed/uasset": patch
"@ue-shed/uasset-win32-x64": patch
---

The first refresh after importing a Project Index snapshot checks the destination workspace
before trusting watcher hints. This catches unreported edits, additions and deletions while
reusing matching Content headers. Plugin dependencies are checked under the local mount points.
