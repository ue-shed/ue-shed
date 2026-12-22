---
"@ue-shed/cli": minor
---

`ue-shed audit texture-log <log-file>` reads what Unreal's texture-memory console commands left in a
game log. From `ListTextures`, `obj gc`, `ListTextures` it lists the textures the collection freed
and the non-streaming textures that survived it, largest first, with `obj refs` commands to paste
next. From `obj refs` output it lists what directly holds each texture and the GC root behind it.
From `r.VT.ListPhysicalPools` samples it reports each virtual texture pool's peak use. It reads the
log only and prints JSON; `--top` sets how many textures to list (25 by default).
