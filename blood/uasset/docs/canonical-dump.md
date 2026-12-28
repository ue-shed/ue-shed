# Canonical dump, format version 2

Two parsers agree when their dumps of the same package list are byte-identical. The Rust side is
`tools/benchmarks/uasset-decode/src/bin/canonical-dump.rs`; `compare-dumps.py` beside its
`Cargo.toml` compares two dumps, and `run-dump.py` runs a tool in several processes. This document
alone defines the output.

## Command line

```
canonical-dump --list <file> [--mode hash|full] [--text-filter]
               [--start <index>] [--end <index>]
               [--package <index> [--export <index>]]
```

- `--mode hash` (default) prints hashes; `--mode full` also prints the values.
- `--start` and `--end` select the list lines from `--start` (default 0) up to, not including,
  `--end` (default the number of lines). Indexes in the output are always those of the whole list.
- `--package` prints only that list line. It cannot be combined with `--start` or `--end`.
- `--export` needs `--package` and prints only that export: no `header` lines, but the `package` and
  `end` lines stay. Exports before it are still decoded, in the same session.
- A selection that is empty or reaches outside the list is an error. So is an `--export` the package
  does not have, or one of a package that does not parse; that run stops without an `end` line.
- `--text-filter` decodes with the policy of `uasset_inspection::projection::TextDecodeFilter`
  (`crates/uasset-inspection/src/projection.rs`). Without it there is no property filter.
- The Rust tool also takes `--coverage <file>`, which counts the tags written. A port needs no such
  option.

The dump goes to stdout. Diagnostics go to stderr and are not compared. Parser errors and panics do
not change the exit code, which is 0; every error in the arguments, the selection or the list makes
it nonzero.

## Package list

UTF-8, one entry per line, LF or CRLF. Every line counts, from index 0; an empty line is an error.
Numbers are decimal digits only, without a sign.

| Line                             | Change made in memory after reading the file       |
| -------------------------------- | -------------------------------------------------- |
| `<path>`                         | none                                               |
| `<path>\ttrunc\t<len>`           | keep the first `len` bytes                         |
| `<path>\txor\t<offset>\t<mask>`  | xor the byte at `offset` with `mask` (0 to 255)    |
| `<path>\tu32\t<offset>\t<value>` | write `value` as 4 little-endian bytes at `offset` |

A `trunc` to the file's length or beyond leaves the file unchanged; it does not pad. An `xor` or
`u32` that does not fit inside the file changes nothing. Offsets and lengths are u64.

## Bytes

Output is ASCII. Every line is one JSON array without spaces, ended by a single LF on every
platform.

| Type     | Written as                                                                  |
| -------- | --------------------------------------------------------------------------- |
| integer  | decimal, `-` if negative, no leading zeros, full 64-bit range               |
| `bool`   | `true` or `false`                                                           |
| `f32`    | string of 8 lowercase hex digits: the IEEE-754 bits, most significant first |
| `f64`    | string of 16 lowercase hex digits, likewise                                 |
| `string` | JSON string, escaped as below                                               |
| `T?`     | `null` when absent, otherwise `T` with no wrapper                           |
| `[T]`    | array in stored order; `[]` when empty                                      |
| `map<T>` | `[[key,T],...]`, keys are strings in ascending order of their UTF-8 bytes   |
| struct   | array of its fields in the order given below                                |
| name     | an enum without payloads: a string such as `"malformed_data"`               |
| tagged   | an enum with payloads: `["tag",payload,...]`, or `["tag"]` without any      |

String escapes: `"` is `\"`, `\` is `\\`, and U+0020 to U+007E are literal, including `/`.
Everything else, including U+007F, is `\u` and 4 lowercase hex digits per UTF-16 code unit, so a
character above U+FFFF is a surrogate pair. There are no short escapes such as `\n`. Strings are
never trimmed, normalized or repaired.

Floats are the bits of the decoded value. Where the model holds an `f64` for a saved `f32` (vectors
and rotators in old packages), the bits are those after conversion, which makes a signalling NaN
quiet and keeps the rest of its payload.

| Value         | Output                          |
| ------------- | ------------------------------- |
| `1.0_f32`     | `"3f800000"`                    |
| `-0.0_f64`    | `"8000000000000000"`            |
| `a"é` LF `😀` | `"a\"\u00e9\u000a\ud83d\ude00"` |

## Lines

```
["dump",2,<filter>]
["package",<index>,<path>,<mutation>,<size>,<input_sha256>,<status>,<error_kind>,
    <exports>]
["header",<index>,<section>,<result>,<error_kind>,<bytes>,<sha256>]
["export",<index>,<export>,<class_path>,<result>,<error_kind>,<bytes>,<sha256>]
["end",<index>,"done"]
```

The `package` line is broken here only to fit the page.

In full mode, `header` and `export` lines have the value as one more element after the hash.
`sha256` is the lowercase hex SHA-256 of the value's canonical bytes exactly as full mode prints
them, with nothing added; `bytes` is their count.

**dump** is the first line of every run, the prologue. Write and flush it once the arguments, the
selection and the list have been checked, before reading the first package. `<filter>` is `"all"`,
or `"text"` with `--text-filter`.

**package** comes once per selected list line, in list order:

- `path` is the path text of the list line.
- `mutation` is `null`, `["trunc",len]`, `["xor",offset,mask]` or `["u32",offset,value]`, echoed even
  if it changed nothing.
- `size` is the byte count after the mutation, or `null` when unreadable.
- `input_sha256` is the lowercase hex SHA-256 of the bytes after the mutation, or `null` when
  unreadable. It shows that both tools parsed the same input.
- `status` is the result of `Package::parse`: `"ok"`, `"error"`, `"panic"`, or `"unreadable"` when
  the file could not be read.
- `error_kind` is the `PackageErrorKind` for `"error"`, otherwise `null`.
- `exports` is the number of exports for `"ok"`, otherwise `null`.

**header** follows. When `status` is `"error"` there is one, with section `"parse_error"` and value
`["error",PackageError]`. When it is `"ok"` there are eight, in this order:

| Section               | Value inside `["ok",...]`                                                                                                    |
| --------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| `"summary"`           | `PackageSummary`                                                                                                             |
| `"names"`             | `[string]`                                                                                                                   |
| `"soft_object_paths"` | `[string]`                                                                                                                   |
| `"imports"`           | `[Import]`                                                                                                                   |
| `"exports"`           | `[Export]`                                                                                                                   |
| `"metadata"`          | `PackageMetadata?`, from `Package::read_metadata`                                                                            |
| `"dependencies"`      | `[PackageDependency]`, from `Package::asset_registry_dependencies` with the summary's own `package_name` as the package name |
| `"gatherable_text"`   | `[GatherableText]?`, from `read_gatherable_text`                                                                             |

The last three can fail on their own, and the package's other lines still follow:

| `result`  | Value                    | `error_kind`       |
| --------- | ------------------------ | ------------------ |
| `"ok"`    | `["ok",...]`             | `null`             |
| `"error"` | `["error",PackageError]` | `PackageErrorKind` |
| `"panic"` | `["panic"]`              | `null`             |

The statuses `"panic"` and `"unreadable"` have no `header` lines.

**export** comes once per export, in table order, only when `status` is `"ok"`. All exports of a
package are decoded in that order by one `AssetDecodeSession` with the embedded source model.
`class_path` is `Export.class_path`, a string or `null`.

| `result`    | Value                      | `error_kind`     |
| ----------- | -------------------------- | ---------------- |
| `"decoded"` | `["decoded",DecodedAsset]` | `null`           |
| `"skipped"` | `["skipped"]`              | `null`           |
| `"error"`   | `["error",AssetError]`     | `AssetErrorKind` |
| `"panic"`   | `["panic"]`                | `null`           |

**end** closes every package, whatever its status. Flush the output after it, before reading the
next package.

### When the process dies

The Rust tool catches a panic, writes `"panic"` for that package, header section or export, and
goes on, with a new session for later exports. A process that cannot catch its traps needs a driver,
such as `run-dump.py`. The driver starts the tool on lines `s` to `e` (`--start s --end e`) and
looks at what it wrote before it ended:

- **No complete `dump` line.** The process never started its work: a missing file, bad arguments or
  a crash at startup. No package is to blame. This is a driver error.
- **Some selected package has no `end` line.** Let `k` be the lowest such index. Package `k` was
  killed, whether or not its `package` line was written, and whatever the exit code.
    1. Drop a last line that has no LF, then append `["end",k,"killed"]`.
    2. If `k + 1 < e`, run again with `--start k+1`, **the same `--end e`** and the same other options,
       and append all its output, including its `dump` line.
- **Every selected package has its `end` line, but the exit code is not 0** or the process did not
  end. It failed after its last package, so again no package is to blame. This is a driver error.

A package that takes longer than the driver's time limit is handled the same way after the driver
stops the process: it is the lowest index without an `end` line. The clock restarts at every `end`
line. After a driver error there is no dump to compare.

A `dump` line inside a dump is therefore valid only directly after a `"killed"` line, and must equal
the first. To join the dumps of consecutive ranges, drop the first line of every range but the first
one. The tool itself never writes `"killed"`.

`run-dump.py --tool <tool> --list <file> --processes <n> --out <folder> [--timeout <seconds>]
[-- <tool options>]` does all this and writes `<folder>/dump.jsonl`. It exits with 0 when every
package is done, 1 when some were killed, and 2 after a driver error, without a `dump.jsonl`.

### What counts as agreement

`compare-dumps.py <list> <first> <second>` passes only if both dumps hold every line of the list,
in order, each with all its `header` and `export` lines and `["end",<index>,"done"]`, without a
panic or an unreadable file, and all compared bytes are equal. Values in a full dump are checked
against their size and hash, and compared when both dumps are full.

| Exit code | Meaning                                                                                               |
| --------- | ----------------------------------------------------------------------------------------------------- |
| 0         | pass                                                                                                  |
| 1         | different                                                                                             |
| 2         | the list or a dump breaks this format                                                                 |
| 3         | no difference, but packages are missing, incomplete, killed, panicked or unreadable                   |
| 4         | an identical selection with `--diagnose-selection`, for `--package` and `--export` runs; never a pass |

### Example

A 4.27 string table cut to two bytes, in full mode (`<fixtures>` stands for the rest of the path):

```
["dump",2,"all"]
["package",0,"<fixtures>/ST_LegacyText.uasset",["trunc",2],2,"294ff954f5e45fff43a60aa402f2885a59d87c58538f233a8f14e9b4cee5211c","error","malformed_data",null]
["header",0,"parse_error","error","malformed_data",194,"36473861af1d4efe55b474d3988f25bb8b885549993ba709b2743503f69db0c5",["error",["package_error","malformed_data",0,"Summary.Tag","requested 4 bytes with only 2 remaining",["archive_error","out_of_bounds",0,"Summary.Tag","requested 4 bytes with only 2 remaining"]]]]
["end",0,"done"]
```

Two lines of an intact table, in full and in hash mode:

```
["header",81,"dependencies","ok",null,50,"9b62d7b0f65f18901c93ed220a30bde0ff98f96b513f25c5bc5bc3a1a11ec28a",["ok",[["/Script/UEShedFixture",true,true,false]]]]
["export",81,0,"/Script/Engine.AssetImportData","skipped",null,11,"629406a5790a81045d75c95e7e5217c6a81ff7d94e2d795a604265eab792b9da"]
```

## Values

`name: type` gives the position and type of each field; only the values are written.

### Identity

- `Span` = `[offset: u64, len: u64]`
- `NameRef` = `[index: u32, number: u32]`, as stored, not resolved
- `IoHash` = string of 40 lowercase hex digits, first byte first
- `PackageIndex`, tagged: `["null"]`, `["import",u32]`, `["export",u32]`; the numbers are zero-based
  table positions

### Structs

```
Guid = [a: u32, b: u32, c: u32, d: u32]
PackageSummary = [span: Span, versions: VersionContext, custom_versions: [CustomVersion],
    saved_hash: IoHash, total_header_size: u32, package_name: string, names: TableLocation,
    soft_object_paths: TableLocation?, localization_id: string?, gatherable_text_data:
    TableLocation?, exports: TableLocation, imports: TableLocation, cell_exports: TableLocation?,
    cell_imports: TableLocation?, metadata_offset: u64?, depends_offset: u64,
    soft_package_references: TableLocation?, searchable_names_offset: u64?,
    thumbnail_table_offset: u64, import_type_hierarchies: TableLocation?, persistent_guid: Guid?,
    generations: [GenerationInfo], saved_by_engine_version: EngineVersion,
    compatible_with_engine_version: EngineVersion, compression_flags: u32, package_source: u32,
    asset_registry_data_offset: u64, bulk_data_start_offset: u64, world_tile_info_data_offset:
    u64?, chunk_ids: [i32], preload_dependencies: TableLocation?,
    names_referenced_from_export_data_count: u32, payload_toc_offset: u64?, data_resource_offset:
    u64?]
VersionContext = [legacy_file_version: i32, legacy_ue3: i32?, ue4: i32, ue5: i32, licensee: i32,
    package_flags: u32]
TableLocation = [count: u32, offset: u64]
CustomVersion = [key: Guid, version: i32, friendly_name: string?]
GenerationInfo = [export_count: u32, name_count: u32]
EngineVersion = [major: u16, minor: u16, patch: u16, changelist: u32, branch: string]
Import = [class_package: NameRef, class_name: NameRef, outer_index: PackageIndex, object_name:
    NameRef, package_name: NameRef?, import_optional: bool?, object_path: string, class_path:
    string]
Export = [class_index: PackageIndex, super_index: PackageIndex, template_index: PackageIndex?,
    outer_index: PackageIndex, object_name: NameRef, object_flags: u32, serial_size: u64,
    serial_offset: u64, forced_export: bool, not_for_client: bool, not_for_server: bool,
    inherited_instance: bool?, package_flags: u32, not_always_loaded_for_editor_game: bool?,
    is_asset: bool?, generate_public_hash: bool?, script_serialization_start_offset: u64?,
    script_serialization_end_offset: u64?, object_path: string, class_path: string?]
PackageMetadata = [root: map<string>, objects: map<map<string>>]
PackageDependency = [package: string, hard: bool, game: bool, build: bool]
GatherableText = [namespace: string, source: string, sites: [GatherableTextSite]]
GatherableTextSite = [key: string, site_description: string, is_editor_only: bool, is_optional:
    bool]
PropertyTypeName = [name: NameRef, parameters: [PropertyTypeName]]
PropertyStream = [class_extensions: ClassSerializationControlExtensions?, records:
    [PropertyRecord], terminator: Span]
ClassSerializationControlExtensions = [raw_flags: u8, overridable_operation: u8?]
PropertyRecord = [name: NameRef, type_name: PropertyTypeName, array_index: i32, flags: u8,
    property_guid: Guid?, struct_guid: Guid?, extensions: PropertyTagExtensions?, payload: Span,
    value: PropertyValue]
PropertyTagExtensions = [raw_flags: u8, override_operation: u8?, experimental_overridable_logic:
    bool?]
TextValue = [source: string, history: TextHistory]
NamedTextFormatArgument = [name: string, value: TextFormatArgumentValue]
VectorValue = [x: f64, y: f64, z: f64]
IntPointValue = [x: i32, y: i32]
FrameRangeBound = [kind: RangeBoundKind, value: i32]
FrameRangeValue = [lower: FrameRangeBound, upper: FrameRangeBound]
RotatorValue = [pitch: f64, yaw: f64, roll: f64]
ColorValue = [r: u8, g: u8, b: u8, a: u8]
LinearColorValue = [r: f32, g: f32, b: f32, a: f32]
DataTableRowHandleValue = [table: PackageIndex, row_name: NameRef]
MapEntry = [key: PropertyValue, value: PropertyValue]
NativeProperty = [name: string, value: PropertyValue]
InstancedStructValue = [struct_type: PackageIndex, payload: Span, value: PropertyValue?]
DecodedDataTable = [kind: DataTableKind, object_path: string, object_guid: Guid?, row_struct:
    string?, parent_tables: [string], properties: PropertyStream, rows: [DataTableRow]]
DataTableRow = [name: NameRef, properties: PropertyStream]
DecodedCurveTable = [object_path: string, mode: CurveTableMode, properties: PropertyStream, rows:
    [CurveTableRow]]
CurveTableRow = [name: NameRef, keys: [CurveKey]]
SimpleCurveKey = [time: f32, value: f32]
RichCurveKey = [interp_mode: u8, tangent_mode: u8, tangent_weight_mode: u8, time: f32, value: f32,
    arrive_tangent: f32, arrive_tangent_weight: f32, leave_tangent: f32, leave_tangent_weight:
    f32]
DecodedStringTable = [object_path: string, namespace: string, entries: [StringTableEntry],
    metadata: map<map<string>>]
StringTableEntry = [key: string, source: string, dev_notes: string]
DecodedDataAsset = [object_path: string, class_path: string, object_guid: Guid?, properties:
    PropertyStream]
DecodedUObject = [native_data: PropertyValue?, object_path: string, class_path: string,
    object_guid: Guid?, properties: PropertyStream, tail: Span]
DecodedEnum = [object_path: string, cpp_form: EnumCppForm, properties: PropertyStream, entries:
    [EnumEntry]]
EnumEntry = [name: NameRef, value: i64, display_name: string?]
DecodedStruct = [object_path: string, struct_flags: u32, properties: PropertyStream, fields:
    [StructField], default_values: PropertyStream]
StructField = [name: NameRef, type_name: NameRef, referenced_path: string?, display_name: string?]
DecodedSkeleton = [object_path: string, object_guid: Guid?, properties: PropertyStream, bones:
    [SkeletonBone], reference_pose: PropertyValue?, tail: Span]
SkeletonBone = [name: NameRef, parent_index: i32]
DecodedAnimSequence = [object_path: string, object_guid: Guid?, properties: PropertyStream,
    skeleton_guid: Guid, global_strip_flags: u8, class_strip_flags: u8, legacy_raw_track_count:
    u32, serialized_compressed_data: bool]
DecodedFunction = [object: DecodedUObject, script_texts: [TextValue]]
DecodedBlueprintGraphNode = [object_path: string, class_path: string, object_guid: Guid?,
    properties: PropertyStream, pins: [EdGraphPin?], user_defined_pins: [EdGraphUserPin], tail:
    Span]
EdGraphPin = [owning_node: PackageIndex, id: Guid, name: NameRef, friendly_name: TextValue,
    source_index: i32, tooltip: string, direction: EdGraphPinDirection, pin_type: EdGraphPinType,
    default_value: string, autogenerated_default_value: string, default_object: PackageIndex,
    default_text_value: TextValue, linked_to: [EdGraphPinReference?], sub_pins:
    [EdGraphPinReference?], parent_pin: EdGraphPinReference?, reference_pass_through_connection:
    EdGraphPinReference?, persistent_guid: Guid, flags: u32]
EdGraphUserPin = [name: NameRef, pin_type: EdGraphPinType, direction: u8, default_value: string]
EdGraphPinType = [category: NameRef, subcategory: NameRef, subcategory_object: PackageIndex,
    container_type: EdGraphPinContainerType, value_type: EdGraphTerminalType?, is_reference: bool,
    is_weak_pointer: bool, member_reference: EdGraphMemberReference, is_const: bool,
    is_uobject_wrapper: bool, serialize_as_single_precision_float: bool]
EdGraphTerminalType = [category: NameRef, subcategory: NameRef, subcategory_object: PackageIndex,
    is_const: bool, is_weak_pointer: bool, is_uobject_wrapper: bool]
EdGraphMemberReference = [parent: PackageIndex, name: NameRef, guid: Guid]
EdGraphPinReference = [owning_node: PackageIndex, pin_id: Guid]
```

`package_flags`, `flags` and other flag words are their raw bits. `Package.decode_memo` is a cache
and is not written.

### Names

| Type                      | Values                                                                                                                                                                             |
| ------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `RangeBoundKind`          | `exclusive`, `inclusive`, `open`                                                                                                                                                   |
| `DataTableKind`           | `plain`, `composite`                                                                                                                                                               |
| `CurveTableMode`          | `empty`, `simple_curves`, `rich_curves`                                                                                                                                            |
| `EnumCppForm`             | `regular`, `namespaced`, `enum_class`                                                                                                                                              |
| `EdGraphPinDirection`     | `input`, `output`                                                                                                                                                                  |
| `EdGraphPinContainerType` | `none`, `array`, `set`, `map`                                                                                                                                                      |
| `ArchiveErrorKind`        | `out_of_bounds`, `invalid_seek`, `invalid_count`, `invalid_boolean`, `allocation_limit`, `missing_null_terminator`, `invalid_string`, `invalid_name_reference`, `integer_overflow` |
| `PackageErrorKind`        | `malformed_data`, `resource_limit`, `unsupported_format`, `unsupported_version`, `unsupported_capability`                                                                          |
| `AssetErrorKind`          | the same five as `PackageErrorKind`                                                                                                                                                |
| `PropertyErrorKind`       | `malformed_data`, `resource_limit`, `unsupported_version`, `unsupported_capability`                                                                                                |

### Tagged

`PropertyValue`:

```
["bool",bool]                 ["float",f32]                 ["double",f64]
["int",i64]                   ["uint",u64]                  ["name",NameRef]
["enum",NameRef]              ["string",string]             ["text",TextValue]
["vector",VectorValue]        ["int_point",IntPointValue]   ["rotator",RotatorValue]
["color",ColorValue]          ["linear_color",LinearColorValue]
["data_table_row_handle",DataTableRowHandleValue]           ["date_time",i64]
["frame_range",FrameRangeValue]                             ["object_ref",PackageIndex]
["guid",Guid]                 ["soft_object_path",string]   ["array",[PropertyValue]]
["set",[PropertyValue]]       ["map",[MapEntry]]            ["struct",PropertyStream]
["native_struct",[NativeProperty]]                          ["raw",RawReason]
["instanced_struct",InstancedStructValue]
```

`RawReason`:

```
["not_requested"]             ["unsupported_type"]          ["decoder_rejected",string]
["legacy_decoder_rejected",string]
["legacy_container_element_without_type_information"]
["feature_unavailable_for_engine_version",string]           ["unsupported_text_history",i8]
```

`TextHistory` and `TextFormatArgumentValue`:

```
["none"]                                   ["base",namespace: string,key: string,dev_notes: string]
["string_table_entry",table_id: string,key: string]
["named_format",format: TextValue,arguments: [NamedTextFormatArgument]]
["ordered_format",format: TextValue,arguments: [TextFormatArgumentValue]]

["int",i64]   ["uint",u64]   ["float",f32]   ["double",f64]   ["text",TextValue]   ["gender",u64]
```

A text with a format history has no saved source of its own, so `source` is computed:

- **In pins and function scripts** (`["named_format",...]` only), go through `format.source`
  once and put in the text of the argument that each `{name}` names, the first of several. What is put
  in is not searched, an unknown name stays as written, and a backquote makes the next `` ` ``, `{`,
  `}` or `|` plain. The text may be 64 times as long as the saved format, less what the formats inside
  it rendered. `int` is signed decimal; `uint`
  and `gender` are unsigned decimal; `text` is its `source`; `float` and `double` are as below.
- **In tagged properties** both format histories exist, but only with `text` arguments. Any other
  argument type leaves the property `raw`, so no number is rendered. The rules are those of
  `crates/uasset-parser/src/codec/text_formats.rs`.

`float` and `double` use Rust's `Display`: the shortest decimal digits that read back as the same
value of that type (`f32` or `f64`), never an exponent, no `.0` on whole numbers, zeros up to the
decimal point, and the sign of zero kept. NaN has no sign or payload.

| Type  | Value                | Text                                              |
| ----- | -------------------- | ------------------------------------------------- |
| `f32` | 0, -0                | `0`, `-0`                                         |
| `f32` | 1, 0.1               | `1`, `0.1`                                        |
| `f32` | bits `40490fdb` (pi) | `3.1415927`                                       |
| `f32` | 1e10, 1e-7           | `10000000000`, `0.0000001`                        |
| `f32` | largest finite       | `340282350000000000000000000000000000000`         |
| `f32` | bits `00000001`      | `0.000000000000000000000000000000000000000000001` |
| both  | NaN, -NaN            | `NaN`, `NaN`                                      |
| both  | infinities           | `inf`, `-inf`                                     |
| `f64` | 0.1 + 0.2            | `0.30000000000000004`                             |
| `f64` | 1e21                 | `1000000000000000000000`                          |

`CurveKey`: `["simple",SimpleCurveKey]`, `["rich",RichCurveKey]`.

`DecodedAsset`:

```
["data_table",DecodedDataTable]            ["curve_table",DecodedCurveTable]
["string_table",DecodedStringTable]        ["data_asset",DecodedDataAsset]
["u_object",DecodedUObject]                ["enum",DecodedEnum]
["struct",DecodedStruct]                   ["skeleton",DecodedSkeleton]
["anim_sequence",DecodedAnimSequence]      ["blueprint_graph_node",DecodedBlueprintGraphNode]
["function",DecodedFunction]
```

An integer property with value -1, of type `IntProperty` (name 7), is the `PropertyRecord`

```
[[3,0],[[7,0],[]],0,0,null,null,null,[1200,4],["int",-1]]
```

### Errors

```
["archive_error",kind: ArchiveErrorKind,offset: u64,path: string,detail: string]
["package_error",kind: PackageErrorKind,offset: u64?,path: string,detail: string,source: Error?]
["property_error",kind: PropertyErrorKind,offset: u64?,path: string,detail: string,source: Error?]
["asset_error",kind: AssetErrorKind,message: string,offset: u64?,field: string?,source: Error?]
```

`source` is the error it was made from: an `archive_error` for the first two, any of the first
three for `asset_error`.

All text must match exactly, so note what Rust puts in it:

- `message` of an error with a source is that source's `Display` text, which starts with the Rust
  spelling of the kind: `MalformedData at byte 8 while reading Summary.Tag: ...`. When `offset` is
  `null`, the middle part is left out: `<Kind> while reading <path>: <detail>`.
- Allocation limits print a computed number:
  `minimum allocation 520000000 exceeds byte limit 268435456`. See below.

The parser runs with its default limits: 1,000,000 elements per array, 16,777,216 (16 Mi) string
code units and 268,435,456 bytes (256 MiB) per allocation. Before reading an array it checks, in this
order:

1. `count` is at most 1,000,000, otherwise `invalid_count`;
2. `count * max(minimum element size, size_of::<T>())` is at most 268,435,456, otherwise
   `allocation_limit` with that product as the number;
3. `count * minimum element size` bytes are left in the input.

The minimum element size is the fewest bytes one element takes in the file, a number in the parser's
source at each call. `size_of::<T>()` is Rust's in-memory size of the element, in a 64-bit build.
Because of the first check, only elements over 268 bytes can fail the second. Of the element types
measured, that is only the optional graph pin (`Option<EdGraphPin>`), with **520 bytes**, so 516,223
or more pins fail with `allocation_limit` even if the file is far too short for them. The next
largest is `Export`, with 152. A port needs 520 as a constant, whatever the size of its own pin, and
must take it again from Rust if the Rust struct changes.

`PropertyError` also holds a `raw_reason` that is private to the Rust parser. It is **not part of
this format**. Where it matters, it reaches the output as the `["raw",...]` value it leads to.
