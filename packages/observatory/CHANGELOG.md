# @ue-shed/observatory

## 0.37.0

### Patch Changes

- Updated dependencies [0f044a3]
    - @ue-shed/protocol@0.37.0
    - @ue-shed/engine@0.37.0
    - @ue-shed/unreal-connection@0.37.0
    - @ue-shed/observability@0.37.0

## 0.36.0

### Patch Changes

- Updated dependencies [f6f46c8]
    - @ue-shed/protocol@0.36.0
    - @ue-shed/engine@0.36.0
    - @ue-shed/unreal-connection@0.36.0
    - @ue-shed/observability@0.36.0

## 0.35.3

### Patch Changes

- Updated dependencies [fb7b076]
    - @ue-shed/engine@0.35.3
    - @ue-shed/protocol@0.35.3
    - @ue-shed/unreal-connection@0.35.3
    - @ue-shed/observability@0.35.3

## 0.35.2

### Patch Changes

- @ue-shed/engine@0.35.2
    - @ue-shed/observability@0.35.2
    - @ue-shed/protocol@0.35.2
    - @ue-shed/unreal-connection@0.35.2

## 0.35.1

### Patch Changes

- @ue-shed/engine@0.35.1
    - @ue-shed/observability@0.35.1
    - @ue-shed/protocol@0.35.1
    - @ue-shed/unreal-connection@0.35.1

## 0.35.0

### Patch Changes

- Updated dependencies [bc28f99]
- Updated dependencies [ad5deaa]
- Updated dependencies [bc28f99]
    - @ue-shed/engine@0.35.0
    - @ue-shed/protocol@0.35.0
    - @ue-shed/observability@0.35.0
    - @ue-shed/unreal-connection@0.35.0

## 0.34.1

### Patch Changes

- @ue-shed/engine@0.34.1
    - @ue-shed/observability@0.34.1
    - @ue-shed/protocol@0.34.1
    - @ue-shed/unreal-connection@0.34.1

## 0.34.0

### Patch Changes

- Updated dependencies [3a6c603]
    - @ue-shed/protocol@0.34.0
    - @ue-shed/engine@0.34.0
    - @ue-shed/unreal-connection@0.34.0
    - @ue-shed/observability@0.34.0

## 0.33.1

### Patch Changes

- @ue-shed/engine@0.33.1
    - @ue-shed/observability@0.33.1
    - @ue-shed/protocol@0.33.1
    - @ue-shed/unreal-connection@0.33.1

## 0.33.0

### Patch Changes

- Updated dependencies
- Updated dependencies [a565b73]
- Updated dependencies [f5c9c09]
    - @ue-shed/protocol@0.33.0
    - @ue-shed/engine@0.33.0
    - @ue-shed/unreal-connection@0.33.0
    - @ue-shed/observability@0.33.0

## 0.32.0

### Minor Changes

- 477cad9: Big maps no longer lose data without saying so, and the limits that cut them can be raised.
    - The observatory's actor catalog stops at 16,384 actors as before, but now reports how many it
      left out: `WorldActorCatalog.omittedActors`, filled from the plugin's new `omittedActors` field on
      snapshots and catalog streams. A host used to see a complete-looking list on bigger maps.
    - World preparation counts actor descriptors and loaded actors up to 4,000,000. It used to refuse
      worlds with more than 100,000.
    - Camera render requests may be up to 4 MiB. Bigger requests (long paths or many tiles) used to fail
      past 64K characters with a generic invalid-request error; an oversize request now says how big it
      was and what the limit is.
    - `AuthoringActorReferencesRequest` takes an optional `maxPropertyVisits` (1 to 100,000,000,
      default 1,000,000). Actor reference scans on big worlds or actors with large arrays used to stop at
      1,000,000 properties with no way to finish; the `scan_limit` error now names the limits to raise.

### Patch Changes

- Updated dependencies [69aed82]
- Updated dependencies [477cad9]
- Updated dependencies [7e4aa1a]
- Updated dependencies [1d5e291]
- Updated dependencies [c76ef90]
    - @ue-shed/protocol@0.32.0
    - @ue-shed/unreal-connection@0.32.0
    - @ue-shed/engine@0.32.0
    - @ue-shed/observability@0.32.0

## 0.31.0

### Patch Changes

- Updated dependencies [ff3c278]
    - @ue-shed/protocol@0.31.0
    - @ue-shed/engine@0.31.0
    - @ue-shed/unreal-connection@0.31.0
    - @ue-shed/observability@0.31.0

## 0.30.0

### Patch Changes

- Updated dependencies [e893be6]
    - @ue-shed/protocol@0.30.0
    - @ue-shed/engine@0.30.0
    - @ue-shed/unreal-connection@0.30.0
    - @ue-shed/observability@0.30.0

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
    - @ue-shed/engine@0.29.0
    - @ue-shed/protocol@0.29.0
    - @ue-shed/unreal-connection@0.29.0
    - @ue-shed/observability@0.29.0

## 0.28.0

### Patch Changes

- Updated dependencies [618560b]
    - @ue-shed/protocol@0.28.0
    - @ue-shed/engine@0.28.0
    - @ue-shed/unreal-connection@0.28.0
    - @ue-shed/observability@0.28.0

## 0.27.1

### Patch Changes

- Updated dependencies [95906cd]
    - @ue-shed/protocol@0.27.1
    - @ue-shed/engine@0.27.1
    - @ue-shed/unreal-connection@0.27.1
    - @ue-shed/observability@0.27.1

## 0.27.0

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
- Updated dependencies [8999b38]
    - @ue-shed/protocol@0.27.0
    - @ue-shed/observability@0.27.0
    - @ue-shed/unreal-connection@0.27.0
    - @ue-shed/engine@0.27.0

## 0.26.0

### Patch Changes

- @ue-shed/engine@0.26.0
    - @ue-shed/observability@0.26.0
    - @ue-shed/protocol@0.26.0
    - @ue-shed/unreal-connection@0.26.0

## 0.25.0

### Patch Changes

- @ue-shed/engine@0.25.0
    - @ue-shed/observability@0.25.0
    - @ue-shed/protocol@0.25.0
    - @ue-shed/unreal-connection@0.25.0

## 0.24.0

### Patch Changes

- Updated dependencies [177d71e]
- Updated dependencies
    - @ue-shed/protocol@0.24.0
    - @ue-shed/engine@0.24.0
    - @ue-shed/unreal-connection@0.24.0
    - @ue-shed/observability@0.24.0

## 0.23.0

### Patch Changes

- Updated dependencies [d2a3165]
- Updated dependencies [33249ad]
- Updated dependencies [742a808]
- Updated dependencies [430728c]
    - @ue-shed/engine@0.23.0
    - @ue-shed/protocol@0.23.0
    - @ue-shed/unreal-connection@0.23.0
    - @ue-shed/observability@0.23.0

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
    - @ue-shed/engine@0.22.0
    - @ue-shed/unreal-connection@0.22.0
    - @ue-shed/observability@0.22.0

## 0.21.0

### Minor Changes

- 5aa35e7: Capture, world preparation and observation can be composed and tested by hosts. Defaults are
  unchanged.
    - `@ue-shed/cameras` exports `MAP_TILE_CAPTURE_MAX_TILES_PER_REQUEST` (also from `./browser` and
      `./map-tiles`) and `makeMapCaptureTestLayer`.
    - `worldPreparationLayer(endpoint, { requestTimeout })` and `makeWorldPreparation` take a request
      timeout (default 30 seconds) for large World Partition maps. `withPreparedWorld` passes a lease ID
      and duration. `WorldVector`, `WorldExtent`, `WorldLayerRequirement` and `WorldContract` types are
      exported.
    - `observatoryLayer` requires `EditorWindowActivation`, so a host can supply its own focus handling.
      `ObservatoryLive` composes it with the engine's activation as before. `makeObservatoryTestLayer`
      provides a complete Observatory for tests.
    - `@ue-shed/niagara` exports `NIAGARA_PREVIEW_MAXIMUM_TOTAL_PIXELS`, and `./browser` now includes
      the pure presentation helpers.

### Patch Changes

- Updated dependencies [9d91e8e]
- Updated dependencies [19c9412]
- Updated dependencies [05f4e1a]
    - @ue-shed/unreal-connection@0.21.0
    - @ue-shed/engine@0.21.0
    - @ue-shed/protocol@0.21.0
    - @ue-shed/observability@0.21.0

## 0.20.0

### Patch Changes

- Updated dependencies [09972f9]
- Updated dependencies [f7e366f]
- Updated dependencies [bc3e398]
- Updated dependencies [68737a3]
    - @ue-shed/protocol@0.20.0
    - @ue-shed/unreal-connection@0.20.0
    - @ue-shed/engine@0.20.0
    - @ue-shed/observability@0.20.0

## 0.19.0

### Patch Changes

- Updated dependencies [9112cd0]
    - @ue-shed/engine@0.19.0
    - @ue-shed/observability@0.19.0
    - @ue-shed/protocol@0.19.0
    - @ue-shed/unreal-connection@0.19.0

## 0.18.0

### Patch Changes

- Updated dependencies [b267701]
- Updated dependencies [fc109a5]
    - @ue-shed/protocol@0.18.0
    - @ue-shed/unreal-connection@0.18.0
    - @ue-shed/engine@0.18.0
    - @ue-shed/observability@0.18.0

## 0.17.1

### Patch Changes

- @ue-shed/engine@0.17.1
    - @ue-shed/observability@0.17.1
    - @ue-shed/protocol@0.17.1
    - @ue-shed/unreal-connection@0.17.1

## 0.17.0

### Minor Changes

- f233a3c: Observatory stream failures now carry a code and a retry flag. UEShedObservatory's StartActorObservation and SetActorObservationCadence failures used to be prose only. They now add `code` and `retrySafe` beside `message` and `recovery`. The codes are `invalid_json`, `missing_cadence`, `invalid_cadence`, `world_unavailable` (the only retry-safe one), `stream_inactive` and `platform_unsupported`.

    `setObservationCadence` passes the code and retry safety on in `ObservatoryConnectionError` (new optional `code`). Actor-feed start failures name the code in their message. Both fields are optional, so older plugins still decode, and their failures stay retry-safe as before.

- ba669e3: **Breaking:** the remaining packages' tagged errors gain the shared guidance shape from the first D4 slice: `message`, `recovery`, `retrySafe` and a typed `nextStep` (`"fix_input" | "retry" | "reconcile" | "escalate"`) beside their existing context fields. `nextStep: "retry"` appears only when `retrySafe` is true.

    Migration: read `nextStep` instead of parsing `message`. Code that constructs these errors itself (test doubles, custom layers) must pass `recovery`, `retrySafe` and `nextStep` where they are new.
    - Indeterminate session Apply failures require `reconcileSession` even when a lower-level port can safely replay a request. Pre-dispatch connection failures, Apply-result lookup and repeat-safe pending Save recovery retain their own guidance.
    - Compiled plugin builds require confirmed owned-process cleanup before advertising a safe repeat. Failed cleanup reports reconciliation and retains the termination failure; pure validation failures remain repeat-safe.
    - World preparation lease identity conflicts require reconciliation instead of retrying unchanged acquisition requirements.
    - Editor readiness preserves the prior slice's recovery actions and retry policy. Newly merged domain-parser errors also adopt the guidance fields.

- 2a05bc5: **Breaking:** exported raw decoders are unary domain parsers. Each package's parsers fail with its own contract error (`code: "invalid_contract"`, `message` naming the value, `recovery`, `retrySafe`, and the schema issue as `cause`) instead of Schema's parse error:
    - `@ue-shed/map-history`: `decodePerforceMapHistoryQuery`, `decodePerforceMapHistory`, `decodePerforceFastMapHistoryQuery`, `decodePerforceFastMapHistory`, `decodeMapHistoryQuery` and `decodeMapHistoryResult` become `parse*`, failing with `MapHistoryContractError`.
    - `@ue-shed/observatory`: `decodeWorldScoutResult` and `decodeWorldScoutFocusResult` become `parse*`, failing with `WorldScoutContractError`.
    - `@ue-shed/project-custodian`: `decodeCustodianScanRequest`, `decodeCustodianReport`, `decodeCustodianPrepareRequest`, `decodeCustodianProposal`, `decodeCustodianExecuteRequest` and `decodeCustodianReceipt` become `parse*`, failing with `CustodianContractError`.

    The private `@ue-shed/scenarios` package and the Map Capture, Content Observatory and Project Custodian extension clients get the same change, with `ScenarioContractError`, `MapCaptureContractError`, `ContentObservatoryContractError` and `CustodianClientContractError`.

    Migration: rename `decode*` to `parse*`, and handle the package's contract error where you handled a `SchemaError`.

### Patch Changes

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
    - @ue-shed/unreal-connection@0.17.0
    - @ue-shed/observability@0.17.0

## 0.16.2

### Patch Changes

- @ue-shed/engine@0.16.2
    - @ue-shed/observability@0.16.2
    - @ue-shed/protocol@0.16.2
    - @ue-shed/unreal-connection@0.16.2

## 0.16.1

### Patch Changes

- @ue-shed/engine@0.16.1
    - @ue-shed/observability@0.16.1
    - @ue-shed/protocol@0.16.1
    - @ue-shed/unreal-connection@0.16.1

## 0.16.0

### Patch Changes

- Updated dependencies [dbb471e]
- Updated dependencies [7d925d7]
    - @ue-shed/protocol@0.16.0
    - @ue-shed/engine@0.16.0
    - @ue-shed/unreal-connection@0.16.0
    - @ue-shed/observability@0.16.0

## 0.15.0

### Patch Changes

- @ue-shed/engine@0.15.0
    - @ue-shed/observability@0.15.0
    - @ue-shed/protocol@0.15.0
    - @ue-shed/unreal-connection@0.15.0

## 0.14.0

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
- Updated dependencies [e96a922]
    - @ue-shed/protocol@0.14.0
    - @ue-shed/engine@0.14.0
    - @ue-shed/observability@0.14.0
    - @ue-shed/unreal-connection@0.14.0

## 0.13.0

### Patch Changes

- @ue-shed/engine@0.13.0
    - @ue-shed/observability@0.13.0
    - @ue-shed/protocol@0.13.0
    - @ue-shed/unreal-connection@0.13.0

## 0.12.0

### Patch Changes

- Updated dependencies [d90ae25]
    - @ue-shed/protocol@0.12.0
    - @ue-shed/engine@0.12.0
    - @ue-shed/unreal-connection@0.12.0
    - @ue-shed/observability@0.12.0

## 0.11.0

### Patch Changes

- Updated dependencies [1f01e74]
- Updated dependencies [a545cd5]
- Updated dependencies [580442c]
- Updated dependencies [67a611c]
    - @ue-shed/protocol@0.11.0
    - @ue-shed/engine@0.11.0
    - @ue-shed/unreal-connection@0.11.0
    - @ue-shed/observability@0.11.0

## 0.10.0

No direct behavioral change. Align with the UE Shed 0.10.0 suite and exact internal dependency pins.

### Patch Changes

- Updated dependencies [8e83f1a]
- Updated dependencies [f66ac19]
- Updated dependencies [5fd5bc7]
    - @ue-shed/protocol@0.10.0
    - @ue-shed/engine@0.10.0
    - @ue-shed/unreal-connection@0.10.0
    - @ue-shed/observability@0.10.0

## 0.9.3

No direct behavioral change. Align with the UE Shed 0.9.3 suite and exact internal dependency pins.

### Patch Changes

- Updated dependencies [0aa99d8]
    - @ue-shed/engine@0.9.3
    - @ue-shed/observability@0.9.3
    - @ue-shed/protocol@0.9.3
    - @ue-shed/unreal-connection@0.9.3

## 0.9.2

### Patch Changes

- Updated dependencies [53bb23f]
    - @ue-shed/engine@0.9.2
    - @ue-shed/observability@0.9.2
    - @ue-shed/protocol@0.9.2
    - @ue-shed/unreal-connection@0.9.2

## 0.9.1

### Patch Changes

- Updated dependencies [ce281fb]
- Updated dependencies [ce281fb]
    - @ue-shed/protocol@0.9.1
    - @ue-shed/engine@0.9.1
    - @ue-shed/unreal-connection@0.9.1
    - @ue-shed/observability@0.9.1

## 0.9.0

### Patch Changes

- Updated dependencies [a3b58fd]
- Updated dependencies [f69d878]
- Updated dependencies [b8c7623]
- Updated dependencies [679d972]
- Updated dependencies [e5c5811]
- Updated dependencies [3d4c6b1]
    - @ue-shed/protocol@0.9.0
    - @ue-shed/engine@0.9.0
    - @ue-shed/unreal-connection@0.9.0
    - @ue-shed/observability@0.9.0

## 0.8.0

### Patch Changes

- a1205bd: Use shared Core window activation for explicit actor navigation. Report window activation separately from actor selection, and leave foreground ownership unchanged during background follow updates.
- Updated dependencies [1a60713]
- Updated dependencies [aa83787]
- Updated dependencies [8c0d895]
- Updated dependencies [64ca9bf]
- Updated dependencies [33d9c5f]
- Updated dependencies [23d243a]
- Updated dependencies [2104cb1]
- Updated dependencies [aa83787]
- Updated dependencies [b0d2955]
- Updated dependencies [64ca9bf]
- Updated dependencies [2104cb1]
- Updated dependencies [12b93d1]
    - @ue-shed/protocol@0.8.0
    - @ue-shed/engine@0.8.0
    - @ue-shed/unreal-connection@0.8.0
    - @ue-shed/observability@0.8.0

## 0.7.1

Align this package with the synchronized UE Shed 0.7.1 suite and exact internal dependency pins. There is no direct behavioral change.

### Patch Changes

- @ue-shed/observability@0.7.1
    - @ue-shed/unreal-connection@0.7.1

## 0.7.0

### Patch Changes

- @ue-shed/unreal-connection@0.7.0
    - @ue-shed/observability@0.7.0

## 0.6.0

### Minor Changes

- 2760900: Add capture selection bounds and Lit capture readiness inspection, optional producer identity and plugin versions, actor catalog metadata, and structured Map Capture and Niagara progress. Expose library APIs and CLI workflows while retaining compatibility with producers that omit optional metadata and progress. Updated inspection operations require the advertised Core and Cameras capabilities.
- ff117a0: Add a headless selected Unreal target service with operation-scoped endpoint capture. Changing
  selection affects subsequent operations while active operations and their children retain their
  starting target. Review capture adapters can resolve an endpoint from an Effect at execution time.

    Expose browser-safe camera and world-observation contracts and pure helpers, plus an observability
    metrics entry point that does not load telemetry exporters. Existing root exports remain available.

### Patch Changes

- Updated dependencies [2760900]
- Updated dependencies [ff117a0]
    - @ue-shed/unreal-connection@0.6.0
    - @ue-shed/observability@0.6.0

## 0.5.1

### Patch Changes

- Align this package with the synchronized UE Shed `0.5.1` patch release. There is no direct
  behavioral change.

- @ue-shed/observability@0.5.1
    - @ue-shed/unreal-connection@0.5.1

## 0.5.0

### Patch Changes

- @ue-shed/observability@0.5.0
    - @ue-shed/unreal-connection@0.5.0

## 0.4.0

### Patch Changes

- @ue-shed/observability@0.4.0
    - @ue-shed/unreal-connection@0.4.0

## 0.3.0

### Patch Changes

- Updated dependencies [bf27d37]
    - @ue-shed/unreal-connection@0.3.0
    - @ue-shed/observability@0.3.0

## 0.2.0

### Patch Changes

- 51c0e1b: Align the unchanged public packages with the synchronized UE Shed `0.2.0` suite release.
- Updated dependencies [51c0e1b]
- Updated dependencies [51c0e1b]
    - @ue-shed/unreal-connection@0.2.0
    - @ue-shed/observability@0.2.0

## 0.1.0

### Patch Changes

- 9c2cdce: Publish the stable 0.1 package set, including the headless Game Text and World Log Map History
  integration packages.
- Updated dependencies [9c2cdce]
    - @ue-shed/observability@0.1.0
    - @ue-shed/unreal-connection@0.1.0
