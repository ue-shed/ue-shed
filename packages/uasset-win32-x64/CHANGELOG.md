# @ue-shed/uasset-win32-x64

## 0.37.0

### Patch Changes

- f8750e7: Project Index header queries now skip blank serialized names that could cause a reader to reject
  an entire page. Plain and dictionary responses keep up to 64 names per package, giving requested
  names priority. Existing indexes work without a rebuild.
- 194cb5c: Project Index scans avoid copying stable package paths and reuse encoded header records during
  catalog staging. A failed metadata check now reports the read error separately from a missing
  package. Refresh diagnostics report staging time separately from the total cost of catalog writes.
- 8ecacae: The first refresh after importing a Project Index snapshot checks the destination workspace
  before trusting watcher hints. This catches unreported edits, additions and deletions while
  reusing matching Content headers. Plugin dependencies are checked under the local mount points.
- a52892d: Large Project Index builds on Windows overlap slow file opens while keeping the same number of
  header parsers. Fast scans continue to read packages directly.

## 0.36.0

### Minor Changes

- f6f46c8: Add offline asset query primitives, a semantic package diff and Project Index diagnostics (name search, dependency closure, referencer walks and index export and seed) to the native reader, `@ue-shed/unreal-assets` and the CLI. The Windows native package now ships Game Text indexing as a sibling `game-text-engine.exe` beside a smaller `uasset.exe`; hosts that copy `uasset.exe` out of the package must copy both.

## 0.35.3

No changes in this release.

## 0.35.2

No changes in this release.

## 0.35.1

No changes in this release.

## 0.35.0

No changes in this release.

## 0.34.1

## 0.34.0

## 0.33.1

### Patch Changes

- a8dc54a: Speeds up cold Project Index builds on large projects without changing the cache format or query
  output.
    - On Windows, package header reads and whole-file asset reads now open files with
      `FILE_WRITE_ATTRIBUTES` (falling back to plain read access on denied or read-only volumes) and
      suppress NTFS `LastAccessTime` updates on the handle, avoiding per-file MFT metadata writes and
      change-journal churn during cold walks. On a project of about 783,000 packages with cold access
      times, header reading drops from about 26.2 s to about 7.0 s (worker processing from about
      21.8 s to about 3.0 s) while leaving file access times untouched.
    - On Windows, content directory discovery now streams 64 KiB `NtQueryDirectoryFile`
      (`FileFullDirectoryInformation`) batches through a thread-local buffer and header observations
      read size and modification time from the open handle via `GetFileInformationByHandleEx`,
      trimming warm directory enumeration by about 8–9% and avoiding redundant path normalization.
    - Large catalog commits now build class and serialized-name postings and encode their directories
      in parallel across bounded key ranges with ~32 MiB batch memory, cutting catalog commit time on
      about 783,000 packages by about 21% (from about 1.93 s to about 1.53 s) with byte-identical
      output.

## 0.33.0

### Minor Changes

- a565b73: A one-file edit no longer rewrites the whole Project Index. A small refresh writes a delta of the
  entries it changed over the committed snapshot, and compacts into a new snapshot once the delta
  grows past 16,384 entries or 5% of the index. A refresh target can name the files a watcher saw
  change (`changedPaths`, uasset-io v1.26): the refresh then looks only at those files and their
  sidecars instead of walking the project, with the same result, and walks anyway when the paths
  alone could miss a change. A complete summary carries `inventoryDigest`, a SHA-256 of every
  inventory fact, so a host can tell whether the inventory changed without paging through it.
  Refreshes run in a worker session of their own that stays warm between edits.
- f5c9c09: Project Index queries can ask for less. uasset-io v1.27 adds a `union` query that pages the
  packages any of up to 16 header filters matches, each once, in path order, and lets header queries
  name the `fields` their items carry (`classes`, `serializedNames`, `matchedSerializedNames`,
  `headerData`). `@ue-shed/unreal-assets` adds `ProjectIndexQuery.cases.Union` and an optional
  `fields` on header queries; a field a query leaves out is empty in its items. On a worker older
  than v1.27 a header query with `fields` reads every field and the adapter leaves out the rest; a
  union fails as `ProjectIndexIncompatibleWorker`. Header items in v1.27 pages may omit `classes` and
  `serializedNames`.

    Every query page also decodes faster: the host validates a dictionary page frame in one walk and
    expands it in one pass instead of two schema walks, and the worker decodes a page's record blocks
    on several threads. On a project of about 800,000 packages a five-filter sweep drops from about
    410 ms to 210 ms with the same frames; as one union with only classes and matched names it takes
    about 170 ms, sends 6.8 MB instead of 17.1 MB and holds about 90 MiB less Node memory.

### Patch Changes

- Faster Game Text scanning, snapshot publication, delta planning, and localization import with
  unchanged output and `UESHT004` format compatibility:
    - Parallelized `extract_text_packages` and `join` with heaviest-first shard staging, streaming
      package-text extraction, surrogate-preserving `join.meta` decoding, and O(1) warm-open witness
      reuse.
    - Bounded Catalog change log (`changes.json`) and delta shard planning (`try_plan_delta`) that
      rekeys only affected shards (up to 32 shards, resolving sidecar edits case-insensitively to exact
      Catalog package paths and falling back to a full plan once the shard budget is exceeded).
    - In-memory `snapshot::Writer` buffering up to 32 MiB before spilling to a temp file, with
      pre-write structural validation and without redundant release-mode post-write reread passes.
    - Single-pass `.po` string decoding and per-batch project-root canonicalization during localization
      import.

    On a project of about 780,000 packages (about 10,800 text-bearing packages), cold Game Text
    preparation drops from about 41.5 s to 13.2 s (3.1× faster) with bit-exact output parity.

- a52dfe7: A Project Index refresh told nothing about what changed (a host that starts cold, or one whose
  file watcher missed a source control sync) no longer walks the whole project on Windows. Each
  generation now records the NTFS change journal position its content was listed at, and the next
  such refresh reads the journal, without administrator rights, for the content directories that
  changed since, then lists and compares only those, with the same result, change report and
  `inventoryDigest` as a walk. On a project of about 800,000 packages an unchanged refresh drops from
  about 1 s and 150 MB to about 30 ms and 24 MB, and a one-file edit from about 1.3 s to about 40 ms.
  It walks as before when the journal cannot say: another platform or file system, a journal that was
  replaced or has wrapped, a directory renamed, moved or deleted below a content root, a changed
  content root, or more than 4,096 changed directories; `walked_because` says why. The cache format
  is unchanged.
- Project Index builds and refreshes stream snapshots directly, move string interning onto header
  workers, and share paths and signatures through a compact arena (`SignatureArena`) and slim
  `HeaderIndex` tables. Persistent refresh sessions reuse verified snapshot state across calls, and
  the retired SQLite Catalog oracle is replaced by an in-memory differential test (dropping the
  `rusqlite` native dependency).
- acd93eb: Project Index queries no longer decode the whole inventory before their first page. The snapshot's
  row index now records a checksum for each 128-row chunk of the inventory and lists the map rows, so
  a query decodes only the chunks its cursor and its matches fall in: on a project of about 800,000
  packages the first inventory or map page drops from about 120 ms to under 10 ms, and the first
  class or name page from about 160 ms to 30–45 ms, with a fraction of the memory. A refresh keeps
  each directory's path once instead of every file's whole path, which takes about 50 MB off an
  unchanged refresh of the same project. One-shot native workers and the Project Index refresh
  worker start with the allocator returning freed memory at once (`MIMALLOC_PURGE_DELAY=0`) unless the
  environment already sets it, which lowers a full build's peak memory by about a third. The cache
  moves to `catalogs-v10`; the first refresh rebuilds it.
- Faster saved-package decoding in `uasset-parser` and `uasset-inspection` with unchanged output:
  container struct replay, reusable decode session tables (honoring dynamic schema providers and
  per-decode omission policy), optional filtered record omission, zero-allocation property tag
  fast-skip, lean `EdGraphPin` decoding, and in-place package path normalization. On large Blueprint
  and level packages this cuts allocated bytes by about 31%, peak live memory by about 20%, and
  decode time by about 16%.

## 0.32.0

### Minor Changes

- 69aed82: Big maps and projects no longer lose data without saying so.
    - Game Text groups past the first 200 can be listed. A search request's new `groupOffset` asks for
      the next page of up to 200 groups, and the answer's `groups.offset` says which page it is, with
      `more` counting the groups after it. Requests without it list the first 200 as before.
    - A Project Index refresh that sees more than 65,536 changed paths still reports
      `complete: false` with empty lists, and now says how many changes there were in `total`. A host
      that needs the paths after a branch switch or mass resave can raise the limit with the refresh
      target's `maximumChanges` (up to 1,048,576; uasset-io v1.25). A summary that kept only the first
      64 diagnostics now counts the rest in `omittedDiagnostics`.
    - Map History no longer misses old moves and renames silently. When Perforce's filelog fills the
      revision window for a file of the map's lineage, the history carries a
      `map_lineage_may_be_incomplete` diagnostic, and the new `limits.maxFilelogRevisions` widens the
      window (default `maxChangelists + maxDirectMapMoves + 2`, as before). The direct-move limit is
      now `limits.maxDirectMapMoves` (default 16), and hitting it says to raise that limit instead of
      suggesting a shorter range, which never helped.

## 0.31.0

## 0.30.0

## 0.29.0

## 0.28.0

## 0.27.1

## 0.27.0

## 0.26.0

### Minor Changes

- 0dff7b5: The asset reader decodes far more of a saved package's properties instead of keeping them as raw
  bytes. On a large UE 4.27 project the values left raw fell from 654,042 to 1,019, and on a UE 5.7
  project from 82,023 to 261. Newly decoded:
    - enum arrays in UE 4.27-era packages, and per-platform values (`PerPlatformFloat`, `Int`, `Bool`,
      `FrameRate`);
    - skeletal mesh sampling tables, field paths, delegate bindings and gameplay tag containers;
    - material input connections and constants, and the `Vector3f`, `Vector4f`, `IntVector2` and
      `Box2f` math types;
    - optional properties and Universal Object Locators;
    - Niagara maps, variable records, VM function bindings and shader parameters;
    - Landscape layer maps and physics constraint instances;
    - formatted text (`FText::Format` with named or ordered text arguments).

    Each layout follows the engine's own serializer for the versions it accepts. Anything else, such as
    text formatted with numbers, which depends on the locale, keeps its raw bytes as before, so coverage
    diagnostics report only what is still raw.

### Patch Changes

- 0eae338: Game Text no longer lists text saved as the result of `FText::Format`, such as a graph node's
  title, a split pin's label or a Sequencer track's name. Unreal doesn't gather a formatted result,
  because it has no text ID; its pattern is gathered where it is defined. Each filled-in result used
  to be listed under the pattern's key, so a pattern used with different arguments showed as **Same
  key, different text**. Inspection still shows the decoded result.
- 279d7eb: Cancelling a Game Text quality check now stops it promptly, while it prepares its columns, and the
  reader stays usable for the next request. Before, a check cancelled during that step could run past
  the cancellation deadline, and the reader was restarted. Results of checks that finish are
  unchanged.
- 0dff7b5: Faster reading and Game Text scans, with identical results. The reader reuses a property layout it
  has already checked when the next export of the same class has the same bytes, and does less lookup
  work per property; the WASM inspector is about 45% faster. Game Text builds its shared strings and
  query indexes with less copying and in parallel, and skips work that can't produce text. A first
  scan of a large UE 4.27 project went from about 36 s to 32 s, and of a UE 5.7 project from 3.4 s to
  3.1 s.

## 0.25.0

### Patch Changes

- 34a3295: The WASM runtime adds `runtime.openPackage(path, bytes)`, a handle that parses a package once and
  serves `inspect`, `extractText`, `extractTextures`, `extractAuthoringTable`, `extractLevelSequences`,
  `extractBlueprints` and `extractAnimations` from it with the same results as the per-call methods;
  `free()` releases it. Inspecting through one handle is 13–33% faster.

    The native reader decodes property streams faster and with about 40% less peak heap, and native text
    extraction decodes only properties that can hold text. Text, places and text-capable gaps are
    unchanged; coverage gaps that cannot hold text are no longer reported, and some exports that failed to
    decode now decode. Game Text cold builds are about 40% faster: the reader allocates with mimalloc,
    reuses its compression contexts, and parses localization manifests and archives in one pass with
    byte-identical columns and diagnostics.

## 0.24.0

### Minor Changes

- The reader answers uasset-io v1.21's `compare_blueprints` request, which compares two saved
  revisions of a Blueprint a page at a time; `compareBlueprintRevisions` in
  `@ue-shed/unreal-assets` uses it.

## 0.23.0

## 0.22.0

## 0.21.0

### Minor Changes

- 5ece9e8: Game Text caches are smaller. Integer and string-ID columns in `UESHT004` snapshots can use two new
  section codecs: zstd over the values' bytes grouped by significance, or over the differences of a
  non-decreasing column. The native writer picks per column by compressing a sample, and encodes a
  layer's sections in parallel; TypeScript readers decode both. Because older readers cannot, the
  cache namespace moves to `game-text-v2` and existing caches rebuild once. On a local UE 5.7
  project (~11k packages) the Game Text cache shrinks from 19.4 MB to 8.3 MB.
- bde914e: The Project Index Catalog is compressed. Snapshots move to `catalogs-v6` (`UESHC004`): the sections
  readers decode whole are zstd frames, and posting lists and header records are independent 64 KiB
  blocks, so queries still decode only what they read. A local UE 5.7 project's snapshot (about
  11,000 packages) shrinks from 9.7 MB to 1.9 MB. Existing `catalogs-v5` caches are ignored and the
  next refresh rebuilds the index.
- 05f4e1a: Package text can skip the host's event stream. uasset-io 1.19 adds `staging` to
  `extract_text_packages`: the reader writes each package's record line to a group file and streams a
  small `staged_text_package` result instead, in completion order, so one large package no longer
  holds back the rest. `AssetReader.stageProjectTextPackages` and `GameTextIndexSource.stage` expose
  it, and cold Game Text imports use it when the reader supports it: each import worker reads and
  validates its own group, and the main thread never parses package text. The reader creates each
  group file exclusively, so a large read split into several requests stages each request in its own
  directory and every staged event names the file holding its record; `batchStagedProtocolPaths`
  sizes those requests including their group numbers. Projection reads now
  default to up to eight workers (at least four) when a request sets no `limits.concurrency`.

    Staged snapshot files are written uncompressed, unsynced and in batched writes, since the writer
    reads them once in the same session; `writeSnapshotFile` takes `{ durable: false }` for this.
    A native writer publishes staged cold layers from their files (`SharedIndexWriter.publishColdFiles`)
    without the host opening each one.

### Patch Changes

- 8a614e0: Build cold Game Text indexes faster with the same results. The native writer encodes a cold
  batch's new layers concurrently, the full join orders units and lines with precomputed collation
  keys and builds place keys in parallel, and joins report `join_*` stage seconds. Cold package
  imports for the native writer skip preparing sorted string runs it never reads, and start fewer
  workers, sized to the packages read, while the reader is still extracting.
- ca41635: Read large saved Blueprints and Niagara packages faster with identical output. A Blueprint's
  graph membership is decoded once per owning export instead of once per graph and node (a 32 MB
  Blueprint went from 4.6 s to 0.35 s), fixed-size numeric array elements no longer allocate an
  error breadcrumb each, and text projection skips numeric leaves.
- b77e2e3: A saved Game Text index can be reopened without rescanning.
    - `GameTextIndexSteps.openCommitted({ projectRoot, targetName? })` opens an already committed view
      and returns `None` when there is none to use, without reading packages or rebuilding.
    - The workspace's `configuredRefresh(false)` uses it to show a saved index at once. Its completed
      result then carries `cached: true` (optional on `TextCorpusQueryRunResult`). The cached view can be
      browsed and searched, but quality rules, operation targets and investigation exports wait until a
      refresh has checked it against the current Project Index. A refresh replaces it.
    - The native engine reports the ID index's load and build seconds separately in `stage_seconds`
      (`id_index_raw_*`, `id_index_line_*` and `id_index_unit_lines_*`).

- 4a25d69: Project Index status no longer starts a process for each check. The `uasset` protocol session now
  answers `project_index_status`, and the process-backed `ProjectIndex` reads status through its
  existing reader session, falling back to a one-off process for an older reader.

## 0.20.0

### Patch Changes

- Bundle uasset-io 1.17 with main-asset class and saved package-name evidence for Game Text
  asset-type filters and moved-package path resolution.

## 0.19.0

### Patch Changes

- Bundle the native Game Text reader with exact-source filters, source groups, aggregates,
  projected localization exports, corpus headers and fingerprints, and indexed ID lookups.

## 0.18.0

## 0.17.1

## 0.17.0

## 0.16.2

## 0.16.1

No direct behavioral changes; version advanced for suite alignment.

## 0.16.0

### Minor Changes

- dbb471e: Tell player text from editor text in Game Text.

    Every text occurrence now records its `audience` (`player`, `editor` or `unknown`), why
    (`audienceReason`) and the policy row that decided it (`audienceRule`). Unreal's own evidence comes
    first: uasset-io v1.11 adds `gather_editor_only` to package text record occurrences, the editor-only
    bit Unreal saved for that text in the package's gatherable text table. Otherwise the reviewed,
    studio-agnostic `TEXT_AUDIENCE_POLICY` table decides (reflection tooltips, Blueprint, animation,
    Niagara and material graph nodes, editor modules, tooltips and categories, the UMG palette
    category and Niagara script metadata are editor text; String Table entries, DataTable cells,
    Blueprint enum display names and widget designer trees are player text). Units, search results and
    localization lines roll their visible occurrences up: player if any is, else unknown if any is,
    else editor.

    Search and query requests take an `audience` filter clause, `facets.audiences` and
    `group: "audience"`; Workbench's Filter and Display menus offer them. `gameTextCsv` and
    `localizationLinesCsv` add an Audience column. With a target that does not gather editor-only data
    (`ShouldGatherFromEditorOnlyData`, false by default), editor text that would read "Not gathered
    yet" is "Outside this target" with `outOfScope: "editor_only_data_not_gathered"`, so localization
    checks skip it; lines outside the gather paths carry `outside_gather_paths`.

    The package text index format moves to `package-text-v4` and joins to `joined-v13`, so existing
    caches read their packages once more. The audience policy is part of each shard key, so later
    policy changes re-encode stored shards without reading packages again.

- 7d925d7: Fold compiled Blueprint copies into the text a Blueprint authored.

    Compiling a Blueprint saves its widget tree, animations and defaults again under the generated
    class (`WBP_X_C`, animations as `Name_INST`), its default object (`Default__WBP_X_C`) and sometimes
    a skeleton class (`SKEL_WBP_X_C`). Game Text listed each widget text twice, and a Blueprint edited
    but not compiled read as "Same key, different text".

    uasset-io v1.12 adds `blueprintClasses` to package text records: each Blueprint, the export its saved
    `GeneratedClass` names, that class's `RF_ClassDefaultObject` export, and a saved skeleton class and
    its default object. Game Text folds every copy into the occurrence at its authored site with the
    same property and key, keeping two same-key properties of one object as two places and leaving
    sites saved only under the class (such as construction-script nodes) as their own places. Nothing
    is folded from names alone, so an asset whose own name ends in `_C` is untouched.

    Each place keeps the authored text as its source and lists its copies in `copies` (`objectPath`,
    `kind`: `generated_class`, `instance`, `class_default` or `skeleton`, and `source`). Counts,
    search, facets, exports, localization joins and the index follow the places. A copy with other text
    no longer makes its key conflicting. When a copy the game runs (the generated class or class
    default) holds other text, the unit gets the `compiled_copy_differs` review signal ("Blueprint not
    compiled since edit") and the Workbench line page says what the game shows; a skeleton-only
    difference is listed but raises no signal. A place's audience rolls up over the place and its
    copies, each classified from its own gather-table bit and class, so an editor-only place with a
    runtime compiled copy stays player text.

    The package text index format moves to `package-text-v5` and joins to `joined-v14`, so existing
    caches read their packages once more.

## 0.15.0

## 0.14.0

### Minor Changes

- 8f9bcf1: Saved text coverage now follows the package's own gatherable text table, the list Unreal's asset
  gather reads. A package is partial only when a runtime entry from that table was not decoded;
  undecodable properties that hold no gatherable text (native Niagara structs, for example) remain
  reported as coverage gaps without making the package partial. The table is used only where Unreal's
  gather would use it; Blueprints with bytecode, which are saved without one, keep the previous
  decoder-gap rule. uasset-io v1.10 adds `gatherCoverage` to package text records, Game Text adds
  `coverage.missingGatherableText` and `gatherable_text_not_decoded` diagnostics with the unread
  source text and Unreal site, and user-defined enum display names are now read as text. Entries
  match on namespace, key and source text, so an unread source variant under a decoded key stays
  missing, and authored bracketed namespaces are compared as Unreal saved them. UE 5.8 user-defined
  enums, which save an extra underlying-type byte, now decode instead of failing.

## 0.13.0

## 0.12.0

## 0.11.0

### Minor Changes

- 1f01e74: Add the opt-in uasset-io v1.8 package-text extraction operation and public reader stream.
  Each decoded package carries occurrences, complete gap counts and at most three diagnostic
  samples. Preserve the existing extraction stream and add a corpus adapter for package records.

    Negotiate uasset-io v1.9 package flags and gatherable-text summary count/offset in saved headers and Project Index
    header pages. Rebuild disposable Catalog caches for header profile 2. Candidate helpers use
    Unreal's gather flag, non-empty summary and saved external-package relationships; the fixture
    audit proves that TextProperty adds no candidates and every decoded occurrence is retained.

    Add optional corpus coverage for `not_gatherable` packages and exclusion diagnostics, retained
    in bounded localization status reports and Game Text coverage notes, with an optional excluded
    count in validated query summaries. This release also adopts the signature-keyed shared
    package-text layer in CLI and Workbench.

- 67a611c: Saved-world reads now produce contract 2.1, which only adds optional fields. Each actor reports
  `decode` (`partial` when its export or a subobject failed or kept a property value undecoded), its
  saved `parentComponent`, and `heldBy` when a child-actor component that names it in `ChildActor`
  belongs to another saved actor. The result lists every unreadable package or export in
  `packageErrors`, with its category, detail and whether an actor may have been lost, instead of only
  counting them in a diagnostic. Exports that decoded with undecoded property values are summarized in
  one `skipped_property` entry per package, with `count`, `exports` and the most frequent types; they
  do not make the package partial. `uasset saved-world --skipped-properties export` lists one entry
  per export instead. 2.0 documents still decode; consumers that pin `minor: 0` must accept `1`.

    The reader decodes `FIntPoint`, `FColor`, `FLinearColor`, `FBox2D` and `FMatrix` inside arrays,
    sets and maps, where they are always binary. An unknown struct inside a container decodes as a
    tagged stream only when the container's tag proves it; otherwise only its property is skipped, with
    the reason recorded, rather than failing the export or guessing. Landscape heightmap edge-fixup exports, which hold only native binary, are
    skipped instead of reported as failures.

## 0.10.0

### Minor Changes

- 8e83f1a: Read saved Game Text from Unreal 4.27 through 5.3 packages that use legacy property tags. The native
  reader and WASM inspection decode legacy tags, containers and text histories alongside the 5.4+
  layout. Text coverage gaps add `legacy_container_element_without_type_information`,
  `feature_unavailable_for_engine_version` and `property_decoder_rejected` reasons beside
  `unsupported_text_history`; consumers that switch exhaustively on the reason should handle them.

## 0.9.3

No direct behavioral change. Align with the UE Shed 0.9.3 suite and exact internal dependency pins.

## 0.9.2

## 0.9.1

## 0.9.0

### Minor Changes

- b8c7623: Add saved Blueprint and Sequencer review through the public reader, CLI, and Workbench:
  typed Level Sequence reads, reference inventory and resolution, and bounded comparisons with
  explicit incomplete evidence. Validate richer Blueprint graphs and regenerated sequences on
  Unreal 5.7 and 5.8. Include native property-bag decoding and saved animation summaries.
- 679d972: Decode boolean container bytes correctly and expose saved bool, integer, byte/enum, and visibility
  channels through Level Sequence schema 5. Preserve omitted defaults, channel flags and enum references;
  extend native/WASM, comparison, and Unreal 5.7/5.8 conformance.
- e5c5811: Expose shared Sequencer settings, scoped camera cuts, binding metadata and saved string/object
  channels through schema 6. Add Blueprint variable declarations, saved CDO overrides and component
  hierarchies/templates through schema 2. Publish bounded contracts and update native/WASM readers,
  reference navigation, comparisons and viewers with independent UE 5.7/5.8 fixture conformance.

    Decode source-checked inherited actor/component native records, including saved construction-script
    member references and conditional scene flags. Expose native evidence separately from tagged
    properties and include it in Blueprint comparisons/navigation and Sequencer reference coverage.

- 3d4c6b1: Decode saved GameplayTagContainer and common math properties through the shared native layouts,
  and expose saved scalar float/double and 3D transform channels through Level Sequence schema 4.
  Each `numeric_channels` entry keeps section-local frame keys, values, interpolation and tangent
  modes, weighted tangents, nullable defaults, extrapolation, tick resolution and ShowCurve; indexed
  paths such as `Translation[0]` preserve axis identity. Missing channels and unsupported sections
  remain explicit coverage gaps. Consumers upgrading from schema 3 must accept the new track kinds
  and required channel arrays.
- 3d4c6b1: Keep saved FText translator notes. Keyed text and StringTable entries saved by UE 5.8 expose
  `dev_notes` in `readSavedAsset` inspection output and compact text extraction, and Game Text
  exposes them on each `TextOccurrence.devNotes`, separate from the source string and localization
  identity. Older packages and empty notes produce `""`. `readSavedTable` text cells are unchanged.

### Patch Changes

- 8de1090: Export bounded DataTable authoring snapshots from the portable inspection projection through
  `extractAuthoringTable`. Keep native authoring JSON unchanged and compare every authoring fixture
  between the native protocol and WASM. Add the read-only website Data Tables viewer and inspector
  handoff using the shared grid and Patterns components.

## 0.8.0

## 0.7.1

Align this package with the synchronized UE Shed 0.7.1 suite and exact internal dependency pins. There is no direct behavioral change.

## 0.7.0

### Minor Changes

- Align this unchanged package with the synchronized UE Shed `0.7.0` release. There is no direct behavioral change.

## 0.6.0

### Minor Changes

- Inspect saved Blueprint graphs without launching Unreal through `readSavedBlueprint`, native IO,
  and the WASM inspection API. Return graph/node identities, saved positions, typed pins and defaults,
  canonical links, tagged node properties, and explicit coverage diagnostics. Inspection is read-only
  and limited to supported uncooked saved revisions; it does not compile or execute Blueprints.

    Improve Project Index discovery, header batching, refresh, and query transport. Bound native
    protocol-worker shutdown and preserve typed reader failures for recovery.

### Patch Changes

- 9d054f5: Use immutable binary Project Index snapshots to improve fresh scans, indexed queries, and cache size.
  Add writer exclusion and interruption recovery checks. Existing catalog caches rebuild on first use.
  Native source builds now require Rust 1.89; SQLite is retained only for opt-in comparison tests.

## 0.5.1

### Patch Changes

- Align this unchanged package with the synchronized UE Shed `0.5.1` patch release. There is no
  direct behavioral change.

## 0.5.0

### Patch Changes

- Align this unchanged package with the synchronized UE Shed `0.5.0` suite release. There is no
  direct behavioral change.

## 0.4.0

### Patch Changes

- Align this unchanged package with the synchronized UE Shed `0.4.0` suite release. There is no
  direct behavioral change.

## 0.3.0

### Minor Changes

- bf27d37: Ship the Windows x64 `uasset` executable with saved-world version 2 output, including
  finite effective transforms, direct root-component attachment evidence, and explicit
  transform-resolution failures.

## 0.2.0

### Patch Changes

- 51c0e1b: Align the unchanged public packages with the synchronized UE Shed `0.2.0` suite release.

## 0.1.0

### Patch Changes

- 9c2cdce: Publish the stable 0.1 package set, including the headless Game Text and World Log Map History
  integration packages.
