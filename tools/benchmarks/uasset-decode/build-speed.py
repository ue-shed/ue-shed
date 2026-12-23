"""Builds the speed tools and libraries of both parsers in every variant, and lists their sizes.

  python build-speed.py --out <folder> [--only rust,blood-default] [--jobs 3]

`cargo` and `blood` must be on the PATH, with the LLVM that `blood` needs. The folder gets `bin`,
`sizes.json` and `sizes.md`; build output stays beside them and makes the next run quick. A build
whose name starts with one of the words after `--only` is built, and the rest keep their size.
"""

import argparse
import gzip
import json
import os
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
WASM = "wasm32-unknown-unknown"
# Blood's default CPU and its checks, for a comparison of the languages and not of their defaults. The
# allocator is the one of the shipping reader.
MATCHED = "-C target-cpu=x86-64-v3 -C overflow-checks=on"

# name: kind, cargo options, RUSTFLAGS, environment.
RUST = {
    "ship": ("exe", [], "", {}),
    "mimalloc": ("exe", ["--features", "mimalloc"], "", {}),
    "count": ("exe", ["--features", "count-allocations"], "", {}),
    "matched": ("exe", ["--features", "mimalloc"], MATCHED, {}),
    "library": ("dll", [], "", {}),
    "library-small": ("dll", [], "", {"CARGO_PROFILE_RELEASE_OPT_LEVEL": "s"}),
    "library-empty": ("dll", ["--features", "empty-probe"], "", {}),
    "wasm": ("wasm", [], "-C target-feature=+simd128", {}),
    "wasm-small": ("wasm", [], "-C target-feature=+simd128", {"CARGO_PROFILE_RELEASE_OPT_LEVEL": "s"}),
    "wasm-empty": ("wasm", ["--features", "empty-probe"], "-C target-feature=+simd128", {}),
}
# Rust's release profile has fat LTO too. "default" is what `blood build --release` gives.
FAT = ["--lto", "full"]
# name: kind, options of `blood build`, BLOOD_CPU.
BLOOD_BUILDS = {
    "ship": ("exe", FAT, None),
    "default": ("exe", [], None),
    "generic": ("exe", FAT, "generic"),
    "library": ("dll", FAT, None),
    "library-default": ("dll", [], None),
    "library-small": ("dll", ["--opt", "s", *FAT], None),
    "library-empty": ("dll", FAT, None),
    # WebAssembly builds always use thin LTO.
    "wasm": ("wasm", [], None),
    "wasm-small": ("wasm", ["--opt", "s"], None),
    "wasm-empty": ("wasm", [], None),
}


def run(name, command, cwd, environment):
    done = subprocess.run(
        command, cwd=cwd, env=environment, text=True, encoding="utf-8", errors="replace",
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    )
    if done.returncode != 0:
        raise SystemExit(f"{name} failed\n{done.stdout[-6000:]}")


def build_rust(out, name):
    kind, options, flags, extra = RUST[name]
    target = out / "rust" / name
    # The package only turns symbols off in the workspace's profile, which it is not part of.
    environment = os.environ | extra | {
        "CARGO_TARGET_DIR": str(target), "RUSTFLAGS": flags, "CARGO_PROFILE_RELEASE_STRIP": "symbols",
    }
    command = ["cargo", "build", "--release", *options]
    command += ["--bin", "decode-speed"] if kind == "exe" else ["--lib"]
    folder = target / "release"
    if kind == "wasm":
        command += ["--target", WASM]
        folder = target / WASM / "release"
    run(f"rust-{name}", command, HERE, environment)
    built = {"exe": "decode-speed.exe", "dll": "uasset_probe.dll", "wasm": "uasset_probe.wasm"}[kind]
    return folder / built, kind


def build_blood(out, name, blood):
    kind, options, cpu = BLOOD_BUILDS[name]
    folder = out / "blood" / name
    package = folder / "dump"
    shutil.rmtree(package, ignore_errors=True)
    package.mkdir(parents=True)
    (folder / "workspace.blood").write_text('Workspace { members: ["uasset", "dump"] }\n')
    shutil.rmtree(folder / "uasset", ignore_errors=True)
    shutil.copytree(blood / "uasset", folder / "uasset", ignore=shutil.ignore_patterns("*_tests.blood", "docs"))
    probe = kind != "exe"
    if name.endswith("-empty"):
        sources = [blood / "probe" / "nothing.blood"]
    else:
        sources = [path for path in (blood / "dump").glob("*.blood") if not path.name.endswith("_tests.blood")]
        sources += [blood / "speed" / "canon.blood", blood / "speed" / "work.blood"]
        sources.append(blood / "probe" / "library.blood" if probe else blood / "speed" / "main.blood")
    if probe:
        sources.append(blood / "probe" / "package.blood")
    # Later files take the place of the dump's own.
    for path in sources:
        shutil.copyfile(path, package / path.name)
    if probe:
        (package / "main.blood").unlink(missing_ok=True)
    built = folder / f"built.{kind}"
    command = ["blood", "--db", str(out / "blood" / "stores" / name), "build", "dump", "--release", *options]
    if probe:
        command += ["--emit", "cdylib"]
    if kind == "wasm":
        command += ["--target", WASM]
    environment = os.environ | ({"BLOOD_CPU": cpu} if cpu else {})
    run(f"blood-{name}", [*command, "-o", str(built)], folder, environment)
    return built, kind


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--only", default="rust,blood")
    parser.add_argument("--blood", type=Path, default=HERE.parents[2] / "blood", help="the Blood workspace")
    parser.add_argument("--jobs", type=int, default=3, help="how many builds at once")
    args = parser.parse_args()
    out = args.out.resolve()
    (out / "bin").mkdir(parents=True, exist_ok=True)
    names = [f"rust-{name}" for name in RUST] + [f"blood-{name}" for name in BLOOD_BUILDS]
    wanted = [name for name in names if name.startswith(tuple(args.only.split(",")))]
    if not wanted:
        raise SystemExit(f"--only selects none of {', '.join(names)}")

    def build(name):
        language, _, variant = name.partition("-")
        built, kind = build_rust(out, variant) if language == "rust" else build_blood(out, variant, args.blood)
        shutil.copyfile(built, out / "bin" / f"{name}.{kind}")
        print(f"{name} built", flush=True)

    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(build, wanted))

    sizes = {}
    for path in sorted((out / "bin").iterdir()):
        data = path.read_bytes()
        sizes[path.name] = {"bytes": len(data), "gzip": len(gzip.compress(data, 9))}
    (out / "sizes.json").write_text(json.dumps(sizes, indent="\t") + "\n")
    rows = ["| File | KiB | gzip KiB |", "|---|--:|--:|"]
    rows += [f"| {name} | {size['bytes'] / 1024:.1f} | {size['gzip'] / 1024:.1f} |" for name, size in sizes.items()]
    (out / "sizes.md").write_text("\n".join(rows) + "\n")
    print("\n".join(rows))


if __name__ == "__main__":
    sys.exit(main())
