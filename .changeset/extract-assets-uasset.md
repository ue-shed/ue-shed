---
"@ue-shed/uasset": minor
---

The reader answers protocol v1.28 `extract_assets`, and texture extraction now streams its results.
Both read a package's header and then only up to the end of the exports they decode, skipping bulk
data saved after them, such as texture pixels, so a project-wide texture pass reads kilobytes per
texture instead of the whole file.
