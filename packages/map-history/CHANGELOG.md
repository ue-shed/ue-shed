# @ue-shed/map-history

## 0.37.0

### Patch Changes

- Updated dependencies [225dede]
- Updated dependencies [bd9b8a5]
- Updated dependencies [3a854dc]
- Updated dependencies [0f044a3]
- Updated dependencies [0f044a3]
    - @ue-shed/unreal-assets@0.37.0
    - @ue-shed/protocol@0.37.0

## 0.36.0

### Patch Changes

- Updated dependencies [f6f46c8]
    - @ue-shed/protocol@0.36.0
    - @ue-shed/unreal-assets@0.36.0

## 0.35.3

### Patch Changes

- Updated dependencies [fb7b076]
    - @ue-shed/protocol@0.35.3
    - @ue-shed/unreal-assets@0.35.3

## 0.35.2

### Patch Changes

- @ue-shed/protocol@0.35.2
    - @ue-shed/unreal-assets@0.35.2

## 0.35.1

### Patch Changes

- @ue-shed/protocol@0.35.1
    - @ue-shed/unreal-assets@0.35.1

## 0.35.0

### Patch Changes

- ad5deaa: Dependencies are on their latest releases: Effect 4.1.7, OpenTelemetry 2.12 with logs 0.223,
  p4client-ts 0.16 and unreal-rc 0.6.
- Updated dependencies [bc28f99]
- Updated dependencies [bc28f99]
    - @ue-shed/protocol@0.35.0
    - @ue-shed/unreal-assets@0.35.0

## 0.34.1

### Patch Changes

- @ue-shed/protocol@0.34.1
    - @ue-shed/unreal-assets@0.34.1

## 0.34.0

### Patch Changes

- Updated dependencies [3a6c603]
    - @ue-shed/protocol@0.34.0
    - @ue-shed/unreal-assets@0.34.0

## 0.33.1

### Patch Changes

- Updated dependencies [a8dc54a]
    - @ue-shed/unreal-assets@0.33.1
    - @ue-shed/protocol@0.33.1

## 0.33.0

### Patch Changes

- Updated dependencies
- Updated dependencies [a52dfe7]
- Updated dependencies
- Updated dependencies [a565b73]
- Updated dependencies [acd93eb]
- Updated dependencies [f5c9c09]
    - @ue-shed/protocol@0.33.0
    - @ue-shed/unreal-assets@0.33.0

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

### Patch Changes

- Updated dependencies [69aed82]
- Updated dependencies [477cad9]
- Updated dependencies [7e4aa1a]
- Updated dependencies [c76ef90]
    - @ue-shed/protocol@0.32.0
    - @ue-shed/unreal-assets@0.32.0

## 0.31.0

### Patch Changes

- Updated dependencies [ff3c278]
    - @ue-shed/protocol@0.31.0
    - @ue-shed/unreal-assets@0.31.0

## 0.30.0

### Patch Changes

- Updated dependencies [e893be6]
    - @ue-shed/protocol@0.30.0
    - @ue-shed/unreal-assets@0.30.0

## 0.29.0

### Patch Changes

- 8766a46: The package parser checks an outer chain's depth before following it, so a malformed package
  fails with a parse error instead of exhausting the stack. A Blueprint diff no longer reports
  false component additions or removals when a construction-script node could not be read. The
  source-text wrapper scan no longer caches a set from a scan that could not list every folder.

    Game Text imports a culture's compiled resource when its archive disappears during a refresh.
    A finding accepted on a culture backed only by a `.locres` stays accepted. Such findings now
    load in the CLI quality report and the workspace.

    A supervised editor session accepts readiness only from the editor it launched. A persistent
    reader request's write is bounded by its deadline and cancellation.

    A visibility-policy change advances the View revision. Map history refuses a project tree that
    a failed revision left mixed. It counts the baseline budget over distinct files, and gives each
    concurrent revision-cache write its own staging file. Playback frames after a partial snapshot
    read as partial. Actor observation leaves live, keeping the last sample, when Unreal's writer
    closes without a reset. The previous session's writer closing late does not end the new session.

    In the Unreal plugins:
    - A camera readback poll can no longer copy an earlier capture into a slot reused for a later
      one.
    - A scenario run that holds live-input isolation past a real-time limit ends as
      `ownership_timeout`, including while PIE is paused.
    - Final renders rescan editor-preview children before each frame.
    - The camera arrangement panel stays read-only until it matches the applied revision, and keeps
      a typed value while it waits.
    - The Game Text commandlet publishes its result through a temporary file and a rename.

    Map history requires p4client-ts 0.15.0.

- Updated dependencies [8766a46]
- Updated dependencies [4e0936f]
    - @ue-shed/protocol@0.29.0
    - @ue-shed/unreal-assets@0.29.0

## 0.28.0

### Patch Changes

- Updated dependencies [618560b]
    - @ue-shed/protocol@0.28.0
    - @ue-shed/unreal-assets@0.28.0

## 0.27.1

### Patch Changes

- Updated dependencies [95906cd]
    - @ue-shed/protocol@0.27.1
    - @ue-shed/unreal-assets@0.27.1

## 0.27.0

### Minor Changes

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

### Patch Changes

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
    - @ue-shed/protocol@0.27.0
    - @ue-shed/unreal-assets@0.27.0

## 0.26.0

### Patch Changes

- @ue-shed/unreal-assets@0.26.0
    - @ue-shed/protocol@0.26.0

## 0.25.0

### Patch Changes

- @ue-shed/unreal-assets@0.25.0
    - @ue-shed/protocol@0.25.0

## 0.24.0

### Minor Changes

- f6f6bd1: Game Text reads a target's C++ and config text (`@ue-shed/code`) and compares two points natively: `comparePoints` lists the lines a change adds, removes, rekeys or edits, and `localizationGateComparison` judges the change against the target's localization as the change found it, so only what the change introduces counts. Package editor text a target does not gather, by Unreal's gather table or else the audience policy, is left out of both points as the index leaves it out of scope, unless the base's manifest names it in that file. A text that only moved to another object of its package, keeping its key, text and property, is unchanged: a Blueprint's generated functions renumber on compile. The gate result gains an optional `change` describing what a changelist check read. `readGameTextChangePoints` reads a submitted changelist, a shelf, a range of submitted changelists or listed working-copy files through revisions the host supplies, and the workspace's new `compareChange` method serves it to hosts that pass `changeRevisions`. Map History reads revisions at a changelist, across a range (`readRangeRevisions`, listing a long range's files in batches a Windows command line holds), at the depot's head or the workspace's; `perforceChangeRevisions` hands those reads to Game Text; it uses a workspace the host names as named; it classifies Perforce failures by cause and refuses a changelist whose status is not the one asked for.

### Patch Changes

- 9a896fc: The workspace's `compareChange` gives no verdict over a change with a package or code file it could not read, as `loc gate` does: it answers `failed` with `unreadable_package` and the files, rather than a verdict that never saw them. Both share `unreadableChangePaths`. A change's points read `.hxx` sources, as the index's join policy does. Map History prints a change's revisions 16 at a time, each batch written before the next, rather than holding a side's files in memory, and keeps each Perforce server's revisions in their own cache folder, so two servers with the same depot path and revision never share bytes. Every revision file names its server's key, workspace copies included, and Game Text names a base localization revision by it.

    The engine's change comparison finds a package text's translations under its namespace without the package marker, as Unreal gathers it, so editing a translated line in an asset is reported. A text edited while its Blueprint function renumbered is judged as an edit of its key's text rather than passing as a move. A code file whose String Table text needs another file (a table registered elsewhere on 4.27) or a CSV that did not import reads as partial, and a file importing a CSV (in UTF-8 or UTF-16) is scanned again rather than reused, since the CSV is read from the project as it is now; its record is named by what the scan found, so an earlier point keeps its own. Code records cached before carry an older version and are read again. Code text scanning imports large String Table CSVs in linear time, reads no engine CSV without an engine root, leaves Unreal Header Tool output out of a revision's files as the full scan does on 5.x, and does not keep an engine wrapper prepass that could not read a header.

- 7d82d07: `changelistRevisions` reads a changelist's revisions with the Perforce client the caller provides;
  `readChangelistRevisions` still finds the project's workspace itself.
- Updated dependencies [177d71e]
- Updated dependencies
    - @ue-shed/protocol@0.24.0
    - @ue-shed/unreal-assets@0.24.0

## 0.23.0

### Patch Changes

- Updated dependencies [7a756bb]
- Updated dependencies [430728c]
    - @ue-shed/unreal-assets@0.23.0
    - @ue-shed/protocol@0.23.0

## 0.22.0

### Patch Changes

- Updated dependencies [1f38a2e]
- Updated dependencies [f682dbc]
- Updated dependencies [1d62dd0]
- Updated dependencies [150caea]
- Updated dependencies [05c1ba5]
- Updated dependencies [704c68b]
- Updated dependencies [5f6f15f]
    - @ue-shed/protocol@0.22.0
    - @ue-shed/unreal-assets@0.22.0

## 0.21.0

### Minor Changes

- 1d22faa: Saved-asset limits and pure helpers are public, so hosts no longer copy them.
    - `@ue-shed/unreal-assets` exports `DEFAULT_TIMEOUT_MS`, `DEFAULT_CATALOG_TIMEOUT_MS` and
      `SAVED_REVIEW_MAX_CHANGES`. `./investigation-files` exports `INVESTIGATION_PRESET_MAX_BYTES` and
      `INVESTIGATION_EXPORT_MAX_BYTES`.
    - `searchBlueprint` accepts `maximumHits`; the default stays `MAX_BLUEPRINT_SEARCH_HITS`.
    - `@ue-shed/map-history/diff` is a browser-safe entry for `diffSavedWorldSnapshots`,
      `actorIdentityOf`, `actorIdentityKey` and `savedWorldTransformsEqual`.
    - `@ue-shed/project-custodian` exports `resolvePolicyDocument`, `PolicyResolution` and
      `ProjectTargetDefinition`, so a host can validate a policy before writing it.
    - `@ue-shed/uasset-inspection-wasm` declares the `DEFAULT_LIMITS` it already exported at runtime.

### Patch Changes

- Updated dependencies [19c9412]
- Updated dependencies [1d22faa]
- Updated dependencies [4a25d69]
- Updated dependencies [05f4e1a]
    - @ue-shed/protocol@0.21.0
    - @ue-shed/unreal-assets@0.21.0

## 0.20.0

### Patch Changes

- Updated dependencies [09972f9]
- Updated dependencies [f7e366f]
- Updated dependencies [68737a3]
    - @ue-shed/protocol@0.20.0
    - @ue-shed/unreal-assets@0.20.0

## 0.19.0

### Patch Changes

- @ue-shed/protocol@0.19.0
    - @ue-shed/unreal-assets@0.19.0

## 0.18.0

### Patch Changes

- Updated dependencies [b267701]
- Updated dependencies [fc109a5]
    - @ue-shed/protocol@0.18.0
    - @ue-shed/unreal-assets@0.18.0

## 0.17.1

### Patch Changes

- @ue-shed/protocol@0.17.1
    - @ue-shed/unreal-assets@0.17.1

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

- 2a05bc5: **Breaking:** exported raw decoders are unary domain parsers. Each package's parsers fail with its own contract error (`code: "invalid_contract"`, `message` naming the value, `recovery`, `retrySafe`, and the schema issue as `cause`) instead of Schema's parse error:
    - `@ue-shed/map-history`: `decodePerforceMapHistoryQuery`, `decodePerforceMapHistory`, `decodePerforceFastMapHistoryQuery`, `decodePerforceFastMapHistory`, `decodeMapHistoryQuery` and `decodeMapHistoryResult` become `parse*`, failing with `MapHistoryContractError`.
    - `@ue-shed/observatory`: `decodeWorldScoutResult` and `decodeWorldScoutFocusResult` become `parse*`, failing with `WorldScoutContractError`.
    - `@ue-shed/project-custodian`: `decodeCustodianScanRequest`, `decodeCustodianReport`, `decodeCustodianPrepareRequest`, `decodeCustodianProposal`, `decodeCustodianExecuteRequest` and `decodeCustodianReceipt` become `parse*`, failing with `CustodianContractError`.

    The private `@ue-shed/scenarios` package and the Map Capture, Content Observatory and Project Custodian extension clients get the same change, with `ScenarioContractError`, `MapCaptureContractError`, `ContentObservatoryContractError` and `CustodianClientContractError`.

    Migration: rename `decode*` to `parse*`, and handle the package's contract error where you handled a `SchemaError`.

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
- Updated dependencies [49cf8f0]
- Updated dependencies [ba669e3]
- Updated dependencies [a8adf03]
- Updated dependencies [d585b1a]
- Updated dependencies [d8e2f99]
- Updated dependencies [9ce62ee]
- Updated dependencies [0e2a894]
- Updated dependencies [a33fffb]
- Updated dependencies [13ed5b7]
- Updated dependencies [9370ea6]
- Updated dependencies [70dec0a]
- Updated dependencies [2f9469b]
- Updated dependencies [2747ae8]
    - @ue-shed/protocol@0.17.0
    - @ue-shed/unreal-assets@0.17.0

## 0.16.2

### Patch Changes

- @ue-shed/protocol@0.16.2
    - @ue-shed/unreal-assets@0.16.2

## 0.16.1

### Patch Changes

- @ue-shed/protocol@0.16.1
    - @ue-shed/unreal-assets@0.16.1

## 0.16.0

### Patch Changes

- Updated dependencies [dbb471e]
- Updated dependencies [7d925d7]
- Updated dependencies [6608e6a]
    - @ue-shed/protocol@0.16.0
    - @ue-shed/unreal-assets@0.16.0

## 0.15.0

### Patch Changes

- @ue-shed/protocol@0.15.0
    - @ue-shed/unreal-assets@0.15.0

## 0.14.0

### Minor Changes

- edd423c: Require `p4client-ts@0.13.0`. Map History now runs Perforce commands through p4client-ts's native
  Effect `P4` layer on the application's Effect runtime, so they share its interruption and no
  separate Promise runtime is created; p4client-ts also takes `effect@^4.0.0` as a peer, so one
  Effect installation serves both. `perforceHistorySourceLayer` accepts p4client-ts 0.13's
  `P4ClientOptions`, which move the top-level `port`, `user`, `client` and `charset` into
  `connection`, plus an optional layer factory for tests. Perforce configuration failures still map to `perforce_configuration`.
  Install the matching exact `p4client-ts` version alongside this package.

### Patch Changes

- d8eca33: Upgrade Effect and its integrations to stable 4.0.4. Update renamed schema and configuration APIs,
  JSON Schema validation, synchronous cache queries, retained resource cleanup, and Remote Control
  response handling while preserving authoritative wire contracts and existing workflow behavior.
  Published libraries now require the application to provide `effect@^4.0.0` as a peer dependency,
  and `@ue-shed/observability` also requires `@effect/opentelemetry@^4.0.0`. Install these in the
  application (or reuse compatible existing versions) so UE Shed shares the application's Effect
  runtime. Workspace development and tests remain pinned to Effect 4.0.4 through the catalog.
- Updated dependencies [8f9bcf1]
- Updated dependencies [d8eca33]
    - @ue-shed/protocol@0.14.0
    - @ue-shed/unreal-assets@0.14.0

## 0.13.0

### Minor Changes

- 634e912: Require `p4client-ts@0.12.1`. Perforce failures that previously returned empty results now surface as
  typed Map History errors: permission failures map to `perforce_authentication`, paths outside the
  client view to `ambiguous_depot_mapping`, and unknown user or charset failures to
  `perforce_configuration`. Install the matching exact `p4client-ts` version alongside this package.

### Patch Changes

- @ue-shed/protocol@0.13.0
    - @ue-shed/unreal-assets@0.13.0

## 0.12.0

### Patch Changes

- Updated dependencies [d90ae25]
- Updated dependencies [d99dcf6]
    - @ue-shed/protocol@0.12.0
    - @ue-shed/unreal-assets@0.12.0

## 0.11.0

### Patch Changes

- Updated dependencies [982743f]
- Updated dependencies [1f01e74]
- Updated dependencies [a545cd5]
- Updated dependencies [580442c]
- Updated dependencies [67a611c]
- Updated dependencies [9b08c67]
    - @ue-shed/unreal-assets@0.11.0
    - @ue-shed/protocol@0.11.0

## 0.10.0

No direct behavioral change. Align with the UE Shed 0.10.0 suite and exact internal dependency pins.

### Patch Changes

- Updated dependencies [8e83f1a]
- Updated dependencies [5fd5bc7]
    - @ue-shed/protocol@0.10.0
    - @ue-shed/unreal-assets@0.10.0

## 0.9.3

No direct behavioral change. Align with the UE Shed 0.9.3 suite and exact internal dependency pins.

### Patch Changes

- @ue-shed/protocol@0.9.3
    - @ue-shed/unreal-assets@0.9.3

## 0.9.2

### Patch Changes

- @ue-shed/protocol@0.9.2
    - @ue-shed/unreal-assets@0.9.2

## 0.9.1

### Patch Changes

- Updated dependencies [ce281fb]
- Updated dependencies [ce281fb]
    - @ue-shed/protocol@0.9.1
    - @ue-shed/unreal-assets@0.9.1

## 0.9.0

### Patch Changes

- Updated dependencies [a3b58fd]
- Updated dependencies [f69d878]
- Updated dependencies [b8c7623]
- Updated dependencies [679d972]
- Updated dependencies [e5c5811]
- Updated dependencies [3d4c6b1]
    - @ue-shed/protocol@0.9.0
    - @ue-shed/unreal-assets@0.9.0

## 0.8.0

### Patch Changes

- Updated dependencies [1a60713]
- Updated dependencies [8c0d895]
- Updated dependencies [64ca9bf]
- Updated dependencies [64ca9bf]
- Updated dependencies [33d9c5f]
- Updated dependencies [23d243a]
- Updated dependencies [2104cb1]
- Updated dependencies [b0d2955]
- Updated dependencies [64ca9bf]
- Updated dependencies [2104cb1]
    - @ue-shed/protocol@0.8.0
    - @ue-shed/unreal-assets@0.8.0

## 0.7.1

Align this package with the synchronized UE Shed 0.7.1 suite and exact internal dependency pins. There is no direct behavioral change.

### Patch Changes

- @ue-shed/protocol@0.7.1
    - @ue-shed/unreal-assets@0.7.1

## 0.7.0

### Patch Changes

- Updated dependencies [1c03e0f]
    - @ue-shed/protocol@0.7.0
    - @ue-shed/unreal-assets@0.7.0

## 0.6.0

### Patch Changes

- Align this package with the synchronized UE Shed `0.6.0` suite release. There is no direct
  behavioral change.
- Updated dependencies [9bd7735]
- Updated dependencies [ff117a0]
- Updated dependencies [efb6898]
- Updated dependencies [2f1137a]
- Updated dependencies [2760900]
- Updated dependencies
- Updated dependencies [ff117a0]
    - @ue-shed/protocol@0.6.0
    - @ue-shed/unreal-assets@0.6.0

## 0.5.1

### Patch Changes

- Align this package with the synchronized UE Shed `0.5.1` patch release. There is no direct
  behavioral change.

- @ue-shed/protocol@0.5.1
    - @ue-shed/unreal-assets@0.5.1

## 0.5.0

### Patch Changes

- @ue-shed/protocol@0.5.0
    - @ue-shed/unreal-assets@0.5.0

## 0.4.0

### Patch Changes

- @ue-shed/protocol@0.4.0
    - @ue-shed/unreal-assets@0.4.0

## 0.3.0

### Minor Changes

- bf27d37: Version the saved-world projection to v2 with finite effective location, quaternion rotation, scale,
  and direct root-component attachment evidence. Map History schema v2 records the new actor shape and
  distinguishes attachment, effective-transform, and transform-resolution changes.

### Patch Changes

- Updated dependencies [bf27d37]
    - @ue-shed/protocol@0.3.0
    - @ue-shed/unreal-assets@0.3.0

## 0.2.0

### Patch Changes

- 51c0e1b: Align the unchanged public packages with the synchronized UE Shed `0.2.0` suite release.
- Updated dependencies [51c0e1b]
- Updated dependencies [51c0e1b]
    - @ue-shed/protocol@0.2.0
    - @ue-shed/unreal-assets@0.2.0

## 0.1.0

### Patch Changes

- 9c2cdce: Publish the stable 0.1 package set, including the headless Game Text and World Log Map History
  integration packages.
- Updated dependencies [9c2cdce]
    - @ue-shed/protocol@0.1.0
    - @ue-shed/unreal-assets@0.1.0
