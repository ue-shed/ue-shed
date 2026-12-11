---
"@ue-shed/plugin-distribution": patch
---

Compiled plugin variants no longer keep `plugins.tar.gz` in the cache. The store checks a compiled
variant by the SHA-256 digests of its extracted files, recorded at extraction, so the archive is
not needed after extraction. A compiled variant cached by an earlier release with its archive is
reused without a download, and leasing it removes the archive. Source variants keep their archive,
which compiled builds are made from.
