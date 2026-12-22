---
"@ue-shed/cli": minor
---

`ue-shed assets collision <package> --engine <root>` prints each component's effective collision:
whether it is enabled, its object type and its response to every channel, with where each answer
came from. `--project` takes the project's `.uproject` or its folder, so a project root that holds
several descriptors is read through the one named.
