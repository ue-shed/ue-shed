---
"@ue-shed/protocol": minor
"@ue-shed/uasset": minor
"@ue-shed/uasset-win32-x64": minor
"@ue-shed/unreal-assets": minor
---

Add offline asset query primitives, a semantic package diff and Project Index diagnostics (name search, dependency closure, referencer walks and index export and seed) to the native reader, `@ue-shed/unreal-assets` and the CLI. The Windows native package now ships Game Text indexing as a sibling `game-text-engine.exe` beside a smaller `uasset.exe`; hosts that copy `uasset.exe` out of the package must copy both.
