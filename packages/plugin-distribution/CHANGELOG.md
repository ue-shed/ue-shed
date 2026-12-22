# @ue-shed/plugin-distribution

## 0.37.0

### Patch Changes

- 75e0669: Compiled plugin variants no longer keep `plugins.tar.gz` in the cache. The store checks a compiled
  variant by the SHA-256 digests of its extracted files, recorded at extraction, so the archive is
  not needed after extraction. A compiled variant cached by an earlier release with its archive is
  reused without a download, and leasing it removes the archive. Source variants keep their archive,
  which compiled builds are made from.
- @ue-shed/engine@0.37.0

## 0.36.0

### Patch Changes

- 83ea20b: UEShedAuthoring's Save says when a package file is read-only, such as a file under source control that is not checked out, instead of reporting only that Unreal failed to save it. The result keeps the `save_failed` code.
- @ue-shed/engine@0.36.0

## 0.35.3

### Patch Changes

- Updated dependencies [fb7b076]
    - @ue-shed/engine@0.35.3

## 0.35.2

### Patch Changes

- @ue-shed/engine@0.35.2

## 0.35.1

### Patch Changes

- a3eb66f: Include `UEShedScene` in the `editor-host` plugin bundle preset (`EDITOR_HOST_PLUGIN_IDS`) so editor hosts that install a single UE 5.6+ source bundle receive both `UEShedScene` and `UEShedSceneEditor`.
- @ue-shed/engine@0.35.1

## 0.35.0

### Patch Changes

- Updated dependencies [bc28f99]
    - @ue-shed/engine@0.35.0

## 0.34.1

### Patch Changes

- 8675d04: Authored visibility leaves out more kinds of actor. A hidden actor is now left out with every
  component it draws and the child actors its components spawned: static, instanced and skeletal
  meshes with opaque, masked or translucent materials. Components that draw nothing, such as a
  collision shape or an editor icon, no longer make an actor unsupported, so most Blueprint actors and
  trees with masked leaves can be hidden. Nanite meshes and terrain are still refused, and an actor
  that draws nothing is refused because there is nothing to leave out; each refusal's diagnostic says
  which. The `authoredVisibility.geometry` capability keeps its value for strict clients; ask
  preflight about a particular actor.
- @ue-shed/engine@0.34.1

## 0.34.0

### Patch Changes

- @ue-shed/engine@0.34.0

## 0.33.1

### Patch Changes

- @ue-shed/engine@0.33.1

## 0.33.0

### Patch Changes

- @ue-shed/engine@0.33.0

## 0.32.0

### Minor Changes

- 41e5407: Baselines, large packages, plugin installs and authoring Apply no longer fail on caps a host couldn't raise.
    - Game Text baselines: `GameTextWorkspaceHost.baselineLimits` sets `maxEntries` (default 100,000)
      and `maxFileBytes` (default 64 MiB, raised from 16 MiB). Saving used to fail at about 50,000
      entries with only "The file operation failed.", because the 16 MiB file cap came before the entry
      cap. Over either limit, the message now gives the sizes and names the option. `LocalizationBaseline`
      no longer bounds `entries` in the schema; `createLocalizationBaseline`,
      `indexedLocalizationBaseline` and `decodeLocalizationBaselineJson` take an optional
      `LocalizationBaselineLimits` instead.
    - WASM inspection: `maxInputBytes` and `maxOutputBytes` can now be raised up to 512 MiB
      (`LIMIT_CEILING_BYTES`); they could only be lowered from 64 MiB, so large `.umap` files threw
      `WasmInputLimitError`. Defaults are unchanged, and the limit errors name the option.
    - Plugin cache: publish, lease and prune wait up to `pluginStoreLayer({ lockWait })` (default
      10 minutes) for another live process holding the same variant's lock. They used to give up after
      about 10 seconds while the other process was still extracting a release of up to 2 GiB, failing
      with `PluginStorageFailure`. The timeout message names `lockWait`.
    - Authoring Apply limits (1,024 commands, 1 MiB, 16 tables) are read from `[UEShed.Authoring]`
      `MaxCommands`, `MaxPayloadBytes` and `MaxTables` in the project's editor config, by both the
      capability manifest and Apply. They were literals typed separately in two plugins, so no project
      could raise them. A refused Apply names the setting.

### Patch Changes

- Updated dependencies [1d5e291]
    - @ue-shed/engine@0.32.0

## 0.31.0

### Patch Changes

- @ue-shed/engine@0.31.0

## 0.30.0

### Patch Changes

- @ue-shed/engine@0.30.0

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

## 0.28.0

### Patch Changes

- @ue-shed/engine@0.28.0

## 0.27.1

### Patch Changes

- @ue-shed/engine@0.27.1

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

- Updated dependencies [8999b38]
    - @ue-shed/engine@0.27.0

## 0.26.0

### Patch Changes

- @ue-shed/engine@0.26.0

## 0.25.0

### Patch Changes

- @ue-shed/engine@0.25.0

## 0.24.0

### Patch Changes

- @ue-shed/engine@0.24.0

## 0.23.0

### Patch Changes

- 430728c: Add the lightweight `@ue-shed/protocol/errors` subpath with the same error schemas as the root export. This entry point is additive. Reuse the shared guidance schemas across libraries and hosts; plugin distribution retains its independent fields with compile-time equality checks.

    Breaking: World preparation errors accept only the documented client and editor failure codes. Each code carries its own recovery guidance. Unknown producer codes fail contract decoding.

    Breaking: Niagara preview failures now require `nextStep` so hosts retain the next recovery action.

    Preserve Niagara session recovery, retry safety and next steps through preview error adaptation. Classify CLI plugin installation failures as input fixes, safe transient retries or escalation. Keep localization guidance host-neutral and add command hints in CLI output.

- Updated dependencies [d2a3165]
- Updated dependencies [33249ad]
- Updated dependencies [742a808]
    - @ue-shed/engine@0.23.0

## 0.22.0

### Patch Changes

- @ue-shed/engine@0.22.0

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
    - @ue-shed/engine@0.21.0

## 0.20.0

### Patch Changes

- @ue-shed/engine@0.20.0

## 0.19.0

### Patch Changes

- Updated dependencies [9112cd0]
    - @ue-shed/engine@0.19.0

## 0.18.0

### Minor Changes

- 75d8605: Support exact UE4Editor compiled variants, UE4 AutomationTool discovery and minimal Game Text
  release asset names. Add a separate 4.27 Game Text source preset with runtime-only Core, shared
  engine adapters and sequential engine verification scripts. Extend the full UE5 suite and its
  existing presets to Unreal 5.6 through 5.8.2, including camera support.

### Patch Changes

- 760610f: Failures no longer read as success or as something they are not:
    - **Plugin store:**
        - A lease that cannot be read, or is still being written, keeps its release from being pruned. Only a lease that stays undecodable for 30 seconds is treated as abandoned.
        - A cache lock that cannot be read is treated as held.
    - **Resuming a review authoring session:** the Review Set is reported missing only when its file is gone. A Review Set that cannot be read or does not decode fails with its own reason and recovery, so a recoverable session is not discarded.

- @ue-shed/engine@0.18.0

## 0.17.1

### Patch Changes

- f014cb9: The `editor-host` plugin bundle now includes `UEShedGameText`, so hosts that install it can fix text
  keys in DataAssets, Blueprint defaults, widgets, graph pins and String Tables through Unreal. Its
  manifest records the `ue-shed-game-text-actions` 1.0 contract. The npm packages are republished for
  suite alignment only; none has a code change.

    0.17.1 also corrects the 0.17.0 migration guide and changelogs, which still described the removed
    TypeScript builder export and `searchWorker` option, and fixes their migration-guide links.

- @ue-shed/engine@0.17.1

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

### Patch Changes

- Updated dependencies [ba669e3]
- Updated dependencies [a8adf03]
- Updated dependencies [9ce62ee]
- Updated dependencies [a33fffb]
    - @ue-shed/engine@0.17.0

## 0.16.2

### Patch Changes

- @ue-shed/engine@0.16.2

## 0.16.1

### Patch Changes

- @ue-shed/engine@0.16.1

## 0.16.0

### Patch Changes

- @ue-shed/engine@0.16.0

## 0.15.0

### Patch Changes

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
    - @ue-shed/engine@0.14.0

## 0.13.0

### Patch Changes

- @ue-shed/engine@0.13.0

## 0.12.0

### Patch Changes

- @ue-shed/engine@0.12.0

## 0.11.0

### Patch Changes

- Updated dependencies [a545cd5]
    - @ue-shed/engine@0.11.0

## 0.10.0

No direct behavioral change. Align with the UE Shed 0.10.0 suite and exact internal dependency pins.

### Patch Changes

- Updated dependencies [f66ac19]
- Updated dependencies [5fd5bc7]
    - @ue-shed/engine@0.10.0

## 0.9.3

No direct behavioral change. Align with the UE Shed 0.9.3 suite and exact internal dependency pins.

### Patch Changes

- Updated dependencies [0aa99d8]
    - @ue-shed/engine@0.9.3

## 0.9.2

### Patch Changes

- 53bb23f: Compiled plugin archives accept paths longer than 100 bytes. The ustar writer split them at a slash
  before the 101st byte from the end, which always left a name over 100 bytes, so packaging any
  plugin with a long source path (such as the camera-authoring panel) failed with "Archive path is
  too long". It now splits at the first slash that fits, measured in bytes.

    Engine discovery also finds engines the Epic Games Launcher installed outside Program Files, by
    reading the Launcher's `LauncherInstalled.dat`.

- Updated dependencies [53bb23f]
    - @ue-shed/engine@0.9.2

## 0.9.1

### Patch Changes

- @ue-shed/engine@0.9.1

## 0.9.0

### Patch Changes

- @ue-shed/engine@0.9.0

## 0.8.0

### Patch Changes

- 1a60713: Add scoped camera arrangement editing, reviewed layouts and recipe import/export, a replaceable native
  Unreal menu, and atomic batch View approval. Persist effective actor hide/protect lists and produce
  Pure, Authored, or paired Review output through the shared renderer. Apply the same visibility policy
  to map-tile capture and live previews. Initial exclusions support loaded opaque non-Nanite static meshes;
  unsupported geometry and unresolved references fail explicitly. Capture requires no authoring UI.
- 23d243a: Add actor-scoped camera arrangement drafts, revision-aware durable commands and approval recovery,
  stable camera ownership in Review Set 1.4, and a replaceable Unreal RC authoring bridge. Provide
  independently optional native camera authoring bridge and reference menu plugins; saved cameras still
  capture with Core+Cameras only.
- b0d2955: Add opt-in editor background ticking for connected live camera streams without changing editor preferences. Release the override on pause, clear, loss of world authority, disconnect, or stalled delivery. Correct round-robin iteration and prioritize the focused camera. Hosts must publish/install matching protocol, cameras, and native plugin versions.
- Updated dependencies [aa83787]
- Updated dependencies [8c0d895]
- Updated dependencies [33d9c5f]
- Updated dependencies [aa83787]
- Updated dependencies [2104cb1]
- Updated dependencies [12b93d1]
    - @ue-shed/engine@0.8.0

## 0.7.1

### Patch Changes

- Support native Unreal 5.8 plugin builds alongside 5.7 by adapting JSON field access and widening portable source compatibility.
- @ue-shed/engine@0.7.1

## 0.7.0

### Patch Changes

- @ue-shed/engine@0.7.0

## 0.6.0

### Patch Changes

- Align this package with the synchronized UE Shed `0.6.0` suite release. There is no direct
  behavioral change.
- @ue-shed/engine@0.6.0

## 0.5.1

### Patch Changes

- 8085e3e: Persist durable Unreal actor GUIDs in Review Views and capture requests, resolve subjects by GUID in
  the Cameras plugin, and initialize revision sessions from the saved camera pose.

    Bind compiled plugin variants to their npm packages and wire contracts, and verify per-module and
    per-native-file provenance during cold-cache installation.

- @ue-shed/engine@0.5.1

## 0.5.0

### Minor Changes

- fba6229: Add exact compiled Unreal Editor plugin variants, immutable variant-aware caching and leases,
  compatibility selection, and a separately invoked supervised bundle builder.

### Patch Changes

- @ue-shed/engine@0.5.0

## 0.4.0

### Minor Changes

- Add the public headless service for installing, verifying, resolving, leasing, and pruning
  immutable UE Shed Unreal plugin distributions.
