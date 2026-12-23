# Blood `.uasset` parser: design

An experiment beside `crates/uasset-parser`, not a replacement. The Rust crate stays the reference for
**what** comes out. This document decides **how** the Blood version works. It is a new design in Blood's
own idiom, not a translation: do not mirror Rust's modules, types or helper names.

Read first: `docs/canonical-dump.md` (what "same result" means), then Blood's own guides in the compiler
checkout (`docs/guide/ownership.md`, `perf.md`, `style.md`, `naming.md`, `docs/blood-style.md`). Good models:
`pkg/msgpack/doc.blood` (flat tape), `pkg/binfmt/elf64.blood` (header reads), `pkg/cbor/types.blood` (faults). `docs/benchmarks.md`
compares speed, memory and size with Rust.

## What must match, and what need not

- **Must:** every decoded value bit for bit, every span, order of records and exports, which exports decode,
  which values are kept as raw and why, and for a refused file the error's kind, offset, path and detail text.
- **Need not:** types, call structure, caching, allocation, evaluation order that nobody can observe.
- The Rust source decides every question of behavior. Scout reports are maps and contain mistakes.
- A difference we choose on purpose goes in the table at the end. Anything else that differs is a bug.

## The five ideas

### 1. Decoded data is a tape

A decoded export is one `Vec<Node>` in wire order. `Node` is 16 bytes and `Copy`. A container node stores the
index just past its last descendant, so skipping a subtree is one load and freeing a document is one free.
Values are never boxed and there is no recursive value type.

Measured on a synthetic 900 KB tagged stream (busy machine, ratios stable over two runs):

| Model                       | parse + drop | allocations | visit every value |
| --------------------------- | -----------: | ----------: | ----------------: |
| Tree of owned nodes         |     394 MB/s |       8,002 |            214 us |
| Tape                        |     878 MB/s |           3 |            102 us |
| Tape, numeric arrays packed |   1,649 MB/s |           2 |             88 us |

- All tags of a tagged stream count as read before its first value, because the order decides which error a
  damaged file reports. There are two ways to get there:
    1. **In one go**, for packages with complete type names (5.4 and later): each value right after its tag. Only when
       a value fails are the tags after it read, and an error in one of them is the one to report
       (`Decoder.first_fault`).
    2. **In two steps**, for older packages, where a record that fails is ordinary: **frame** every tag through the
       terminator into a reusable scratch list, then **materialize** a record for each. Newer ones do it too while formatted
       texts have a budget, because a text before a damaged tag must not spend any of it.

    Framing is a public step of its own. Curve tables and other readers frame a stream and then decode only the
    records they want.

- The caller owns the `Doc` that decoding writes into. Reusing one `Doc` with `clear()` makes steady-state
  decoding allocation free; keeping one per export retains everything. Both modes are benchmarked.

**Node kinds.** `a`, `b`, `c` are 32-bit; wider or rarer data goes to a side table (`Extra`) by index, `0` = none.

| Node                                                 | Holds                                                                                                                            |
| ---------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| `Stream`                                             | end; class-extension flags and operation (present or absent); terminator offset; exists even when empty                          |
| `Record` (two nodes)                                 | end, name, `TypeId`, flags, payload offset and length, `Extra` for array index, GUIDs, tag extensions                            |
| `Bool`, `Int`, `UInt`, `Float`, `Double`, `DateTime` | the bits, unchanged                                                                                                              |
| `Name`, `Enum`, `Object`                             | name index and number, or package index                                                                                          |
| `Str`, `SoftPath`                                    | `Text`                                                                                                                           |
| `Guid`, colors, vectors, frame ranges                | small ones inline; wider ones as a validated offset into the input plus component width                                          |
| `Array`, `Set`, `Map`                                | end, count; map entries are key then value                                                                                       |
| `Packed`                                             | element kind (width, signedness, bool rule), count, offset                                                                       |
| `Fixed`, `FixedItems`                                | a native struct of nothing but numbers, or an array of them: layout, offset, count                                               |
| `Fields`, `Field`                                    | a native struct: end; each field's name as `Text`, then its value                                                                |
| `Instance`                                           | end, type, payload span; followed by nothing, a raw value or a decoded value, which are three different things                   |
| `FText`                                              | end, rendered source, history kind; then history parts, with formatted arguments as `Arg` nodes that keep name and argument kind |
| `Raw`                                                | reason kind plus an index into the retained failures when the reason carries one                                                 |

Removed set and map keys are validated and leave no node. A struct element whose records were all declined by the
filter keeps a `Raw(NotRequested)` node, so later indices do not shift.

**Packed arrays** are allowed only for the element types in Rust's `ScalarKind`. Everything else, including legacy
byte arrays that may really be enum names, starts as ordinary nodes. Extending the list needs its own test.

**Rollback.** `Doc.mark()` records the lengths of the nodes, every side table, the text pool and the trail.
`Doc.rewind(mark)` restores them. A speculative decoder uses its own `Copy` cursor; the enclosing bounded cursor
advances only on commit. A retry that must keep the original result on failure copies that result (it is a small
`Copy` value) before it rewinds. Nothing ever edits a finished record that has later siblings: recovery that depends
on the owning class or on sibling tags runs while its record is being materialized, using the framed tags.

**Lifetime.** A `Doc` holds offsets, not views. Reading one needs the input, its `Package` and the `Decoder` that
filled it (which owns the type table), so readers are obtained from `decoder.read(doc)` and borrow all of them.

### 2. The input is the string storage

`Text` is an 8-byte `Copy` handle: offset and length, with the top bit choosing the input or a side pool. The last
64 KiB of offsets mean a name of the engine model, so that the field names of native structs need no pool.
ASCII text (nearly all of it) points into the input. Latin-1 with high bytes and UTF-16 are transcoded once into
the `Doc`'s or `Package`'s pool. Validation always happens at decode time.

Offsets into the _supplied bytes_ are therefore 31-bit, and an input of 2 GiB or more is refused with a typed error
before parsing. Anything the file merely _claims_ (serial offsets, sizes, positions in errors) stays 64-bit, because
a header can be parsed without the rest of its file. A pool that would pass 2 GiB counts as an exhausted rendering
budget for formatted text and as a `ResourceLimit` failure for anything else.

### 3. Names and types become small integers once

- **Symbols.** Every name string the parser compares against (`StructProperty`, `RowStruct`, `None`, ...) is a
  variant of one generated `Sym` enum. A package's names are classified once, on first decode. After that,
  dispatch is an integer `match`, never a string comparison.
- **Types.** A property's complete type name is interned into the decoder's type table on first sight and is a
  `TypeId` from then on. The key is the complete `(index, number)` sequence plus one bit: "carries a nonzero struct
  GUID", which makes a legacy struct user-defined. The table stores children, symbol, element width and the
  **candidate** decoders. A type without parameters is found by its name's index, any other by one keyed hash and a chain.

    A type is not a decision. The final choice also depends on the record's flags, payload length, owner class, name and
    filter, so one function, `choose(type, record, scope)`, makes it. Version, custom-version and package-flag gates
    are the same for the whole package and may be resolved into the table.

**Seen tags.** Streams of one kind repeat their tags: every row of a table, every element of an array of structs.
Rust replays the layout of a whole stream. Here `Frames` remembers single tags, 256 of them, by the bytes of their name
and type: what these led to, and what the filter said. A known tag that fits and has no rare parts skips the reading of
both. Any other tag goes to the ordinary reader from its first byte, so every failure is that reader's own. This also
works when rows leave out different defaults, where no layout repeats.

A remembered tag also knows the **quick reading** of its type: how many bytes a value takes and which node it becomes.
If the length and the flags fit, tag and value are written as one block of nodes. Strings, arrays of numbers or names and
paths from the package's table have a quick reading too, though their length differs. What is wrong or unusual goes to the
ordinary reader, which finds the error. Of the rare parts, the two that older tags nearly always have, a struct GUID of
zeros and an empty extension, are bits in the tag and not a row in a side table.

**Rows that a filter declines whole.** Rust replays layouts, and this is where it pays: when nothing in a row is wanted,
only the tags have to be compared. `Leap` keeps a copy of the last such row and where its tags are. A row of the same length whose
tags have the same bytes is passed over in one comparison per stretch. It only learns from streams that the filter left empty
and gives up after four tries that found no other row.

**Decisions are made once.** What a type, a class or a package always answers is worked out on first use and stored:
`struct_kind` and `quick_of` per type, `class_facts` per class, `Member` per container (which tells, for example, that its
structs can only be tagged streams), `has_blueprint` per package.

It is why a filter's answer may depend only on a tag's name, type, flags and rare parts, and not on where the value is or
how long. What is remembered holds for one table of names, one of types and one filter, so `Decoder.begin` clears all of
it together, and a new filter waits for that.

**Native structs of nothing but numbers stay in the input.** Any bytes are a valid value of such a layout, so once there are
enough of them only the place is written down: one node for a struct, and one for a whole array of them. `Fixed` takes a
value apart when it is read. As nodes, the keys of a curve took over ten times their size in the file, and nearly half of the time
that animations needed went into writing them.

**Listed nodes.** An export can be a graph node only because the graph around it lists it. Rust keeps a set of paths for
every graph. Here a graph is read once and marks the exports in it, so what is kept is one small record for each export,
also when graphs share their bytes. Exports whose class already says that they are nodes are left out.

### 4. A failure is data; its text is rendered once, at the edge

Hot code fails with a small `Copy` value: `Fault` (closed enum with numeric arguments), an optional 64-bit offset and an
optional field. Both are optional independently: some of Rust's errors have offset zero and some have none. No strings,
no allocation, no path argument threaded through calls, no `try` just to add context.

- **Tables:** the cursor carries the current table and row as plain integers; the read names the field.
- **Properties:** the decoder keeps a **trail**, a reused bounded stack of 16-byte steps. Entering a record pushes a
  step that restarts the path at `Property.<name>`; entering a container pushes a step whose index is updated once
  per element. Step labels cover `[i]`, `.Elements[i]`, `.ElementsToRemove[i]`, `.KeysToRemove[i]`,
  `.Entries[i].Key`, `.Entries[i].Value` and the native field names.
- **Type names:** on failure, a `@cold` function re-reads that one type from its original start and bound and builds
  the nested `.Parameters[i]` path under the current trail.
- `report.blood` is the only file that contains message text. It turns a failure and its trail into Rust's exact words.

Where Rust keeps a value as `Raw` with a formatted reason, the active steps are copied next to the failure _before_
rewinding, and the `Raw` node points at them. The text is rendered on request.

### 5. Malformed input never traps

A trap kills the process and cannot be caught, so every length, offset and count from the file is guarded before
use, with subtraction (`end - at < n`), never addition (`at + n > end`). Subtraction traps on underflow too, so every
cursor keeps `start <= at <= end <= input.len`; only `cursor.blood` can change those fields. Every recursion has a depth counter with
Rust's limit. `mutation` and `truncation` sweeps run on every change; one trap is a release blocker.

## Files

One package, `blood/uasset`, `caps: []`: it cannot touch files, clocks or the network. Command line, C ABI and
WebAssembly are separate packages on top.

`pub` marks what a host may use. A plain `fn` or `struct` is meant for this package only, although Blood lets a host call it.

| File                                            | Owns                                                                                   |
| ----------------------------------------------- | -------------------------------------------------------------------------------------- |
| `cursor`, `charge`                              | `Cur`: bounded `Copy` cursor over the input; refusing a count before it costs anything |
| `text`, `distinct`                              | `Text`, the pool, FString framing, Latin-1 and UTF-16; repeated texts in a group       |
| `fault`, `trail`, `report`                      | `Fault`, `Failure`; the place inside a value; all message text                         |
| `sym` (generated), `names`, `types`             | symbols, the name table, the type table                                                |
| `version`, `summary`, `tables`, `paths`, `pack` | version gates, package summary, imports and exports, object paths, `Package`           |
| `index`, `depends`, `metadata`, `gather`        | the reduced header reader and header sections                                          |
| `tape`, `read`                                  | `Node`, `Doc` and its builder; reading one back                                        |
| `tag`, `stream`, `leap`                         | tags and what is remembered of them; streams read in one go; rows passed over whole    |
| `value`, `container`, `legacy`                  | property values, arrays, sets and maps, containers of older packages                   |
| `compound*`, `ftext*`                           | serializers that hold other values; localized text                                     |
| `schema`, `schema_table` (generated), `native*` | engine model, structs without tags                                                     |
| `fixed`                                         | native structs of nothing but numbers, which stay in the input                         |
| `decoder`                                       | the state all decoders share, the filter, probes                                       |
| `export*`, `object`, `asset*`                   | exports, their classes, native records, one file per kind of asset                     |
| `graph*`                                        | graph nodes, pins, functions and their scripts                                         |

Beside it, `blood/index` makes the record a project index keeps of a package (`sort` puts its names in order), and
`blood/scan` does that for every package below a folder. Its threads take folders to list and files to read from one `queue`,
so reading starts before the last folder is listed.

Generated tables come from `blood/tools/*.py`, read the same JSON as Rust's `build.rs`, and are checked in. A test
regenerates them and compares.

## Blood rules learned here (v0.0.19)

- `blood check` passing proves little: ownership lowering refuses more. **Build and run tests** for every change.
- A `Vec` of a type that both owns children and holds views does not lower (`BorrowedReturn`). Store offsets.
- A view returned through a `mut` cursor borrows the _cursor_. Pass the input separately from the position if the
  result must outlive the next read.
- `f(p, g(mut p))` can show `f` the changed `p`. Take the value first, on its own line.
- `blood test` prints nothing when all pass and caches verdicts. Use `--json` to see how many ran.
- `let s = x[a..b]` may copy text. Write `let s: view str = ..`.
- `.get()` on `Vec` and `Map` clones. Index, or use `get_view`.
- `@overflow(wrap)` only where the surrounding guards already bound the arithmetic; say so in a comment.
- Maps keyed by anything from the file are `std.SecureMap`. Creating one with a random key needs a capability this
  package does not have, so `Decoder.new` takes a `SipKey` from its host. Tests pass a fixed one.

## What made it faster (Zen 3)

Found with `sample.py`, which shows functions, and with samples of single instructions.

- **A processor waits when it reads as one word what was just written as two.** Small structs do that when they are
  built field by field and copied whole. It was the largest cost by far. Build such a value from one load (`NameRef.of`),
  keep it in registers with `@inline(always)`, or write it straight to where it stays. A result over 16 bytes comes back
  through memory and has the same problem. `Read.value` and `Packed.get` are inlined for that reason: most callers ask for
  one kind of value.
- What does not have to be written is faster than any way of writing it: see the native structs above.
- Fewer, larger appends: one block for a record and its value costs one length check instead of three.
- A fieldless enum and two plain words beat an enum whose variants hold data, in stacks that are written and read at once.
- A general function that is called for one thing in nine cases out of ten needs that case in front, inlined, and the
  rest behind `@inline(never)`.
- Left out: copying the nodes of a whole earlier row when decoding. In the fixtures 27% of the nodes are in streams with the
  layout of an earlier one, but in newer engine packages only 2%.

## Verification

1. Unit tests beside each file, ported from what the Rust tests _assert_, not from how they are written.
2. The canonical dump, compared with Rust over the repository fixtures, then the mutation list, then local engine
   content from 4.27 and 5.6 to 5.8. Zero differences, or an entry below.
3. Truncation at every byte and single-byte corruption over small fixtures: no trap, no hang.
4. A second dump mode with a name filter, since filtering changes which records exist.
5. Benchmarks compare the same work: Rust and Blood both decode, then visit **every** value into a checksum that must
   agree. Lazy decoding cannot hide there. Retained size, peak working set, allocations and binary size are
   reported beside speed, once with each side's shipping flags and once with matched CPU, LLVM and overflow checks.
   Besides whole-corpus runs, five cases measure what Rust's replay is good at: repeated DataTable rows, repeated struct
   elements, variable-length payloads, mostly declined filters, and many exports of one class.

## Deliberate differences

| Difference                                                                                   | Why                                                                                                                                                                    |
| -------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Inputs of 2 GiB and larger are refused                                                       | 31-bit offsets into supplied bytes                                                                                                                                     |
| More than 2 GiB of transcoded or rendered text in one `Doc` is refused                       | same handle; Rust would allocate it                                                                                                                                    |
| Limits are constants, not caller settings                                                    | the experiment only needs the defaults                                                                                                                                 |
| An index record of a package with over 2 GiB of class paths is refused                       | `Text` cannot point that far; Rust would allocate it                                                                                                                   |
| No `TaggedStreamReplay` or session caches in the API                                         | an acceleration detail of the Rust design                                                                                                                              |
| A filter is not told where a value is or how long                                            | its answer is remembered for the next tag of the same kind                                                                                                             |
| Pin and script texts that insert their arguments may write 256 MiB in all                    | Rust has no limit there, and 35 arguments in 2 KB exhaust its memory                                                                                                   |
| The 256 MiB for a record that is tried again with formatted texts are spent in another order | Rust reads nested older maps again at every level and pays each time; here a reading is remembered. It takes more than 100 MB of rejected text in one record to see it |
| Nested older maps cost their depth, and not twice as much with every level                   | the same results, but 20 levels in 3 KB take Rust seconds                                                                                                              |

**Allocation limits stay.** Rust refuses a count when `count * max(wire size, size_of::<T>())` passes 256 MiB, and
checks that _before_ the remaining bytes. With counts up to one million this is reachable for any element over 268
bytes, for example graph pins and wide native records. `charge.blood` holds Rust's sizes for those types as constants,
and native layouts keep their computed minimum size. Blood's own smaller records must not change the outcome.
