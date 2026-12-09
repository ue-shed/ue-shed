---
"@ue-shed/authoring": patch
"@ue-shed/plugin-distribution": patch
---

UEShedAuthoring's Save says when a package file is read-only, such as a file under source control that is not checked out, instead of reporting only that Unreal failed to save it. The result keeps the `save_failed` code.
