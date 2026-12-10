---
"@ue-shed/protocol": minor
---

uasset-io protocol v1.28 adds `extract_assets`: the exports of up to 64 chosen classes in a project
or path list, streamed one package at a time as `asset_package` results whose `inspection` holds
only those exports, then an `asset_summary`. `SavedAssetExtractionEvent` is the new event schema.
An optional `properties` list (1 to 256 names) keeps only the tagged properties with those names,
at any depth, so callers that read a few fields receive only those.
