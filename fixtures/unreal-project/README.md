# Generic Unreal fixture

This is the reproducible Unreal Engine project used by UE Shed integration and conformance tests. Its
first content slice exercises generic DataTable authoring under `/Game/Fixture/Authoring`.

Saved-package inventory and CLI tests copy fixture files listed in Git's index into temporary
projects. Ignored, locally generated content does not participate in portable fixture counts. Stage
new fixture files before running these tests; existing files use their current working contents.

## Saved Blueprint and Sequencer review

`BP_ReviewFixture` adds a branch, bool variable get/set, reroute, comment, function graph and linked
call to the minimal Blueprint fixture. It also includes six scalar/container/object variables,
category/tooltip metadata, a saved CDO override, nested scene and non-scene components, template
properties and attachment to Character's native root component. `UEShedSavedReviewFixture.cpp` builds it through editor APIs.
`FixtureExpected/parser-targets/blueprint-review.json` records loaded graph membership, GUIDs,
positions, pin categories/defaults and links. The conformance script normalizes Unreal's first
subobject `:` separator to the parser's export outer-chain `.` notation; it does not discard graph
or pin evidence.

`-run=UEShedBuildFixture -SavedReviewOnly` generates Blueprint and text/nested Sequence fixtures;
a separate invocation with `-VerifyOnly -SavedReviewEvidence=<directory>` reloads them and writes
independent evidence. Use an isolated fixture project for regeneration. `pnpm test:uasset-engine-matrix`
automates generation/reload plus native/WASM/public-reader comparisons on both UE 5.7 and UE 5.8.

## Cooked texture audit

[`FixtureSource/Audits/cooked-textures.json`](FixtureSource/Audits/cooked-textures.json) lists 25
textures under `/Game/Fixture/Audits/Cooked`, one per cook rule: alpha detection, compression
settings, sRGB greyscale, HDR, LOD bias, MaxTextureSize, sizes that are not a multiple of 4 or not a
power of two, padding, NeverStream, uncompressed texture groups and a colour adjustment the model
declines. `/Game/Fixture/Audits/Sprites` holds two Paper2D sheets and three sprites; one sheet is
re-saved at twice its size after its sprites were made, so Unreal rescales them on load.

`-run=UEShedBuildFixture -TextureAuditOnly` generates them; add `-VerifyOnly` to reload only. Both
write `texture-cook.json` (`BeginCacheForCookedPlatformData` for Windows: format, pixel format and
every mip) and `paper-sprites.json` (sprite rectangles after `PostLoad`) to
`-TextureAuditEvidence=<directory>`. The committed packages come from UE 5.7; evidence from both
engines is in `FixtureExpected/texture-audit`. `pnpm test:uasset-engine-matrix` regenerates them on
each engine and compares the evidence and the offline estimate.

`cooked-bulk.ue<version>.json` records the `.ubulk` size of every audit texture after a real
Windows cook (`-run=cook -targetplatform=Windows -COOKDIR=<project>/Content/Fixture/Audits`, with
`-SkipZenStore` on 5.8 so it writes loose files): the mip bytes that stream. The matrix does not
run this cook because it compiles shaders first; rerun it by hand when the fixture textures change.

`console.ue<version>.log` is real console output for the texture-memory log parsers, trimmed to
the commands: a `-game -NullRHI` session on `L_CameraLoad` with
`-ExecCmds="ListTextures,obj gc,ListTextures,ListTextures -csv,obj refs name=/Engine/EngineResources/DefaultTexture.DefaultTexture,r.VT.ListPhysicalPools,quit"`.
NullRHI creates no virtual texture pools, so only the pool totals appear.

## Localization target

`FixtureGame` has native `en` and foreign `de`/`fr`. It gathers only
`Content/Fixture/Localization/*` and the runtime module's `Source/UEShedFixture` text.
Its String Table, DataTable and data asset cover named/ordered arguments (including a deliberate
German argument mismatch), a plural pattern, translator notes, duplicate source under distinct
keys, empty/missing French translations, outdated translations and a German PO edit awaiting sync.
After the final gather, a String Table key is added, another source changes and a third key is
removed from the fully readable table. Existing `ST_Game` entries exercise outside-target text;
C++ text exercises gathered-only evidence.

Built-in check inputs add ten String Table keys: `RichText`, `Whitespace`, `LineBreak`,
`LiteralEscape`, `Ordinal`, `Gender`, `Hangul`, `MissingPluralForm`, `MalformedModifier`, and
`NestedPlural`. German/French authored translations exercise broken rich tags, unsafe boundary
spaces, changed line-break counts, literal backslash control sequences, required/redundant plural
forms, malformed positional modifiers, and an argument rename inside quoted plural values.
`LiteralEscape` has an empty final PO override in each foreign culture so the literal archive text
remains selected for checks. Existing entries retain their intent; the ten keys add thirty
translated state records (84 total). Missing notes, equal-source identities and empty translations
are covered by the existing fixture too.

Evidence additionally records decoded PO text and a `validation` object per manifest identity and
culture. `FTextFormat::ValidatePattern` and `GetFormatArgumentNames` record source/translation
patterns; `FCulture::GetValidPluralForms` records required categories. Rich tags and safe whitespace
are checked through `FTextLocalizationResourceGenerator::GenerateLocRes` with a single-entry
in-memory helper and the respective validation flags, observing warning counts. No oracle helper
is saved. `PortableObjectPipeline` records the export/import escape round trip. Older raw evidence
fields remain unchanged. The fixture's new expected fields require regeneration on both engines.

Set `UE_SHED_UNREAL_ENGINE_ROOT` to a discovered 5.7 or 5.8 installation, then run
`pnpm fixture:generate-localization`. This builds the editor and runs every stage in a fresh
process. The command resets only `Content/Localization/FixtureGame`. The commandlet saves target
settings to `Config/DefaultEditor.ini` through `ULocalizationSettings` and generates the five
per-operation configs through `LocalizationConfigurationScript`. Translation inputs are in
`FixtureSource/Localization/translations.json`; `FLocTextHelper` writes archives and the PO DOM
makes the final unsynced edit. Assets, operation configs, manifests, archives, PO, locres, locmeta
and reports are generated by Unreal and must never be hand-written.

The final verification process reloads assets, manifest, archives and PO through Unreal APIs,
and writes `FixtureExpected/localization/evidence.ue<version>.json`. The authored
`FixtureSource/Localization/expected-states.json` is intent, independent of those outputs.
`pnpm test:localization-fixture` checks both committed engine evidence files against this intent
without an engine. Empty and omitted translation inputs both yield Unreal's empty French archive
translation; their shared product state is `not_translated`.

Use `UE_SHED_LOCALIZATION_FIXTURE_ROOT` to generate in an explicit disposable project copy;
an optional argument to `fixture:generate-localization` selects its evidence directory.
After a successful disposable-copy run, the runner replaces `ue<major.minor>-output/` beside the
version-specific evidence with an unchanged copy of `Content/Localization/FixtureGame/**`.
The default destination is `FixtureExpected/localization/` in the selected copy. Canonical runs
already retain their generated files under `Content/Localization/FixtureGame`.
`pnpm fixture:verify-localization <directory>` only reloads and records evidence after the build.
`pnpm test:uasset-engine-matrix` regenerates localization in each engine's disposable fixture copy
and compares fresh evidence with the committed version-specific evidence. It retains all 13
process logs. The oracle converts absolute project prefixes in source locations to project-relative
paths and uses `/` separators, preserving line numbers. JSON object field order is ignored in the
comparison; arrays, identities, sources, translations, paths and 5.8 `DevNotes` are retained. No
generated key is normalized: every authored identity and target GUID is explicit. Package save
GUIDs, PO header dates and word-count report timestamps are Unreal-owned and outside the semantic
evidence comparison.

`FixtureExpected/localization/ue5.8-output` holds the UE 5.8 run's generated target files (manifest
with `DevNotes`, archives, PO, compiled resources, reports). They are copied unchanged from the
disposable 5.8 copy that produced `evidence.ue5.8.json`, so format readers are tested on real 5.8
bytes. Two independent 5.8 runs produced identical manifests and archives; PO files differ only in
header dates.

The smaller [4.27 fixture](../unreal-427-localization/README.md) proves source-only gather output
formats without a compiled module.

## Game Text problem cases

The project's stock `Game` target holds one deliberate instance of each problem Game Text reports,
including the ones studio projects rarely contain. Native culture `en`, foreign `de`, `fr` and
`ja`. It gathers `Content/Fixture/GameTextProblems/*`, excludes its `Excluded/` folder and does not
gather editor-only data. Assets are under `/Game/Fixture/GameTextProblems/`; String Table
namespaces start with `Fixture.GameTextProblems.`.

`pnpm fixture:generate-game-text-problems` builds the editor and runs every stage in a fresh
process, in this order: create the assets and target settings, gather, import translations
(`FixtureSource/GameTextProblems/translations.json`), export, compile, change two sources, gather,
export, compile, reports, blank one German PO entry, then re-key one DataTable row. It resets only
`Content/Localization/Game` and `Content/Fixture/GameTextProblems`. Commit the generated packages,
`Config/Localization/Game_*.ini`, `Config/DefaultEditor.ini` and the target's files with the inputs.
The committed baseline is generated with UE 5.7.

[`expected-cases.json`](FixtureSource/GameTextProblems/expected-cases.json) is the authored intent:
each case's finding or signal, and the finding count per check with and without
[`rules.json`](FixtureSource/GameTextProblems/rules.json). The Game Text integration test
`game-text-problems-fixture.integration.test.ts` checks it in memory and through the index, and
compares Unreal's own `Game_Conflicts.txt`.

| Case                         | Expected                                                    | Asset · key                                         |
| ---------------------------- | ----------------------------------------------------------- | --------------------------------------------------- |
| Clean line                   | no finding (control)                                        | `ST_FixtureProblemLines` · `Clean`                  |
| Renamed argument             | `format_argument_renamed` (fr `{Quantité}`)                 | `ST_FixtureProblemLines` · `RenamedArgument`        |
| Dropped argument             | `format_arguments` (de)                                     | `ST_FixtureProblemLines` · `DroppedArgument`        |
| Added argument               | `format_arguments` (ja `{PlayerName}`)                      | `ST_FixtureProblemLines` · `AddedArgument`          |
| Optional argument            | `format_arguments` (de) only without `optionalArguments`    | `ST_FixtureProblemLines` · `OptionalArgument`       |
| Dropped tag                  | `rich_text_tags` (de)                                       | `ST_FixtureProblemLines` · `MissingTag`             |
| Added tag                    | `rich_text_tags_added` (de)                                 | `ST_FixtureProblemLines` · `AddedTag`               |
| Tag case changed             | `rich_text_tag_case` (fr)                                   | `ST_FixtureProblemLines` · `TagCase`                |
| Optional tag                 | `rich_text_tags_added` (fr) only without `optionalTags`     | `ST_FixtureProblemLines` · `OptionalTag`            |
| Unbalanced tag               | `rich_text` (de)                                            | `ST_FixtureProblemLines` · `UnbalancedTag`          |
| `//` separator dropped       | `segment_separator` (de) with its `separator`               | `ST_FixtureProblemLines` · `Separator`              |
| Edge whitespace              | `whitespace` (de)                                           | `ST_FixtureProblemLines` · `EdgeWhitespace`         |
| Interior line break dropped  | `line_breaks` (fr)                                          | `ST_FixtureProblemLines` · `LineBreak`              |
| Much shorter translation     | `length_outlier` (de)                                       | `ST_FixtureProblemLines` · `LengthOutlier`          |
| "skip" as translation        | `placeholder_translation` (fr)                              | `ST_FixtureProblemLines` · `PlaceholderTranslation` |
| Empty translation            | `empty_translation` (de)                                    | `ST_FixtureProblemLines` · `EmptyTranslation`       |
| Literal `\n` in translation  | `po_escape_safety` (de; its PO entry is blank)              | `ST_FixtureProblemLines` · `PoEscape`               |
| Source changed after import  | `outdated_translation` (de, fr, ja)                         | `ST_FixtureProblemLines` · `Beacon`                 |
| Only CRLF changed to LF      | `source_line_endings_changed` (de, fr, ja)                  | `ST_FixtureProblemLines` · `TornPage`               |
| "Back" under three keys      | `duplicate_source`; `inconsistent_translation` (de, 2 to 1) | `ST_FixtureProblemLines` · `BackFrom*`              |
| TODO, Lorem ipsum, TBT       | `placeholder_text`; TODO is also the rule file's term       | `ST_FixtureProblemLines` · `Placeholder*`           |
| Unclosed tag, `</b>` closing | `source_markup`                                             | `ST_FixtureProblemLines` · `Markup*`                |
| Leading and doubled spaces   | `source_whitespace`                                         | `ST_FixtureProblemLines` · `Source*Space`           |
| "1,000", "00:30"             | `number_only_text`                                          | `DT_FixtureItems` · `Price`, `Timer`                |
| Invariant cell, keyed column | `culture_invariant_text`                                    | `DT_FixtureItems` · row `CellarKey`                 |
| Row re-keyed after gather    | Key changed: `Moonstone` → `MoonstoneRelic`                 | `DT_FixtureItems` · row `Moonstone`                 |
| Two tables, one namespace    | `string_table_key_collision`; Same key, different text      | `ST_FixtureMenuA`/`ST_FixtureMenuB` · `Resume`      |
| Menu labels over budget      | `character_budget`; de `localization_character_budget`      | `ST_FixtureMenuB` · `Resume`, `Quit`                |
| Row set by key, edited       | Same key, different text                                    | `DT_FixtureQuestLog` · `QuestIntro`                 |
| Branched widget, edited      | Same key, different text                                    | `WBP_FixtureObjective`(`_Copy`) · `ObjectiveTitle`  |
| Edited, not compiled         | Blueprint not compiled since edit (`compiled_copy_differs`) | `WBP_FixtureStaleCompile` · `StaleHint`             |
| Variable category            | Editor text; out of scope, editor-only data not gathered    | `WBP_FixtureObjective` · `ObjectiveCategory`        |
| Excluded folder              | Out of scope, outside gather paths                          | `Excluded/DA_FixtureExcluded` · `OverlayLabel`      |
| Self-serializing struct      | Partly read package: gathered text the reader cannot decode | `DA_FixturePartlyRead` · `RewardLabel`              |

The branched widget is built twice with the same keys, as a file-level copy (a Perforce branch or
integrate) edited on its own keeps them. The quest log's two rows are given one key directly. Neither
comes from copying inside the editor: a Content Browser Duplicate gives every text a new key, and
a copy retyped in the same package gets a new key too (see
[Game Text identity cases](#game-text-identity-cases)). The
stale widget is compiled, its designer text block is edited, and it is saved without compiling.
The pinned counts also hold what the cases imply: every untranslated foreign line and every
outdated line has an empty PO `msgstr` (`empty_translation`), untranslated lines of a source with
edge spaces report `whitespace`. The re-keyed row and its old gathered key describe the same
place, so their pairing is no longer reported as Same text, other key (`duplicate_source`);
the key change remains visible until the next gather. The test reads package records, as the index
does, so Blueprint compiled copies fold into their places.
`DA_FixturePartlyRead` keeps text in `FUEShedFixtureNativeText`, a struct with its own serializer
(`UEShedGameTextProblemTypes.h`, outside the parser source model's headers). Unreal's gather walks
its properties; the reader cannot decode its bytes, so the gather table has a site it cannot find.
`PoEscape`'s German PO entry is blanked after export because a PO file cannot carry a literal
`\n`: Unreal's PO import turns it into a line break. Translations of `Moonstone` stay under the old
key; the re-keyed row is not gathered.

## Game Text identity cases

The `GameTextActions` target (native `en`, foreign `de`) records what Unreal does to text ids when
text is copied, so that actions which give text a new id or merge ids can be tested against real
behavior. It gathers `Content/Fixture/GameTextActions/*` with Unreal's default gather cache and
without editor-only data. Assets are under `/Game/Fixture/GameTextActions/`.

No text gets a chosen key. Each is typed as the details panel and graph pins type it:
`TextNamespaceUtil::GetTextIdForEdit` keeps the current id only when no other text in the package
uses it, otherwise it makes a GUID key, inside the package's localization namespace. Copies use
the editor's own paths: `FDataTableEditorUtils::DuplicateRow`, node paste
(`FEdGraphUtilities::ImportNodesFromText`, then a new node GUID, as `PasteNodesHere` does) and
`IAssetTools::DuplicateAsset`. A branch is a plain file copy made without loading the package, as
a Perforce branch or integrate makes.

`pnpm fixture:generate-game-text-actions` builds the editor and runs each stage in a fresh process:
author the assets and target settings, copy inside packages, duplicate assets, branch, edit the
branch, slice 2, gather, reports, source gather, then record evidence. It resets only
`Content/Localization/GameTextActions`, `Content/Localization/GameTextActionsSource`,
`Content/Fixture/GameTextActions` and its `Content/__ExternalActors__` folder. The committed
content packages are generated with UE 5.7. For 5.8,
set `UE_SHED_LOCALIZATION_FIXTURE_ROOT` to a disposable copy and pass this checkout's
`FixtureExpected/game-text-actions` as the output directory.

`FixtureExpected/game-text-actions/evidence.ue<version>.json` is Unreal's own gather table for every
package, from `FPropertyLocalizationDataGatherer`, with each package's localization namespace.
Keys are GUIDs, so the evidence changes with every generation. The authored
[`expected-cases.json`](FixtureSource/GameTextActions/expected-cases.json) states only relations:
whether two places share an id and whether their packages share a localization namespace.
`game-text-actions-fixture.integration.test.ts` checks both engines' evidence against it, compares
Unreal's `GameTextActions_Conflicts.txt`, and checks that the saved-package reader finds every
runtime text Unreal gathers, apart from pinned gaps.

| Assets            | Where the text lives                                                   |
| ----------------- | ---------------------------------------------------------------------- |
| `DT_ActionRows`   | DataTable rows `Lantern`, `Rope` and their duplicates                  |
| `DA_ActionNotes`  | Data asset property                                                    |
| `BP_ActionSign`   | Variable default, Print Text literal in BeginPlay, TextRender template |
| `WBP_ActionPanel` | Widget designer text block                                             |
| `*_Duplicate`     | Content Browser Duplicate of each; the widget's copy is retyped        |
| `Branched/*`      | File copy of each; the data asset, a row and the widget are retyped    |

Slice 2 (`Slice2/`, Plan 058 A4) adds the places slice 1 leaves out:

| Assets                      | Where the text lives                                                                |
| --------------------------- | ----------------------------------------------------------------------------------- |
| `ST_IdentityTable`          | String Table `IdentityTable` with entries `Welcome` and `Farewell`                  |
| `DA_IdentityReferences`     | Typed text, a String Table reference and culture-invariant text                     |
| `BP_IdentityLiterals`       | Print Text literals of each saved kind: typed, culture invariant, table             |
| `BP_IdentityParent`         | A text variable default                                                             |
| `BP_IdentityChildInherits`  | A child Blueprint that inherits the parent's default unchanged                      |
| `BP_IdentityChildOverrides` | A child Blueprint whose Class Defaults retype it                                    |
| `L_IdentityLevel`           | A TextRender actor in a level                                                       |
| `L_IdentityWorld`           | A TextRender actor saved as a World Partition external actor (`__ExternalActors__`) |

The slice-2 stage runs after `EditBranch`, and `Evidence` also records the folder's maps and their
external actor packages. `expected-cases.json` marks slice-2 cases with `"slice": 2`, lists the
places Unreal does not gather in `notGathered`, and records in `evidenceSlices` which slices each
engine's evidence covers. Both engines' evidence covers slice 2. Slice 2 was added to the committed
content by running only its stage, the gather, reports and evidence on UE 5.7, so slice 1's packages
and evidence are unchanged. The UE 5.8 evidence comes from a separate complete generation in a
disposable project; its GUIDs are independent of the committed UE 5.7 content.

To compare newly generated saves with their own engine's evidence, set
`UE_SHED_GAME_TEXT_ACTIONS_FIXTURE_ROOT` to that disposable project and
`UE_SHED_GAME_TEXT_ACTIONS_FIXTURE_ENGINE` to `5.7` or `5.8`, then run
`node scripts/test.ts packages/game-text/src/game-text-actions-fixture.integration.test.ts`.
Each disposable project must also contain the other engine's evidence file, because the relation
checks cover both files. The default test uses committed UE 5.7 content and evidence.

C++ `LOCTEXT` is gather-only: `FixtureSource/GameTextActions/GameTextActionsLoctext.cpp` is not
compiled, and `GameTextActions_Source.ini` gathers it with `GatherTextFromSource` into its own
`Content/Localization/GameTextActionsSource` manifest, so the asset gather and its evidence are
unchanged. The saved-package reader never sees C++ text; the test checks only what Unreal gathers.
Unreal joins a dotted `LOCTEXT` namespace into one id namespace and records a repeated `LOCTEXT`
with the same id and text once, at its first place.

`FixtureExpected/game-text-actions/ue5.8-saved/BP_IdentityLiterals.uasset` retains the small Blueprint
from the separate UE 5.8 generation. Its typed literal includes the translator note
"A lit lantern, not a command". The portable Rust regression reads both engines' real saved
Blueprints, checks complete graph-pin decoding, and checks typed, culture-invariant and String
Table literals in compiled bytecode, including the UE 5.8 translator note. Synthetic malformed
and framing tests remain separate. Slice 2 found that the graph pin reader did not decode a pin
holding a String Table reference (FText history 11); it now does, as tagged text properties do.

What UE 5.7 and UE 5.8 do:

- **A duplicated row and a pasted node keep their ids.** Retyping one copy gives it a new key.
- **Content Browser Duplicate gives every text a new key** in a new package namespace, and splits
  ids the original shared.
- **A branch keeps every id**, package namespace included. A branch copy retyped on its own keeps
  its key, so the data asset and the widget collide with their originals: they are the only two
  entries in Unreal's conflict report. The branched `Lantern` row gets a new key when retyped,
  because `Lantern_Copy` uses the same id in that package.
- **A compiled literal follows its pin.** The Print Text pin and the compiled BeginPlay bytecode
  hold the same id.
- **Only typed literals are gathered from bytecode.** A culture-invariant literal is not gathered,
  and a String Table reference is gathered from the table, as are String Table references in
  properties. A typed text with the same source as a table entry keeps its own id.
- **A child Blueprint that inherits a default unchanged gathers nothing for it**; the parent's
  package gathers it. Retyping it in the child's Class Defaults gives it a new key in the child's
  package namespace.
- **Level and World Partition actors are gathered where they are saved.** The external actor's
  text is gathered from its own package under `__ExternalActors__` (with the map's path as its
  site), and Unreal's gather picks it up even though the gather paths name only the map's folder.

The reader finds every runtime text Unreal gathers here, including the Print Text literals it
reads from `ExecuteUbergraph` bytecode; `readerGaps` pins any it misses and is empty. A file-level
copy keeps its original saved package name, and the reader still reports that name as the copy's
object path, where Unreal uses the file's location (`Branched/...`).

## Large World Partition map

Run `pnpm fixture:generate-world-partition` to build, generate, and verify
`/Game/Fixture/WorldPartition/L_WorldPartitionStress` in a fresh Unreal commandlet process.
This opt-in fixture contains 5,120 spatially loaded mesh actors across 4 km × 4 km:
1,024 rolling-height ground tiles, 2,048 buildings, 1,024 cone trees, and 1,024 sphere props.
Buildings, vegetation, and props have separate editor Data Layer assets; ground stays outside them.
One non-spatial directional light illuminates the map. Geometry uses stock engine meshes.
The terrain is stepped mesh terrain, not Landscape; this does not cover Landscape streaming,
HLOD generation, runtime streaming, or pixel-level capture completeness.

The generator and capture presets are checked in; generated map, Data Layer assets, and external
actor packages are ignored. Existing maps are verified without overwriting local edits. Use a clean
fixture checkout to regenerate a modified or incomplete map. Normal `fixture:generate` and
`fixture:verify` retain their small-fixture scope.

Verification checks the saved descriptor population and Data Layer assignments, then loads and
unloads three distant 400 m × 400 m areas independently. Each area must register exactly 61
actors while the remaining thousands stay unregistered. Releasing each loader must unregister
its actors without dirtying the map. This tests editor selective loading; it does not imply that
Unreal immediately garbage-collects the released objects.

Capture presets are in [world-partition-capture-areas.json](FixtureSource/world-partition-capture-areas.json).
Coordinates are centimeters; region extents are half sizes. Resolve an actor by its stable label
from a fresh world plan before constructing an actor-context request: regenerated actor GUIDs are
not stable. Use `world.describe` identity and `@ue-shed/world` preparation with the chosen region,
then `renderPreparedCamera` with `preserve_loading`. These regions include surrounding ground and
neighboring geometry, not just the subject actor. Data Layer asset paths are listed in the presets.

To open it with the companions enabled:

```powershell
$env:UE_SHED_FIXTURE_AUTHORING_MAP = "/Game/Fixture/WorldPartition/L_WorldPartitionStress"
pnpm fixture:launch-authoring
```

## Requirements

- Unreal Engine 5.7 installed through the Epic Games Launcher on any drive, or an explicit engine
  root supplied through `UE_SHED_UNREAL_ENGINE_ROOT`.
- Visual Studio 2022 with the Unreal Engine C++ workload on Windows.

The local UE 5.7 installation is a development baseline, not a runtime product default. The fixture
runner discovers a matching Launcher installation or uses explicit configuration.

## Commands

From the repository root:

```powershell
pnpm fixture:build
pnpm fixture:generate
pnpm fixture:verify
pnpm fixture:snapshot .tmp/live-snapshots
pnpm fixture:evidence .tmp/uasset-evidence
pnpm test:uasset-conformance
```

`fixture:generate` compiles the project and regenerates the committed DataTables from JSON under
`FixtureSource/Authoring`. `fixture:verify` loads the committed assets in a fresh commandlet
process and compares their row structures and row names with `fixture-contract.json`, without
regenerating them. Use `fixture:generate` explicitly when changing fixture assets.

The fixture enables the separately packaged core and authoring companions plus stock Remote Control.
Remote Control binds to loopback on ports 30001 and 30002. A full editor used for live HTTP tests
must retain rendering capability; `-RenderOffScreen` is suitable, while `-NullRHI` intentionally
prevents Unreal's web Remote Control module from starting. Commandlet conformance remains headless.
The fixture explicitly disables Unreal's **Use Less CPU when in Background** setting. This is
required for a foreground Workbench to receive moving PIE actors; it is a fixture-only live
observation setting, not a UE Shed runtime requirement.

`fixture:evidence` loads the saved fixtures in a fresh commandlet and writes three independent evidence
sets: shared authoring snapshots under `authoring/`, parser implementation targets under
`parser-targets/`, and the level property view under `levels/`. The checked-in target shapes in
`FixtureExpected/parser-targets` cover StringTable namespace, entries, and nested metadata,
localized-text DataAsset, Texture2D, and Enhanced Input semantics. Emit and compare evidence from the committed assets through
`test:uasset-conformance`; use `fixture:generate` explicitly for asset regeneration and do not hand-edit
the expected shapes.

`levels/L_CameraLoad.json` is the editor-side view of the fixture level: the declared property set of
every class the level instantiates, plus the property tags each of the 16,605 exports actually wrote.

That second part is recorded, not inferred. The commandlet runs Unreal's own
`SerializeTaggedProperties` for each object through an archive that records the property behind every
write, so the evidence is exact by construction. Inferring it from property flags and an archetype
comparison was tried first and was wrong three separate ways: the class default object is the wrong
delta baseline (Unreal compares against the archetype), a hand-rolled transient check misses
`CPF_SkipSerialization` (`UModel::Polys`), and even a correct flag matrix still over-reports
properties the editor mutates during load. Do not replace the recorder with a flags-based
approximation.

The parser is then held to that evidence exactly: it must decode every recorded tag and must never
report one that was not recorded. `FixtureExpected/level-decode-gaps.json` pins the result, and
`undecodedByClass` is empty — the parser decodes every tagged property on disk in this level. Its
`postLoadMutatedByClass` entry is the one editor-side artifact, explained inline in that file.

`test:uasset-conformance` is the complete saved-package lane. It verifies committed assets
in a fresh Unreal process without regenerating them, emits evidence in another process, and
structurally compares every
DataTable and CompositeDataTable against the Rust parser. It also rejects drift between real Unreal
and the four checked-in parser target shapes, and rejects drift in level decode coverage: the parser
must decode every property tag Unreal wrote, must never report one it did not, and must match the
pinned counts exactly.

`fixture:apply` and `fixture:save` are low-level conformance runners for checked-in protocol requests.
Normal users should use the public libraries or the `ue-shed authoring` CLI flows.

## Contract

[`fixture-contract.json`](fixture-contract.json) is readable without launching Unreal. It declares
the contract version, engine baseline, asset paths, row structures, source definitions, expected row
names, and the field families each table exercises.

Generated build products, editor state, and locally installed plugin binaries are ignored. The
generated `.uasset` files are committed together with their reviewable JSON sources so contributors
can validate and reproduce them.

`/Game/Fixture/Blueprints/BP_GraphFixture` is a UE 5.7 Actor Blueprint with a saved BeginPlay event
linked to a function call. It protects the portable graph projection's node, position, pin, default,
and link decoding without relying on a studio project. The commandlet's `-BlueprintOnly` flag
regenerates just this package.

## Camera / Map Review map

`/Game/Fixture/Cameras/L_CameraLoad` is regenerated by the fixture commandlet. It includes:

- Sky atmosphere, realtime-capture sky light, directional sun, and height fog
- A multi-piece opaque `ReviewSubject` building, a translucent review subject for depth-assessment
  limitation coverage, and a stable `ReviewOccluder` actor for explicit Clear-capture coverage
- Ten Map Review gallery subjects plus explicit occlusion bays, offset 10,000 units along X
  beyond the observation grid. The live authoring, framing, Clear-capture, and recording flows
  use these actors in the same map and share its sky, sunlight, fog, and colored materials.
- 4,096 observation actors in three recognizable families (World Scout density at the stream max):
    - **UEShedFixtureStationary** — 3,278 slate cubes that stay put (tick disabled in PIE)
    - **UEShedFixtureFlying** — 409 cyan spheres on airborne orbits
    - **UEShedFixtureIntermittent** — 409 amber cylinders that cycle visibility
- 32 camera sources bound to the first 32 movers (unchanged camera-load schedule max). Camera 01's
  mover is attached to the next mover, providing a conventional-level nested attachment chain.

## Offline Map Review map

`/Game/Fixture/Offline/L_OfflineWorld` is a tiny World Partition map committed with six external
actor packages. It is deliberately separate from the live camera map: the showcase reads its map
package and exact `Content/__ExternalActors__/Fixture/Offline/L_OfflineWorld` subtree from disk,
including a direct cross-package attachment whose resolved location and scale depend on its parent
transform. It needs no editor, Remote Control endpoint, or fixture plugin capability.

`pnpm showcase` exposes this map and the ordinary `L_CameraLoad` level in Map Review through
`UE_SHED_SAVED_WORLD_MAPS`. This keeps the World Partition sample visible while also proving that
offline review accepts a conventional level package.

## Native parser coverage

`Content/Fixture/ParserNative` contains three curve assets, a two-bone Skeleton, a DataAsset with
float/double/empty channels and tagged/native/null/unsupported InstancedStruct values, and a real
Level Sequence with float and double tracks. Source inputs are in `UEShedNativeParserTypes.h` and
`UEShedNativeParserFixture.cpp`. Package annotations cover root/object maps, empty values and Unicode.

`BP_MeshComponents`, generated by `UEShedMeshComponentFixture.cpp`, holds instanced,
hierarchical, foliage and plain static mesh component templates, with override vertex colours and
painted vertices on mesh-less components so neither save nor load rewrites them. The verify pass
writes `mesh-components.json` from the loaded components' instance, custom data, cluster tree and
LOD colour APIs, plus the Cube's LOD 0 vertex count for the host-supplied mesh check.

`MT_Native`, generated by `UEShedMorphTargetFixture.cpp`, is a standalone morph target with two
LODs whose deltas sit on both sides of the codec's position and tangent ranges. The verify pass
round-trips each LOD through the engine's own `UE::MorphTargetVertexCodec::Encode` and `Decode` at
the default tolerance and writes `morph-targets.json` with the deltas that came back clamped.

`BS_Native` and `BS_Defaults`, generated by `UEShedBodySetupFixture.cpp`, are standalone body
setups: one with every simple shape kind, a non-default trace flag, double-sided geometry and a
named profile, the other with nothing set. `body-setups.json` records the loaded shapes and the
body's trace flag, profile, collision and object type.

`CV_Eval`, generated by `UEShedCurveEvalFixture.cpp`, is a vector curve whose three channels cover
what the native float, vector and colour curves don't: oscillate, cycle-with-offset, constant and
none extrapolation, auto and user tangents, one-sided tangent weights and an empty curve. The
verify pass evaluates every channel of `CF_Native`, `CV_Native`, `CC_Native` and `CV_Eval` with
`FRichCurve::Eval` in a fresh process, inside and outside the keyed range, and writes
`curve-samples.json`.

`LS_Discrete`, generated by `UEShedDiscreteSequenceFixture.cpp`, adds bool, visibility, integer,
byte and enum sections, default-only and empty channels, negative frames, full int32/uint8 values,
and an explicit inversion flag. Fresh-process channel getters supply independent key/default
evidence. Saved default flags and key arrays may be elided; the projection retains that absence
instead of inferring effective values from class defaults.

The DataAsset also includes populated/empty/nested property bags, array values, type/object
references, Unicode metadata, and a bag inside InstancedStruct. UE 5.8 adds a Name-to-Int32 map.
`UEShedPropertyBagFixture.cpp` constructs these through Unreal's property-bag API. `A_Native` and
`UEShedAnimationParserFixture.cpp` add two bone tracks, a float curve, a notify, saved rational frame
rate, and root-motion settings. Fresh-process evidence uses property-bag getters and animation-data
model APIs, independently of the parser's byte representation.

Build `UEShedFixtureEditor`, run the fixture commandlet with `-NativeParserOnly`, then run a new
process with `-NativeParserOnly -VerifyOnly -NativeParserEvidence=<directory>`. Only accept the
second process's `native-coverage.json`; commit it under `FixtureExpected/parser-targets` with the
saved assets. Set `UE_SHED_NATIVE_EVIDENCE_DIR` to that directory and run
`cargo test -p uasset-inspection --test native_coverage` to compare with the fresh evidence.
Full fixture and conformance commands include this coverage; ordinary Rust and WASM tests need
no installed engine.

`LS_SavedDetails`, generated by `UEShedSavedSequenceFixture.cpp`, covers shared section settings,
manual easing, additive blend evidence, Unicode/empty string keys, a default-only string channel,
object keys with an explicit null, and three camera cuts with local/external binding scopes. Loaded
API evidence includes possessable/spawnable identity, object templates and cut ranges. Camera actor
and component native suffixes intentionally keep the recursive reference inventory partial.

`LS_SavedDetails` also covers inherited actor/component native data: a camera component saves two
modified member references, the root scene component saves an empty list and the conditional static
bounds marker. Independent reload evidence uses `GetUCSModifiedProperties` and saved scene settings;
both engine matrix lanes regenerate these bytes independently.
