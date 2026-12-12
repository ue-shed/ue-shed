# @ue-shed/blueprints

## 0.37.0

### Patch Changes

- Updated dependencies [0f044a3]
    - @ue-shed/protocol@0.37.0

## 0.36.0

### Patch Changes

- Updated dependencies [f6f46c8]
    - @ue-shed/protocol@0.36.0

## 0.35.3

### Patch Changes

- Updated dependencies [fb7b076]
    - @ue-shed/protocol@0.35.3

## 0.35.2

### Patch Changes

- @ue-shed/protocol@0.35.2

## 0.35.1

### Patch Changes

- @ue-shed/protocol@0.35.1

## 0.35.0

### Patch Changes

- Updated dependencies [bc28f99]
- Updated dependencies [bc28f99]
    - @ue-shed/protocol@0.35.0

## 0.34.1

### Patch Changes

- @ue-shed/protocol@0.34.1

## 0.34.0

### Patch Changes

- Updated dependencies [3a6c603]
    - @ue-shed/protocol@0.34.0

## 0.33.1

### Patch Changes

- @ue-shed/protocol@0.33.1

## 0.33.0

### Patch Changes

- Updated dependencies
- Updated dependencies [a565b73]
- Updated dependencies [f5c9c09]
    - @ue-shed/protocol@0.33.0

## 0.32.0

### Patch Changes

- Updated dependencies [69aed82]
- Updated dependencies [477cad9]
- Updated dependencies [7e4aa1a]
- Updated dependencies [c76ef90]
    - @ue-shed/protocol@0.32.0

## 0.31.0

### Patch Changes

- Updated dependencies [ff3c278]
    - @ue-shed/protocol@0.31.0

## 0.30.0

### Patch Changes

- Updated dependencies [e893be6]
    - @ue-shed/protocol@0.30.0

## 0.29.0

### Patch Changes

- Updated dependencies [8766a46]
    - @ue-shed/protocol@0.29.0

## 0.28.0

### Patch Changes

- Updated dependencies [618560b]
    - @ue-shed/protocol@0.28.0

## 0.27.1

### Patch Changes

- Updated dependencies [95906cd]
    - @ue-shed/protocol@0.27.1

## 0.27.0

### Patch Changes

- Updated dependencies [73c7081]
- Updated dependencies [79a96ef]
- Updated dependencies [b9e73b1]
- Updated dependencies [d104ec9]
- Updated dependencies [61ae5df]
- Updated dependencies [c773bcd]
- Updated dependencies [acaa3ee]
- Updated dependencies [81fe6ab]
- Updated dependencies [fe2f488]
    - @ue-shed/protocol@0.27.0

## 0.26.0

### Patch Changes

- @ue-shed/protocol@0.26.0

## 0.25.0

### Patch Changes

- @ue-shed/protocol@0.25.0

## 0.24.0

### Patch Changes

- Updated dependencies [177d71e]
- Updated dependencies
    - @ue-shed/protocol@0.24.0

## 0.23.0

### Patch Changes

- Updated dependencies [430728c]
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
- Updated dependencies [05f4e1a]
    - @ue-shed/protocol@0.21.0

## 0.20.0

### Patch Changes

- Updated dependencies [09972f9]
- Updated dependencies [f7e366f]
- Updated dependencies [68737a3]
    - @ue-shed/protocol@0.20.0

## 0.19.0

### Patch Changes

- @ue-shed/protocol@0.19.0

## 0.18.0

### Patch Changes

- Updated dependencies [b267701]
- Updated dependencies [fc109a5]
    - @ue-shed/protocol@0.18.0

## 0.17.1

### Patch Changes

- @ue-shed/protocol@0.17.1

## 0.17.0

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

## 0.16.2

### Patch Changes

- @ue-shed/protocol@0.16.2

## 0.16.1

### Patch Changes

- @ue-shed/protocol@0.16.1

## 0.16.0

### Patch Changes

- Updated dependencies [dbb471e]
- Updated dependencies [7d925d7]
    - @ue-shed/protocol@0.16.0

## 0.15.0

### Patch Changes

- @ue-shed/protocol@0.15.0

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
    - @ue-shed/protocol@0.14.0

## 0.13.0

### Patch Changes

- @ue-shed/protocol@0.13.0

## 0.12.0

### Patch Changes

- Updated dependencies [d90ae25]
    - @ue-shed/protocol@0.12.0

## 0.11.0

### Patch Changes

- Updated dependencies [1f01e74]
- Updated dependencies [a545cd5]
- Updated dependencies [580442c]
- Updated dependencies [67a611c]
    - @ue-shed/protocol@0.11.0

## 0.10.0

No direct behavioral change. Align with the UE Shed 0.10.0 suite and exact internal dependency pins.

### Patch Changes

- Updated dependencies [8e83f1a]
- Updated dependencies [5fd5bc7]
    - @ue-shed/protocol@0.10.0

## 0.9.3

No direct behavioral change. Align with the UE Shed 0.9.3 suite and exact internal dependency pins.

### Patch Changes

- @ue-shed/protocol@0.9.3

## 0.9.2

### Patch Changes

- @ue-shed/protocol@0.9.2

## 0.9.1

### Patch Changes

- Updated dependencies [ce281fb]
- Updated dependencies [ce281fb]
    - @ue-shed/protocol@0.9.1

## 0.9.0

### Minor Changes

- 4191d85: Add headless saved Blueprint graph indexing, navigation, bounded search, reference layout and display
  metadata. Keep the Solid viewer in Workbench and have it consume the public helpers, including search
  across saved nodes and pins. Preserve ambiguous identities, opaque evidence and absent saved values.

### Patch Changes

- Updated dependencies [a3b58fd]
- Updated dependencies [f69d878]
- Updated dependencies [b8c7623]
- Updated dependencies [679d972]
- Updated dependencies [e5c5811]
- Updated dependencies [3d4c6b1]
    - @ue-shed/protocol@0.9.0
