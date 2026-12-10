# Cooked and packaged artifact inspection (2026-12-10)

**Issue:** TOOL-213

**Outcome:** Build a reduced version. A separate, opt-in pak crate that lists, verifies and
extracts classic `.pak` files is cheap and was proven against the engines' own tool. Decoding
cooked object payloads (StaticMesh render data, instance buffers, collision) is not ready to build:
it needs a game-schema source that UE Shed does not have and layouts that carry no on-disk version.
IoStore listing should be decided next, because default UE 5.7 and 5.8 packaged builds put every
package in IoStore, not in the classic pak.

## Question

Should UE Shed gain a separate, opt-in package or crate for inspecting cooked and packaged
artifacts (`.pak`, cooked `.uasset` + `.uexp`), and what would it take? The use cases are listing
`.pak` contents without `UnrealPak`, checking cooked StaticMesh LOD render data, verifying shipped
instanced meshes, and feeding cooked collision to offline tools.

The core `uasset-parser` handles only classic, uncooked, versioned editor packages
([roadmap: current boundary](uasset-parser-roadmap.md#current-boundary)). It rejects unversioned
summaries (`crates/uasset-parser/src/package.rs:1067`) and unversioned property serialization
(`package.rs:1117`). Nothing here proposes changing that.

## What the engines write

All references are to `Engine/Source` of the installed UE 4.27, UE 5.7 (5.7.4) and UE 5.8 (5.8.3)
builds, read-only.

### Classic pak

| Item                 | UE 4.27                                                                | UE 5.7 / 5.8                                                                                                                                                                        |
| -------------------- | ---------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Latest pak version   | 11, `Fnv64BugFix` (`Runtime/PakFile/Public/IPlatformFilePak.h:99-114`) | 12, `Utf8PakDirectory` (5.7 `IPlatformFilePak.h:154-170`, 5.8 `:164-180`)                                                                                                           |
| Footer (`FPakInfo`)  | Same layout                                                            | GUID, encrypted-index byte, magic `0x5A6F12E1`, version, index offset/size, SHA1, 5×32-byte method names (5.7 `IPlatformFilePak.h:209-300`)                                         |
| Primary index        | Same fields (`Private/IPlatformFilePak.cpp:5200-5279`)                 | Mount point, entry count, path-hash seed, optional path-hash and full-directory index locations with SHA1, encoded entries, unencodable entries (5.7 `Private/PakFile.cpp:404-500`) |
| Directory file names | `FString` (`IPlatformFilePak.cpp:5433`)                                | v12: `FUtf8String` (int32 byte count, no terminator) (5.7/5.8 `PakFile.cpp:726`; string framing in `Runtime/Core/Private/Containers/String.cpp.inl:1779-1950`)                      |
| Encoded entry        | Same bitfield (`IPlatformFilePak.cpp:6154`)                            | 32-bit-safe flags, 6-bit method index, encrypted bit, 16-bit block count, block-size code, then block sizes (5.7/5.8 `PakFile.cpp:1734-1867`)                                       |
| Encryption           | AES-256, 16-byte aligned blocks                                        | Same; index decrypted before SHA1 check (5.7 `PakFile.cpp:899`, alignment `:1857`)                                                                                                  |

The issue assumed v10/v11. UE 5.7 and 5.8 write v12; the only reader-visible change is the UTF-8
file names in the directory index. Directory names stay `FString`. Archive booleans in the primary
index are 32-bit.

### What a default packaged build produces

| Engine | Defaults (`Engine/Config/BaseGame.ini`)                                                                                                  | Result                                                                                                                     |
| ------ | ---------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| 4.27   | `UsePakFile=True`, `bCompressed=True`, `PakFileCompressionFormats=Oodle`, `PakFileCompressionMethod=Kraken` (`:85-89`); no `bUseIoStore` | Classic pak v11 holding every cooked package; IoStore is opt-in (TOC version 3, `Runtime/Core/Private/IO/IoStore.h:11-19`) |
| 5.7    | `bUseIoStore=True`, `bUseZenStore=False`, `PackageCompressionFormat=Oodle`, `PackageCompressionMethod=Kraken` (`:92-99`)                 | Packages in `.utoc`/`.ucas`; a classic pak v12 still holds non-package files (ini, png, res, uplugin)                      |
| 5.8    | `bUseIoStore=True`, `bUseZenStore=True` (`:93-100`)                                                                                      | The cooker writes to the Zen store; staging builds IoStore containers plus the same small classic pak                      |

UAT creates IoStore containers when `-iostore` is passed or the project setting is true, unless
`-skipiostore` is passed (5.7 `Programs/AutomationTool/Scripts/CopyBuildToStagingDirectory.Automation.cs:5711-5737`,
5.8 `:6243-6268`). On 5.8 `-skipiostore` alone is not enough: the cooker still writes Zen output, and
staging fails with "A Zen file manifest must not exist when staging without IoStore" (5.8
`CopyBuildToStagingDirectory.Automation.cs:6410-6414`). A classic `.pak` + `.uexp` build on 5.8 needs
`bUseZenStore=False` as well. Development builds compress at Oodle level 4 (`PackageCompressionLevel_DebugDevelopment=4`).

### IoStore and Zen

| Item                        | UE 4.27 | UE 5.7 / 5.8                                                                                                     |
| --------------------------- | ------- | ---------------------------------------------------------------------------------------------------------------- |
| TOC version                 | 3       | 8, `ReplaceIoChunkHashWithIoHash` (`Runtime/Core/Internal/IO/IoStore.h:25-38`)                                   |
| Container header version    | n/a     | 5, `SoftPackageReferencesOffset` (`Runtime/Core/Public/IO/IoContainerHeader.h:96-107`)                           |
| Zen package summary version | n/a     | 4, `ExportDependencies` (5.7 `Runtime/CoreUObject/Public/Serialization/AsyncLoading2.h:272-281`, 5.8 `:271-280`) |

In IoStore a package is one `ExportBundleData` chunk with a Zen package header, not a classic
summary followed by a `.uexp`. Reading packages out of IoStore therefore needs a second package
header reader, not only a container reader.

### Cooked classic packages

Cooked packages carry `PKG_Cooked`, `PKG_UnversionedProperties` and `PKG_FilterEditorOnly`
(5.7 `Runtime/CoreUObject/Public/UObject/ObjectMacros.h:139,143,161`). The summary writes zero for
every version field and no custom versions, so the reader cannot learn the layout from the file; it
must be told which engine build wrote it. The `.uasset` is the header only; exports live in `.uexp`.

Unversioned property data (`Runtime/CoreUObject/Private/Serialization/UnversionedPropertySerialization.cpp`,
5.7 `:342-370`, `:669-693`; 5.8 `:360-380`; 4.27 `:279-290`, `:473`) is a header of 16-bit fragments
(skip count up to 127, value count up to 127, zero-mask flag, last flag) followed by values with no
names, types or sizes. Fragment indices count positions in the struct's flattened `PropertyLink`
order (own properties, then the super chain, built by `UStruct::Link` in
`Runtime/CoreUObject/Private/UObject/Class.cpp:1074-1137`), with `ArrayDim` expanded and editor-only
properties skipped when the archive filters editor data. A value that cannot be decoded cannot be
skipped, so one unknown property type stops the whole object.

### StaticMesh, instanced meshes and collision

- `FStaticMeshRenderData::Serialize` (4.27 `Runtime/Engine/Private/StaticMesh.cpp:1472`, 5.7
  `:2469`, 5.8 `:2486`) states that render data is derived data with no native versioning; the
  layout follows the exact engine build. On desktop it may write `MinMobileLODIdx`, depending on the
  `r.StaticMesh.KeepMobileMinLODSettingOnDesktop` console variable at cook time (5.7 `:2497`, 5.8
  `:2514`, 4.27 `:1498`), so the layout also depends on project configuration.
- Per LOD (`FStaticMeshLODResources::Serialize`, 5.7 `:870`, 5.8 `:875`, 4.27 `:656`): strip flags,
  sections, bounds, `bIsLODCookedOut`, `bInlined`, then in UE5 a ray-tracing-geometry flag (5.7
  `:920`, 5.8 `:925`; absent in 4.27). Non-inlined LODs go to bulk data (`.ubulk`, or an IoStore
  `BulkData` chunk). `SerializeBuffers` (5.7 `:620`) writes position, tangent/UV and colour vertex
  buffers, the index buffer, and reversed, depth-only and wireframe index buffers as strip flags and
  cook-time console variables allow. UE5 adds Nanite resources and an optional ray-tracing proxy
  after the LODs.
- `UInstancedStaticMeshComponent::Serialize` (4.27 `Runtime/Engine/Private/InstancedStaticMesh.cpp:2492`,
  5.7 `:3545`, 5.8 `:3524`) gates cooked render data on custom versions
  (`FFortniteMainBranchObjectVersion`, `FEditorObjectVersion`) that cooked packages do not store, and
  switches per-instance data width on `LARGE_WORLD_COORDINATES`.
- Cooked collision is Chaos derived data in `UBodySetup` cooked format bulk data, read by
  `FChaosDerivedDataReader` (5.7 `Runtime/Engine/Private/PhysicsEngine/BodySetup.cpp:393-420`,
  `:542`). It is a Chaos object-graph serialization, not a triangle list.

## Ground truth

The fixture project was copied to scratch folders `proj-5.7` and `proj-5.8` outside the repository
(290 tracked files) and built with each engine's `Build.bat`. `RunUAT BuildCookRun` cooked
`/Game/Fixture/Scenarios/L_MovementGym` for Win64 Development, which references
`/Engine/BasicShapes/Cube`. Nothing was cooked in the repository.

| Run                                       | Result    | Wall time | Output                                                                                                       |
| ----------------------------------------- | --------- | --------- | ------------------------------------------------------------------------------------------------------------ |
| 5.7, `-skipiostore`                       | Succeeded | 40 s      | One pak v12, 146,120,802 bytes, 2,589 entries (440 packages, 440 `.uexp`, 30 `.ubulk`), Oodle                |
| 5.7, `-iostore`                           | Succeeded | 28 s      | `.utoc` v8 with 1,012 chunks, 124 MB `.ucas`, `global.utoc`, plus a 1,677-entry pak v12 of non-package files |
| 5.8, `-skipiostore`                       | Failed    | 38 s      | Zen manifest present; staging refused (see above)                                                            |
| 5.8, `-skipiostore`, `bUseZenStore=False` | Succeeded | 27 s      | One pak v12, 143,453,746 bytes, 2,781 entries (499 packages), Oodle                                          |
| 5.8, `-iostore`                           | Succeeded | 30 s      | `.utoc` v8 with 1,087 chunks, plus a 1,747-entry pak v12 of non-package files                                |

Engine and plugin content dominates: only 10 entries are fixture content. The first attempts failed
for local reasons, not format reasons: Git Bash rewrote `/Game/...` in `-map`, and another session
held UE 5.7's build-tool mutex, so the game target was built separately with `-WaitMutex` and
BuildCookRun ran without `-build`.

The cooked summaries confirm the source reading. On both engines `Cube.uasset` and
`L_MovementGym.umap` have legacy version -9, every other version field 0, no custom versions,
flags `Cooked | UnversionedProperties | FilterEditorOnly`, and a total header size equal to the
file size. The same source mesh cooks differently per engine: `Cube.uasset` + `Cube.uexp` are
1,538 + 6,323 bytes on 5.7 and 1,618 + 6,039 bytes on 5.8. In IoStore, Cube is one 7,194-byte
(5.7) or 6,906-byte (5.8) `ExportBundleData` chunk, from `UnrealPak IoStore -List=<utoc> -CSV=...`.

The repository's own `uasset info` (built from this branch) reads the uncooked fixture map and
refuses the extracted cooked `Cube.uasset` with `asset_unsupported_capability`, so the core boundary
holds as documented.

The fixture has no instanced static mesh, so no cooked instance buffer was produced or inspected.
UE 4.27 was not cooked; its column comes from source reading only.

## Feasibility spike

A throwaway Rust reader (`spike-pak` in the same scratch folder, about 400 lines,
dependencies `sha1`, `flate2`, `libloading`) was written from the engine serializers above. It reads
the v8+ footer, checks the primary and full-directory index SHA1, decodes encoded and unencoded
entries, reads v11 and v12 names, verifies each payload against the SHA1 in its in-place header,
and extracts None, Zlib and Oodle entries. For Oodle it loads `OodleLZ_Decompress` from a library
path supplied on the command line.

| Check                                                      | 5.7 pak         | 5.8 pak         | 5.7 IoStore pak | 5.8 IoStore pak |
| ---------------------------------------------------------- | --------------- | --------------- | --------------- | --------------- |
| Listing vs `UnrealPak -List` (path, offset, size, method)  | 2,589 identical | 2,781 identical | 1,677 identical | 1,747 identical |
| Index SHA1 (primary and directory)                         | Pass            | Pass            | Pass            | Pass            |
| Payload SHA1 and size                                      | 2,589 pass      | 2,781 pass      | not run         | not run         |
| Extracted bytes vs `UnrealPak -Extract` (SHA-256 per file) | 2,589 identical | 2,781 identical | not run         | not run         |

Opening a 146 MB pak and decoding its index took 1.6 ms; extracting all of it took about 1.2 s.
`UnrealPak -List` took about 0.5 s and `-Extract` about 1.8 s on the same file. Without an Oodle
library the spike verified the 1,751 stored entries and reported the 838 Oodle entries as skipped,
which is the degraded mode a product reader would have. The spike also reads the `.utoc` header
(version 8, entry and block counts, block size 65,536, directory index size); it does not list
IoStore chunks.

Not proven: encrypted paks (no key was configured, so the AES path is untested), 4.27 v11 paks
(the name path is the same `FString` read used for directories, but no 4.27 pak was produced), and
pruned paks without a full directory index.

The spike took roughly an hour of work. Writing it was the small part; checking each field against
the engine source was most of it.

## Unversioned properties need a game schema

To decode any cooked object, the reader needs, for every class and struct in the export's
inheritance chain, the property order, `ArrayDim`, full property types (including container inner
types and enum underlying sizes) and which properties are editor-only, plus every native struct
serializer those properties use. All of it must match the engine build and the project's compiled
game modules, including plugins.

`crates/uasset-source-gen` is not that source today. It parses `UPROPERTY` declarations for the
classes named in its configs (`crates/uasset-source-gen/config/*.json`, `src/lib.rs:552-584`) and
does not track `#if WITH_EDITORONLY_DATA` regions, so it cannot tell which properties a cooked game
build omits. It models a chosen set of target classes, not every class a cooked package may contain.
Extending it would mean a much larger C++ subset and still guessing at plugin and generated code.

The dependable source is Unreal itself: a separately enabled UE Shed editor commandlet that walks
the loaded reflection data and writes the game schema (the order `GetOrCreateUnversionedSchema`
uses with editor-only properties skipped) for a named project and engine build. The generator can
then check that dump against source for the classes it already models. That schema is a per-project,
per-engine-build artifact the host supplies, which fits [base, not
constraints](../vision-and-architecture.md#base-not-constraints): UE Shed reads Unreal's own
description and does not maintain its own copy.

## Dependencies and licensing

- **Oodle.** UE 5.7 and 5.8 link Oodle Data statically (`Runtime/OodleDataCompression/OodleDataCompression.Build.cs`,
  SDK 2.9.14 in 5.7, `oo2core_win64.lib`); 4.27 uses the OodleData plugin (SDK 2.9.0). The SDK
  headers are copyright Epic Games Tools LLC and ship under the Unreal Engine EULA, together with an
  SDK source archive (`Sdks/2.9.14/src/oodle2_src_for_unreal_data_2.9.14.zip`). The engine installs
  also contain loadable `oo2core` DLLs, but only as dependencies of AutomationTool scripts (5.7
  `Binaries/DotNET/AutomationTool/AutomationScripts/BuildGraph/oo2core_9_win64.dll`, 5.8
  `.../BuildGraph/net10.0/runtimes/win-x64/native/oo2core.dll`). The spike loaded both successfully.
  UE Shed must not vendor, link or redistribute Oodle: the SDK comes under the Unreal Engine EULA,
  which an MIT project cannot pass on to its users, and `scripts/check-license-boundary.ts` would reject an unlisted crate
  anyway. The workable shape is a host-supplied library path, loaded at runtime on native builds
  only, with an explicit typed failure when it is absent. Those DLL locations are incidental, not a
  contract, so the host or user names the file; UE Shed does not search engine folders for it. An
  MIT-licensed Rust decoder exists (`oozextract`), but its relationship to earlier
  reverse-engineered decoders was not checked; adopting it needs a licensing review first.
- **Zlib, SHA1, AES.** `flate2`, `miniz_oxide`, `sha1` and the RustCrypto `aes` crate are MIT or
  Apache-2.0 (`miniz_oxide` also offers Zlib) and pure Rust;
  they would be new entries in `rustDependencyLicenses`. `libloading` is ISC, which is in the
  accepted list. The pak AES key is a caller-supplied 32-byte value: held only in memory, wiped after
  use, never written to logs, diagnostics, spans, error messages or wire events, and never accepted
  on a command line that could land in process listings (stdin or a host secret store instead).
- **What the license check enforces.** `scripts/check-license-boundary.ts` requires an MIT root,
  pins `peculiar-sheets`, forbids formula-engine production paths, and requires every crate in
  `Cargo.lock` to have a recorded, accepted permissive license. It cannot see a runtime-loaded
  library, so the rule that Oodle is never vendored must also be written down where the crate lives.

## Boundary and shape

- A new crate, `unreal-pak` (MIT, `unsafe_code = "forbid"` outside one small, feature-gated Oodle
  loader module), and later a sibling for cooked headers. `uasset-parser`, `uasset-inspection` and
  their WASM build stay unchanged and do not depend on it.
- The reader core takes a positioned byte source (offset, length) rather than a path, so it stays
  portable and WASM-buildable for listing and verification; Oodle loading is native-only and behind
  a cargo feature that is off by default.
- Hosts reach it through a separately enabled capability: an opt-in `uasset-io` request family
  (`pak.list`, `pak.verify`, `pak.extract`) with `ts-rs`-generated types under the
  [native engine boundary](../decisions/0012-native-engine-boundary.md), and a CLI command over it.
  Typed outcomes include encrypted-without-key, Oodle-unavailable, unsupported version and pruned
  index.
- Shared with existing crates: the `uasset-io` request/event transport and its typed failures. Extracted cooked packages are not passed to `uasset-parser`; a cooked-header reader
  would share only small helpers (FString, FName map) and should own them until a real overlap
  appears.

### Testing per engine without large binaries

- Synthetic paks built in Rust tests by a small writer: v11 and v12 names, 64-bit offsets, multiple
  blocks, unencodable entries, the encrypted flag, a corrupt index SHA1, truncated footers.
- A few hand-sized paks committed (kilobytes), stored or Zlib only, so portable CI never needs
  Oodle.
- An opt-in engine lane that runs each discovered engine's `UnrealPak` on a response file to create
  small paks in temporary storage (seconds, no cook), including Oodle and an AES test key, then
  compares the crate with `UnrealPak -List` and `-Extract` as the spike did. UE 5.7 and 5.8 are
  required; 4.27 is the v11 lane.
- A cook lane like the one above stays a manual evidence run; its output is not committed.

## Recommendation

Build a reduced version: classic pak listing, verification and extraction as a separate opt-in
crate. Do not build cooked object decoding now.

| Step | Pull request                                                                                                   | Proof                                                                                                                        | Rough size                               |
| ---- | -------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------- |
| 1    | `unreal-pak` crate: footer, primary and directory index, encoded entries, SHA1 index checks, v8-v12 listing    | Synthetic tests; engine lane listing identical to `UnrealPak -List` on 4.27, 5.7 and 5.8                                     | 700-900 lines with tests                 |
| 2    | Extraction and payload SHA1 for stored and Zlib entries; caller-supplied AES key with the handling rules above | Byte-identical extraction vs `UnrealPak -Extract`; encrypted pak made with a test key in the engine lane                     | 400-600 lines                            |
| 3    | Host-supplied Oodle library (native feature, default off)                                                      | Same extraction comparison with Oodle paks on 5.7 and 5.8; typed failure without a library; license note in the crate README | 150-250 lines                            |
| 4    | `uasset-io` request family, CLI command, `ts-rs` types, capability switch                                      | Contract tests; CLI fixture tests; the parser and WASM gates unchanged                                                       | 500-800 lines across Rust and TypeScript |

**IoStore follow-up decision, due after step 2.** On default UE 5.7 and 5.8 builds the classic pak
holds only non-package files, so a pak-only tool cannot show what shipped for UE5 projects that
keep the defaults. Listing IoStore containers (TOC v8, chunk IDs, directory index, compression
blocks) is about the same size as step 1 and reuses the decompression of steps 2-3; it should be
decided as the next step rather than left open-ended. Reading packages out of IoStore is a separate,
larger decision because it needs the Zen header reader.

**Cooked object decoding stays deferred** until there is both a named consumer and an accepted
schema source (the commandlet above). The first increment after that would be a cooked classic
header reader that joins `.uasset` and `.uexp` and reports export names, classes and sizes for a
caller-stated engine build, with no property decoding. StaticMesh LOD render data would follow only
per engine build, with fresh-process Unreal evidence on 5.7 and 5.8, because its layout has no
on-disk version and depends on cook-time console variables and platform features. Instance buffers
and collision come after that, if ever.

## Risks

- **Oodle.** Every default pak and IoStore container from these engines is Oodle-compressed. Without
  a user-supplied library, extraction degrades to stored entries only, and the location of a usable
  library is not something Epic promises. Distributing Oodle is not an option.
- **IoStore is the UE5 default.** A classic-pak reader alone serves UE 4.27 and UE5 projects that
  opt out (on 5.8, two settings). Shipping it without the IoStore decision would look more useful
  than it is.
- **Unversioned layouts.** Cooked summaries and properties carry no version and no types. Any
  mistake in the caller-stated engine build or the schema produces garbage rather than an error,
  unless every read is bounded and cross-checked against export sizes.
- **Per-build layouts.** Render data and Chaos collision change without a version bump. Supporting
  them means tracking each engine release with fresh evidence, a recurring cost.
- **Format drift.** Pak v12 arrived without notice in the issue's assumptions; each new engine needs
  the engine lane to run before support is claimed.
- **Keys.** An AES key that reaches a log, crash report or wire event is a real leak for the user's
  shipped content. The handling rules are part of the feature, not hardening for later.

## Evidence

Kept in a local scratch folder on the machine that ran the evaluation. It is not committed and
is not kept:

- `proj-5.7`, `proj-5.8`: copied fixture projects; `logs/proj-5.8-config-before` is the 5.8 config
  before `bUseZenStore=False` was added.
- `cook.sh`, `cook58pak.sh`, `logs/cook-*.log`, `logs/build-*.log`: build and cook commands and
  logs; `logs/cook-5.8-pak-zen-default-failed.log` is the failed 5.8 classic run.
- `stage-5.7-pak`, `stage-5.7-iostore`, `stage-5.8-pak`, `stage-5.8-iostore`: staged builds.
- `spike-pak`: the throwaway reader; `listings/`: spike and `UnrealPak` listings, normalized
  comparisons, per-file SHA-256 lists and the IoStore CSVs.
- `probes/summary.py`: the cooked summary probe.
