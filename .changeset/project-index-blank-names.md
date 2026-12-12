---
"@ue-shed/uasset": patch
"@ue-shed/uasset-win32-x64": patch
---

Project Index header queries now skip blank serialized names that could cause a reader to reject
an entire page. Plain and dictionary responses keep up to 64 names per package, giving requested
names priority. Existing indexes work without a rebuild.
