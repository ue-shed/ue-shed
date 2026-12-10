---
"@ue-shed/uasset": minor
---

The reader answers protocol v1.28 `extract_assets`, and texture extraction now streams its results.
Both read a package's header and then only up to the end of the exports they decode, skipping bulk
data saved after them, such as texture pixels, so a project-wide texture pass reads kilobytes per
texture instead of the whole file.
`extract_assets` decodes only the properties a request's `properties` names. An extraction of a
whole project filtered by exact class paths reads only the packages a Project Index already in the
cache (`UE_SHED_PROJECT_INDEX_CACHE_ROOT`, or the default `uasset index` uses) says hold those
classes, after refreshing it, instead of every package's header; with no index it scans as before
and never creates one. Selected-export reads also run up to 24 workers, since they wait on files
more than they decode.
