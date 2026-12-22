---
"@ue-shed/uasset": patch
"@ue-shed/uasset-win32-x64": patch
"@ue-shed/uasset-inspection-wasm": patch
"@ue-shed/game-text": patch
---

Faster asset inspection and text scans. Inspecting a package as JSON is 1.3 to 2.8 times faster, and
decoding UE 5 packages about 1.2 times faster, or 2.7 times for maps with painted or instanced meshes.
Scanning UE 5 packages for text is 1.2 to 1.9 times faster in memory, which made
whole-project scans of two UE 5 projects 1.1 and 1.4 times faster.

Text scans no longer report coverage gaps for Niagara variables and Sequencer double channels, which
cannot hold text. Packages whose Niagara data the reader can't decode had listed them as gaps that may
contain text, so gap counts can fall and a package can change from partial to complete. The text found
is the same. The WebAssembly reader still lists these gaps, now marked as unable to contain text. The
first Game Text scan after updating reads every package again, once.
