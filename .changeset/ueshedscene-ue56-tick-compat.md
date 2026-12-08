---
"@ue-shed/scene": patch
---

Fix `UEShedScene` compilation on Unreal Engine 5.6 by calling the zero-argument `TickRenderingTickables()` overload on UE < 5.7 and `TickRenderingTickables(RHICmdList)` on UE 5.7+.
