---
"@ue-shed/uasset": patch
"@ue-shed/uasset-win32-x64": patch
"@ue-shed/uasset-inspection-wasm": patch
"@ue-shed/game-text": patch
---

Damaged or hostile packages of a few kilobytes can no longer use up the memory or keep the reader busy
for seconds. Text that repeats its arguments may now render at most 64 times the bytes it was saved in,
and containers nested in older packages are no longer read twice as often with every level.

Two kinds of values are read that were lost before:

- User-defined enums show the display names of their entries. They were always empty.
- Curve tables with keys saved before UE 5.4, such as UE 4.27's, are decoded. They were rejected as
  malformed.

Text on Blueprint pins is put together as Unreal does it: braces in an inserted value stay as they are,
even when they look like another argument.
