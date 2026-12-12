---
"@ue-shed/uasset": patch
"@ue-shed/uasset-win32-x64": patch
---

Large Project Index builds on Windows overlap slow file opens while keeping the same number of
header parsers. Fast scans continue to read packages directly.
