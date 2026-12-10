---
"@ue-shed/unreal-assets": minor
"@ue-shed/cli": minor
---

Answer a saved component's effective collision offline: collision enabled, object type and the
response to every channel, including the project's own channels by name, each with where it came
from.

`resolveComponentCollision` combines a component's effective `BodyInstance` (from
`readEffectiveProperties`) with the project's collision profiles from config
(`collisionSettingsFromConfig`, fed by Config Explorer through `collisionConfigFromExplanations`)
by the rules Unreal applies on load: a named profile decides everything after profile redirects
and `EditProfiles`, a `Custom` body keeps its saved values over the channel defaults, and channel
names follow `CollisionChannelRedirects`. Values only native code sets are reported as unknown
unless the host names the profile a native class's constructor sets.

`ue-shed assets collision <package> --engine <root>` prints the result as text or JSON.

Both agree with what Unreal Editor 5.7 and 5.8 load for every shape component of the composed-state
fixture map.
