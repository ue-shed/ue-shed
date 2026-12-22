---
"@ue-shed/uasset": patch
---

`uasset scan` is faster on large projects, with the same output. A whole-project text scan of a UE 4.27 project with about 170,000 packages takes about a quarter of the time it did: packages without text are ruled out without reading their thumbnails, file sizes come from the folder listing, and results are written in large blocks. Generic and texture scans write their results the same way.
