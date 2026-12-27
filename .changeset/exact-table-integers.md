---
"@ue-shed/uasset": patch
"@ue-shed/uasset-win32-x64": patch
"@ue-shed/uasset-inspection-wasm": patch
---

DataTable snapshots read from saved files keep every digit of 64-bit whole numbers. Values beyond
2^53 were rounded, so `9223372036854775807` read as `9223372036854776000`.
