"""Times whole project scans, one program after another in turns, on a warm or an emptied file cache.

    run-scan.py --folder <project>/Content --out <results.json> --rounds 5 [--cold]
        --tool <name>=<command with {folder}, {project} and {cache}> ...

A command gets a new empty {cache} folder every time. For --cold, every package below the folder is
opened once without buffering before each run, which makes Windows drop what it holds of the file;
the folders themselves stay cached. Nothing below the folder is written.
"""

import argparse
import ctypes
import json
import os
import shlex
import shutil
import statistics
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from ctypes import wintypes
from pathlib import Path

kernel = ctypes.WinDLL("kernel32", use_last_error=True)
kernel.CreateFileW.restype = wintypes.HANDLE
kernel.CreateFileW.argtypes = [
    wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE,
]
kernel.CloseHandle.argtypes = [wintypes.HANDLE]
kernel.GetProcessTimes.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(ctypes.c_ulonglong)] * 4
GENERIC_READ, SHARE_ALL, OPEN_EXISTING, NO_BUFFERING = 0x80000000, 7, 3, 0x20000000


class Memory(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
        (name, ctypes.c_size_t)
        for name in ("peak", "working", "peak_paged", "paged", "peak_nonpaged", "nonpaged", "pagefile", "peak_pagefile")
    ]


class Counters(ctypes.Structure):
    _fields_ = [(name, ctypes.c_ulonglong) for name in ("reads", "writes", "others", "read", "written", "other")]


kernel.K32GetProcessMemoryInfo.argtypes = [wintypes.HANDLE, ctypes.POINTER(Memory), wintypes.DWORD]
kernel.GetProcessIoCounters.argtypes = [wintypes.HANDLE, ctypes.POINTER(Counters)]


def packages(folder):
    for root, _, names in os.walk(folder):
        for name in names:
            if name.endswith((".uasset", ".umap")):
                yield os.path.join(root, name)


def forget(paths):
    def one(path):
        handle = kernel.CreateFileW(path, GENERIC_READ, SHARE_ALL, None, OPEN_EXISTING, NO_BUFFERING, None)
        if handle in (None, wintypes.HANDLE(-1).value):
            raise ctypes.WinError(ctypes.get_last_error(), path)
        kernel.CloseHandle(handle)

    with ThreadPoolExecutor(32) as pool:
        for _ in pool.map(one, paths, chunksize=256):
            pass


def run(command, folder):
    with tempfile.TemporaryDirectory(prefix="scan-") as cache:
        filled = [
            part.format(folder=folder.as_posix(), project=folder.parent.as_posix(), cache=Path(cache).as_posix())
            for part in shlex.split(command)
        ]
        environment = dict(os.environ)
        while "=" in filled[0]:
            name, _, value = filled.pop(0).partition("=")
            environment[name] = value
        started = time.perf_counter()
        process = subprocess.Popen(filled, stdout=subprocess.PIPE, env=environment)
        output = process.stdout.read()
        if process.wait() != 0:
            raise SystemExit(f"{command} exited with {process.returncode}")
        wall = (time.perf_counter() - started) * 1e3
        handle = int(process._handle)
        times = [ctypes.c_ulonglong() for _ in range(4)]
        kernel.GetProcessTimes(handle, *map(ctypes.byref, times))
        memory, counters = Memory(cb=ctypes.sizeof(Memory)), Counters()
        kernel.K32GetProcessMemoryInfo(handle, ctypes.byref(memory), memory.cb)
        kernel.GetProcessIoCounters(handle, ctypes.byref(counters))
        return {
            "wallMs": wall,
            "userMs": times[3].value / 1e4,
            "kernelMs": times[2].value / 1e4,
            "peakMiB": memory.peak / 2**20,
            "readMiB": counters.read / 2**20,
            "reported": json.loads(output),
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--folder", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--cold", action="store_true")
    parser.add_argument("--tool", action="append", required=True, metavar="NAME=COMMAND")
    args = parser.parse_args()
    tools = dict(tool.split("=", 1) for tool in args.tool)
    paths = list(packages(args.folder)) if args.cold else []
    runs = {name: [] for name in tools}
    if not args.cold:
        for command in tools.values():
            run(command, args.folder)
    order = list(tools)
    for _ in range(args.rounds):
        for name in order:
            if args.cold:
                forget(paths)
            runs[name].append(run(tools[name], args.folder))
        # So that no program always follows the same one.
        order = order[1:] + order[:1]
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps({"folder": args.folder.name, "cold": args.cold, "runs": runs}, indent="\t"))
    for name, results in runs.items():
        def middle(key):
            return statistics.median(result[key] for result in results)

        walls = sorted(result["wallMs"] for result in results)
        inner = statistics.median(r["reported"].get("totalMs", r["reported"].get("durationMs")) for r in results)
        print(
            f"{name:16} wall {middle('wallMs'):8.0f} ms ({walls[0]:.0f}-{walls[-1]:.0f})  own {inner:8.0f}"
            f"  user {middle('userMs'):8.0f}  kernel {middle('kernelMs'):8.0f}  peak {middle('peakMiB'):7.1f} MiB"
            f"  read {middle('readMiB'):8.1f} MiB"
        )


if __name__ == "__main__":
    main()
