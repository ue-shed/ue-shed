# Package headers

Read `design.md` and `foundation.md` first. This covers what comes before the exports' data.

| File             | Offers                                                                           |
| ---------------- | -------------------------------------------------------------------------------- |
| `summary.blood`  | `Summary`: every field, version and custom-version gates, `unindexed_span`       |
| `tables.blood`   | `PackageIndex`, `Imports`, `Exports` and their rows                              |
| `paths.blood`    | the outer-chain check, object and class paths, soft object paths                 |
| `pack.blood`     | `Package`: reads all of the above and resolves names and indices                 |
| `index.blood`    | `Index`: the same header for searching, also around bytes that were never loaded |
| `depends.blood`  | `Dependencies`: what Unreal's asset registry records                             |
| `metadata.blood` | `Metadata`: notes on the package and its objects                                 |
| `distinct.blood` | finds the first repeat in a group of texts                                       |
| `gather.blood`   | `GatheredTexts`: the gatherable text table                                       |

## Use

```blood
let p = Package.new()
p.read(input)?                                   // a whole file
p.read_header(header, file_len)?                 // or only its header
let row = p.exports.row(input, i)                // every field of an export
let _ = p.push_path(input, row.class, mut out)   // appends the class path
```

**What must stay alive.** Nothing holds the input. Whatever takes `input` needs the bytes the package was read from, or a
longer read of the same file; shorter or other bytes can trap. `Text`, `NameRef` and `PackageIndex` belong to one package.
`Dependencies`, `Metadata` and `GatheredTexts` have their own `pool` for their texts. `Metadata.read` wants the complete file.

**Reuse.** Every type here has `new` and a `read` that forgets the last file and keeps the storage, so a loop over many files
stops allocating. After a failure the value is only good for rendering that failure and for the next read.

**Decoding.** Names are read but not classified, because an index never needs symbols. Call `p.names.classify(input)` once
before decoding.

## Choices

- **Rows stay in the input.** A row's size depends only on the version, so a layout of field offsets is made once per file.
  One pass checks every row whole and keeps the links that paths follow (outer, name, package or class). `row` loads the
  other fields when asked. A row that fails the pass is read again field by field, which finds the error Rust reports first.
- **Paths are never stored.** Reading walks each outer chain once, with one byte of depth per row, so a cycle, a missing row
  or a chain over 64 deep fails the package even if nobody asks for a path. Building one afterwards cannot fail.
- **Two cursors.** A failed seek reports where its cursor was. Names, imports and exports share one; soft paths have their own.
- **Duplicates are found as they are read.** Metadata keys and object paths are compared as text, because `Rock` number 2 and
  `Rock_1` are the same key. `Distinct` compares up to 64 short ones with each other and finds more through a keyed hash, so
  nothing after the first repeat is read or written out. `Metadata.new` takes the key: file content decides what is hashed.
- **Dependencies are sorted integers first.** Many imports share a package, so name references are deduplicated as 64-bit keys
  and only distinct names are compared as text.
- **An index is a `Package`** that checks the soft object paths without keeping them, so both accept the same headers.
  `Package.keeps_soft_paths` tells them apart, and `Metadata.read` requires it because metadata refers to those paths.

## Reading around unread bytes

1. Load a prefix and call `x.package.read_summary(prefix, file_len)`.
2. `x.package.summary.unindexed_span()` gives the bytes nobody needs, usually thumbnails. Load the rest around them.
3. `x.read_leading(input, span.0, file_len)`, then `deps.read_around(x.package, input, span, name)`.

A failure can mean that something needed was in the span. Load the whole header and call `read_tables` to find out: every call
starts again from the summary.

## Allocations

Counted over 10,530 engine headers already in memory.

- A reused `Package`, `Index`, `Dependencies` or `Metadata` allocates nothing once its buffers have grown. That includes the
  check for duplicate custom versions, which sorts a copy of the keys when there are more than 1,024.
- A new `Package` for each header takes about 6 allocations (5 KB). Rust's `Package` takes 495 (49 KB), because it stores every
  path.
- `Index.classes` returns a new list, so an index with dependencies and class paths takes 1.4 allocations (0.6 KB) for each
  header. Rust takes 87 (18 KB).

## Differences from Rust

- Only those in `foundation.md`: 2 GiB limits on the input and on one text pool.
- Paths come out through `push_path` and are not fields.
