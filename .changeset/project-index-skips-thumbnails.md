---
"@ue-shed/uasset": patch
---

Building a Project Index no longer reads the thumbnail images saved in package headers. In a UE 4.27
project where they are most of the header data, a first build is about 1.7 times faster, or twice as
fast when Windows already has the files cached. UE 5 projects gain less. The index is the same.
