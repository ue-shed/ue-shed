# @ue-shed/engine

## 0.37.0

### Patch Changes

- Updated dependencies [0f044a3]
    - @ue-shed/protocol@0.37.0
    - @ue-shed/unreal-connection@0.37.0

## 0.36.0

### Patch Changes

- Updated dependencies [f6f46c8]
    - @ue-shed/protocol@0.36.0
    - @ue-shed/unreal-connection@0.36.0

## 0.35.3

### Patch Changes

- fb7b076: Add `UEShedScene.UEShedSceneLibrary` to `@ue-shed/engine`'s Remote Control launch allowlist and accept read-side `resolutionQuality: 0` in `SceneScalabilityLevels` (`SceneDescribedResponse`) when stock Unreal editors report auto/default resolution quality.
- Updated dependencies [fb7b076]
    - @ue-shed/protocol@0.35.3
    - @ue-shed/unreal-connection@0.35.3

## 0.35.2

### Patch Changes

- @ue-shed/protocol@0.35.2
    - @ue-shed/unreal-connection@0.35.2

## 0.35.1

### Patch Changes

- @ue-shed/protocol@0.35.1
    - @ue-shed/unreal-connection@0.35.1

## 0.35.0

### Minor Changes

- bc28f99: Editor readiness can watch the editor log and process: `waitUntilReady` reports boot phases (`booting_engine`, `compiling_shaders`, `loading_map`, `waiting_remote_control`) through `onProgress`, names the last phase when the deadline passes, and fails with `process_exited` as soon as the editor exits. Launch options gain `worldPartitionRegions: "none"`, which opens a partitioned map without restoring its last loaded regions. Camera review selection reports an unloaded World Partition subject as `subject_unloaded` (selection contract minor 2) with its descriptor (GUID, container, editor bounds, data layers, unloaded reason) and recovery guidance, distinct from a missing subject; authoring resume keeps the session instead of marking it stale. Authored visibility now leaves out Nanite meshes, and offscreen captures no longer draw on-screen debug messages or stats.

### Patch Changes

- Updated dependencies [bc28f99]
- Updated dependencies [ad5deaa]
- Updated dependencies [bc28f99]
    - @ue-shed/protocol@0.35.0
    - @ue-shed/unreal-connection@0.35.0

## 0.34.1

### Patch Changes

- @ue-shed/protocol@0.34.1
    - @ue-shed/unreal-connection@0.34.1

## 0.34.0

### Patch Changes

- Updated dependencies [3a6c603]
    - @ue-shed/protocol@0.34.0
    - @ue-shed/unreal-connection@0.34.0

## 0.33.1

### Patch Changes

- @ue-shed/protocol@0.33.1
    - @ue-shed/unreal-connection@0.33.1

## 0.33.0

### Patch Changes

- Updated dependencies
- Updated dependencies [a565b73]
- Updated dependencies [f5c9c09]
    - @ue-shed/protocol@0.33.0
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

## 0.31.0

### Patch Changes

- Updated dependencies [ff3c278]
    - @ue-shed/protocol@0.31.0
    - @ue-shed/unreal-connection@0.31.0

## 0.30.0

### Patch Changes

- Updated dependencies [e893be6]
    - @ue-shed/protocol@0.30.0
    - @ue-shed/unreal-connection@0.30.0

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
    - @ue-shed/protocol@0.29.0
    - @ue-shed/unreal-connection@0.29.0

## 0.28.0

### Patch Changes

- Updated dependencies [618560b]
    - @ue-shed/protocol@0.28.0
    - @ue-shed/unreal-connection@0.28.0

## 0.27.1

### Patch Changes

- Updated dependencies [95906cd]
    - @ue-shed/protocol@0.27.1
    - @ue-shed/unreal-connection@0.27.1

## 0.27.0

### Minor Changes

- 8999b38: Expose typed supervisor-resolution and review/map-tile capture/release failures instead of `unknown`.
  Supervisor resolution reports `ProcessSupervisorUnavailable` with the original Node failure in
  `cause`; explicit executable overrides retain their existing behavior. Map-tile ports expose named
  unions of their existing tagged transport, protocol and timeout failures. Restoration refusals now
  report `MapTileCaptureRestorationError`, retain the decoded response and keep the run owned until
  release succeeds. Host ports that previously returned arbitrary failures must classify them into
  the declared unions, using Effect's tagged `UnknownError` at a foreign throwing API boundary when
  necessary. Capture results, RPC requests, polling, release ordering and cancellation are unchanged.

    Review capture ports now expose `ReviewCaptureError`, retaining the existing
    `ReviewCaptureConnectionError` and its concrete nested causes, plus tagged `UnknownError` for
    unclassified host-boundary throws/rejections. Known host failures must retain their cause and
    truthful guidance through the connection error. Per-view failure outcomes, endpoint resolution,
    resource scopes and interruption are unchanged.

    Package text diff counters now validate as non-negative integers, matching the cardinalities
    `diffPackageText` produces. This tightens the TypeScript-owned result schema for custom producers;
    it does not constrain authored Unreal numeric values or a host's quality policy. Source quality
    hydration also preserves the receiver of host-supplied finding-list methods.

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
    - @ue-shed/unreal-connection@0.27.0

## 0.26.0

### Patch Changes

- @ue-shed/protocol@0.26.0
    - @ue-shed/unreal-connection@0.26.0

## 0.25.0

### Patch Changes

- @ue-shed/protocol@0.25.0
    - @ue-shed/unreal-connection@0.25.0

## 0.24.0

### Patch Changes

- Updated dependencies [177d71e]
- Updated dependencies
    - @ue-shed/protocol@0.24.0
    - @ue-shed/unreal-connection@0.24.0

## 0.23.0

### Minor Changes

- d2a3165: Editor launches take per-run options, on both `UnrealProjectLauncher` and supervised sessions:
    - `startupMap` opens a map directly (`/Game/Maps/Arena`) instead of loading the default map first. A `/Game` map or a launched plugin's map that does not exist fails with `startup_map_missing` before spawning, because the editor would otherwise open the default map without a word.
    - `logPath` writes the run's editor log to an absolute path; the launch result, session handle and early-exit error name it.
    - `sourceControl: "disabled"` starts the editor without connecting to source control for that run.
    - `additionalArguments` passes other editor switches. Switches the launcher owns, or that would break the session or the user's project (plugins, Remote Control, `-NullRHI`, `-run=`, `-game`, crash-recovery switches and others), are refused with `invalid_request`; `reservedUnrealEditorArgument` gives the reason.
    - With plugins, `remoteControlAllowedFunctions` allows single engine or project functions on UE 5.8, and `remoteControlWebSocketPort` sets the WebSocket port, so a host no longer rewrites the launcher's arguments.
    - Supervised sessions add `unattended` (no dialogs; refused with `recovery_pending` while the project has unsaved work to recover, because the editor would delete it) and `window: "offscreen"` (UE 5 only).

    Live Coding is now really off in plugin sessions: `-NoLiveCoding` is a build-tool switch the editor ignores, so the launcher sets the Live Coding setting for the run instead. Niagara preview and other commandlets pass `-SCCProvider=None` in place of `-nop4`, which only AutomationTool reads.

- 33249ad: A supervised editor session now checks the project's build ID and the engine's Remote Control build before it starts the editor, as the plain launcher does. A project compiled for another engine fails at once with `build_mismatch` (stage `validation`, next step `fix_input`) instead of a readiness timeout. `SupervisedEditorSessionError` gains the codes `build_mismatch`, `invalid_module_manifest`, `plugin_unavailable` and `engine_plugins_stale`; the launcher's error is kept as the cause.
- 742a808: `ProcessSupervisorExecutable` and `processSupervisorExecutableLayer(path)` let a host run the
  Windows process supervisor from its own location, such as an Electron app's resources, instead of
  resolving it from the installed `@ue-shed/engine-win32-x64` package. Editor launches and foreground
  permission both use it.

### Patch Changes

- Updated dependencies [430728c]
    - @ue-shed/protocol@0.23.0
    - @ue-shed/unreal-connection@0.23.0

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
    - @ue-shed/unreal-connection@0.22.0

## 0.21.0

### Minor Changes

- 9d91e8e: Hosts can configure Remote Control access, editor launches and plugin sources without changing UE
  Shed. All additions are optional; existing calls behave as before.
    - `makeRemoteControlClient` accepts `passphrase`, sent as Unreal's Remote Control `Passphrase`
      header, and extra `headers` for every request. An editor's HTTP 401 now reports a refused
      passphrase, with `fix_input` guidance, instead of a generic refusal.
    - A launch can add the host's own Remote Control classes to the UE 5.8 allowlist:
      `remoteControlAllowedClasses` on the `with_plugins` launch mode and on
      `SupervisedEditorSessionRequest`. `unrealRemoteControlPermissions(pluginIds, additionalClasses)`
      and the `RemoteControlAllowedClass` schema (`Module.Class`) are exported.
    - `readEngineInstallation(root)` reads an engine root's version without the registry or a project.
    - `EditorConnectionRequest.requestTimeout` bounds each manifest request.
    - Test layers: `makeEditorWindowActivationTestLayer`, `makeEditorForegroundPermissionTestLayer`,
      `makeEditorForegroundResponsivenessTestLayer`, `makePluginDistributionTestLayer` and
      `makeCompiledPluginBuilderTestLayer`.
    - `githubReleaseSourceLayer` accepts `assetNames`, so it serves bundles other than Map Review's.

### Patch Changes

- Updated dependencies [9d91e8e]
- Updated dependencies [19c9412]
- Updated dependencies [05f4e1a]
    - @ue-shed/unreal-connection@0.21.0
    - @ue-shed/protocol@0.21.0

## 0.20.0

### Patch Changes

- Updated dependencies [09972f9]
- Updated dependencies [f7e366f]
- Updated dependencies [bc3e398]
- Updated dependencies [68737a3]
    - @ue-shed/protocol@0.20.0
    - @ue-shed/unreal-connection@0.20.0

## 0.19.0

### Patch Changes

- 9112cd0: Engine discovery also reads the Launcher's `HKLM\SOFTWARE\EpicGames\Unreal Engine` keys, so it finds
  Launcher engines when `LauncherInstalled.dat` does not list them. The newly exported
  `installedEngineRoots` lists the candidate engine folders (Launcher install list, those registry
  keys and `Program Files\Epic Games`) for hosts that choose an engine by version, and
  `registeredBuildRoot` resolves a custom engine association. `makeEngineInstallationDiscoveryLayer`
  builds the discovery layer with a supplied registry query, so tests see only the engines they
  create.
- @ue-shed/protocol@0.19.0
    - @ue-shed/unreal-connection@0.19.0

## 0.18.0

### Patch Changes

- Updated dependencies [b267701]
- Updated dependencies [fc109a5]
    - @ue-shed/protocol@0.18.0
    - @ue-shed/unreal-connection@0.18.0

## 0.17.1

### Patch Changes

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

- a8adf03: **Breaking:** tagged errors in `@ue-shed/unreal-connection`, `@ue-shed/unreal-assets` and `@ue-shed/cameras` share one shape: `message`, `recovery`, `retrySafe` and a typed `nextStep` (`"fix_input" | "retry" | "reconcile" | "escalate"`) beside their existing context fields.
    - `@ue-shed/protocol` exports `ErrorGuidanceFields` and `ErrorNextStep` for that shape.
    - `RemoteControlClientError`, `UnrealConnectionError`, `UnrealCapabilityError`, `AssetReaderError`, `InvestigationError`, the six `ProjectIndex*` errors and the camera, capture, map-tile and review errors now carry `recovery` and `nextStep`. Errors that had no `retrySafe` gain it.
    - `nextStep: "retry"` appears only when `retrySafe` is true. Mutations whose outcome is unknown after a transport failure report `reconcile`.
    - Low-level `RemoteControlClient.request` defaults to non-idempotent. Set `idempotent: true` only for reads or operations with a proven replay guarantee. A lost response, timeout or server failure can occur after applying a mutation; it is never proof that replay is safe.
    - Renderer reads preserve typed connection guidance, and malformed capability/preflight responses require escalation instead of transient retries.
    - `EditorConnectionError` also adopts the shared guidance fields. Editor readiness preserves upstream recovery instructions and polls only transient failures with `nextStep: "retry"`; permanent refusals and malformed responses fail immediately even when repeating the read is safe.
    - Malformed outer HTTP JSON follows the same recovery rules as malformed Remote Control envelopes: reconcile uncertain mutations and escalate read protocol failures.

    Migration: read `nextStep` instead of parsing `message` or branching on `kind`/`code` to decide what to do next. Code that constructs these errors itself (test doubles, custom reader or Remote Control layers) must pass `recovery`, `nextStep` and, where new, `retrySafe`.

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

- a33fffb: Fix text keys in assets through Unreal (ADR 0011). The new, separately enabled `UEShedGameText` editor plugin changes, regenerates and adopts text keys and retypes source in DataAsset properties, Blueprint class defaults, SCS component templates and widget trees, using the editor's own id rules. It then compiles each owning Blueprint, reads every place back and saves only when asked, over Remote Control or `-run=UEShedGameText`. Requests validate every target before editing, with dry runs, typed `key_conflict`, `stale_expected` and rollback errors carrying `recovery`, `retrySafe` and `nextStep`.
    - `@ue-shed/protocol`: the `ue-shed-game-text-actions` 1.0 request and result schemas (`contracts/game-text/v1`) and `gameTextObjectPath` in the capability manifest.
    - `@ue-shed/engine`: Remote Control allow-lists `UEShedGameTextLibrary` when the plugin is enabled.
    - `@ue-shed/game-text`: `runGameTextActions`, `gameTextActionsRequest`, `gameTextActionForOccurrence(id, occurrence, edit, packageFile)` and `verifyGameTextActions` (compare a re-read with the editor's result). Keep the scanned package file with each place so a copied package never targets its original through a saved object path.
    - Compilation and rollback suppress Save on Compile. Partial-save receipts retain applied edits and generated keys, separately report package persistence, and require reconciliation rather than mutation replay. Lost mutation replies are also unsafe to retry.

    Additive; no migration needed. DataTable cells keep using Authoring Apply 1.2, and graph pins are not action places yet.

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
    - @ue-shed/unreal-connection@0.17.0

## 0.16.2

### Patch Changes

- @ue-shed/protocol@0.16.2
    - @ue-shed/unreal-connection@0.16.2

## 0.16.1

### Patch Changes

- @ue-shed/protocol@0.16.1
    - @ue-shed/unreal-connection@0.16.1

## 0.16.0

### Patch Changes

- Updated dependencies [dbb471e]
- Updated dependencies [7d925d7]
    - @ue-shed/protocol@0.16.0
    - @ue-shed/unreal-connection@0.16.0

## 0.15.0

### Patch Changes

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
- e96a922: Launch UE4 projects. The project launcher and supervised editor sessions now use `UE4Editor`
  binaries and `UE4Editor.modules` manifests for 4.x engines instead of always expecting
  `UnrealEditor`, so 4.27 launches no longer fail with `editor_missing` or report the Remote Control
  check as unverifiable. `unrealEditorExecutable`, `validateUnrealProjectBuildId`, and
  `validateUnrealRemoteControlBuild` take an optional `EngineVersion`; omitting it keeps UE5 naming.
  On macOS, `unrealEditorExecutable` now returns the binary inside the editor's app bundle
  (`UE4Editor.app/Contents/MacOS/UE4Editor` or `UnrealEditor.app/Contents/MacOS/UnrealEditor`)
  instead of a bare path that Unreal installations don't have.
- Updated dependencies [8f9bcf1]
- Updated dependencies [d8eca33]
    - @ue-shed/protocol@0.14.0
    - @ue-shed/unreal-connection@0.14.0

## 0.13.0

### Patch Changes

- @ue-shed/protocol@0.13.0
    - @ue-shed/unreal-connection@0.13.0

## 0.12.0

### Patch Changes

- Updated dependencies [d90ae25]
    - @ue-shed/protocol@0.12.0
    - @ue-shed/unreal-connection@0.12.0

## 0.11.0

### Minor Changes

- a545cd5: Keep a local Unreal editor responsive while a UE Shed host is in the foreground. The Core v1
  foreground responsiveness contract (`EditorForegroundLeaseRequest`, `EditorForegroundLeaseResult`,
  `EditorForegroundStateRequest`, `EditorForegroundStateResult`) and the manifest's
  `foregroundResponsivenessObjectPath` describe UE Shed Core's Windows-only
  `editor.foreground-responsiveness.v1` lease. `EditorForegroundResponsiveness.hold` holds a lease as a
  scoped resource: it refuses a non-loopback endpoint before sending anything, renews at a third of
  the TTL, re-acquires after a lost lease or an editor restart, degrades quietly to Unreal's normal
  policy, and releases when the scope closes. `isLoopbackEndpoint` is the shared local-only rule.

### Patch Changes

- Updated dependencies [1f01e74]
- Updated dependencies [a545cd5]
- Updated dependencies [580442c]
- Updated dependencies [67a611c]
    - @ue-shed/protocol@0.11.0
    - @ue-shed/unreal-connection@0.11.0

## 0.10.0

### Minor Changes

- f66ac19: Plan and run Unreal localization recipes with owned process trees, bounded progress, cancellation,
  private failure logs and audited write receipts. Support UE 4.27 commandlet executable naming and
  headless CLI operation planning, including import-then-compile sync.

### Patch Changes

- 5fd5bc7: Expose initialized live DataTable defaults and bounded actor/component row-reference lookup.
  Add an optional Unreal automation provider with explicit local-player input injection and owned
  CSV capture control, typed headless clients, shared contracts, and an authoring/automation source
  bundle. Existing hosts adopt the versioned UE Shed contracts without legacy native endpoints.

    Text values now carry their localization identity (snapshot 2.3, Apply 1.2): localized namespace and
    key, string-table entry, culture-invariant, or generated. Apply writes text from that identity,
    mints keys in the table package on request, and keeps identity for Apply 1.1 clients that rewrite an
    unchanged display string. Apply 1.2 refuses to remove a row whose text identity changed since
    review. Producer refusals are typed `UnrealConnectionError` codes. A new
    `editor-host` plugin bundle combines camera authoring with DataTable authoring.

- Updated dependencies [8e83f1a]
- Updated dependencies [5fd5bc7]
    - @ue-shed/protocol@0.10.0
    - @ue-shed/unreal-connection@0.10.0

## 0.9.3

### Patch Changes

- 0aa99d8: Expose a structured engine_plugins_stale launch failure when Remote Control dependencies have
  outdated module identities on a buildable Windows source engine. Missing binaries and installed
  engines retain plugin_unavailable, allowing hosts to offer a targeted rebuild only when appropriate.
- @ue-shed/protocol@0.9.3
    - @ue-shed/unreal-connection@0.9.3

## 0.9.2

### Patch Changes

- 53bb23f: Compiled plugin archives accept paths longer than 100 bytes. The ustar writer split them at a slash
  before the 101st byte from the end, which always left a name over 100 bytes, so packaging any
  plugin with a long source path (such as the camera-authoring panel) failed with "Archive path is
  too long". It now splits at the first slash that fits, measured in bytes.

    Engine discovery also finds engines the Epic Games Launcher installed outside Program Files, by
    reading the Launcher's `LauncherInstalled.dat`.

- @ue-shed/protocol@0.9.2
    - @ue-shed/unreal-connection@0.9.2

## 0.9.1

### Patch Changes

- Updated dependencies [ce281fb]
- Updated dependencies [ce281fb]
    - @ue-shed/protocol@0.9.1
    - @ue-shed/unreal-connection@0.9.1

## 0.9.0

### Patch Changes

- Updated dependencies [a3b58fd]
- Updated dependencies [f69d878]
- Updated dependencies [b8c7623]
- Updated dependencies [679d972]
- Updated dependencies [e5c5811]
- Updated dependencies [3d4c6b1]
    - @ue-shed/protocol@0.9.0
    - @ue-shed/unreal-connection@0.9.0

## 0.8.0

### Minor Changes

- 8c0d895: Add verified editor-window activation through UE Shed Core and the engine library, with a Windows foreground permission handoff scoped to the connected process. Restore minimized windows and report actual activation, OS refusal, unavailable windows, and unsupported platforms.
- 33d9c5f: Add capability-negotiated asynchronous editor map opens with operation identities, bounded retained
  results and read-only completion polling. Lost acknowledgements never replay the map-open command;
  long loads remain pending and expired waits report an indeterminate outcome. Expose current editor
  map state separately, retaining compatibility with older synchronous companions.

    Workbench confirms cross-map Review Set opens, offers saved-review-only browsing, reports editor/map
    differences, and lets users explicitly follow the editor or switch it to their chosen map. Clarify
    that browsing saved camera sets only reveals drafts; selecting a draft opens it for editing.

### Patch Changes

- aa83787: Reject mismatched project and engine module build IDs before spawning Unreal Editor, with recovery
  guidance for custom engine builds whose major/minor versions match but whose binaries differ.
- aa83787: Validate Remote Control and its required engine-plugin dependencies before launching a live
  editor connection. Report missing DLLs, missing module manifests and mismatched build identities
  with recovery guidance before Unreal opens its missing-modules dialog. Plain editor launches
  do not require Remote Control.
- 2104cb1: Serialize camera approvals against their destination before committing recovery intent, honor explicitly reviewed native recovery after later host edits, and reuse equivalent capture profiles. Renew camera render leases after synchronous opening preparation.

    Allow the World preparation API through UE 5.8 Remote Control permissions. Expose the editor project root so Workbench can reject map synchronization and switching against a different project. Correlate camera workspace previews with their provisioned camera identity and preserve keyboard focus across virtualized outliner updates.

- 12b93d1: Edit whole camera sets as transient Unreal camera actors with multi-selection, pilot switching,
  automatic draft synchronization, native duplication/deletion and Undo/Redo. Keep whole-set review
  in a separate on-demand See Previews panel. Enable the exact UE Shed Remote Control APIs required
  by UE 5.8 without changing project configuration or allowing arbitrary remote calls.

    Allow first-camera creation without a preselected Review Set, using the public createMapReviewSet
    workflow to persist a fresh destination. Distinguish editable camera sets from published Review Sets,
    surface create/open failures, and avoid unnecessary Unreal calls when opening saved collections.

    Redesign native camera authoring around actor selection and visible preset cards before creation,
    compact Select/Pilot rows, collapsed advanced settings, automatic-save status and a separate review
    footer. Add the public Effect setup host and bounded native setup queue so connected hosts can persist
    and attach a complete preset directly from Unreal without opening a Workbench page. Keep creation
    failures visible, avoid replay after lost acknowledgements, and skip hidden Workbench live rendering
    for native-created sets.

    Use a resizable camera-list/inspector split, two-column framing fields, compact action rows and native
    dock-style tabs. Enable numeric scrubbing with bounded live updates and retention of the final value
    through host acknowledgement; cancel unsent adjustments if their editing scope or session changes.

- Updated dependencies [1a60713]
- Updated dependencies [8c0d895]
- Updated dependencies [64ca9bf]
- Updated dependencies [33d9c5f]
- Updated dependencies [23d243a]
- Updated dependencies [2104cb1]
- Updated dependencies [b0d2955]
- Updated dependencies [64ca9bf]
- Updated dependencies [2104cb1]
    - @ue-shed/protocol@0.8.0
    - @ue-shed/unreal-connection@0.8.0

## 0.7.1

Align this package with the synchronized UE Shed 0.7.1 suite and exact internal dependency pins. There is no direct behavioral change.

### Patch Changes

- @ue-shed/protocol@0.7.1
    - @ue-shed/unreal-connection@0.7.1

## 0.7.0

### Patch Changes

- Updated dependencies [1c03e0f]
    - @ue-shed/protocol@0.7.0
    - @ue-shed/unreal-connection@0.7.0

## 0.6.0

### Patch Changes

- Align this package with the synchronized UE Shed `0.6.0` suite release. There is no direct
  behavioral change.
- Updated dependencies [9bd7735]
- Updated dependencies [ff117a0]
- Updated dependencies [2f1137a]
- Updated dependencies [2760900]
- Updated dependencies
- Updated dependencies [ff117a0]
    - @ue-shed/protocol@0.6.0
    - @ue-shed/unreal-connection@0.6.0

## 0.5.1

### Patch Changes

- Align this package with the synchronized UE Shed `0.5.1` patch release. There is no direct
  behavioral change.

- @ue-shed/protocol@0.5.1
    - @ue-shed/unreal-connection@0.5.1

## 0.5.0

### Patch Changes

- @ue-shed/protocol@0.5.0
    - @ue-shed/unreal-connection@0.5.0

## 0.4.0

### Patch Changes

- be0fa20: Add portable headless Niagara preview capture, validation, and atomic publication.
- @ue-shed/protocol@0.4.0
    - @ue-shed/unreal-connection@0.4.0

## 0.3.0

### Minor Changes

- 70ef061: Add an Effect-scoped supervised Unreal Editor session with validated launch inputs, capability-based
  readiness, typed exit outcomes, caller-owned POSIX process-group teardown, and a Windows x64 native
  supervisor that assigns the suspended editor to a private kill-on-close Job Object before resuming it.

### Patch Changes

- Updated dependencies [bf27d37]
    - @ue-shed/protocol@0.3.0
    - @ue-shed/unreal-connection@0.3.0

## 0.2.0

### Minor Changes

- 51c0e1b: Publish engine discovery, project launch, editor readiness, PIE, and editor-world control as the
  headless `@ue-shed/engine` library. Publish Config Explorer and Project Custodian with browser-safe
  contracts and Node service layers. Add portable Map Capture plans, editor-world previews,
  orthographic tile-pyramid capture, safe map control, and more precise JSON and provisioning
  contracts.

### Patch Changes

- Updated dependencies [51c0e1b]
    - @ue-shed/protocol@0.2.0
    - @ue-shed/unreal-connection@0.2.0
