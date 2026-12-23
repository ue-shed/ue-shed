# Foundation: how to build on it

Read `design.md` first. `Scene.error` renders Rust's error text, and `Scene.source` the `ArchiveError` underneath.

## Rules

1. **Cursors.** `cursor.Cur` is a `Copy` value over the whole input, so positions are absolute. Every read names a `Field`.
   A child borrows its parent: take it from a cursor that stays put (`whole.child(at, len, field)`), as the example does.
2. **Counts.** Call `c.count(field)`, then `charge.room(c, count, wire_size, field)` before trusting it. Use `charge.array` where
   Rust uses `read_tarray`: it reports the count's own offset. Use `room_for` with a constant for a large Rust element.
3. **Trail.** Push on the way in, pop on success. A failure leaves its steps, so render or keep it **before** rewinding.
4. **Documents.** Each `open_*` needs a `close`; a record holds exactly one value. `doc.mark()` and `doc.rewind(mark)` undo
   everything, pool and trail included.
5. **Marks. Whoever holds a mark only changes what came after it.** Pop and replace only steps you pushed yourself, and never
   `close` or `set_source` a node from before the mark. `rewind` traps when the trail from before the mark is shorter or its top
   step differs, in release too; it cannot see a changed node or deeper step.
6. **Frames** are a stack that marks do not cover. Whoever catches a failure takes `frames.len()` first and calls
   `frames.rewind(len)` after.
7. **Raw values.** `raw(reason)` is for reasons without words. `raw_failure(mark, reason, failure, wording)` rewinds and keeps the
   failure: `Whole` error text, only its `Detail`, or Rust's sentence for a struct with `NoLayout` or `NotTagged`. A rejected instance
   keeps its type with `raw_instance(type_index)`. Keep what the words are made of and not the words: `Scene.raw_detail` words them.
8. **Progress.** An element decoder consumes at least one byte or fails, and a record is accepted only when its payload is used
   up. Otherwise a few kilobytes can ask for any number of nodes.
9. **Full documents.** Builders never fail. Check `doc.is_full()` once per export, before reading, and report `DocumentFull`.
   Rewinding does not reset it and `clear` does. `label` also fails with it, so a caught failure cannot hide it.
10. **Lifetimes.** Per package: clear `Names` and `Types`, read all names, then `names.classify(input)`. `NameRef`, `TypeId` and
    `Text` mean nothing with another package's tables. Text from `names.pool` must not go into a `Doc`.

## Worked example

From `read_tests.blood`, where it also runs over every truncation and corruption of its input:

```blood
struct Item { names: Names, types: Types, frames: Frames, doc: Doc }

/// Appends one struct stream to the document and returns its node.
fn decode_item(mut w: Item, input: [u8], mut c: cursor.Cur, v: Versions) -> u32 fails { Failure } {
    let framed = w.frames.read(mut c, v, w.names, mut w.types, mut w.doc.trail)?
    let stream = w.doc.open_stream(framed.class)
    let whole = cursor.Cur.over(input)?
    for i in framed.first..framed.last {
        let tag = w.frames.tag(i)
        let record = w.doc.open_record(tag, w.frames.extra(tag))
        w.doc.trail.push(.Record(tag.name))
        let body = whole.child(tag.at.to_u64(), tag.len.to_u64(), .PropertyPayload)?
        let before = w.doc.mark()
        if !decode_field(mut w.doc, mut body, w.types, tag.type_id)? {
            w.doc.rewind(before)
            w.doc.raw(.UnsupportedType)
        } else if body.left() != 0 {
            let rest: Fault = .TrailingBytes { left: body.left(), type_name: w.types.name(tag.type_id) }
            w.doc.raw_failure(before, .Rejected, Failure.unplaced(rest, .Whole), .Detail)
        }
        w.doc.trail.pop()
        w.doc.close(record)
    }
    w.doc.end_stream(stream, framed.terminator)
    w.frames.close(framed)
    stream
}

/// Appends one value and moves past it, or returns false when the type is not supported. It never
/// appends a value without moving, because a small file could then ask for any number of them.
fn decode_field(mut doc: Doc, mut c: cursor.Cur, types: Types, id: TypeId) -> bool fails { Failure } {
    match types.sym(id) {
        .IntProperty => doc.int(c.i32(.Int32)?.to_i64()),
        .StrProperty => {
            let text = doc.pool.read(mut c, .String)?
            doc.string(text)
        }
        .ArrayProperty => {
            let elem = types.param(id, 0) ?? NO_TYPE
            let width = types.width(elem)
            let count = c.count(.Count)?
            charge.room(c, count, if width == 0 { 1 } else { width.to_u64() }, .Count)?
            if types.sym(elem) == .IntProperty {
                let at = c.run(count.to_u64() * 4, .Whole)?
                doc.packed(.Int32, at, count)
                return true
            }
            let array = doc.open_array(count)
            doc.trail.push(.Item { field: .Whole, index: 0, tail: .Whole })
            for i in 0..count {
                doc.trail.replace(.Item { field: .Whole, index: i, tail: .Whole })
                if !decode_field(mut doc, mut c, types, elem)? { return false }
            }
            doc.trail.pop()
            doc.close(array)
        }
        _ => { return false }
    }
    true
}
```

A caller that wants the error text, and then its document back:

```blood
let mark = w.doc.mark()
let tags = w.frames.len()
let result = try decode_item(mut w, input, mut c, test_versions(1018))
assert result is .Err(_)
if result is .Err(failure) {
    let scene = Scene { input, names: w.names, pool: w.doc.pool, object: "/Game/Example.Example" }
    // The trail still says where it stopped, so render before rewinding.
    assert scene.error(failure, w.doc.trail.active())
        == "MalformedData at byte $at while reading Property.Item[0].String: ANSI FString does not end in a null byte"
}
w.doc.rewind(mark)
w.frames.rewind(tags)
```

## Adding things

- **A failure:** add a `Fault` variant. The compiler then points at `archive_kind`, `kind` and `Scene.detail`.
- **A place:** add a `Field` and its text. Text that starts with `.` extends the path, other text replaces it. A header section
  is a `Table`: `c.set_table(.Exports)`, then `c.set_row(i)`. Names known only at run time are `Step.Named(doc.label(name)?)`.

## Choices

- `Cur` has its own namespace, because Blood seals fields per namespace. `Failure` is 40 bytes, 24 of them the `Fault`.
- Type ids are hash-consed bottom-up, behind small caches that are verified and never trusted.
- The nested `.Parameters[i]` path comes from trail steps pushed while a new type is read, not from a cold second read. Known
  types take a shortcut and push nothing, and there is no second reader to keep in agreement.
- A filter sees `(name, type name)` before the type is read. Declined tags are checked in full and leave no `Tag` and no type.
- `RowHandle` is a node kind the design's table lacks. A gender argument holds a `UInt`.

## Rust element sizes

`charge.blood` needs a constant only where one million elements pass 256 MiB, so above 268 bytes. Measured on x86-64 while
the crate's own tests ran, so a type no test reaches would be missing here.

|       Bytes | Types                                                                                                       |
| ----------: | ----------------------------------------------------------------------------------------------------------- |
|     **520** | **`Option<EdGraphPin>`, the only constant: `charge.GRAPH_PIN`**                                             |
|   152 to 64 | `Export`, `EdGraphUserPin`, `Import`, `GatherableText`, `StringTableEntry`, `MapEntry`, `StructField`       |
|          56 | `NativeProperty`, `GatherableTextSite`, `DataTableRow`, `(String, NativeValue)`                             |
|          48 | `CustomVersion`, `(String, String)`, `(String, BTreeMap)`, `(String, Vec<(NameRef, String)>)`               |
|      40, 32 | `NamedTextFormatArgument`; `PropertyValue`, `NativeValue`, `CurveTableRow`, `CurveKey`, `(NameRef, String)` |
|      24, 16 | `String`, `Option<EdGraphPinReference>`; `PropertyTypeName`, `TextFormatArgumentValue`, `(NameRef, i64)`    |
| 12 and less | `SkeletonBone`, `PackageIndex`, `NameRef`, `(i32, i32)`, `i32`, `bool`, `()`                                |

## Differences from Rust

- Inputs of 2 GiB and more fail with `InputTooLarge`, and a full text pool with `TextPoolFull`. Both are `ResourceLimit`.
- An offset of `u64::MAX` counts as absent. No file can produce it: saved offsets are non-negative `i64`.
- A document holds at most `MAX_NODES` nodes, kept failures or kept steps, and then fails with `DocumentFull`.
- The example refuses element types it does not know by keeping the whole property raw. Rust fails with an error of its own.
- Limits are constants. `read_soft_object_path` is not ported: only tests call it in the Rust crate.
- `AnsiPayload`, `WidePayload`, `SizeTooWide` and `TextLengthTooWide` have their text but nothing here can raise them.
