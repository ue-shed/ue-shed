#!/usr/bin/env python3
"""Writes the packages that show the Rust parser's layout caches at their best, and their opposites.

    make-speed-cases.py --out <folder>

Rust remembers the tags of the last stream and replays them on the next one. Each package here is one
large case of that kind, so that `run-speed.py` compares the parsers where Rust has an advantage of
its own. `list.txt` names all of them, and `<case>.txt` one each.
"""

import argparse
import importlib.util
import sys
from pathlib import Path

ROWS = 20_000
# Building a package takes time that grows with the square of its exports.
EXPORTS = 3_000


def builder():
    """`make-synthetic.py`, whose name is not one that `import` takes."""
    path = Path(__file__).with_name("make-synthetic.py")
    spec = importlib.util.spec_from_file_location("make_synthetic", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


make = builder()
i32, f32, f64, string = make.i32, make.f32, make.f64, make.string


def fixed_row(p, n):
    """The same tags and sizes in every row."""
    return p.stream(
        p.tag("Id", "IntProperty", i32(n)), p.tag("Speed", "FloatProperty", f32(n / 7)),
        p.tag("Enabled", "BoolProperty", true=n % 2 == 0),
        p.tag("Kind", "NameProperty", p.fname("Kind", n % 5)),
        p.native("At", "Vector", f64(n, n + 1, n + 2)),
        p.tag("Mesh", "ObjectProperty", i32(-1)))


def varied_row(p, n):
    """The same tags with payloads of other lengths."""
    return p.stream(
        p.tag("Id", "IntProperty", i32(n)),
        p.tag("Title", "StrProperty", string("x" * (n * 7 % 23) + str(n))),
        p.tag("Tags", "ArrayProperty(NameProperty)",
              i32(n % 6) + b"".join(p.fname("Tag", each) for each in range(n % 6))),
        p.tag("Weights", "ArrayProperty(FloatProperty)",
              i32(n % 9) + f32(*(n / (each + 1) for each in range(n % 9)))))


def unlike_row(p, n):
    """Other tags than the row before."""
    fields = [("A", "IntProperty", i32(n)), ("B", "DoubleProperty", f64(n / 3)),
              ("C", "NameProperty", p.fname("Kind", n % 5)), ("D", "StrProperty", string(str(n))),
              ("E", "UInt32Property", i32(n)), ("F", "Int64Property", make.i64(n))]
    return p.stream(*(p.tag(*each) for bit, each in enumerate(fields) if (n % 63 + 1) >> bit & 1))


def texts_row(p, n):
    """One text among properties that a text filter declines."""
    return p.stream(
        *(p.tag(f"Value{each}", "FloatProperty", f32(n / (each + 1))) for each in range(20)),
        p.tag("Title", "TextProperty", p.text(f"Row {n}", "Fixture", f"Key{n}")))


def table(row):
    def fill(p):
        p.asset(make.ENGINE + ".DataTable", make.array(
            [p.fname("Row", n) + row(p, n) for n in range(ROWS)]))
    return fill


def elements(p):
    kind = make.struct_type("Row", "/Script/Fixture")
    p.thing(p.tag("Rows", f"ArrayProperty({kind})",
                  make.array([fixed_row(p, n) for n in range(ROWS)])))


def exports(p):
    for n in range(EXPORTS):
        p.export(make.THING, "Thing", p.root(
            p.tag("Id", "IntProperty", i32(n)), p.tag("Speed", "FloatProperty", f32(n / 7)),
            p.native("At", "Vector", f64(n, n + 1, n + 2)),
            p.tag("Kind", "NameProperty", p.fname("Kind", n % 5))) + i32(0), number=n)


def numbers(p):
    p.thing(p.tag("Floats", "ArrayProperty(FloatProperty)",
                  i32(ROWS * 25) + f32(*range(ROWS * 25))),
            p.tag("Names", "ArrayProperty(NameProperty)",
                  i32(ROWS * 5) + b"".join(p.fname("Kind", n % 9) for n in range(ROWS * 5))))


CASES = {
    "equal-rows": table(fixed_row), "equal-elements": elements, "varied-lengths": table(varied_row),
    "unlike-rows": table(unlike_row), "one-text-a-row": table(texts_row), "many-exports": exports,
    "large-arrays": numbers,
}


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--out", type=Path, required=True)
    out = parser.parse_args().out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    paths = []
    for name, fill in CASES.items():
        package = make.Package(make.UE58)
        fill(package)
        path = out / f"{name}.uasset"
        path.write_bytes(package.build())
        (out / f"{name}.txt").write_text(f"{path}\n", encoding="utf-8", newline="\n")
        paths.append(path)
        print(f"{name}: {path.stat().st_size:,} bytes")
    (out / "list.txt").write_text("".join(f"{path}\n" for path in paths), encoding="utf-8",
                                  newline="\n")


if __name__ == "__main__":
    main()
