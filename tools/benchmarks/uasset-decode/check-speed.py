"""Times what CI does with the parser alone, in Rust and in Blood: format or lint, type check, tests.

    check-speed.py --rust <checkout> --blood <workspace> --out <empty folder> [--rounds 3] [--jobs N]

Works on copies in the output folder. Each round starts from nothing, then runs everything again
without a change, after a change in a function that everything uses, and after one that few use.
Dependencies are downloaded before. Blood runs again only the tests that a change can reach.
"""

import argparse
import json
import os
import shutil
import statistics
import subprocess
import time
from pathlib import Path

RUST = {
    "format": "cargo fmt -p uasset-parser -- --check",
    "lint": "cargo clippy --locked -q -p uasset-parser --all-targets -- -D warnings",
    "test": "cargo test --locked -q -p uasset-parser --all-targets",
    "wasm check": "cargo check --locked -q -p uasset-parser --lib --target wasm32-unknown-unknown",
}
BLOOD = {
    "check": "blood --db {store} check uasset",
    "lint": "blood --db {store} lint uasset",
    "test": "blood --db {store} test uasset",
}
# Blood's lint fails for advice too, and there is some, so its result doesn't count.
ADVISORY = {BLOOD["lint"]}
# The file, a line in it and what goes after that line; {n} is another number every time.
EDITS = {
    "rust": {
        "used everywhere": (
            "crates/uasset-parser/src/archive.rs",
            "    pub fn read_i32(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<i32, ArchiveError> {",
            "        std::hint::black_box({n}_u32);",
        ),
        "used by enums": (
            "crates/uasset-parser/src/asset.rs",
            "fn enum_cpp_form(raw_form: u8, cpp_form_offset: u64) -> Result<EnumCppForm, AssetError> {",
            "    std::hint::black_box({n}_u32);",
        ),
    },
    "blood": {
        "used everywhere": (
            "uasset/cursor.blood",
            "pub fn Cur.u64(mut c: Cur, field: uasset.Field) -> u64 fails { uasset.Failure } {",
            "    let _ = {n}u32.black_box()",
        ),
        "used by enums": (
            "uasset/asset_enum.blood",
            "priv fn Decoder.enumerators(mut w: Decoder, mut c: cursor.Cur) -> Rows fails { Failure } {",
            "    let _ = {n}u32.black_box()",
        ),
    },
}


def edit(root, place, number):
    name, line, added = place
    path = root / name
    # Always from the untouched text, so edits don't pile up.
    kept = path.with_name(path.name + ".kept")
    if not kept.exists():
        shutil.copyfile(path, kept)
    text = kept.read_text(encoding="utf-8")
    if text.count(line + "\n") != 1:
        raise SystemExit(f"{name} has no single line {line!r}")
    path.write_text(text.replace(line, line + "\n" + added.replace("{n}", str(number))), encoding="utf-8", newline="\n")


def run_all(steps, root, environment, log, store):
    took = {}
    for name, command in steps.items():
        started = time.perf_counter()
        done = subprocess.run(
            command.format(store=store), cwd=root, env=environment, stdout=log, stderr=subprocess.STDOUT, shell=True
        )
        took[name] = time.perf_counter() - started
        if done.returncode != 0 and command not in ADVISORY:
            raise SystemExit(f"failed: {command}; see {log.name}")
    return took


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--rust", type=Path, required=True)
    parser.add_argument("--blood", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--jobs", type=int, default=os.cpu_count())
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True)
    ignored = shutil.ignore_patterns("target", "node_modules", ".git", ".blood")
    shutil.copytree(args.rust, out / "rust", ignore=ignored)
    shutil.copytree(args.blood, out / "blood", ignore=ignored)
    results = []
    number = 0
    for round_index in range(args.rounds):
        for language, steps in (("rust", RUST), ("blood", BLOOD)):
            root = out / language
            fresh = out / f"built-{language}-{round_index}"
            environment = os.environ | {
                "CARGO_TARGET_DIR": str(fresh), "CARGO_BUILD_JOBS": str(args.jobs), "BLOOD_JOBS": str(args.jobs),
                "RUSTC_WRAPPER": "", "CARGO_TERM_COLOR": "never",
            }
            with open(out / f"{language}-{round_index}.log", "wb") as log:
                for state in ("from nothing", "no change", *EDITS[language]):
                    if state in EDITS[language]:
                        number += 1
                        edit(root, EDITS[language][state], number)
                    took = run_all(steps, root, environment, log, fresh)
                    results.append({"round": round_index, "language": language, "state": state, "seconds": took})
            for place in EDITS[language].values():
                shutil.copyfile(root / (place[0] + ".kept"), root / place[0])
    (out / "results.json").write_text(json.dumps({"jobs": args.jobs, "runs": results}, indent="\t"))
    print(f"{args.jobs} jobs, median of {args.rounds}, seconds")
    for state in ("from nothing", "no change", "used everywhere", "used by enums"):
        for language, steps in (("rust", RUST), ("blood", BLOOD)):
            rows = [r["seconds"] for r in results if r["language"] == language and r["state"] == state]
            parts = {name: statistics.median(row[name] for row in rows) for name in steps}
            total = statistics.median(sum(row.values()) for row in rows)
            print(f"{state:16} {language:6} {total:6.1f}  " + ", ".join(f"{k} {v:.1f}" for k, v in parts.items()))


if __name__ == "__main__":
    main()
