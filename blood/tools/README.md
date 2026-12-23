# Generators of the Blood parser

Python 3, standard library only. They write these files of `blood/uasset`, which are checked in:

| File                        | Made from                                   |
| --------------------------- | ------------------------------------------- |
| `sym.blood`                 | `symbols.txt`                               |
| `schema_table.blood`        | `crates/uasset-parser/source-models/*.json` |
| `schema_digest_tests.blood` | the same JSON, by `model_dump.py`           |

```
python generate.py            write them
python generate.py --check    compare byte for byte and run the symbol finder, exit 1 on a problem
python -m unittest test_generators
```

`--out DIR` names another package folder and `--models DIR` another folder of models.

## Adding a symbol

1. Add the string to `symbols.txt`, one per line, sorted by bytes.
2. Run `python generate.py`, then the package's tests.

The variant is the string split at everything that is not a letter or digit, each piece starting with
a capital: `/Script/Engine` is `ScriptEngine`, `K2Node_Event` is `K2NodeEvent`. `None` is `None_`. When
two strings give the same variant, or one gives something that is not a variant name (`3DVector`,
`---`), the generator stops; name it in `VARIANTS` in `sym_table.py`. It also refuses a string like `Name_3`, because that is how a numbered name renders.

`python find_symbols.py` looks for strings the Rust parser compares and `symbols.txt` lacks. A string
that only looks like a symbol goes in `not_symbols.txt` with a reason after a tab. The finder reads
tokens, not types, so it misses a string that is compared through a constant of another shape or only
returned; `--all` lists what it was unsure about, and the prefix and suffix tests no symbol can
answer.

## Changing the engine model

Change the JSON and run `python generate.py`. The generator works out what Rust's `CompiledLayout`
works out on first use, and stops at a model Rust could not compile or the tables cannot hold.
Structs and reflected fields are not generated, because no reader uses them.
`blood/uasset/schema.blood` describes the format.

`model_dump.py` describes the JSON as text without using the table generator. The test "the tables
say what the JSON says" describes the tables in the same words and compares length and digest. When it
fails, `python generate.py --dump FILE` writes the expected text to compare with `describe_model()`
in `schema_tests.blood`.
