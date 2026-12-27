---
"@ue-shed/unreal-assets": minor
"@ue-shed/protocol": minor
"@ue-shed/uasset": minor
"@ue-shed/uasset-win32-x64": minor
---

A Project Index exported on one machine can now be reused on another even when file times differ, as
they do under source control that stamps files when it syncs them. `importProjectIndex` seeds the
exported snapshot and refreshes it in one step, reading only the files the host lists in
`changedPaths` and those that differ in size. `onlyReadOnly` also reads every writable file again.
On a project of about 940,000 packages, a first index went from 206 to 22 seconds. An import that
fails before it commits leaves the cache as it was, and an existing index is replaced only with
`force`.

`exportProjectIndexSnapshot` takes `compact` for a smaller file to copy: 111 MB instead of 251 MB for
an index of about 950,000 packages. Importing and seeding recognise it. Imports need a uasset-io v1.29 worker.
