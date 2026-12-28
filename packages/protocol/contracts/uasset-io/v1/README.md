# UAsset IO protocol v1

The checked-in JSON Schemas in this directory are the language-neutral authority for the UAsset
process seam. A caller writes one request to the uasset protocol command's stdin. The command writes
one NDJSON event stream to stdout.

Version 1 carries the complete request envelope, stream-control events, and typed result frames.
Every frame carries the same contract, requestId, and sequence. A supported request begins with
accepted and ends with exactly one terminal event. Sequence is contiguous from zero; completed, failed,
and rejected are terminal. An explicitly supplied empty paths array means zero work and must not
select a project root.

Minor version 1.1 adds bounded Project Index operations (`project_index_status`,
`project_index_refresh`, `project_index_rebuild`, `project_index_query`) and their typed result
frames. Version 1.0 operations and the cumulative meaning of `maximumOutputBytes` remain unchanged.
Paired TypeScript and native workers negotiate additive operations; a worker that cannot decode an
operation rejects it before `accepted`.

Minor version 1.2 adds the single-package `blueprint` operation and its versioned saved-graph
projection. It carries editor graph nodes, arbitrary tagged node properties, native pin data, and
deduplicated links without requiring Unreal Engine to load the asset. Graph membership drives
discovery of engine, plugin, and project graph/node subclasses; unsupported saved revisions and
Control Rig's separate RigVM model fail explicitly.

Minor version 1.3 adds optional `pageEncoding: "dictionary"` to `project_index_query` and the
`project_index_dictionary_page` result. The page carries a local `strings` array; header `classes`
and `serializedNames` are zero-based references into it. Map items, paths, item ordering, generation,
and cursors retain their existing meaning. Each page is independent, with at most 1,024 items,
64 references per header field, and 131,072 dictionary strings. Decoders must reject references
outside that page's dictionary before expanding them. This relational check supplements JSON Schema.
Public library query results expand to the original string arrays. Omitting `pageEncoding` retains
the original result format; an older worker rejects the new field before accepting the request.

Minor version 1.4 adds `project_index_count`, available in both `protocol` and `protocol-session`.
Its `request` carries `projectId`, `expectedGeneration`, and between 1 and 16 `filters`. Filters use
the existing query kinds and value bounds, without pagination fields. The result carries the same
identity and generation plus `count`: the number of distinct package paths matching any filter.
Overlapping filters, including map and header matches for the same package, count once. Counts read
the immutable inventory and checked postings without hydrating package evidence. Stale generations
and corrupt postings fail with the same typed errors as queries. Old workers reject the operation
before accepting it.

Minor version 1.5 added `level_sequence` in both `protocol` and `protocol-session`. Version 1.6
advances its result to schema-5 with typed discrete channels. Its request carries `assetPath`.
Decode diagnostics, projection
coverage gaps and reference coverage gaps make the terminal outcome partial. Blueprint and
Level Sequence reads are bounded to 64 MiB before parsing. Older workers reject the new operation
before acceptance. Native/WASM fixture conformance checks the same sequence record fields.

Minor version 1.7 advances `level_sequence` records to schema 6 and `blueprint` records to schema 2.
Sequence records add shared section settings, the separately saved camera-cut track, scoped cut IDs,
possessable/spawnable metadata, and string/object channels. Blueprint records add saved declarations,
CDO overrides and construction component/template inventory. Missing fields and unsupported native
bytes remain explicit nullable evidence or coverage gaps. The public readers request minor 1.7 and
validate these record versions; older result shapes are rejected at the boundary. Optional `native_data`
retains source-checked actor/component instance records separately from tagged properties in generic
inspection and Blueprint saved objects. Unknown subclass bytes remain explicit gaps.

Minor version 1.8 adds the opt-in `extract_text_packages` operation and result kind. Its selection
and limits match `extract_text`; hosts request minor 8 and validate that result kind. Older
workers reject the new operation before acceptance, and new workers reject it below minor 8.
Each `text_package_record` preserves all occurrence fields, carries package status and
`decodeErrors`, and replaces individual gaps with `gapCounts` by all four existing reasons plus
at most three `gapSamples`. The sampling rule preserves the first gap, then prefers unsupported
histories for the two remaining slots, matching today's corpus diagnostics. `text_summary` and
outer scan diagnostics retain their existing meaning. `extract_text` continues to emit each
occurrence, gap and package event for existing consumers. Cumulative output limits still apply.
The native producer bounds an encoded package-text frame to 64 MiB and reports `resource_limit`
before emitting an oversized frame. Consumers can explicitly retain the legacy stream for such
packages. This producer limit supplements structural schema validation.

Minor version 1.9 adds optional package-header gather evidence to saved header scans and both
Project Index header page encodings. `PackageHeaderData` retains raw `packageFlags`,
`gatherableTextDataCount`, `gatherableTextDataOffset`, and an exact `hasTextProperty` name-map
probe. New workers suppress these fields below minor 9 so strict old decoders retain their
existing shapes. Saved scans request this minor through `headerData: true`; public Project Index
queries request minor 9. A missing optional field is an upgrade requirement before pruning,
not evidence that the package contains no text. The package-record operation remains minor 8.

Minor version 1.10 adds optional `gatherCoverage` to `text_package_record`. The worker reads the
package summary's gatherable text table (the text Unreal's localization gather collects from that
package) and checks each runtime, non-editor-only site against the decoded occurrences by
namespace and key. `runtimeSites` counts those sites, `missing` counts sites no occurrence matched,
and `missingSamples` keeps the first three with their source string and Unreal site description.
Whenever the worker reads the table, `status` is `partial` only if `missing` is non-zero:
undecodable properties that hold no gatherable text no longer make a package partial, and
`gapCounts` and `gapSamples` remain detail. The worker reads the table only when Unreal's asset gather
would (`CalculatePackageLocCacheState`); packages Unreal loads instead, such as Blueprints with
bytecode, which are saved without a table, keep the decode-error-or-gap rule, as do packages
saved before the table existed and unreadable tables. The worker decides status before negotiation and
strips `gatherCoverage` below minor 10, so a minor 8 or 9 record can be `complete` with non-zero
gaps, and a missing field does not say which rule applied. The status rule also applies to
`text_package` events and terminal partial outcomes; the gather table cannot see Blueprint script
bytecode text, so `complete` still does not certify parity with a fresh gather.

Minor version 1.11 adds optional `gather_editor_only` to each occurrence of a `text_package_record`.
When the worker reads the package's gather table (under the 1.10 rule), every keyed occurrence whose
namespace, key and source the table lists carries Unreal's editor-only bit for that text:
`IsEditorOnly` from its site contexts, `true` only when every site with that namespace, key and
source is editor-only, since a gather that skips editor-only data still collects text with one
runtime site. Namespaces are matched as coverage matches them: a serialized `FText` loses its
package marker once, a String Table entry keeps its authored namespace. A missing field means the
table was not read or does not list the text; it is not evidence of runtime text. The worker strips
the field below minor 11. `text_occurrence` events are unchanged.

Minor version 1.12 adds optional `blueprintClasses` to a `text_package_record`: one entry for each
decoded object in the package whose saved `GeneratedClass` names an export of the same package
(a Blueprint). `generatedClass` is that export; `classDefault` is the one export flagged
`RF_ClassDefaultObject` whose class is the generated class. `SkeletonGeneratedClass` is transient,
so `skeletonClass` is present only when the package saved a top-level export of the generated
class's own class named `SKEL_` plus the generated class's name, with `skeletonClassDefault` its
default object. Paths are spelled like occurrence object paths. Text saved under these exports is a
compiled representation copy of the Blueprint's authored text; consumers can fold it into the
authored site. The field is omitted when the package has no Blueprint, and the worker strips it
below minor 12.

Minor version 1.14 adds optional `field` and `offset` context to inspection decode errors, including
full-depth scan results. The worker suppresses both keys for earlier protocol minors so existing
strict consumers retain the original error shape. Current public inspection and full-scan readers
request minor 14; their optional fields also accept older workers that omit this context. Header
scans keep their existing minor negotiation. This does not alter decode-error counts or partial status.

Minor version 1.17 adds optional `packageName` to a `text_package_record`: the package name its
summary serializes, which the record's object paths are built from. Unreal names a package from
its file's location, so a file moved or copied outside Unreal keeps an old name here; a host can
compare it with the name the file's location gives and move the package's own paths. UE 4.27
packages that save `None` report `None`, with package-relative paths. The same minor adds optional
`assetClass`: the class of the package's main asset, chosen as Unreal's loader does (the export
flagged as an asset and named after the package's file, else the first such export). An actor
saved in its own package reports the class of the world it belongs to. The field is absent when no
export is flagged as an asset. The worker strips both fields below minor 17.

Result frames use an explicit result kind. Generic inspection, authoring, scan, compact text,
compact texture, Blueprint graph, and saved-world values each have a named schema; there is no
untyped result field.
The shared inspection schemas are exported from `@ue-shed/protocol` so the Effect reader and the
Rust worker can converge on one wire shape.

Expected request or operation failures use rejected or failed and exit 0. Non-zero process exits are
reserved for failures that prevent the command from establishing or completing the protocol stream.
Existing human command exit behavior remains unchanged.

Change JSON Schema and fixtures first, keep Effect schemas conformant with
pnpm --filter @ue-shed/protocol contract:check, then add Rust conformance coverage.

The TypeScript and Rust sides both run the complete shared fixture set. TypeScript coverage is in
`packages/protocol/src/uasset-io.test.ts`; Rust coverage is `cargo test -p uasset-io protocol`.
Adding a result variant requires a valid fixture that both tests decode, plus an invalid fixture when
the boundary rule needs a rejection case.

### Saved translator notes

Generic keyed-text values may include `dev_notes`; new producers emit it even when empty.
StringTable entries and compact text occurrences also carry `dev_notes`. Consumers default missing
entry/occurrence notes from older producers to `""`. This additive evidence does not change the
source-only authoring value contract. The package decoder gates the serialized FString on
FortniteMain custom version >= 260 and the absence of `FILTER_EDITOR_ONLY`.

Minor version 1.18 adds optional `textGapCounts` to `text_package_record`, with the same four
reason keys and nonnegative integer counts as `gapCounts`. It counts only gaps whose undecoded
bytes may contain FText. Gap samples and streamed `text_coverage_gap` values add optional boolean
`may_contain_text`; absent classification from an older reader means unknown (text-capable).
Every gap remains reported. Without a usable saved gather table, only text-capable gaps or decode
errors make a package partial; with a usable table, only missing runtime gather entries do. Undecoded graph pins remain partial even when a runtime table is usable. The worker strips
both new fields below minor 18, including classifications on individually streamed gaps.

Minor version 1.19 adds optional `staging` to `extract_text_packages`: a directory and one group
number below 4096 for each requested path. The worker then writes each package's record, or its
package `error`, as one JSON line (the same object a `text_package_record` result carries) to
`<directory>/<group>.ndjson`, and streams a `staged_text_package` result with the package path,
group and line size in its place. Lines and staged results follow completion order, not path
order. The directory must exist and hold none of the group files; the worker creates each file it
writes and flushes them all before the summary. The closing `text_summary` is unchanged. Staging
needs explicit paths and is rejected below minor 19. A host reads each group in its own worker, so
package text never crosses the host's event stream.

From 1.19, `protocol-session` also answers `project_index_status`, so a host that holds a reader
session reads status without starting a process. Older workers fail it in a session with
`unsupported_session_operation` before doing any work; ask them through `protocol` instead.

Minor version 1.20 adds `findings_evaluate`, `findings_accept` and `findings_query` to the
native Game Text engine. Evaluation takes the canonical internal v4 rule document inline as JSON
text in `rules`, read with lone UTF-16 units preserved, and the host's resolved
`collationLocale`. `findings_accept` registers a review's accepted findings for a findings
`key` and returns an acceptance key. `findings_query` takes a JSON payload naming the findings
`key`, a view, filters, an order and a page of at most 5,000 findings, and returns them with
interned places, the existing finding evidence and identities, and optional counts. Responses over
16 MiB use a scoped `{file}` result; the host reads and deletes it. Evaluation and reads retain
the pinned joined identity, and stale findings fail explicitly. Existing engine operations retain
their minor-15 requirement. The earlier `rows`, `findings_lines` and `findings_units` reads are
gone: a host and an engine of different builds refuse each other's contract hash, below.

From 1.20 the engine's `capabilities` outcome also carries `contract`: the engine's `buildId` and
the `contractHash` of its Rust-owned contract. A host compares them once, on a session's first
call, refuses a different contract and then trusts the session's messages.

Minor version 1.21 adds `compare_blueprints`, in `protocol` and `protocol-session`. Its request
names a `before` and an `after` saved Blueprint file (either may be absent for an asset a change
adds or deletes; a request that names neither is rejected), an `offset` and a `limit` of 1 to
1,000 entries. The `blueprint_comparison` result carries one page of the native graph diff: the
whole diff's counts and parent class, then up to `limit` entries from `offset` (variables,
components, class defaults, then each changed graph's nodes and wires, a graph renamed and
nothing else being one entry), with `total` counting them all. It also says which sides read in
part (the outcome is then partial), what either file holds that the diff does not read
(`widget_layout`, `widget_animations`, `timelines`), and the seconds spent reading, projecting and
comparing. Graphs, nodes, pins, variables and components pair by saved identity, so moved and
renumbered nodes are counted rather than listed. Older workers reject the operation before
acceptance.

Minor version 1.22 adds `compare_packages` and extends `publish_packages`. `compare_packages`
compares a refresh's changed shards, given as a plan file (one `{group, expected}` line per shard),
with the shards the index holds. It writes each shard's rows (`{group}.rows`, little-endian 32-bit
integers: a held row, or -1 minus the index of a changed entry) and the changed entries
(`changed.ndjson`, plan-file lines) to `outputDirectory`. It reports per shard whether the held
records are `current` (same format and audience policy), and how many entries it retained,
changed and must read. A `publish_packages` input may name its rows in `rowsFile` in place of
`rows`, and may omit `previousKey` for a shard the index doesn't hold yet. A refresh that changes
every package shard then sends one bounded request and still publishes all shards in one root
publication. Rust interns each string domain once across a request's input files. Older workers
reject these forms before acceptance.

Minor version 1.23 adds package dependencies to the Project Index. `project_index_query` takes two
new query kinds, `dependencies` and `dependents`, each naming 1 to 1,024 project-relative package
`paths`, with optional `transitive` and `edges` (`hard`, `game`, `build`: a present field requires
that value). `dependents` also takes optional `classes`, which keep results with one of those
exact export classes without narrowing the walk. Both return `package` items: the package path
and name, its export classes, and its dependencies as the Asset Registry records them, each with
its `packagePath` when it resolves to an indexed package, and `failure` when its header could not
be read. Dictionary pages carry the same item with page-string references. Count requests do not
take the dependency kinds.

`project_index_status`, `project_index_refresh` and `project_index_rebuild` take optional
`plugins`, which selects a separate catalog that also indexes content plugins under `Plugins/`; its
`projectId` ends in `#plugins`. A refresh or rebuild may set `changes` to receive
`summary.changes`: the base generation, the paths whose signature changed or appeared, the paths
removed, and `complete: false` when there were more than 65,536 (the lists are then empty). From
1.23 every summary also lists its content `mounts` (Unreal mount name and project-relative
directory). Older minors reject the new fields and kinds before acceptance, and their summaries
omit `mounts` and `changes`.

Minor version 1.24 adds `package_header`, in `protocol` and `protocol-session`. It reads one
package's header from a file holding the package's leading bytes, for a host that holds only the
start of a package (for example from a version-control server) and knows the whole package's
size. The request names the file in `assetPath` and the whole package's size in `fileBytes`, a
positive integer. The reader checks every export span against `fileBytes`, as a header scan checks
them against a file's real length. So the file need hold only the summary and the header
(`total_header_size` bytes), and the reader never reads past the header. Optional `packagePath`
names the package in the result's `path`, such as its project-relative path; without it, `path` is
`assetPath`.

The `package_header` result carries an `outcome`:

- `{ "status": "header", "header": … }`: the `SavedAssetHeader` a header-depth scan gives for the
  whole file. Its exports carry their class names and paths, `matched_names` is empty, and
  `package` holds the name and `header_data`. The package name and object paths come from the
  summary, as in a scan: a scan does not name a package from where its file sits. UE 4.27 packages
  that save `None` therefore have package-relative object paths. Class paths of engine and script
  classes are absolute either way.
- `{ "status": "needs_bytes", "requiredBytes": n }`: the file ends before the header does. Supply at
  least `n` leading bytes and read again. While the summary cannot be read, `n` is the 64 KiB window
  a disk read grows its summary probe to, or `fileBytes` when that is smaller. Once the summary is
  readable, `n` is the exact header size. `n` is always more than the file held, so a host reaches
  the header in at most three reads.

A `fileBytes` of zero is rejected before acceptance. A `fileBytes` smaller than the file fails with
`invalid_request`. A header the parser refuses fails with the codes an inspection uses, such as
`malformed_data`, including a `fileBytes` smaller than where the last export's data ends. Header
scans and other reads of files on disk are unchanged: a file truncated on disk still fails as
`asset_malformed_data`. Older workers reject the operation before acceptance, and the worker
rejects it below minor 24.

Minor version 1.25 lets a big refresh report what it would otherwise drop. `project_index_refresh`
and `project_index_rebuild` take optional `maximumChanges`, 1 to 1,048,576: the most changed and
removed paths the change report lists (65,536 when absent). Past it the report still says
`complete: false` with both lists empty, which means "too many changes, reload", and now also
carries `total`, the number of changed and removed entries. A host that needs the paths after a
branch switch or mass resave raises `maximumChanges` instead. The summary carries
`omittedDiagnostics` when the refresh recorded more diagnostics than the 64 it keeps, so a full
list no longer hides how many problems were left out. Both fields are absent when there is nothing
to count. The worker rejects `maximumChanges` below minor 25 and strips `total` and
`omittedDiagnostics` from results for older minors.

Minor version 1.26 makes a one-file edit cheap to index. `project_index_refresh` takes optional
`changedPaths`, at most 65,536: the files that changed since the last refresh, as a file watcher
reports them, project-relative or absolute. The worker then lists only those files' directories,
compares only their bundles (a package and its sidecars) with the index and reads only the changed
headers, instead of walking the project, and the summary, change report and pages are what a walk
would give. It walks anyway when the paths alone could miss a change: no complete committed index,
more than 4,096 paths, a path that may be a directory, a `.uproject` or `.uplugin`, changed mount
points, or a path in another case than the files on disk. Name files, not the directories that
hold them. `project_index_rebuild` does not take `changedPaths`. A complete summary (refresh,
rebuild and status) carries `inventoryDigest`, the lowercase hex SHA-256 of every inventory fact:
each package path, its own and its sidecars' sizes and modified times, and its header data. Equal
digests mean equal inventories, whichever refreshes wrote them, so a host can tell whether the
inventory changed without paging through it; a partial summary has none. From 1.26
`protocol-session` also runs `project_index_refresh` and `project_index_rebuild`, so a host can
keep one warm worker for refreshes; older workers fail them in a session with
`unsupported_session_operation` before doing any work. The worker rejects `changedPaths` below
minor 26 and strips `inventoryDigest` from results for older minors. A refresh without
`changedPaths` on a Windows volume that keeps a change journal reads the journal for the content
directories that changed since the committed index was listed, instead of walking, and gives what
a walk would give; it walks whenever the journal cannot say. Requests and results are unchanged.

Minor version 1.27 lets a header query ask for less. `project_index_query` takes a `union` query:
1 to 16 `filters`, each an `exact_classes`, `class_prefixes`, `class_name_suffixes` or
`serialized_names` filter with 1 to 64 values. It pages the packages any filter matches, each once,
in path order, with the same cursor, page bound and generation check as the other kinds, so a host
that needs several filters makes one pass instead of a query per filter and a merge. Header queries
(`exact_classes`, `class_prefixes`, `class_name_suffixes`, `serialized_names` and `union`) take
optional `fields`, the header fields each item carries: `classes`, `serializedNames`,
`matchedSerializedNames` and `headerData`, each at most once, and not both `serializedNames` and
`matchedSerializedNames`. `matchedSerializedNames` fills `serializedNames` with only the names the
query's `serialized_names` filters ask for, in header order, so a host can tell which packages
matched a name without receiving every name. A field `fields` leaves out is absent from every item
(`classes` and `serializedNames` are therefore optional in header items) and never enters the
page's `strings`; `[]` carries only `kind`, `packageName` and `packagePath`. Without `fields` an item
carries every field, as before. The worker rejects `union` and `fields` below minor 27, before
`accepted`. A host whose worker predates 1.27 can send the same header query without `fields` and
drop what it did not ask for; a union has no such fallback.

Minor version 1.28 adds `extract_assets`, a projection of the exports of chosen classes. Its
selection matches `extract_text`, plus `classes`: 1 to 64 class filters that match as scan
`classes` filters do (a full class path, or a bare class name). Each selected package with such an
export yields one `asset_package` result carrying `fileBytes` and an `inspection` whose `assets` and
`decode_errors` cover only those exports and which has no `metadata`; other packages are skipped
after their header. The worker reads each package's header and then only up to the end of the last
selected export, so bulk data saved after the exports (texture pixels, for example) is never read.
Results stream one package at a time in path order, followed by `asset_summary` (`depth: "assets"`).
Packages that cannot be read or parsed are summary diagnostics. The optional `properties`, 1 to
256 names, keeps only the tagged properties with those names, at any depth: a struct's fields are
matched by their own names, so a caller lists a struct and the fields it reads in it. Other tagged
properties are read and validated but left out of `assets`. Without it every property is kept.
The worker rejects the operation below minor 28, and an empty or oversized `classes` or
`properties`, before `accepted`.

Minor version 1.29 adds `project_index_import`: seed the index from a snapshot another workspace
exported and refresh it, in one step, with a refresh's events and summary. It takes a refresh's
`cacheRoot`, `projectRoot`, `plugins`, `changes` and `maximumChanges`, plus `snapshotPath` (a
block-format export or a compact one; the worker tells them apart by their first bytes) and
`changedPathsFile`, a UTF-8 file of the project-relative paths that differ from the snapshot, one
per line (`\n` or `\r\n`, blank lines skipped), in any case, order and separator, duplicates
allowed; an empty file says none do, and paths that name no file are ignored. A path that is
absolute, names a parent (`..`) or holds a NUL fails the request with `invalid_request` before
anything is installed. A file of the snapshot's path, kind and size that the list does not name
keeps its snapshot entry with the local modified time instead of being read; with `onlyReadOnly:
true`, a writable file is read as well. A package with a sidecar is kept only if every file of its
bundle is. Every other file is read as a refresh reads it, and plugin headers are always read again,
since a snapshot carries no mount table to trust them with. `changedPackages` counts the packages
read, and the change report (with `changes: true`) lists the files not kept from the snapshot and
the snapshot's files that are gone, relative to the snapshot's generation. Nothing is published
until the refresh commits: a request that fails or is cancelled before then leaves the cache as it
was. The metrics and result follow the commit, so a request whose response is lost, or exceeds
`maximumOutputBytes`, may have committed: check `project_index_status` before retrying. An existing
index fails the request with `project_index_exists` unless `force` is true, and is replaced only
when the import commits. If the host wrongly leaves a changed file off the list, its entry stays
wrong until the file next changes. The worker rejects the operation below minor 29, and with
`changedPaths`, before `accepted`; `protocol-session` runs it too.

### Active package input budget

`limits.maximumInFlightPackageBytes` is an optional positive integer byte limit for text and
texture projection. Texture and asset projections read only a package's header and selected
exports, so they charge each package 1 MiB rather than its file size. Omission uses 268,435,456 bytes (256 MiB), independently of
`limits.concurrency`. Workers admit the first fitting package in the bounded delivery window;
smaller inputs may pass a waiting larger one. An input larger than the whole limit starts only
when no other package is active and runs alone, including against zero-byte inputs. Credits are
held through package processing and worker serialization, then released before result delivery.
The size is filesystem metadata observed before scheduling. Unknown sizes reserve the largest
representable file size; the worker retains its existing per-package read diagnostic.
This bounds input sizes, not decoded allocations, staged
results or working set. Existing requests and result shapes are unchanged; older workers reject
the new optional limit before accepting it. Hosts may continue omitting it.
