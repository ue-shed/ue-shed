---
"@ue-shed/unreal-assets": patch
---

Speed up saved Blueprint reference extraction for large graphs by computing each reference's
sort key once. Reference order and duplicate entries are preserved.
