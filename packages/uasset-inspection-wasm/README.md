# `@ue-shed/uasset-inspection-wasm`

Portable WebAssembly inspection for classic, uncooked, versioned Unreal package bytes. The package
accepts a `Uint8Array` and a display path; it does not discover files, read project roots, run
processes, maintain caches, or write assets.

The first public contract is deliberately small:

- generic inspection returns schema 8;
- `extractAuthoringTable` returns a schema-1 `ok` / `partial` / `error` envelope containing
  the native authoring contract 2.1 snapshot for a DataTable or Composite DataTable;
- `extractText`, `extractTextures`, `extractLevelSequences`, `extractBlueprints`, and `extractAnimations` return compact
  schema-1 envelopes;
  LevelSequence records use schema 6 and include saved scalar/transform and discrete channels, nested-sequence and cinematic-shot semantics plus
  a recursive inventory of every decoded object, soft-object, and DataTable-row reference in the
  package;
- malformed, unsupported, partial, and resource-limited packages are represented as typed result
  values;
- cooked, unversioned, IoStore/Zen, swapped-endian, and native bulk-data decoding remain outside
  the parser boundary.

Level Sequence reference inventory walks structs, arrays, sets, and map keys and values. Every
reference records its owning object/class, precise property path, target, kind, and whether the
target is internal to the package or external. `reference_coverage_gaps` identifies raw property
values, native object tails, or unresolved package indices that could conceal or prevent resolving
a reference; an empty list means the inventory is complete for the saved package's decoded property
surface. It does not recursively load referenced packages or evaluate Sequencer bindings.

Scalar float/double and 3D transform sections expose `numeric_channels`: section-local frame keys,
values, interpolation/tangent modes, weighted tangents, nullable defaults, extrapolation, channel tick
resolution, and ShowCurve. Indexed paths such as `Translation[0]` preserve axis identity. `enabled`
is true for scalar channels, or the saved transform mask bit (null when unavailable). Missing channels and unsupported
sections remain explicit coverage gaps; no editor defaults or evaluated world transforms are invented.
Schema 5 also adds `discrete_channels` for bool, integer, byte/enum and visibility sections. Typed
keys, saved default values/presence flags, extrapolation names, integer interpolation and external
inversion flags, and enum references retain serialized evidence. Null flags/defaults mean absent or
undecodable properties; null key arrays differ from explicitly saved empty arrays. No effective
constructor/CDO defaults are inferred. Consumers upgrading from schema 4 must accept the new
`discrete` track kind and required `discrete_channels` array. Upgrade native/WASM and consumers together.
The language-neutral record schema is published at
`@ue-shed/uasset-inspection-wasm/contracts/level-sequence.v6.schema.json`.

Schema 6 adds required `settings`, `camera_cut` and `value_channels` section fields. Section settings
retain saved rows, priority, active/locked flags, frame pre/post-roll, and reflected blend/easing
properties. The separate camera-cut track joins cuts with binding GUIDs, sequence IDs and resolve
parent indices. Bindings distinguish possessables and spawnables, retaining parent GUIDs and saved
template identity/class. String and object-path channels preserve Unicode/empty strings, defaults,
local frame keys, and soft/hard references. A null object key differs from an omitted default or key
array. Upgrade native/WASM producers and schema-6 consumers together; schemas 4 and 5 remain published.

Blueprint records now use schema 2 and include a required `definition`: saved parent class, nullable
variable declarations, the proven saved class default object, and construction component inventory.
Declarations retain names/GUIDs, full pin types (including map terminals), categories, decimal 64-bit
flags, declaration default text and reflected metadata. Saved CDO/template properties are separate
from declaration defaults. Components retain ordered roots/children, classes, templates, sockets and
native/inherited parent identity. Omitted values remain null; dependencies and effective inherited
or constructor defaults are not inferred. Undecoded template native bytes produce explicit definition
gaps while decoded topology and tagged properties remain usable. The record contract is published as
`contracts/blueprint.v2.schema.json`.

`extractAnimations` joins AnimSequence exports to their saved AnimationSequencerDataModel and FK
Control Rig section. Schema-1 records include duration, frame rate/count, rate scale, looping,
skeleton references, bone tracks, float-curve names/key counts, absolute notify timing, and
root-motion settings. Absent saved properties stay null with coverage gaps; unknown data models
and unsupported notify timing make the summary partial. It does not load dependencies or evaluate
poses. The record contract is published as `contracts/animation.v1.schema.json`. The same method
is available on Node/browser runtimes and their convenience exports; native CLI parity is checked
with `uasset animation <path> --format json`.

Generic inspection also decodes InstancedPropertyBag descriptors and bounded values through the
existing `native_struct` representation: `CustomVersion`, `HasData`, and, for populated bags,
`Descriptors` and `Value`. Descriptors retain GUIDs, value types, references, container types and
saved metadata. UE 5.8 adds property flags and map key descriptors. Empty bags have no value field;
unknown custom versions remain explicit unsupported evidence. These values are parameters as saved,
without StateTree/PCG evaluation.

The default input and serialized-output limit is 64 MiB. A runtime created with `maxInputBytes` or
`maxOutputBytes` can raise either up to 512 MiB (`LIMIT_CEILING_BYTES`) for large `.umap` files, or
lower it. The Rust adapter also bounds package
exports and compact projection records. JavaScript rejects an oversized `Uint8Array` before
wasm-bindgen copies it into WebAssembly linear memory, and Rust stops JSON serialization when the
output cap is reached instead of first constructing an oversized string.

`extractAuthoringTable(path, bytes)` is available on initialized Node/browser runtimes and their
convenience exports. Its snapshot comes from `uasset-inspection::authoring`, the same projection
as native IO's `authoring` protocol operation. Saved rows, nested values, parent precedence,
row references, diagnostics and partial coverage preserve the native snapshot contract; schema
and fingerprints remain explicitly unavailable. External parent/reference packages are not loaded.
Non-table packages return `unsupported_capability`; other failures use the existing projection
kind vocabulary. Input/output, export and projection-item caps apply.

Experimental: a runtime created with `blood`, the compiled `blood/inspection` library, answers
`inspect`, `extractAuthoringTable`, `extractBlueprints` and `extractLevelSequences` with the Blood
parser instead and returns the same JSON, with three exceptions for damaged or hostile packages. It
sorts the diagnostics of unreadable Blueprint nodes, which Rust lists in a changing order. Of a
package with too many exports and broken tables it reports the exports, as Rust's package handle
does. And it refuses packages that would take minutes or fill the memory: those whose exports share
too many bytes, whose paths have over 1 GiB of text in all, or whose tracks list the same large
sections over and over. The library is not in this package. Build it in `blood` with
`blood build inspection --release --emit cdylib --target wasm32-unknown-unknown -o inspection.wasm`.
`createBloodRuntime({ blood })` offers only those four operations and never loads the Rust reader. The
website uses it when built with `VITE_BLOOD_URL` set to where the library is served. `compare-answers.mjs` in
`tools/benchmarks/uasset-decode` compares both.

The envelope contract is published as `contracts/authoring-table.v1.schema.json`; its snapshot
definitions are copied from the authoritative protocol authoring v2 schema without alteration.
`scripts/test-uasset-wasm.ts` validates the envelope and compares snapshots structurally with the
native protocol for every DataTable/Composite DataTable in the authoring fixture directory.

These public limits compose with the parser's own `ArchiveLimits`: declared table/container counts
are rejected before allocation, and nested property types, values, and struct fields are bounded by
the parser. The WASM adapter calls the same `Package::parse` and `decode_export` paths; it adds host
input/output, export, and projection caps rather than duplicating parser nesting or allocation
policy.

## Node

```js
import {
	createNodeRuntime,
	inspect,
	extractText,
	extractTextures,
	extractLevelSequences,
	extractBlueprints
} from "@ue-shed/uasset-inspection-wasm/node";

const runtime = createNodeRuntime();
const bytes = new Uint8Array(await readFile("Content/Fixture/Example.uasset"));
const inspection = runtime.inspect("Content/Fixture/Example.uasset", bytes);
const text = runtime.extractText("Content/Fixture/Example.uasset", bytes);
const sequences = runtime.extractLevelSequences("Content/Fixture/Example.uasset", bytes);
const blueprints = runtime.extractBlueprints("Content/Fixture/Example.uasset", bytes);

// The root Node entry exposes the same operations when a configured runtime is not needed.
const sameInspection = inspect("Content/Fixture/Example.uasset", bytes);
void extractTextures;
void extractLevelSequences;
void extractBlueprints;
void sequences;
void blueprints;
void sameInspection;
```

## Parse-once package handle

When several operations run on the same bytes, `openPackage` parses the package once and decodes
its exports lazily at most once. Every handle method returns exactly the same result as the
matching runtime method called with the same path and bytes. Call `free()` when done; it is
idempotent.

```js
const runtime = createNodeRuntime();
const bytes = new Uint8Array(await readFile("Content/Fixture/Example.uasset"));
const handle = runtime.openPackage("Content/Fixture/Example.uasset", bytes);
try {
	const inspection = handle.inspect();
	const blueprints = handle.extractBlueprints();
	void inspection;
	void blueprints;
} finally {
	handle.free();
}
```

## Browser

Use the explicit browser entry so bundlers do not select the Node loader:

```js
import { createBrowserRuntime } from "@ue-shed/uasset-inspection-wasm/browser";

const runtime = await createBrowserRuntime();
const bytes = new Uint8Array(await (await fetch("/assets/Example.uasset")).arrayBuffer());
const inspection = runtime.inspect("Example.uasset", bytes);
```

The browser entry loads its adjacent `.wasm` file using `import.meta.url`. Servers should serve
`.wasm` with `application/wasm`; the generated loader falls back to an ordinary fetch when
streaming instantiation is unavailable.

`WasmInputLimitError`, `WasmOutputLimitError`, `WasmProtocolError`, and
`WasmInitializationError` are thrown for host/runtime failures. Parser failures are returned as
`status: "error"` values with schema-specific `kind` fields, so malformed input does not require
exception-based control flow.

The npm package is MIT licensed. It is a read-only bytes-to-evidence adapter and does not publish
the private Rust crate to crates.io.

Generic UObject inspection and Blueprint saved objects expose optional `native_data` for the inherited
actor/component serialization supported by the source model. Member-parent references participate in
Sequencer reference inventory and Blueprint navigation/comparison. Class default objects use their
separate property save path, and unsupported subclass/conditional bytes remain opaque.
