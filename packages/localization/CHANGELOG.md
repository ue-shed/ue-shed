# @ue-shed/localization

## 0.37.0

### Patch Changes

- 7841831: Review batched translation edits in one pass over the manifest and each affected culture's PO
  and archive. This speeds up change-set review and the checks performed before writing translations.
- Updated dependencies [0f044a3]
    - @ue-shed/protocol@0.37.0
    - @ue-shed/config-explorer@0.37.0
    - @ue-shed/engine@0.37.0
    - @ue-shed/unreal-connection@0.37.0

## 0.36.0

### Patch Changes

- Updated dependencies [f6f46c8]
    - @ue-shed/protocol@0.36.0
    - @ue-shed/config-explorer@0.36.0
    - @ue-shed/engine@0.36.0
    - @ue-shed/unreal-connection@0.36.0

## 0.35.3

### Patch Changes

- Updated dependencies [fb7b076]
    - @ue-shed/engine@0.35.3
    - @ue-shed/protocol@0.35.3
    - @ue-shed/config-explorer@0.35.3
    - @ue-shed/unreal-connection@0.35.3

## 0.35.2

### Patch Changes

- @ue-shed/config-explorer@0.35.2
    - @ue-shed/engine@0.35.2
    - @ue-shed/protocol@0.35.2
    - @ue-shed/unreal-connection@0.35.2

## 0.35.1

### Patch Changes

- @ue-shed/config-explorer@0.35.1
    - @ue-shed/engine@0.35.1
    - @ue-shed/protocol@0.35.1
    - @ue-shed/unreal-connection@0.35.1

## 0.35.0

### Patch Changes

- Updated dependencies [bc28f99]
- Updated dependencies [ad5deaa]
- Updated dependencies [bc28f99]
    - @ue-shed/engine@0.35.0
    - @ue-shed/protocol@0.35.0
    - @ue-shed/unreal-connection@0.35.0
    - @ue-shed/config-explorer@0.35.0

## 0.34.1

### Patch Changes

- @ue-shed/config-explorer@0.34.1
    - @ue-shed/engine@0.34.1
    - @ue-shed/protocol@0.34.1
    - @ue-shed/unreal-connection@0.34.1

## 0.34.0

### Patch Changes

- Updated dependencies [3a6c603]
    - @ue-shed/protocol@0.34.0
    - @ue-shed/config-explorer@0.34.0
    - @ue-shed/engine@0.34.0
    - @ue-shed/unreal-connection@0.34.0

## 0.33.1

### Patch Changes

- @ue-shed/config-explorer@0.33.1
    - @ue-shed/engine@0.33.1
    - @ue-shed/protocol@0.33.1
    - @ue-shed/unreal-connection@0.33.1

## 0.33.0

### Patch Changes

- Updated dependencies
- Updated dependencies [a565b73]
- Updated dependencies [f5c9c09]
    - @ue-shed/protocol@0.33.0
    - @ue-shed/config-explorer@0.33.0
    - @ue-shed/engine@0.33.0
    - @ue-shed/unreal-connection@0.33.0

## 0.32.0

### Minor Changes

- 1d5e291: Long Unreal work on big projects no longer has to fail at a limit the host can't raise.
    - A Game Text localization step that runs past 30 minutes no longer has to time out: set
      `timeoutSeconds` on the host passed to `makeGameTextOperations`. The timeout's recovery names it.
    - A verbose gather whose commandlet log passes 256 MiB no longer has to stop: raise it with
      `makeLocalizationOperationsLayer({ logLimits: { maxBytes } })`. The failure now names
      `logLimits.maxBytes`. `defaultLocalizationLogLimits` and `defaultLocalizationTimeoutSeconds` are
      exported.
    - A Niagara preview whose cold shader compile takes over 30 minutes no longer has to time out: pass
      `commandletTimeoutMs`, or `sessionTimeoutMs` for a host-owned session, to `runNiagaraPreview`.
      A session that returns no result in time now fails with `process_timeout` naming the option,
      instead of a generic "session failed or was cancelled".
    - A supervised editor's first open with an empty DDC no longer fails validation when given more
      than an hour: `readinessTimeoutMs`, `readinessPollIntervalMs` and `terminationTimeoutMs` accept up
      to 24 hours. A readiness timeout now names `readinessTimeoutMs`.
    - Remote Control calls in `@ue-shed/unreal-connection` send stable operation names (for example
      `unreal.authoring.apply`, `unreal.authoring.save`, `unreal.authoring.actor_references`) instead of
      `remote_control.<Function>`, so a host can give one slow call more time. Both READMEs list the
      names. An `UnrealConnectionError` from a failed call carries the new name in `operation`.

### Patch Changes

- Updated dependencies [69aed82]
- Updated dependencies [477cad9]
- Updated dependencies [7e4aa1a]
- Updated dependencies [1d5e291]
- Updated dependencies [c76ef90]
    - @ue-shed/protocol@0.32.0
    - @ue-shed/unreal-connection@0.32.0
    - @ue-shed/engine@0.32.0
    - @ue-shed/config-explorer@0.32.0

## 0.31.0

### Patch Changes

- Updated dependencies [ff3c278]
    - @ue-shed/protocol@0.31.0
    - @ue-shed/config-explorer@0.31.0
    - @ue-shed/engine@0.31.0
    - @ue-shed/unreal-connection@0.31.0

## 0.30.0

### Patch Changes

- Updated dependencies [e893be6]
    - @ue-shed/protocol@0.30.0
    - @ue-shed/config-explorer@0.30.0
    - @ue-shed/engine@0.30.0
    - @ue-shed/unreal-connection@0.30.0

## 0.29.0

### Patch Changes

- Updated dependencies [8766a46]
    - @ue-shed/engine@0.29.0
    - @ue-shed/protocol@0.29.0
    - @ue-shed/config-explorer@0.29.0
    - @ue-shed/unreal-connection@0.29.0

## 0.28.0

### Patch Changes

- Updated dependencies [618560b]
    - @ue-shed/protocol@0.28.0
    - @ue-shed/config-explorer@0.28.0
    - @ue-shed/engine@0.28.0
    - @ue-shed/unreal-connection@0.28.0

## 0.27.1

### Patch Changes

- Updated dependencies [95906cd]
    - @ue-shed/protocol@0.27.1
    - @ue-shed/config-explorer@0.27.1
    - @ue-shed/engine@0.27.1
    - @ue-shed/unreal-connection@0.27.1

## 0.27.0

### Minor Changes

- b9e73b1: Game Text answers what on disk differs from its index, read-only, so a host can show "N saved
  packages changed since the last scan" without its own snapshot of the tree or a Project Index
  refresh:
    - `GameTextIndexSteps.diskChanges` and the workspace's `diskChanges` take a project root, an
      optional localization `target`, optional project-relative `paths` (at most 4,096) and a page
      (`after`, `limit` up to 1,000). Without `paths`, the reader walks `Content` as the Project Index
      does and compares every package's bundle signature with the indexed one; with `paths`, it checks
      only those, and a sidecar checks its package. With `target`, the target's manifest, archives,
      POs and review file are compared by size and modification time. The answer is `not_indexed`, or
      `ready` with counts (`packages` and `localization`, each `added`, `changed`, `removed`) and a page
      of items in path order with the next page's cursor. Nothing is written.
    - `watchDiskChanges` (on the steps and, as a host-only method, on the workspace) returns a `Stream`
      of `{ status: "not_indexed" }` or `{ status: "ready", changed, files, counts, checking }`: one full
      check, then `Content` and the target's folders are watched with `fs.watch` through the new
      `DiskWatcher` service (`DiskWatcherNodeLive`). Bursts settle for 300 ms by default (`settle`);
      named files are rechecked by path, and folder events, watcher errors and published scans run a
      full walk.
    - The engine contract adds the `disk_changes` builder request (`DiskChangesRequest`,
      `DiskChangesAnswer`, `DiskChangeItem`, `DiskChangeCounts`, `DiskChangeKind`) and
      `JoinedReviewFile`; the uasset-io request and event schemas add the action and its outcome
      (`diskChanges`), sent with contract minor 16.
    - A localization target's join records its review file's path, size and modification time
      (`reviewFile`), keyed like file provenances, so a target with a review file gets a new
      generation once. `LocalizationReviewSnapshot` has the file's `provenance` when it exists.

- 84915c0: Expose parameterless service operations as reusable Effect/Stream properties. Callers execute
  `yield* ids.generate` rather than `yield* ids.generate()`; parameterful operations remain functions.
  Implementations retain per-execution work, original service and scope requirements, fresh IDs and
  named tracing. Native schemas and wire representations are unchanged. Hosts must migrate their supplied service
  implementations and local checked-dispatcher adapters when adopting the coordinated suite release.
  See `docs/engineering/effect-operation-properties.md` for migration guidance and the consumer audit.

    Game Text progress hooks and corpus comparison layers preserve their supplied error types rather
    than widening them to `unknown`. Private viewer read/search ports use the same generic error
    parameterization. Recoverable file/JSON/schema boundaries retain their original tagged failures
    and nested causes; trusted construction failures remain defects.

    Export a tagged `GameTextWorkspaceHostFailure` constructor in place of the former untagged host
    failure interface. Host adapters supply the original failure as `cause` with the existing recovery
    guidance. Reject non-finite TypeScript measurement/cache metadata and localization memory budgets,
    while retaining finite fractional values and existing host policy. Wait for cancelled plugin archive
    IO to settle before releasing staging resources, including cancellation through the owning fiber.

- acaa3ee: Game Text shows a culture's translations from its compiled `.locres` when the culture has no
  archive.
    - The native localization import reads compiled resources (format `"locres"`), versions 0 to 3:
      an archive-shaped layer with each entry's display string and the hash of the source it was
      compiled from (`entry.source-hash`). Malformed resources fail with the typed `malformed_locres`
      and recovery guidance. The hash is verified against Unreal-compiled version 3 resources; for
      versions 0 to 2 it is exposed but marked unverified.
    - A culture whose archive is missing reads its resource. Against the manifest source, or the saved
      source without a manifest, it is `translated`, `not_translated` (the source or native text was
      compiled in) or `needs_update` (the source changed since the compile). An entry the resource
      lacks is `not_translated` with a manifest and `unknown` without one.
    - The shipped translation's origin can be `"locres"`, culture states carry the `locres` entry, and
      rules read it as `latest` with `latestOrigin: "locres"`.
    - In a project with no gather configs, target discovery finds compiled resources by Unreal's runtime
      convention, `Content/Localization/<Target>/<culture>/<Target>.locres`. A Dashboard target of the
      same name gets them; another name becomes a `resource_files` target. Both are marked
      `resourcesDiscovered`, and the Workbench labels them "discovered".

### Patch Changes

- d104ec9: Game Text reviews and change checks no longer slow down or miss results on large targets:
    - Comparing a change lists the findings that fail it first across every page, not only within one
      page, so a failure is never left behind a page of warnings. The engine's `compare_points` request
      takes the failing checks as `failOn`; `readGameTextChangePoints` passes them through.
    - Fixing an ID reads every place of a unit, a page at a time, so a reviewed place beyond the unit's
      first 500 is found rather than reported as no longer in the scan. A unit that changes between
      pages is still refused.
    - A related unit may list as many places as its request asks for, up to 500, instead of failing to
      decode beyond 50.
    - Setting review flags or accepting findings, and reviewing staged edits, read each line's source,
      shipped translation and review fingerprint from the index in one engine request per culture
      (`review_lines`, new in the engine contract, exposed as `NativeTextQuery.reviewLines`), instead of
      decoding the target's manifest, archive and PO files in the host for every line.
      `reviewLocalizationChangeSet` takes such lines in place of parsed files.
    - A fingerprint from parsed files (`localizationEvidenceFingerprint`) and a staged edit's review
      from parsed files now choose the shipped translation as the index's join does when a line has
      duplicate archive or PO entries or its archive is unreadable (`shippedEvidenceTranslation`), so
      a review they stamp is current to the join.

- Updated dependencies [73c7081]
- Updated dependencies [79a96ef]
- Updated dependencies [b9e73b1]
- Updated dependencies [d104ec9]
- Updated dependencies [61ae5df]
- Updated dependencies [84915c0]
- Updated dependencies [c773bcd]
- Updated dependencies [acaa3ee]
- Updated dependencies [81fe6ab]
- Updated dependencies [fe2f488]
- Updated dependencies [8999b38]
    - @ue-shed/protocol@0.27.0
    - @ue-shed/unreal-connection@0.27.0
    - @ue-shed/engine@0.27.0
    - @ue-shed/config-explorer@0.27.0

## 0.26.0

### Patch Changes

- @ue-shed/config-explorer@0.26.0
    - @ue-shed/engine@0.26.0
    - @ue-shed/protocol@0.26.0
    - @ue-shed/unreal-connection@0.26.0

## 0.25.0

### Patch Changes

- @ue-shed/config-explorer@0.25.0
    - @ue-shed/engine@0.25.0
    - @ue-shed/protocol@0.25.0
    - @ue-shed/unreal-connection@0.25.0

## 0.24.0

### Patch Changes

- Updated dependencies [177d71e]
- Updated dependencies
    - @ue-shed/protocol@0.24.0
    - @ue-shed/config-explorer@0.24.0
    - @ue-shed/engine@0.24.0
    - @ue-shed/unreal-connection@0.24.0

## 0.23.0

### Minor Changes

- 742a808: The write audit around a localization commandlet run no longer reads the whole project. It records
  every file's size and modification time, hashes the plan's own files, and after the run hashes only
  files that are new or whose size or modification time changed. A write outside the plan is still
  reported. On a 35,000-file, 15.7 GB project the audit used to fail with `limit_exceeded` after 10
  seconds, so no gather or compile could run; its first snapshot now takes 2.6 seconds.
  `LocalizationAuditLimits.maxFileBytes` and `maxTotalBytes` now bound only hashed bytes, and the
  default `maxEntries` is 1,000,000. A change found by size or modification time alone carries
  `beforeUnread: true`, because the file's earlier content was not hashed.

### Patch Changes

- 430728c: Add the lightweight `@ue-shed/protocol/errors` subpath with the same error schemas as the root export. This entry point is additive. Reuse the shared guidance schemas across libraries and hosts; plugin distribution retains its independent fields with compile-time equality checks.

    Breaking: World preparation errors accept only the documented client and editor failure codes. Each code carries its own recovery guidance. Unknown producer codes fail contract decoding.

    Breaking: Niagara preview failures now require `nextStep` so hosts retain the next recovery action.

    Preserve Niagara session recovery, retry safety and next steps through preview error adaptation. Classify CLI plugin installation failures as input fixes, safe transient retries or escalation. Keep localization guidance host-neutral and add command hints in CLI output.

- Updated dependencies [d2a3165]
- Updated dependencies [33249ad]
- Updated dependencies [742a808]
- Updated dependencies [430728c]
    - @ue-shed/engine@0.23.0
    - @ue-shed/config-explorer@0.23.0
    - @ue-shed/protocol@0.23.0
    - @ue-shed/unreal-connection@0.23.0

## 0.22.0

### Minor Changes

- 07fd9e8: `applyLocalizationChangeSet` takes an optional `prepareWrites` hook. It is called with every PO
  file the write will replace, from the freshly read evidence, before the first one is written, so
  a host can check them all out; a failure writes nothing.

### Patch Changes

- Updated dependencies [1f38a2e]
- Updated dependencies [f682dbc]
- Updated dependencies [1d62dd0]
- Updated dependencies [150caea]
- Updated dependencies [05c1ba5]
- Updated dependencies [704c68b]
- Updated dependencies [5f6f15f]
    - @ue-shed/protocol@0.22.0
    - @ue-shed/config-explorer@0.22.0
    - @ue-shed/engine@0.22.0
    - @ue-shed/unreal-connection@0.22.0

## 0.21.0

### Minor Changes

- ad955ec: Localization runs and Game Text carry-over are usable from a host's own code.
    - `makeLocalizationOperationsLayer({ auditLimits })` sets the bounds of the before/after write
      audit of a commandlet run. The defaults, `defaultLocalizationAuditLimits` (100,000 entries,
      512 MiB per file, 2 GiB in total), are unchanged; raise them for projects whose audited files are
      larger. `LocalizationOperationsLive` keeps the defaults.
    - `makeLocalizationOperationsTestLayer` provides a complete operations implementation for tests.
    - `localizationCarryChanges(before, after)` from `@ue-shed/game-text/corpus` turns the keys a gather
      changed into change-set entries for the new keys, as `ue-shed loc run --carry` does.
    - `GameTextIdRepairsApi` from `@ue-shed/game-text/workspace` names the ID repair workflow type.

### Patch Changes

- Updated dependencies [9d91e8e]
- Updated dependencies [19c9412]
- Updated dependencies [05f4e1a]
    - @ue-shed/unreal-connection@0.21.0
    - @ue-shed/engine@0.21.0
    - @ue-shed/protocol@0.21.0
    - @ue-shed/config-explorer@0.21.0

## 0.20.0

### Patch Changes

- Updated dependencies [09972f9]
- Updated dependencies [f7e366f]
- Updated dependencies [bc3e398]
- Updated dependencies [68737a3]
    - @ue-shed/protocol@0.20.0
    - @ue-shed/unreal-connection@0.20.0
    - @ue-shed/config-explorer@0.20.0
    - @ue-shed/engine@0.20.0

## 0.19.0

### Patch Changes

- Updated dependencies [9112cd0]
    - @ue-shed/engine@0.19.0
    - @ue-shed/config-explorer@0.19.0
    - @ue-shed/protocol@0.19.0
    - @ue-shed/unreal-connection@0.19.0

## 0.18.0

### Minor Changes

- fc109a5: Route simple DataTable ID repairs through native Game Text when Authoring is absent. Use native
  Game Text for cell-key regeneration even when Authoring is present, since Authoring's cell commands
  cannot generate new keys. Admit the narrow key-repair capability independently of full localization
  authoring. String-table migration
  project checks use Core's projectRoot fact or an explicit host callback without editor-world
  control. Preserve receipts, expected-value checks, session binding and saved-file verification.

### Patch Changes

- Updated dependencies [b267701]
- Updated dependencies [fc109a5]
    - @ue-shed/protocol@0.18.0
    - @ue-shed/unreal-connection@0.18.0
    - @ue-shed/config-explorer@0.18.0
    - @ue-shed/engine@0.18.0

## 0.17.1

### Patch Changes

- @ue-shed/config-explorer@0.17.1
    - @ue-shed/engine@0.17.1
    - @ue-shed/protocol@0.17.1
    - @ue-shed/unreal-connection@0.17.1

## 0.17.0

### Minor Changes

- ba669e3: **Breaking:** the remaining packages' tagged errors gain the shared guidance shape from the first D4 slice: `message`, `recovery`, `retrySafe` and a typed `nextStep` (`"fix_input" | "retry" | "reconcile" | "escalate"`) beside their existing context fields. `nextStep: "retry"` appears only when `retrySafe` is true.

    Migration: read `nextStep` instead of parsing `message`. Code that constructs these errors itself (test doubles, custom layers) must pass `recovery`, `retrySafe` and `nextStep` where they are new.
    - Indeterminate session Apply failures require `reconcileSession` even when a lower-level port can safely replay a request. Pre-dispatch connection failures, Apply-result lookup and repeat-safe pending Save recovery retain their own guidance.
    - Compiled plugin builds require confirmed owned-process cleanup before advertising a safe repeat. Failed cleanup reports reconciliation and retains the termination failure; pure validation failures remain repeat-safe.
    - World preparation lease identity conflicts require reconciliation instead of retrying unchanged acquisition requirements.
    - Editor readiness preserves the prior slice's recovery actions and retry policy. Newly merged domain-parser errors also adopt the guidance fields.

- d8e2f99: Errors are translated on purpose instead of being caught wholesale or matched with `instanceof`.
    - **Breaking (`@ue-shed/host`):** authoring session failures no longer expose an internal error tag as their public `code`. The codes are `session_live_failed`, `session_storage_failed`, `session_transition_refused`, `draft_intent_rejected`, `invalid_session_id`, `session_corrupt`, `session_not_found`, `editor_capability_missing` and `editor_connection_failed`; `authoring_session_failure` remains the default. Every session pipe names the failures it translates, so a new failure type is a compile error instead of a silently caught one. Live and connection failures now report their real `retrySafe`.
    - Tagged errors are matched by tag (`Schema.is` guards such as `isSnapshotStoreError`, `isLocalizationError` and `isProjectIndexError`, `Effect.catchTag`, or `Predicate.isTagged`), never with `instanceof`, so checks keep working across package copies and after a schema round trip.
    - The shared Game Text index decides whether to retry a racing open from the `missing` code instead of searching the message for `ENOENT`.

    Migration: hosts that branched on authoring session codes such as `AuthoringSessionStorageError` should switch to the new codes. Code that matched UE Shed errors with `instanceof` should match on `_tag` or use the exported guards.

- 0e2a894: Add durable, host-neutral Game Text ID repair proposals and verified receipts. The Showcase
  can split conflicting sources, choose shared text, and merge duplicate keys through optional
  Unreal property and DataTable editing capabilities, with explicit preview, approval and recovery.

    Expose reusable localization text actions for nested table cells, graph text pins, String Table
    entries/references and explicit localizable conversion. Add capability-negotiated native operations
    and durable String Table key migration with a persisted redirect, migrated references and an
    optional, explicitly selected deletion action with saved-file verification. Migration retains the
    old entry by default and can complete without deletion.

### Patch Changes

- 9ce62ee: Complete the TypeScript Effect/error audit and integrate native Game Text indexing in production
  hosts. Public schema parsers now return domain errors with the original parse issues. All production
  tagged errors carry recovery, retry safety and next-step guidance, with deliberate classification
  and cause retention at adapter boundaries. All eight reviewed SDKs enforce named public entry
  points and caller documentation, with no grandfathered raw decoder factories. Nested cause
  stringification, direct error translations and helper adapters are covered by regression guards.

    Use the new `GameTextIndexBuilderLive` layer with the host's `AssetReader`; CLI, Workbench and packed
    consumer conformance use the same native implementation. The TypeScript builder became test-only later in this release. Native worker/capability failures do not silently fall back. Scoped cancellation
    releases staging, writer leases and processes; native failures use stable codes independent of prose.
    PO provenance changes no longer force an otherwise eligible native join to rebuild fully.

    Obsolete public `*Shape` aliases are removed from connection, asset reader/Project Index and camera
    entry points; use their `*Api` names. Private `columnarTextCorpusQuery` and
    `makeGameTextSearchWorker` constructors are no longer exported. See the
    [migration guide](https://github.com/ue-shed/ue-shed/blob/main/docs/engineering/effect-audit-migration.md) for error and composition changes.

    AssetReader test layers now require a complete explicit port, including configuration and projection
    operations; omitted operations no longer install runtime "not stubbed" failures. Protocol transport
    budget/validator helpers are private to the asset-reader adapter.

    Game Text and Enhanced Input distinguish `reader_failed` from `invalid_project`; Game Text workspace
    index failures use `index_failed`. Reader recovery guidance and structured causes survive these
    translations. Portable localization failures keep installation candidates, authored payloads and
    secret configuration private through explicitly sanitized causes.

- Updated dependencies [2bae469]
- Updated dependencies [bb9d55e]
- Updated dependencies [f403f84]
- Updated dependencies [ba669e3]
- Updated dependencies [a8adf03]
- Updated dependencies [d585b1a]
- Updated dependencies [9ce62ee]
- Updated dependencies [0e2a894]
- Updated dependencies [a33fffb]
- Updated dependencies [13ed5b7]
- Updated dependencies [9370ea6]
- Updated dependencies [70dec0a]
- Updated dependencies [2f9469b]
- Updated dependencies [2747ae8]
    - @ue-shed/protocol@0.17.0
    - @ue-shed/engine@0.17.0
    - @ue-shed/config-explorer@0.17.0
    - @ue-shed/unreal-connection@0.17.0

## 0.16.2

### Patch Changes

- @ue-shed/config-explorer@0.16.2
    - @ue-shed/engine@0.16.2

## 0.16.1

### Patch Changes

- @ue-shed/config-explorer@0.16.1
    - @ue-shed/engine@0.16.1

## 0.16.0

### Patch Changes

- @ue-shed/engine@0.16.0
    - @ue-shed/config-explorer@0.16.0

## 0.15.0

### Patch Changes

- @ue-shed/config-explorer@0.15.0
    - @ue-shed/engine@0.15.0

## 0.14.0

### Patch Changes

- d8eca33: Upgrade Effect and its integrations to stable 4.0.4. Update renamed schema and configuration APIs,
  JSON Schema validation, synchronous cache queries, retained resource cleanup, and Remote Control
  response handling while preserving authoritative wire contracts and existing workflow behavior.
  Published libraries now require the application to provide `effect@^4.0.0` as a peer dependency,
  and `@ue-shed/observability` also requires `@effect/opentelemetry@^4.0.0`. Install these in the
  application (or reuse compatible existing versions) so UE Shed shares the application's Effect
  runtime. Workspace development and tests remain pinned to Effect 4.0.4 through the catalog.
- Updated dependencies [d8eca33]
- Updated dependencies [e96a922]
    - @ue-shed/config-explorer@0.14.0
    - @ue-shed/engine@0.14.0

## 0.13.0

### Patch Changes

- @ue-shed/config-explorer@0.13.0
    - @ue-shed/engine@0.13.0

## 0.12.0

### Patch Changes

- @ue-shed/engine@0.12.0
    - @ue-shed/config-explorer@0.12.0

## 0.11.0

### Minor Changes

- 6218a5c: Change-set review treats an absent and an empty previous translation as the same: both mean no
  translation ships. A translation carried to a changed key before Unreal's gather stays current
  after the gather gives that key an empty translation.

    Add the `prepare` operation: Unreal's gather, then its PO export, in one GatherText process.

- 580442c: Share typed localization failure recovery between the event reader and streamed index importer.
  Malformed manifests, archives and PO files retain the existing recovery guidance through indexed
  CLI and Workbench workflows, with file and position details from the streaming reader.

### Patch Changes

- 982743f: Raise localization evidence and saved-reader limits tenfold, apply entry limits per file, and preserve read failure causes and recovery guidance in Game Text and the CLI.
- 580442c: Match UE 5.7 and 5.8 localization loaders by rejecting escaped unpaired UTF-16 surrogates in manifests and archives. Both the event parser and streaming index importer report the file, character offset, and typed malformed-manifest or malformed-archive failure. Saved package strings remain lossless WTF-8.
- 23c8d9c: Speed up localization file parsing and retain compact PO evidence for large targets. Byte-exact PO parsing and serialization remain available; applying translations rereads and checks the file before writing.

    Target PO evidence now exposes decoded entries in `value.entries`. Use `projectPOEvidence` to convert a full parsed document when constructing evidence; `parsePO` and `serializePO` keep their existing types and results.

- 02b5128: Match saved text carrying Unreal package namespaces to gathered localization identities, so
  translations, key changes, review fingerprints and gates use the same namespace and key as Unreal.
  Preserve full saved namespaces for asset inspection and detect shared identities and source
  conflicts across packages without false duplicate-source findings.
- 656ecf5: Import Unreal manifest, archive and PO files into Game Text snapshots by streaming, keyed by
  content hash, with a file-stat check that skips unchanged files without opening them. The PO
  parser exposes block decoding for streaming callers and takes a faster path for unescaped fields.
- Updated dependencies [a545cd5]
    - @ue-shed/engine@0.11.0
    - @ue-shed/config-explorer@0.11.0

## 0.10.0

### Minor Changes

- 8d812df: Add pure Unreal localization quality checks, provenance-bearing version-1 change-set proposals,
  and `ue-shed loc check` with optional exclusive proposal JSON creation.
- f66ac19: Plan and run Unreal localization recipes with owned process trees, bounded progress, cancellation,
  private failure logs and audited write receipts. Support UE 4.27 commandlet executable naming and
  headless CLI operation planning, including import-then-compile sync.
- bdbcaec: Add read-only Unreal localization target discovery, bounded saved-file evidence, pure format
  decoders, and byte-preserving PO serialization for Unreal 4.27, 5.7 and 5.8 layouts.
- 64976b1: Track localization review state in a project-owned review file per target. Records keep reviewed,
  proofread, approved and machine translated flags against a fingerprint of the source and the
  translation that ships next, so later edits read as changed since review. Game Text adds review
  lenses, accepted check findings and reviewed and proofread report shares.
- 271dcd1: Write reviewed translation change sets into PO files. Changes are revalidated against fresh
  evidence: the source must match the manifest, and the replaced translation must match what ships
  next. Only the edited `msgstr` values change, through an atomic, hash-guarded replace. Game Text
  adds browser-safe edit request and result schemas for hosts that stage edits.

### Patch Changes

- Updated dependencies [f66ac19]
- Updated dependencies [5fd5bc7]
    - @ue-shed/engine@0.10.0
    - @ue-shed/config-explorer@0.10.0
