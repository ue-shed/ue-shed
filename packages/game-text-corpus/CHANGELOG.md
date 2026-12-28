# @ue-shed/game-text-corpus

## 0.37.0

### Patch Changes

- Updated dependencies [225dede]
- Updated dependencies [bd9b8a5]
- Updated dependencies [3a854dc]
- Updated dependencies [0f044a3]
- Updated dependencies [0f044a3]
- Updated dependencies [7841831]
    - @ue-shed/unreal-assets@0.37.0
    - @ue-shed/protocol@0.37.0
    - @ue-shed/localization@0.37.0
    - @ue-shed/game-text@0.37.0

## 0.36.0

### Patch Changes

- Updated dependencies [f6f46c8]
    - @ue-shed/protocol@0.36.0
    - @ue-shed/unreal-assets@0.36.0
    - @ue-shed/game-text@0.36.0
    - @ue-shed/localization@0.36.0

## 0.35.3

### Patch Changes

- Updated dependencies [fb7b076]
    - @ue-shed/protocol@0.35.3
    - @ue-shed/localization@0.35.3
    - @ue-shed/game-text@0.35.3
    - @ue-shed/unreal-assets@0.35.3

## 0.35.2

### Patch Changes

- @ue-shed/game-text@0.35.2
    - @ue-shed/localization@0.35.2
    - @ue-shed/protocol@0.35.2
    - @ue-shed/unreal-assets@0.35.2

## 0.35.1

### Patch Changes

- @ue-shed/game-text@0.35.1
    - @ue-shed/localization@0.35.1
    - @ue-shed/protocol@0.35.1
    - @ue-shed/unreal-assets@0.35.1

## 0.35.0

### Patch Changes

- Updated dependencies [bc28f99]
- Updated dependencies [ad5deaa]
- Updated dependencies [bc28f99]
    - @ue-shed/protocol@0.35.0
    - @ue-shed/game-text@0.35.0
    - @ue-shed/localization@0.35.0
    - @ue-shed/unreal-assets@0.35.0

## 0.34.1

### Patch Changes

- @ue-shed/game-text@0.34.1
    - @ue-shed/localization@0.34.1
    - @ue-shed/protocol@0.34.1
    - @ue-shed/unreal-assets@0.34.1

## 0.34.0

### Patch Changes

- Updated dependencies [3a6c603]
    - @ue-shed/protocol@0.34.0
    - @ue-shed/game-text@0.34.0
    - @ue-shed/localization@0.34.0
    - @ue-shed/unreal-assets@0.34.0

## 0.33.1

### Patch Changes

- Updated dependencies [a8dc54a]
    - @ue-shed/unreal-assets@0.33.1
    - @ue-shed/game-text@0.33.1
    - @ue-shed/localization@0.33.1
    - @ue-shed/protocol@0.33.1

## 0.33.0

### Patch Changes

- Updated dependencies
- Updated dependencies [a52dfe7]
- Updated dependencies
- Updated dependencies [a565b73]
- Updated dependencies [acd93eb]
- Updated dependencies [f5c9c09]
    - @ue-shed/game-text@0.33.0
    - @ue-shed/protocol@0.33.0
    - @ue-shed/unreal-assets@0.33.0
    - @ue-shed/localization@0.33.0

## 0.32.0

### Patch Changes

- Updated dependencies [41e5407]
- Updated dependencies [69aed82]
- Updated dependencies [477cad9]
- Updated dependencies [7e4aa1a]
- Updated dependencies [1d5e291]
- Updated dependencies [c76ef90]
    - @ue-shed/game-text@0.32.0
    - @ue-shed/protocol@0.32.0
    - @ue-shed/unreal-assets@0.32.0
    - @ue-shed/localization@0.32.0

## 0.31.0

### Patch Changes

- Updated dependencies [ff3c278]
    - @ue-shed/protocol@0.31.0
    - @ue-shed/unreal-assets@0.31.0
    - @ue-shed/game-text@0.31.0
    - @ue-shed/localization@0.31.0

## 0.30.0

### Patch Changes

- Updated dependencies [391529c]
- Updated dependencies [e893be6]
    - @ue-shed/game-text@0.30.0
    - @ue-shed/protocol@0.30.0
    - @ue-shed/unreal-assets@0.30.0
    - @ue-shed/localization@0.30.0

## 0.29.0

### Patch Changes

- Updated dependencies [8766a46]
- Updated dependencies [4e0936f]
    - @ue-shed/game-text@0.29.0
    - @ue-shed/protocol@0.29.0
    - @ue-shed/unreal-assets@0.29.0
    - @ue-shed/localization@0.29.0

## 0.28.0

### Patch Changes

- Updated dependencies [618560b]
    - @ue-shed/game-text@0.28.0
    - @ue-shed/protocol@0.28.0
    - @ue-shed/localization@0.28.0
    - @ue-shed/unreal-assets@0.28.0

## 0.27.1

### Patch Changes

- Updated dependencies [95906cd]
    - @ue-shed/game-text@0.27.1
    - @ue-shed/protocol@0.27.1
    - @ue-shed/unreal-assets@0.27.1
    - @ue-shed/localization@0.27.1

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
- Updated dependencies [8999b38]
    - @ue-shed/game-text@0.27.0
    - @ue-shed/protocol@0.27.0
    - @ue-shed/localization@0.27.0
    - @ue-shed/unreal-assets@0.27.0

## 0.26.0

### Patch Changes

- Updated dependencies [0eae338]
- Updated dependencies [279d7eb]
- Updated dependencies [0dff7b5]
- Updated dependencies [0dff7b5]
    - @ue-shed/game-text@0.26.0
    - @ue-shed/unreal-assets@0.26.0
    - @ue-shed/localization@0.26.0
    - @ue-shed/protocol@0.26.0

## 0.25.0

### Patch Changes

- Updated dependencies [34a3295]
    - @ue-shed/game-text@0.25.0
    - @ue-shed/unreal-assets@0.25.0
    - @ue-shed/localization@0.25.0
    - @ue-shed/protocol@0.25.0

## 0.24.0

### Patch Changes

- Updated dependencies [177d71e]
- Updated dependencies [9a896fc]
- Updated dependencies [f6f6bd1]
- Updated dependencies
    - @ue-shed/protocol@0.24.0
    - @ue-shed/unreal-assets@0.24.0
    - @ue-shed/game-text@0.24.0
    - @ue-shed/localization@0.24.0

## 0.23.0

### Patch Changes

- Updated dependencies [7a756bb]
- Updated dependencies [87d6e83]
- Updated dependencies [a91f56c]
- Updated dependencies [354c9e9]
- Updated dependencies [ed1feff]
- Updated dependencies [ed1feff]
- Updated dependencies [742a808]
- Updated dependencies [430728c]
    - @ue-shed/unreal-assets@0.23.0
    - @ue-shed/game-text@0.23.0
    - @ue-shed/localization@0.23.0
    - @ue-shed/protocol@0.23.0

## 0.22.0

### Minor Changes

- 74c1cd0: New package: `compareGameTextCorpus` checks a host's Game Text index against a generated corpus's
  planted answers. It runs on the host's `GameTextIndexRefresh`, or on UE Shed's own from
  `gameTextCorpusIndexLayer`, and returns every disagreement with its triage against the known
  defects. The package also exports the corpus plan's decoder, the answer format and the
  localization files a plan writes.

### Patch Changes

- Updated dependencies [1f38a2e]
- Updated dependencies [f682dbc]
- Updated dependencies [1d62dd0]
- Updated dependencies [150caea]
- Updated dependencies [05c1ba5]
- Updated dependencies [704c68b]
- Updated dependencies [1b811c4]
- Updated dependencies [5f6f15f]
- Updated dependencies [91c03c9]
- Updated dependencies
- Updated dependencies [07fd9e8]
    - @ue-shed/game-text@0.22.0
    - @ue-shed/protocol@0.22.0
    - @ue-shed/unreal-assets@0.22.0
    - @ue-shed/localization@0.22.0
