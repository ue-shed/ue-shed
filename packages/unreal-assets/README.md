# `@ue-shed/unreal-assets`

The application must provide `effect@^4.0.0` as a peer dependency. Reuse one compatible
Effect installation across the application and UE Shed libraries.

The paired TypeScript/native reader caps cumulative protocol output at 10 GiB. Catalog scans
default to a 50-minute timeout; single-asset operations keep their 30-second timeout. Hosts can
configure `catalogTimeoutMs` and `timeoutMs` explicitly.

Saved Blueprint and Level Sequence review works offline through `readSavedBlueprint` and
`readSavedLevelSequence`. Both return diagnostics and an explicit `complete`/`partial` outcome.
Native review reads are limited to 64 MiB. Sequence schema 5 includes bindings, tracks, section
ranges, text/numeric keys, transform channel masks, subsequence/shot references, and coverage gaps.
Unsupported tracks remain visible as structure.

Schema 5 adds boolean, integer, byte/enum, and visibility channels under `discrete_channels`.
Each `value_type` determines its key/default value type. Frame/value pairs retain local saved times;
enum references, extrapolation names, integer interpolation flags, and external inversion flags are
saved evidence only. Nullable fields mean the property was not serialized or could not be decoded,
not an inferred constructor/CDO default. `keys: null` differs from an explicitly saved empty array.
An entirely absent channel is a `missing_channel` gap. Comparisons include these values and flags.

```ts
import { Effect } from "effect";
import { AssetReaderLive, readSavedLevelSequence } from "@ue-shed/unreal-assets";
import { compareSavedSequences } from "@ue-shed/unreal-assets/saved-review";

const changes = await Effect.runPromise(
	Effect.gen(function* () {
		const before = yield* readSavedLevelSequence({ assetPath: "before/LS_Intro.uasset" });
		const after = yield* readSavedLevelSequence({ assetPath: "after/LS_Intro.uasset" });
		return compareSavedSequences(before, after);
	}).pipe(Effect.provide(AssetReaderLive))
);
```

The browser-safe `./saved-review` entry exports `blueprintReferences`, `sequenceReferences`,
`resolveSavedReference`, `compareSavedBlueprints`, and `compareSavedSequences`, plus output schemas.
Reference resolution requires an explicit package inventory, preserves the complete object target,
and reports internal, native, resolved, ambiguous, or unavailable targets. It never guesses disk paths.
Blueprint inventories cover decoded graph, declaration, saved CDO and component-template
properties plus pin type/default references. They do not cover every package export. Workbench follows indexed Blueprint and sequence packages; other references remain
labeled as outside that inventory.

Comparisons return schema version 1 with categorized changes and before/after evidence. Blueprint
graphs/nodes use GUIDs when present, pins use saved IDs, and Sequencer tracks/sections use relative
saved object paths. Recreated objects without preserved identities appear as removals/additions.
Map/set ordering is normalized; array order is retained. Duplicate identities, partial reads, and
the 5,000-change output limit produce warnings. No-change results describe decoded saved evidence,
not runtime equivalence, effective constructor/inherited defaults, compilation, or evaluated playback.
Schema-2 Blueprint reads compare declarations, saved CDO overrides and component templates separately.
Schema-6 Sequencer reads compare shared settings, camera scopes, string/object keys and binding metadata.
These readers require native protocol minor 1.7.

```powershell
pnpm ue-shed assets blueprint 'C:/Project/Content/BP_Player.uasset'
pnpm ue-shed assets sequence 'C:/Project/Content/LS_Intro.uasset' --baseline 'C:/Baseline/LS_Intro.uasset'
```

Their JSON output contract is published at
`@ue-shed/unreal-assets/contracts/saved-review.v1.schema.json` and as the `SavedReviewOutput` runtime schema.

These read-only commands emit JSON and accept `--reader <executable>`. They require no Unreal process
or durable authoring session. Partial coverage appears in `outcome`; malformed and unsupported assets
fail with reader errors. `pnpm test:saved-review` checks public-reader/native/WASM and committed
Unreal-oracle conformance. `pnpm test:uasset-engine-matrix` regenerates and reloads both UE 5.7 and 5.8
fixtures before comparing independent loaded-API evidence.

## Consume a Project Index snapshot

A host can supply a trusted, fully downloaded `.catalog` file to initialize an empty local cache.
The host owns artifact selection and transfer. To produce the file, refresh the source workspace
and call `exportProjectIndexSnapshot(sourceRoot, outputPath, { cacheRoot: sourceCache })`.

The host supplies the local project root, snapshot path, cache directory, native reader executable
and timeout in milliseconds. This Effect seeds the cache and returns the result of checking the
local checkout.

```ts
import {
	foldProjectIndexRefresh,
	projectIndexProcessLayer,
	refreshProjectIndex,
	seedProjectIndexSnapshot
} from "@ue-shed/unreal-assets";
import { Effect, Stream } from "effect";

const initializeIndex = Effect.gen(function* () {
	yield* seedProjectIndexSnapshot(projectRoot, snapshotPath, { cacheRoot, reader: executable });
	const events = yield* Stream.runCollect(refreshProjectIndex({ projectRoot }));
	return yield* foldProjectIndexRefresh(events);
}).pipe(Effect.provide(projectIndexProcessLayer({ cacheRoot, executable, timeoutMs })));
```

Use the refresh summary's `projectId` and `generation` for local queries. Before refresh, a seeded
index describes the source checkout. A different file size or modification time causes a reread
even when the two workspaces are at the same revision. For a plugin-inclusive index, pass
`plugins: true` to both refresh targets and to the export and seed options.

If the host has no usable snapshot or already has a committed index, run the refresh alone.
Seeding preserves an existing generation unless you explicitly pass `force: true`.

### Import a snapshot

When the host knows which files differ from the snapshot's revision (source control can say which
files it changed since that revision), `importProjectIndex` seeds and refreshes in one step and
reads only those files. A workspace whose source control stamps files at sync time otherwise reads
every header again, since no timestamp matches.

```ts
import {
	exportProjectIndexSnapshot,
	foldProjectIndexRefresh,
	importProjectIndex,
	projectIndexProcessLayer
} from "@ue-shed/unreal-assets";
import { Effect, Stream } from "effect";

// On the exporting machine; `compact: true` writes a smaller file to copy.
const exported = exportProjectIndexSnapshot(sourceRoot, snapshotPath, {
	cacheRoot: sourceCache,
	compact: true,
	reader: executable
});

// On this machine. `changedPaths` is project-relative, any case or slash; `[]` if none differ.
const imported = Stream.runCollect(
	importProjectIndex({ projectRoot, snapshot: snapshotPath, changedPaths, onlyReadOnly: true })
).pipe(
	Effect.flatMap(foldProjectIndexRefresh),
	Effect.provide(projectIndexProcessLayer({ cacheRoot, executable, timeoutMs }))
);
```

A file keeps the snapshot's entry, with its local modified time, when it has the snapshot's path,
kind and size, `changedPaths` does not list it and, with `onlyReadOnly`, it is read-only; a package
keeps it only with its whole bundle. Everything else is read, plugin headers included, and the
result equals a local refresh of the same files. `changedPackages` counts the packages read. The
list can hold millions of paths: the library passes it to the worker in a temporary file it removes
itself. Pass `plugins: true` as for a refresh, and `changes: true` for the files not kept from the
snapshot.

**The host vouches for every file it leaves off `changedPaths`.** A changed file wrongly left off,
whose size did not change, keeps the exporter's entry until the file next changes and a refresh
reads it.

Nothing is published until the import commits: an import that fails or is interrupted before then
leaves the cache as it was. The result is sent after the commit, so if it is lost (a dropped worker,
or an output limit too small for it) the import may still have committed: check
`getProjectIndexStatus` before retrying. A project that already has an index fails with
`ProjectIndexAlreadyExists`; refresh it instead, or pass `force: true` to replace it with the
snapshot. The CLI equivalent is `ue-shed project-index import <project> <snapshot> --cache <dir>
--changed <file> [--read-only-only] [--force] --format json`. Needs a uasset-io v1.29 worker.

## Query the Project Index

Project Index aggregate queries return a count and its committed generation without loading all
candidate headers. `countProjectIndex({ projectId, expectedGeneration, filters })` accepts 1–16
`ProjectIndexFilter` values: `Maps`, `ExactClasses`, `ClassPrefixes`, `ClassNameSuffixes`, or
`SerializedNames`. Each filter except `Maps` requires a `values` array of 1–64 non-empty strings.
Empty filter lists are rejected. A package matching any filter counts once, even when several
filters match. The production binary Catalog reads checked snapshot postings; SQLite is used only
for explicit oracle tests.

The CLI translates repeatable selector flags into these filters. With no selector flags, it
returns zero for the committed generation without invoking the count API:

```powershell
pnpm ue-shed project-index count 'C:/Projects/Game' 'C:/Caches/Game' --exact-class '/Script/Engine.StringTable' --serialized-name 'TextProperty'
```

Run `project-index refresh` first if the catalog is absent or needs to discover disk changes.

The Project Index also holds each package's dependencies as Unreal's Asset Registry records them
(`hard`, `game`, `build`), so a host can find what an asset needs, or what uses it, without
reading headers itself. The `Dependencies` query returns the packages at `paths` and, when
`transitive`, every indexed package they reach. `Dependents` returns the indexed packages that
depend on `paths` (which may already be deleted) and, when `transitive`, their dependents; its
`classes` keep matching results without narrowing the walk. `edges` limits either walk, for
example `{ game: true }` for what the game loads. Results are `package` items whose dependencies
carry a `packagePath` when they resolve to an indexed package.
`projectIndexDependencyClosures(items, roots, follow?)` splits one transitive page into per-root
sets. These need uasset-io v1.23.

```ts
const summary =
	yield *
	foldProjectIndexRefresh(
		yield *
			Stream.runCollect(refreshProjectIndex({ projectRoot, plugins: true, changes: true }))
	);
// summary.changes: the paths whose signature changed or that were removed since the last refresh.
const page =
	yield *
	queryProjectIndex(
		ProjectIndexQuery.cases.Dependencies.make({
			projectId: summary.projectId,
			expectedGeneration: summary.generation,
			limit: 1024,
			paths: ["Content/VFX/NS_Impact.uasset"],
			transitive: true
		})
	);
```

`plugins: true` selects a separate catalog that also indexes content plugins under `Plugins/`
(its `projectId` ends in `#plugins`), so a dependency on plugin content resolves. `changes: true`
adds `summary.changes`, up to 65,536 paths or the target's `maximumChanges` (at most 1,048,576);
when there are more, `complete` is false, the lists are empty and `total` counts the changes. A
summary that kept only the first 64 diagnostics counts the rest in `omittedDiagnostics`. The walk does not apply `CoreRedirects`, mounts every content plugin whether or not the
project enables it, and does not read `AdditionalPluginDirectories`.

A host with a file watcher passes the files it saw change as `changedPaths` on a refresh target
(uasset-io v1.26). The refresh then looks only at those files and their sidecars instead of walking
the project, with the same result, and walks anyway when the paths alone could miss a change (a
directory, a `.uproject` or `.uplugin`, more than 4,096 paths). Refreshes run in a worker session of
their own, kept warm between edits, so a refresh never delays a query. A complete summary carries
`inventoryDigest`, a SHA-256 of every inventory fact: compare it with the last one you saw instead
of paging through the inventory.

The process and compatibility boundary for read-only inspection of saved Unreal asset packages. It
discovers a compatible `uasset` executable, validates its versioned CLI JSON output, and returns
normalized package evidence with explicit partial and unsupported results.

```sh
npm install --save-exact @ue-shed/unreal-assets @ue-shed/uasset
```

Node.js 22.14 or newer is required. The main entry point provides:

```ts
import {
	AssetReader,
	AssetReaderLive,
	discoverSavedAssets,
	readSavedAsset,
	readSavedBlueprint,
	readSavedLevelSequence,
	readSavedWorld,
	readSavedTable,
	scanSavedProject
} from "@ue-shed/unreal-assets";
```

## Saved translator notes

`extractProjectTextPackages(options)` is an opt-in stream for paired `uasset-io` v1.8 workers.
It emits one `text_package_record` per decoded package and a `text_summary`. Records retain
source, identity, location, notes and edit capability for every occurrence, plus status,
decode-error count, all gap counts by reason, and at most three gap samples. An explicit empty
`paths` list starts no process. Older workers reject the operation; callers can keep using
`extractProjectText` until they migrate. The existing TextCorpusService, localization/CLI and
Workbench workflows, scale replay, and diagnostic native text command still use the legacy
event stream. No consumer has been switched to persistent package columns yet.
The method is optional on custom `AssetReaderApi` implementations, preserving existing service
implementations; the public accessor returns a typed `unsupported_capability` error when absent.

Keyed FText (`history: "base"`) and StringTable entries saved by UE 5.8 retain translator
notes as `dev_notes` in `readSavedAsset` inspection output. Empty notes stay `""`.
The parser reads this field only at FortniteMain custom version 260 or later, when
`FILTER_EDITOR_ONLY` is absent. Older packages retain their existing layout.

`readSavedTable` remains the shared source-value authoring snapshot: its text cells contain
`{ kind: "text", value }`. Use `readSavedAsset` for namespace, key, and translator notes, or
compact text extraction (`occurrence.dev_notes`). Game Text exposes those notes on each
`TextOccurrence.devNotes`, keeping different notes for different occurrences of the same key.

## Reading one saved Blueprint graph

`readSavedBlueprint` opens one uncooked `.uasset` in the supported UE 5.7 saved-revision window and
returns a schema-1 saved-graph projection together with the protocol outcome and diagnostics. The
projection includes graph and node identity, saved node positions, pin types and defaults, pin
hierarchy, canonical links, arbitrary tagged node properties, and explicit coverage gaps. Graph and
node discovery follows saved membership rather than an engine class allowlist, so engine, plugin,
and project subclasses share the same topology path. It neither starts Unreal nor compiles the
Blueprint.

```ts
const { blueprint, diagnostics, outcome } = yield * readSavedBlueprint({ assetPath });
const eventGraph = blueprint.graphs.find((graph) => graph.name === "EventGraph");
```

The operation is intentionally read-only and targets UE4 522 packages from UE 4.27 and UE5 saved
revisions 1000–1018. Older saves require the source-verified Framework/Release custom-version
framing; pin source-index and precision fields follow their independent custom-version gates.
Cooked/editor-filtered packages, Control Rig's separate RigVM model, referenced-package loading,
bytecode reconstruction, and package mutation are outside this boundary. A non-empty
`coverage_gaps` array means the topology remains useful but a reference,
native property payload, or node-subclass tail was not fully projected.

## Reading the exports of chosen classes

`extractProjectAssets({ projectRoot, classes })` streams each package's exports of `classes` as a
`SavedAssetInspection`, one package at a time, then an `asset_summary`. Classes match as scan
`classes` filters do. Each inspection holds only those exports and no package metadata, and the
reader reads only the package's header and those exports, never bulk data saved after them. Use it
instead of a full-depth `scanSavedProject` when a project-wide pass needs a few classes, such as
every `Texture2D`: the full scan decodes every export of each matching package and returns them all
at once. It needs native protocol minor 1.28.

```ts
import { Effect, Stream } from "effect";
import { extractProjectAssets } from "@ue-shed/unreal-assets";

const textureCount = extractProjectAssets({
	projectRoot: "C:/Projects/Example",
	classes: ["/Script/Engine.Texture2D"]
}).pipe(
	Stream.runFold(
		() => 0,
		(count, event) =>
			event.event === "asset_package" ? count + event.inspection.assets.length : count
	)
);
```

## Reading a header from a package's leading bytes

`readSavedPackageHeader` reads one package's header from a file that holds only the package's
first bytes, given the size of the whole package. A host that reads a package revision from a
version-control server can learn which classes it holds without downloading a file that may be
hundreds of MB. The result is the `SavedAssetHeader` that `scanSavedProject({ depth: "header" })`
gives for the whole file: each export with its class name and class path, and the package facts.
It needs native protocol minor 1.24.

```ts
import { Effect } from "effect";
import {
	readSavedPackageHeader,
	type AssetReader,
	type AssetReaderError,
	type SavedAssetHeader
} from "@ue-shed/unreal-assets";

// The host's own fetch: writes a revision's first `bytes` bytes to `file`.
declare const fetchLeadingBytes: (bytes: number, file: string) => Effect.Effect<void>;

const readHeader = (
	bytes: number
): Effect.Effect<SavedAssetHeader, AssetReaderError, AssetReader> =>
	fetchLeadingBytes(bytes, "C:/tmp/L_Example.part").pipe(
		Effect.andThen(
			readSavedPackageHeader({
				assetPath: "C:/tmp/L_Example.part",
				fileBytes: 312_000_000, // the revision's full size, from the server
				packagePath: "Content/Maps/L_Example.umap"
			})
		),
		Effect.catchTag("PackageHeaderNeedsBytes", (needed) => readHeader(needed.requiredBytes))
	);

const header = yield * readHeader(64 * 1024);
const classes = header.exports.map((exported) => exported.class_path);
```

A host cannot know the header's size before the first read. When the file ends before the header
does, the read fails with `PackageHeaderNeedsBytes`, whose `requiredBytes` is how many leading bytes
to supply next. While the summary cannot be read, that is the 64 KiB summary window, or the whole
package when it is smaller. Once the summary is readable, it is the exact header size. Each request
asks for more than the file held, so a host reaches the header in at most three reads. A first read
of 64 KiB usually needs at most one more.

The reader checks every export span against `fileBytes`, exactly as a header scan checks them
against a file's real length. It never reads export data, so the bytes past the header need not be
present. A `fileBytes` that is not a positive whole number, or that is smaller than the file, fails
with an `AssetReaderError` of kind `invalid_input`. A header that a scan would also refuse, including
a `fileBytes` shorter than the export data the header describes, fails as malformed data. Scans and
other reads of files on disk are unchanged: a file that really is truncated still fails.

The package name and object paths come from the package's own summary, as in a header scan, which
does not name a package from where its file sits. UE 4.27 packages save the name `None`, so their
object paths are package-relative. Class paths of engine and script classes are absolute either
way, so class lookup does not depend on the name. `path` is `packagePath` when given (for example
the project-relative or depot path the host fetched), otherwise `assetPath`.

## Reading one saved map

`readSavedWorld` invokes the map-targeted `uasset saved-world` operation. Unlike a project scan, it
reads a conventional level's single `.umap` or, for World Partition, only the selected map's
`__ExternalActors__` subtree. The returned catalog carries saved-package authority, actor
package/object identity, class and label evidence, plus a transform-resolution status. It can be
partial when unrelated exports fail to decode while actor transforms remain usable. Contract v2
exposes finite effective location, quaternion rotation, and scale plus direct root-component
attachment paths without inferring parent actor ownership.

```ts
const world =
	yield *
	readSavedWorld({
		mapPath: "Content/Maps/L_Example.umap",
		projectRoot
	});

const transformedActors = world.actors.filter((actor) => actor.transform.status === "resolved");
```

This is saved disk state, not a live Observatory snapshot: bounds, Focus in Unreal, Follow, and
camera framing still require a connected editor authority. `maximumAssets` is a pre-decode safety
limit (100,000 by default in the native reader); exceeding it returns `AssetReaderError` with
`kind: "resource_limit"`.

`SavedWorld` is one authority-tagged current read, not a historical corpus. Cross-run actor
identity, daily observation lifecycle, diff policy, persistence, retention, and capture correlation
belong to the consuming product.

## Scanning a whole project

For routine project opening and repeated candidate queries, prefer the headless `ProjectIndex` over
a whole-project scan. Its refresh operation performs one Content traversal and publishes a committed
Generation to a disposable Catalog; maps and header-evidence queries return stable pages capped at
1,024 items. Callers configure the cache root, but never depend on SQLite tables or filenames.

```ts
const events = refreshProjectIndex({ projectRoot });
const page =
	yield *
	queryProjectIndex(
		ProjectIndexQuery.cases.ExactClasses.make({
			expectedGeneration,
			limit: 100,
			projectId,
			values: ["/Script/Engine.Texture2D"]
		})
	);
```

Queries do not silently refresh. If the expected Generation is stale, refresh and restart paging;
if the disposable Catalog is corrupt or incompatible, use `rebuildProjectIndex`. `scanSavedProject`
remains the explicit compatibility API for callers that genuinely need a generic scan.

Query results are deeply frozen after domain validation. The same validated page can pass through
the process adapter and public helper without rechecking every name; arbitrary inputs still run
the complete schema. Copy a result if a consumer needs a mutable working model. The paired native
adapter requests protocol v1.3 dictionary pages, which share repeated strings during transport and
expand to the existing public string arrays. Older workers require an upgrade; callers of the
native v1.1 query format can still omit `pageEncoding` to receive ordinary pages.

`countProjectIndex({ projectId, expectedGeneration, filters })` counts distinct package paths
matching any of 1–16 `ProjectIndexFilter` values. Overlapping filters count each package once.
The native v1.4 operation reads checked postings without loading header evidence. It shares the
query session and stale-generation behavior. Use it for badges and summaries that only need a
count; ordinary queries still return complete evidence. The memory adapter computes the same
union from pages and remains usable without the native worker.

`scanSavedProject` invokes `uasset scan <project-root>` once and streams newline-delimited results
back, so a project-wide scan costs one process instead of one per package. Prefer it over
`discoverSavedAssets` plus `readSavedAsset` per path.

`classes`, `classPrefixes`, and `names` are selection rules the reader evaluates against each
package **header**, so packages that cannot hold what you are looking for are never fully read or
decoded. A package is selected when it matches any rule; with no rules every package is selected.
`names` matches the package name table, which selects by serialized property type — a package
holding any `FText` names `TextProperty` in its header.

```ts
// Every Texture2D in the project.
scanSavedProject({ classes: ["Texture2D"], projectRoot });

// Everything under one folder, plus one specific package.
scanSavedProject({
	paths: ["Content/Characters", "Content/UI/T_Icon.uasset"],
	projectRoot
});
```

`paths` narrows enumeration to directories or individual `.uasset` files, relative to the project
root or absolute, and must resolve inside it. It defaults to `Content`. A list too large for one
4 MiB reader request is sent in consecutive batches, one reader process at a time, and merged into
one result; projections such as `extractProjectText` likewise stream the batches in order and close
with one merged summary. Before batching, paths the reader would read twice are dropped (repeats,
and paths beneath another requested directory), and a package a later batch reports again is
skipped, so each package appears once as it would from one request. Batches are cut against the
measured size of the rest of the request, filters included; a single path that cannot fit beside
it fails with an `AssetReaderError` of kind `request_too_large`. `maximumAssets` refuses a scan
during enumeration, before any package is decoded, and surfaces as an `AssetReaderError` of kind
`resource_limit`. In a batched scan it bounds the unique packages of the whole scan and is checked
after each batch, so a later batch can be refused after earlier ones were read. A batched header
scan keeps one cache per batch beside `cachePath`.

Pass `inventory: true` when a caller needs a persisted project signature. The same native scan then
streams the path, size, and modified time of every package and `.uexp`, `.ubulk`, or `.uptnl`
sidecar beneath the selected roots. This inventory is independent of class filters, so a client can
derive maps and validate its own cached projections without a second Node filesystem walk.

`resolveScanTarget` turns any user-supplied path into the `projectRoot` and `paths` pair a scan
needs, so callers accepting a path from a person do not each reimplement the walk:

```ts
// A project root or .uproject scans all of Content; anything else scopes to itself.
const target = yield * resolveScanTarget("Fixture/Content/Characters");
yield * scanSavedProject({ ...target, projectRoot: target.projectRoot });
```

It walks up to the owning `.uproject` and fails when there is none, because object paths are only
meaningful relative to a project root.

Its authoring payload is derived from the same language-neutral schema and snapshot contract emitted
by `UEShedAuthoring`; it is not a second package-reader-specific authoring model.

This package owns process execution, schema-version negotiation, limits, and diagnostics. It does not
own DataTable authoring policy, live editor state, mutation, or Save.

`readSavedTable` sends one `uasset-io` protocol request and validates every streamed result against
the shared runtime contract. `readSavedTable` and `readSavedAsset` share one lazily started native
protocol session for the lifetime of their `AssetReader` layer. Calls are serialized through that
bounded worker; interruption terminates it, and closing the layer closes the process. Project scans
remain explicit batched operations in fresh workers. Protocol validation rejects excess fields on
every frame; measured large frames use the schema's exact type-side parser, while smaller frames use
the normal decoder. The executable keeps the human `authoring` command for compatibility.
The reader runs, in order: the executable passed to `assetReaderLayer`; for `AssetReaderLive`,
`UE_SHED_UASSET_EXECUTABLE`; the executable in the installed `@ue-shed/uasset-win32-x64` package,
which installing `@ue-shed/uasset` brings in; else `uasset` on `PATH`. `getAssetReaderSource`
reports which of these it chose as `"configured"`, `"package"` or `"path"`. The reader is started
without a shell, so a `PATH` entry must be the executable itself, not an npm `.cmd` shim. The UE
Shed source-checkout launchers incrementally build `crates/uasset-io` and configure its executable
automatically; this package does not depend on a monorepo-relative path. Expected partial outcomes are typed terminal protocol
events; the legacy human command retains exit code 6 for compatibility.

The reader currently normalizes DataTables and the parser's supported saved-asset inspection models.
Unsupported classes, parser versions, malformed output, process failures, and configured limits are
represented explicitly by the exported schemas or `AssetReaderError`; untrusted parser output is
always validated. This library does not mutate or save packages.

`@ue-shed/uasset` is the separately published executable launcher. The library never downloads a
binary and never falls back to a source checkout. Use `assetReaderLayer` to configure an explicit
executable when embedding another compatible producer.

## Values a package does not save

Unreal saves only what differs from an object's archetype, so a placed component with no
`BoxExtent` of its own still has one. `readEffectiveProperties` follows the archetypes the way
`UObject::GetArchetype` does: the same-named subobject of the outer's archetype, the Blueprint
class's construction-script template, an inherited component override of a child Blueprint, the
same-named template of a Blueprint super class, then the class default object. Blueprint classes in
other packages are found from the project root (the nearest folder above the package with a
`.uproject`, or `project`: the root or its `.uproject`). Structs merge member by member, as tagged structs are saved.

```ts
const result =
	yield *
	readEffectiveProperties("Content/Maps/L_Town.umap", {
		classPattern: "^BoxComponent$",
		fields: ["BoxExtent", "BodyInstance.CollisionProfileName"]
	});
// result.exports[0].chain  -> the objects the values were inherited through
// result.exports[0].fields -> { path, source, value, depth, owner }
```

Each field has a `source`. `saved` values name the object that saved them. The rest are not in any
package: `class_default` is the native class default, and `native_constructor` means the chain ends
at a default subobject whose native constructor may have set the value (a trigger box's extent, a
character's capsule size). Those are reported, never guessed. `unresolved` means the chain broke
before the value was found; `reason` says why and `unresolved_path` names the object. An object
whose saved properties cannot be read (`unsupported_version` for tagged properties saved before UE
4.27, or `decode_failed`) may have saved the value, so nothing past it is searched.

`queryPlacedVolumes` lists the box, sphere and capsule components of actors placed in maps with
their world transform, scaled size and bounds. Transforms compose through `AttachParent` with
Unreal's rules: absolute location, rotation and scale flags, the matrix path when a scale is
negative, capsule radius scaled by the smaller of X and Y. What saved packages cannot answer stays
visible:

- A native default subobject often saves no `AttachParent`. It is listed under `unresolved` unless
  `nativeSubobjectsAttachToRoot` says to treat it as attached to the actor's root.
- Socket attachments, and parents saved in another package, are `unresolved`.
- A component whose map or archetype saved its properties before UE 4.27 is `unresolved` with the
  issue `unsupported_version`, never a volume at a default place or size.
- `extent.source` is `native_constructor` when the size shown is the component class default and a
  native constructor may have changed it.
- A project's native shape subclasses are unknown to saved packages; name them in `nativeVolumeClasses`.

## Effective collision

A component's collision is its saved `FBodyInstance` combined with the project's collision config,
the way `FBodyInstance::LoadProfileData` combines them when Unreal loads it. The config is the
merged `[/Script/Engine.CollisionProfile]` arrays (`Profiles`, `DefaultChannelResponses`,
`EditProfiles`, `ProfileRedirects`, `CollisionChannelRedirects`) of the engine's `BaseEngine.ini`
and the project's `DefaultEngine.ini`; `collisionConfigFromExplanations` takes them from Config
Explorer with the line that wrote each value.

```ts
const settings = collisionSettingsFromConfig(config, collisionChannelCount(engineVersion));
const saved =
	yield *
	readEffectiveProperties("Content/Maps/L_Town.umap", {
		classPattern: "Component$",
		fields: ["BodyInstance", "bUseDefaultCollision"]
	});
const collision = resolveComponentCollision(saved.exports[0]!, settings, {
	nativeProfiles: { "/Script/Engine.BoxComponent": "OverlapAllDynamic" }
});
// collision.collisionEnabled, .objectType, .responses (one per channel), each with its source
```

The engine's rules apply, verified against UE 5.7 and 5.8 source and the editor's own answers:

- A profile name other than `Custom` takes collision enabled, object type and every response
  from that profile, after a profile redirect; whatever the body saved for them is ignored.
- `Custom` (and a profile the config does not define, which Unreal turns into `Custom`) keeps the
  saved collision enabled and object type. Responses start at each channel's default (Block, the
  gizmo channel Ignore, a project channel its `DefaultChannelResponses` default) and the saved
  `ResponseArray` applies over them by channel name. Unknown channel names are dropped.
- A profile starts from the channel defaults, applies its `CustomResponses`, then the first
  `EditProfiles` entry of its name. A later profile replaces an earlier one of the same name.
  Channel names resolve through display names first, then `CollisionChannelRedirects`.
- UE 5.8 has 64 channels; earlier versions 32.

What cannot be known offline is reported, never guessed:

- A profile or body value no package saves is the native class default, set in C++. Name the
  profile each native class's constructor sets in `nativeProfiles`, or it is `native_default`.
- A component a native constructor created (a trigger box's collision component) is
  `native_constructor`: its owner's constructor may have set anything.
- A static mesh component using its mesh's default collision is `mesh_default_collision`.
- A `Custom` body that inherits a value from deeper in its archetype chain than the link that saved
  `Custom` carries an `inherited_across_profile` note: an archetype between them may have used a
  named profile, which Unreal re-applies from current config.
- Plugin and Game Feature config layers are not read, so a profile only they define shows up as
  `unknown_profile`. The owning actor's own collision switch is not part of the answer.

`ue-shed assets collision <package> --engine <root> [--native-profile <class>=<profile>]` prints the
same answers.

## License

MIT. Unreal Engine is a trademark of Epic Games, Inc. This project is not affiliated with or
endorsed by Epic Games.

Saved actor/component instance records are available as optional `native_data` alongside tagged
properties. Blueprint saved CDO/component objects retain this evidence, and comparisons/reference
navigation include it. Supported inherited records cover modified construction-script member
references and uncooked actor/scene flags. Unknown subclass bytes remain explicit coverage gaps;
class default objects use a different save path and have no instance native record.
