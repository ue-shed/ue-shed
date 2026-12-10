---
"@ue-shed/unreal-assets": minor
---

`extractProjectAssets({ projectRoot, classes })` streams each package's exports of the given classes
as an inspection, one package at a time, instead of returning every package's full inspection at
once as a full-depth `scanSavedProject` does. The reader reads only each package's header and those
exports, so a project-wide pass over every `Texture2D` no longer reads the textures' pixel data. It
needs a uasset-io v1.28 reader; `AssetReaderApi.extractProjectAssets` is optional for test readers.
`properties` keeps only the named tagged properties, shrinking what the reader sends.
