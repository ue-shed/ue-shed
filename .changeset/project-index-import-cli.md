---
"@ue-shed/cli": minor
---

`ue-shed project-index import` builds this machine's Project Index from one exported on another,
reading only the files listed in `--changed` and those that differ in size. `project-index export
--compact` writes a smaller file to copy.
