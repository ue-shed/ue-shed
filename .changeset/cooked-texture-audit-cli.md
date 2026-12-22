---
"@ue-shed/cli": minor
---

`ue-shed audit cooked-textures <project-root> --policy <file>` estimates what every saved Texture2D
cooks to on Windows: texture format, pixel format, top mip after LOD bias, bytes per mip, and which
mips stay resident or stream. It reads only saved packages, matches Unreal 5.7 and 5.8, and says why
when it cannot estimate a texture (for example colour adjustments or virtual textures). The policy
file is yours: byte maximums, allowed pixel formats and uncompressed-fallback checks per texture
group or path, exclusions, and your device profile's texture LOD groups. Findings carry facts such
as the MaxTextureSize that would fit or the size after padding to a multiple of 4; nothing is
changed.
