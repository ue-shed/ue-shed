# UEShedAuthoring

The separately enabled editor capability for live DataTable snapshots, bounded transactional Apply,
operation-result lookup, and explicit Save. Its reflected functions carry the shared versioned JSON
contract over stock Remote Control. Apply preflights semantic fingerprints, supports the five
canonical command shapes across several tables, restores every table if any command fails, and keeps
a bounded operation-result cache so clients never need to replay uncertain mutation.

One Apply holds at most 1,024 commands, 16 tables and 1 MiB of request characters by default. A
project raises them in its editor config (for example `Config/DefaultEditor.ini`); UE Shed Core
advertises the same values as the manifest's `authoringLimits`, so TypeScript callers follow them:

```ini
[UEShed.Authoring]
MaxCommands=1024        ; 1 to 1000000
MaxPayloadBytes=1048576 ; 1 to 268435456
MaxTables=16            ; 1 to 10000
```

Snapshots include known field defaults from an independently initialized row struct, including
native constructors and authored Blueprint struct defaults. Values use the same typed codec as
rows and Apply. Properties the codec cannot fully represent retain `unknown` defaults.

Rows and field descriptors name a field by its authored name. From snapshot 2.4 each descriptor,
nested struct members included, also carries `propertyName`: the property's FName, which saved
packages and saved-package property paths use. The two differ for Blueprint (User Defined) struct
members, such as `DisplayName` and `DisplayName_2_<guid>`. Commands accept either name; the FName
resolves directly. Values and the fingerprint are unchanged.

Text values carry an `identity` alongside the display string: `localized` (namespace, key, and
source string), `string_table` (table id and key), `culture_invariant`, `none`, or `generated`.
Apply 1.2 writes text from its identity. A localized write keeps the given namespace and key, or
mints a new key in the table package when the key is omitted; a string-table write must name an
existing entry; generated text (formatted, numeric, and other derived histories) is read-only, and
defaults containing it stay `unknown`. Apply 1.1 requests compare and write display strings only,
and rewriting an unchanged display string leaves the existing text identity in place.

Apply 1.3 adds a `cause` to a `command_failed` error, naming why the command failed (for example
`stale_cell`, `unknown_row`, `rename_conflict` or `expected_enum`); `code` stays `command_failed`.

Save 1.2 reports each package that failed with a `code`: `table_not_found` when the DataTable
could not be loaded, `save_failed` when Unreal could not save the package. A package file that
is read-only, as a file under source control is until it is checked out, fails with `save_failed`
and a message that says so. Save never checks a file out or prompts for it.

The table fingerprint leaves text identity out, so Apply 1.1 clients still match it. Apply 1.2
checks identity per command instead:

- `set_cell` compares its `oldValue`, identity included;
- `remove_row` compares the reviewed `row` with the live row, identity included. Text nested in
  structs, arrays, sets and maps is compared too, and each identity stays tied to its map key or
  set element. If a key or string-table reference changed since review, the removal is a
  conflict, even when the display text is the same.

Both comparisons read `float` values as Unreal stores them, rounded to 32 bits. A draft can
therefore name a float it wrote earlier in the same Apply.

Apply tells open DataTable editors about its changes through Unreal's DataTable editor
notifications, so an open table shows the applied or restored rows without another edit. Each
table in the plan gets one `RowData` pre-change before its commands run and one post-change after
it commits or rolls back. Row add, remove, rename and move send their own `RowList` pair through
`FDataTableEditorUtils`, and rollback sends a `RowList` pair around restoring the table.

`FindActorsReferencingRow(RequestJson, ResultJson)` implements
`unreal-authoring-actor-references` version 1.0. The request selects an already-loaded editor or PIE
`worldObjectPath`, an already-loaded `tableObjectPath`, and an existing `rowName`, plus explicit
`maxActors` (1–100000) and `maxResults` (1–10000). It examines loaded actors and their components,
including nested structs, static arrays, arrays, sets, and map keys and values. It does not load
worlds or assets, switch editor worlds, or traverse unrelated UObject references.

Results contain actor object paths, the scanned actor count, and `isComplete`. The optional
`maxPropertyVisits` (1–100000000, default 1000000) bounds the reflected properties read across the
whole scan; big worlds and actors with large arrays reach the default first. Depth (64), request
characters (16384), and output path characters (4194304) are additionally bounded. A reached scan
bound returns `status: "ok"`, `isComplete: false`, and a `scan_limit` diagnostic naming the limits a
caller can raise. Invalid targets or requests return `status: "rejected"` with typed errors. Results
describe currently loaded actors only; unloaded World Partition actors are outside this query.

Requests are also capped at 16384 UTF-8 bytes, so multibyte characters cannot bypass the transport
payload bound.

Native automation tests `UEShed.Authoring.Defaults` and `UEShed.Authoring.ActorReferences` create
transient tables, Blueprint structs, worlds, actors, and components, and verify that read operations
preserve row values and dirty state. `UEShed.Authoring.DefaultsCodec` creates a row through the
actual command decoder using the snapshot defaults, and `UEShed.Authoring.TextIdentity` covers
localized, minted, string-table, culture-invariant, generated, and Apply 1.1 text writes.
`UEShed.Authoring.EditorNotifications` listens like an open DataTable editor and checks the
notifications for a cell edit, an added row, and a rolled-back Apply. The plugin gate passes
shared wire fixtures via `-UEShedAuthoringContractFixtures=<directory>`.
