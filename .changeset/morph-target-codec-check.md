---
"@ue-shed/uasset": minor
---

`uasset morph-targets <package>` lists each saved morph target's LODs and the deltas Unreal's morph
delta codec would clamp or drop, at the skeletal mesh LOD's position error tolerance (or
`--position-tolerance` when the mesh is in another package). Clamped deltas render with a smaller
offset than was authored.
