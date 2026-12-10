---
"@ue-shed/uasset": minor
---

`uasset mesh-components <package>` reports each saved static mesh component's instance count, custom
data and cluster tree size, and its painted vertex colours per LOD. It flags colours that don't match
the mesh's vertex count (pass the counts with `--mesh-vertices`), colours for a LOD the mesh lacks,
and painted vertex caches the editor would discard. `uasset query` now shows these saved records as
`$native.*` fields instead of leaving them undecoded.
