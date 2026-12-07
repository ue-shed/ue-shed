# Docs

Start here when choosing what to read. Prefer the highest-authority document that answers the
question; do not treat ideas or research as product contracts.

## Read order for agents and contributors

1. [Vision and architecture](vision-and-architecture.md) — product boundary, sequencing, open-source
   gates.
2. [Engineering index](engineering/README.md) — how to design and implement packages. Load only the
   focused guides relevant to the work; read
   [agent adoption](engineering/agent-adoption.md) when touching a maintained workflow, CLI,
   extension, trusted host, or Unreal integration.
3. The focused [product](products/) contract for the domain you are changing.
4. [Showcase](showcase.md) when running or documenting demos.

Implementation plans live outside this tree in [`plans/`](../plans/README.md). Mark plan status
there; do not invent a second status source in docs.

## Map

For user walkthroughs, see the website's `/docs` section. Contributors maintaining its screenshots
should follow [Website and illustrated guides](engineering/website.md).

| Path                                                     | Authority                   | Use it for                                                                                  |
| -------------------------------------------------------- | --------------------------- | ------------------------------------------------------------------------------------------- |
| [vision-and-architecture.md](vision-and-architecture.md) | Canonical intent            | Boundaries, sequencing, suite shape                                                         |
| [engineering/](engineering/README.md)                    | Canonical engineering       | Effect, schemas, UI, tests, observability, agent adoption                                   |
| [products/](products/)                                   | Canonical product contracts | Shipped promises and acceptance for a domain                                                |
| [showcase.md](showcase.md)                               | Canonical demos             | Fresh-clone walkthroughs and live setup                                                     |
| [releases/](releases/0.13.0.md)                          | Release notes               | User-facing changes and compatibility notes                                                 |
| [decisions/](decisions/)                                 | Accepted ADRs               | Settled design choices                                                                      |
| [ideas/](ideas/README.md)                                | Vision / brainstorm         | Directions not yet product contracts                                                        |
| [research/](research/)                                   | Dated investigation         | Historical notes; not living authority                                                      |
| [`plans/`](../plans/README.md)                           | Executable work             | Active implementation plans; completed plans under [`archive/`](../plans/archive/README.md) |

## Products

- [Saved Blueprint graph tools](../packages/blueprints/README.md) — public navigation, search,
  reference layout and saved display metadata; the [Blueprint Graphs extension](../extensions/blueprint-graphs/README.md)
  owns the host-neutral viewer.

- [Sequencer extension](../extensions/sequencer/README.md) — shared saved Level Sequence timeline,
  channel evidence and section inspector, available at `/sequencer` and in Workbench.

- [Asset Inspector extension](../extensions/asset-inspector/README.md) — host-neutral, read-only
  saved-package summaries, specialized asset panels, and typed property trees; available on the
  public website at `/inspect`.

- [Shared world preparation](products/world-preparation.md) — actor context, selective and spatial
  editor loading, scoped ownership, readiness evidence and capture composition.

- [Scene overrides](products/scene-overrides.md) — non-destructive Runtime and Editor scene
  overrides (show flags, post-process, view-local visibility, scalability, CVars, world rendering,
  and explicit flushes) for visual captures and performance testing.

- [Shared camera rendering](products/camera-rendering.md) — public editor-world rendering lifecycle,
  backend policies, compatibility and downstream adoption.

- [Composable map tile sources](products/map-tile-sources.md) — caller-selected source footprints,
  dimension/memory limits, lossless crops and optional parent derivation.

- [Camera arrangement authoring](products/camera-authoring.md) — actor-scoped drafts, optional native
  editing, Unreal RC synchronization, and recoverable approval.

| Document                                                  | Domain                                                  |
| --------------------------------------------------------- | ------------------------------------------------------- |
| [data-authoring.md](products/data-authoring.md)           | DataTable authoring product                             |
| [unreal-automation.md](products/unreal-automation.md)     | Live defaults, actor references, input, and CSV capture |
| [hosting-grill.md](products/hosting-grill.md)             | Hosting / authoring grill contract                      |
| [hosting-conformance.md](products/hosting-conformance.md) | Hosting conformance gates                               |
| [map-review.md](products/map-review.md)                   | Map Review product                                      |
| [map-capture.md](products/map-capture.md)                 | Orthographic map tile pyramids                          |
| [map-history.md](products/map-history.md)                 | Perforce-backed saved map history                       |
| [config-explorer.md](products/config-explorer.md)         | Saved Unreal config provenance                          |
| [game-text.md](products/game-text.md)                     | Saved text corpus, quality review and localization      |
| [input-atlas.md](products/input-atlas.md)                 | Enhanced Input scan, conflicts, usage and platforms     |
| [scenario-studio.md](products/scenario-studio.md)         | Live PIE scenario execution                             |
| [project-custodian.md](products/project-custodian.md)     | Reclaimable Unreal workspace storage                    |
| [niagara-preview.md](products/niagara-preview.md)         | Portable Niagara preview evidence                       |

## Decisions

| ADR                                                                          | Title                                           |
| ---------------------------------------------------------------------------- | ----------------------------------------------- |
| [0001](decisions/0001-authoring-first-proving-slice.md)                      | Authoring-first proving slice                   |
| [0002](decisions/0002-derive-authoring-contract-and-drafts.md)               | Derive authoring contract and drafts            |
| [0003](decisions/0003-demand-driven-local-camera-frames.md)                  | Demand-driven local camera frames               |
| [0004](decisions/0004-own-the-uasset-parser.md)                              | Own the UAsset parser                           |
| [0005](decisions/0005-gate-peculiar-sheets-and-defer-custom-authoring-ui.md) | Gate Peculiar Sheets; defer custom authoring UI |
| [0006](decisions/0006-bounded-observatory-transform-stream.md)               | Bounded Observatory transform stream            |
| [0007](decisions/0007-separate-uasset-inspection-and-io.md)                  | Separate UAsset parsing, inspection, and IO     |
| [0008](decisions/0008-editor-world-camera-preview-stream.md)                 | Stream Map Review from the editor world         |
| [0009](decisions/0009-localization-change-sets-and-review-state.md)          | Localization change sets and review state       |
| [0010](decisions/0010-game-text-performance-policy.md)                       | Bounded Game Text preparation and query caching |
| [0011](decisions/0011-game-text-actions.md)                                  | Game Text actions run in Unreal (proposed)      |

## Research

- [Game Text scan work (2026-11-02)](research/game-text-scan-work-2026-11-02.md) —
  streaming controls, retained allocation/query preparation changes, unchanged-output evidence and
  alternating Windows full-scan measurements.

- [Game Text publication and query preparation (2026-11-01)](research/game-text-publication-2026-11-01.md) —
  alternating Windows full-scan measurements, unchanged full exports, bounded parallel preparation,
  and rejected dictionary/cache/WAL designs.

- [UAsset parser speed on ARM64 (2026-10-31)](research/uasset-parser-speed-arm64-2026-10-31.md) —
  local machine baseline, profile-guided experiments, unchanged-output evidence and verification.
  The [source follow-up](research/uasset-parser-speed-followup-2026-10-31.md) records final-configuration
  ablations and additional scalar decoding trials.
  The [source and layout investigation](research/uasset-parser-speed-source-design-2026-11-01.md)
  records the next source checkpoint and its retained and rejected experiments.

- [Architecture and API catalog (2026-10-21)](research/architecture-api-catalog-2026-10-21.md) —
  per-package findings for downstream hosts: Workbench- and CLI-only capabilities, unexported
  internals, hard-coded policy, test layers and entry points, with a ranked top 15.

- [Effect audit and native index rollout (2026-10-18)](research/effect-audit-native-rollout-2026-10-18.md) —
  production integration, error/API migration, repeated host measurements and acceptance evidence.

- [Blueprint text diagrams and Pele (2026-10-17)](research/blueprint-diagrams-2026-10-17.md) —
  saved-graph fidelity, dedicated/flowchart port extensions, performance/layout comparisons and
  UE 5.7/5.8 evidence.

- [p4client-ts 0.13 adoption (2026-10-14)](research/p4client-ts-0.13-consumer-trial-2026-10-14.md) —
  Map History's native Effect adapter, upstream feedback and its resolution, and real-server checks.
- [Map screenshot pipeline revisited (2026-10-13)](research/map-capture-screenshot-pipeline-2026-10-13.md) —
  UE 5.7/5.8 internals, adopter timings, warmup and master/block benchmarks, and derived-pyramid costs.
- [Game Text pipeline performance (2026-10-13)](research/game-text-pipeline-performance-2026-10-13.md) —
  consolidated Rust/TypeScript, cold-index and 150 MiB cache experiments, raw timing samples,
  retained/rejected decisions and verification. The accepted policy is [ADR 0010](decisions/0010-game-text-performance-policy.md).

- [UAsset source-derived parser model](../crates/uasset-source-gen/README.md) — source-derived class
  metadata, composable native serialization layouts, and Unreal-backed parser conformance.

- [Unreal code text](../crates/unreal-code/README.md) — the `GatherTextFromSource` port: two-tier
  scan, wrapper prepass, String Tables, engine lines, and conformance with 4.27, 5.7 and 5.8 gathers.

- [Source-model parser optimization (2026-09-19)](research/uasset-source-model-performance-2026-09-19.md) —
  allocation reductions, before/after timings and memory, and unchanged fixture output.

- [UE Shed core parser swap (2026-09-19)](research/uasset-core-swap-2026-09-19.md) — replacement native
  and WASM parsers against current main's consumers, required contract updates, and integration tests.

- [World Partition: data, APIs, and preparation (2026-09-10)](research/world-partition-2026-09-10.md) —
  saved descriptor evidence, editor/runtime loading differences, current capture gaps, and a shared
  scoped preparation service.

- [32×32 moving-camera scale test (2026-09-07)](research/map-capture-grid32-2026-09-07.md) — 1,024
  captured tiles, a 16K assembly, and a six-level viewer pyramid over expanded world bounds.

- [Moving the lit camera: tile seams (2026-09-07)](research/map-capture-moving-camera-2026-09-07.md) —
  2×2 and 4×4 viewport-camera captures recover detail; render differences and seam visibility are distinct.

- [Plugin-only map capture freeze (2026-09-07)](research/map-capture-freeze-2026-09-07.md) — verified
  material clocks and tick restoration; persistent tiled lighting differences.

- [Showcase-first project review (2026-09-06)](research/project-review-2026-09-06.md) —
  first-run and refresh reproductions, UI/runtime observations, architecture, and prioritized improvements.

- [Fresh Catalog scan optimization (2026-09-06)](research/fresh-scan-2026-09-06.md) —
  current-pipeline profiling, batched observations, staging/posting construction, and rejected parser checkpoint.

- [Full project flow performance (2026-09-06)](research/full-flow-2026-09-06.md) —
  scan/refresh/query experiments, headless counts, parser replay, actual Electron startup, and parity.

- [Project Index query transport (2026-09-06)](research/query-transport-2026-09-06.md) —
  dictionary pages, immutable validated results, transport bytes, and separate stage measurements.

- [Map Capture quality audit (2026-09-06)](research/map-capture-quality-2026-09-06.md) — renderer
  comparisons, exposure and temporal-state failures, viewport correctness fixes, and alternatives.

- [Parallel project discovery (2026-09-05)](research/discovery-2026-09-05.md) —
  demand-driven worker startup, fresh/warm timings, query profiling, and Linux oracle checks.

- [Header pipeline speed pass (2026-09-05)](research/header-pipeline-2026-09-05.md) —
  parser replay, parallel signature validation, and three-size scan measurements.

- [Binary Catalog hardening and production selection (2026-09-05)](research/custom-catalog-hardening-2026-09-05.md) —
  final before/after timings, recovery, SQLite oracle, platform artifacts, and CI separation.

- [Custom binary Catalog prototype (2026-09-05)](research/custom-catalog-prototype-2026-09-05.md) —
  SQLite-oracle tests, three-size timings, indexed queries, and refresh regressions.

- [32×32 moving-camera scale test (2026-09-07)](research/map-capture-grid32-2026-09-07.md) — 1,024
  captured tiles, a 16K assembly, and a six-level viewer pyramid over expanded world bounds.

- [Moving the lit camera: tile seams (2026-09-07)](research/map-capture-moving-camera-2026-09-07.md) —
  2×2 and 4×4 viewport-camera captures recover detail; render differences and seam visibility are distinct.

- [Plugin-only map capture freeze (2026-09-07)](research/map-capture-freeze-2026-09-07.md) — verified
  material clocks and tick restoration; persistent tiled lighting differences.

- [Map Capture quality audit (2026-09-06)](research/map-capture-quality-2026-09-06.md) — renderer
  comparisons, exposure and temporal-state failures, viewport correctness fixes, and alternatives.

- [Canonical SQLite and incremental snapshots (2026-09-05)](research/sqlite-canonical-2026-09-05.md) —
  production migration, three-size before/after timings, lifecycle validation, and cache repair.

- [Rust core speed pass 2 and actual-project SQLite comparison (2026-09-05)](research/rust-core-speed-round2-2026-09-05.md) —
  discovery, protocol validation, and real Catalog comparisons across three project sizes.
- [Rust core review and SQLite reassessment (2026-09-05)](research/rust-core-review-2026-09-05.md) —
  baseline, implemented fixes, native storage comparisons, and CI tradeoffs.

| Note                                                                                                | Topic                              |
| --------------------------------------------------------------------------------------------------- | ---------------------------------- |
| [uasset-parser-roadmap.md](research/uasset-parser-roadmap.md)                                       | Parser expansion roadmap           |
| [hosting-ue57-boundary.md](research/hosting-ue57-boundary.md)                                       | UE 5.7 hosting boundary notes      |
| [map-capture-performance-2026-08-13.md](research/map-capture-performance-2026-08-13.md)             | Map Capture performance experiment |
| [anti-slop-audit-2026-08-18.md](research/anti-slop-audit-2026-08-18.md)                             | Anti-slop code-quality audit       |
| [map-review-detected-occluder-feasibility.md](research/map-review-detected-occluder-feasibility.md) | Automatic Clear intervention       |
