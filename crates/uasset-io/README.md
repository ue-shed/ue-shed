# `uasset-io`

Filesystem and process-facing execution for saved Unreal packages. This crate owns project
discovery, bounded file reads, cache/signature work, concurrency, protocol framing, and the
native `uasset` executable boundary. It delegates package meaning to `uasset-parser` and portable
projections to `uasset-inspection`.

The Project Index uses an immutable binary Catalog with no database engine in the default build.
Native IO requires Rust 1.89. `cargo test -p uasset-io` diffs the binary Catalog against the
in-memory reference Catalog on every page. See
[the storage guide](../../docs/engineering/binary-project-index.md) for persistence, recovery, and limits.

The `uasset protocol` command accepts one bounded JSON request on stdin and emits validated
newline-delimited events on stdout. The contract and shared fixtures live in
`packages/protocol/contracts/uasset-io/v1/`. Human commands remain diagnostic compatibility
commands; the public TypeScript reader uses the protocol mode.

`uasset protocol-session` accepts one bounded request per input line and completes each response
before reading the next. It supports inspection, authoring, leading-bytes header reads, and
Project Index queries so a scoped client can amortize process startup without allowing unbounded
concurrent decode work. Batched scans continue to use the one-request `protocol` command.

Protocol v1.28 `extract_assets` and the `extract_texture` projection read a package through
`scanner::open_and_parse_header` and then only up to the end of the last export they decode
(`project_io::project_selected_exports`), so a texture's pixel data, saved after its exports, is
never read. Both stream one package at a time. `extract_assets` decodes only the exports of the
requested classes, through `uasset_inspection::saved_inspection::inspect_package_exports_with_checkpoint`.

Protocol v1.24 `package_header` reads one package's header from a file of its leading bytes and
the declared size of the whole package. `scanner::read_leading_package_header` reads the summary
window and then the header, never export data. It hands those bytes to the portable
`uasset_inspection::package_header::parse_leading_header`, which checks export spans against the
declared size. The result goes through the same projection a header-depth scan uses
(`scan_header_entry`), so both give the same header for the same package. Scans and other reads
of files on disk still measure the file's length, and their checks are unchanged.

Every protocol operation runs through the typed Rust executor: inspection, authoring, header/full
scans, filters, cache, inventory, text/texture extraction, and saved-world inspection. The
protocol adapter serializes typed result frames directly at the stdout boundary, without an
intermediate dynamic JSON tree. Typed inspection projects from the parser's decoded model directly
into the protocol model instead of constructing and recursively adapting the separate generic
inspection DTO. Human commands are thin diagnostic adapters over the same executors.

```sh
cargo test -p uasset-io
cargo run -p uasset-io -- protocol < request.json
```

`uasset animation <asset.uasset|-> --format json` emits schema-1 animation summaries from the
portable inspection library. Exit 0 means complete saved evidence; exit 6 means partial coverage.
This diagnostic CLI command accepts bounded file/stdin bytes. It does not add a protocol operation.

`uasset mesh-components <package|dir>... [--mesh-vertices <mesh>=<lod0>[,<lod1>...]]` emits schema-1
static mesh component summaries: saved per-instance transform counts, custom data values and
cluster nodes for instanced and hierarchical components, and per-LOD override vertex colour and
painted vertex counts with findings from the editor's colour rules. The mesh's vertex counts aren't
in the component's package; pass them to check colours against the mesh. A component that keeps
its archetype's instances reports no count and a coverage gap. Exit 0 is complete, 6 partial.

`uasset morph-targets <package|dir>... [--position-tolerance <value>]` emits schema-1 morph target
summaries: per LOD the saved delta count, base mesh vertex count, sections, the generated-by-engine
flag and source file, and the source vertices whose position or tangent the UE 5.7/5.8 morph delta
codec clamps, or whose delta it drops as zero. The precision comes from the LOD's
`MorphTargetPositionErrorTolerance` when the base skeletal mesh is in the same package; otherwise
from `--position-tolerance` (default 20, the engine's default). UE 4.27's half-float rule isn't
applied.

`uasset body-setups <package|dir>... [--default-shape-complexity <flag>]` emits schema-1 collision
summaries for each stock body setup: box, sphere, capsule, convex and tapered capsule shapes with
their mass and collision settings, the level set count, the trace flag, double-sided geometry and
the default body's profile, collision and object type. Unsaved settings report the class defaults.
`CTF_UseDefault` resolves only when the project's `DefaultShapeComplexity` is passed, and a named
profile's collision comes from the project's profile table when the body loads.

`uasset curves <package|dir>... [--at <time>[,<time>...]]` emits schema-1 samples for each saved
`FRichCurve` property (float, vector and colour curves among them): its key count, default value,
extrapolation and `[time, value]` pairs from a port of UE 5.7/5.8 `FRichCurve::Eval`, at the given
times or at each curve's key times. Weighted, linear, constant and extrapolated samples match the
editor bit for bit; unweighted cubic segments can differ in the last bits, as the 5.7 and 5.8
editors do from each other.

These four audits share one input model. A path is a package file, a directory or a `/Game/...`
package path resolved like `uasset query`'s. One package file writes that package's document,
unchanged. Several paths or a directory write one batch document, `{ schema_version: 1, status,
files_scanned, files_matched, total_hits, packages, errors }`: `packages` holds, in path order,
each package document with results or diagnostics, `total_hits` counts their results, and
`errors` (left out when empty) lists each file that couldn't be read as `{ path, code, message }`.
The batch is `partial` (exit 6) when a package is partial or a file failed. `--ext` (default
`.uasset,.umap`) picks the files listed in directories and `--concurrency`/`-j` sizes the worker
pool. Each file's header picks the exports the audit decodes: body setups, static mesh components
(directly or through saved Blueprint-generated classes), morph targets with their package's
skeletal meshes, and for curves every export only when the name map holds `RichCurve`, which
every saved `FRichCurve` tag names. A file with none is never read past its header, and a
matching one is read only through the end of its last selected export, never its bulk-data tail.
Diagnostics therefore cover the selected exports only.

DataTable authoring and typed inspection now delegate to `uasset-inspection::authoring` and
`uasset-inspection::saved_inspection`. `protocol_result` re-exports their existing wire models.
IO owns file reads, cancellation tokens and failure mapping; portable projection calls receive
small checkpoint closures. No NDJSON or TypeScript protocol schema changed. Native fixture tests
compare the portable snapshot's JSON structurally with the file-reading authoring wrapper.

Text, texture and saved-world wire models and their pure conversions now belong to
`uasset-inspection::text_wire`, `texture_wire` and `saved_world_wire`. These modules sit beside the
portable evidence projections because they preserve the native protocol's serde contract without
changing the evidence models serialized by WASM. `protocol_result` re-exports all moved types,
including the saved-world contract, authority, diagnostics and summary family.

`direct_executor/project_io` retains the text/texture event builders and package/status envelopes,
scanning, filters, header-cache adaptation, roots, limits, signatures, manifests, saved-world
filesystem enumeration and progress. These operations frame or describe native IO.
Projection diagnostics, error vocabulary and failure mapping remain here because they report
native execution failures; the WASM adapter does not need these mappings.

Protocol v1.8 adds the opt-in `extract_text_packages` operation. It returns one
`text_package_record` per decoded package, preserving every occurrence field while aggregating
coverage gaps into four reason counts and at most three samples. The first sample survives;
later unsupported-history samples replace non-history samples in slots two and three. Decode
diagnostics become `decodeErrors`, the count the corpus uses. The text summary and outer scan
diagnostics retain their existing meaning. Aggregation happens while projecting exports, before
creating protocol frames; millions of gap frames are never retained in this mode.
Encoded package-text frames are capped at 64 MiB during serialization; overflow is a typed
`resource_limit` terminal failure, with no partial JSON frame written.

The reader still owns the package read and projection; Game Text owns normalization and the
shared string/column store. The existing `extract_text` operation and human text projection
remain compatible. A host opts in by requesting minor 8 and the new operation; an older worker
rejects the unknown operation before acceptance. No fallback silently changes the requested
result shape. Candidate and signature-aware shared-store refresh remain separate work.

The remaining adapter audit found:

- `project_index_io::to_protocol_*` and dictionary-page encoding adapt Catalog query/refresh results,
  so they remain with the filesystem-backed index and its protocol seam.
- `direct_executor::summary_diagnostics` adapts scan diagnostics, so it remains with scan framing.
- The `protocol_adapter` event/contract helpers remain process framing. Its test-only generic
  inspection adapter remains an independent oracle for typed-inspection parity.
- `legacy` retains CLI argument, human-text and JSON event presentation; it defines command output
  framing rather than portable saved-asset meaning.
- Blueprint and Level Sequence executors already return portable projection models directly;
  their reads, cancellation and diagnostic handling remain IO.
