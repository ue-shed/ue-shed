---
"@ue-shed/cli": minor
---

`ue-shed audit sprites <project-root>` finds Paper2D sprites whose source texture changed size since
their rectangle was set. For each it says whether the sprite covers the whole texture or part of a
sheet, the rectangle Unreal will have after it rescales the sprite on load, and whether that lands
on fractional pixels. A part-of-sheet sprite is only right after a rescale if the whole sheet was
scaled evenly, so check those. Pass `--no-sprite-resize` when the project sets
`bResizeSpriteDataToMatchTextures=False`; the sprites then keep their old rectangles.
