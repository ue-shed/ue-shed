---
"@ue-shed/uasset": patch
"@ue-shed/uasset-win32-x64": patch
---

Project Index scans avoid copying stable package paths and reuse encoded header records during
catalog staging. A failed metadata check now reports the read error separately from a missing
package. Refresh diagnostics report staging time separately from the total cost of catalog writes.
