---
"@ue-shed/unreal-assets": minor
---

Two offline queries answer what a saved package does not say by itself.

`ue-shed assets effective <package> --fields BoxExtent,BodyInstance.CollisionProfileName` (and
`readEffectiveProperties`) resolves a property an export does not save by following its
archetypes: the placed component, the Blueprint class's component template, an inherited component
override in a child Blueprint, then the parent Blueprint's template, across packages. Structs are
merged member by member, as Unreal saves them. Every value names the object it came from. A value
no package saves is reported as `class_default`, or as `native_constructor` when a native
constructor may have changed it, instead of being guessed. An object whose properties cannot be
read, such as one saved before UE 4.27, makes the value `unresolved` with a `reason`
(`unsupported_version`) instead of a default.

`ue-shed assets volumes <map or folder>` (and `queryPlacedVolumes`) lists the box, sphere and
capsule components of actors placed in maps with their world transform, scaled size and bounds,
composed through the attachment chain with Unreal's rules for absolute flags, mirrored scale and
capsule scaling. `--at x,y[,z]` and `--box x0,x1,y0,y1` filter by position. Components whose
attachment only native code knows are listed as unresolved unless `--native-attach-root` is given,
and so are those whose map or archetype was saved before UE 4.27 (`unsupported_version`).

Both agree with what Unreal Editor 5.7 and 5.8 report for the same saved fixture map.
