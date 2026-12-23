#!/usr/bin/env python3
"""Compares the speed and memory of parsers that share the command line of `decode-speed`.

    run-speed.py --tool rust=<exe> --tool blood=<exe> --list fixtures=<file> --out <folder>

Every tool runs each operation in processes of its own, and the tools take turns, so a machine that
slows down does so for all of them. Operations that visit what they decoded must give the same number
in every tool, or nothing is reported. Memory and processor time are read from outside, in the same
way for every tool. The first tool named is the one that the others are compared with.
"""

import argparse
import ctypes
import json
import statistics
import subprocess
import sys
import time
from ctypes import wintypes
from pathlib import Path

OPERATIONS = ("parse", "header", "index", "decode", "combined", "visit", "text")
TIMEOUT_SECONDS = 600
HIGH_PRIORITY_CLASS = 0x80


class MemoryCounters(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("page_faults", wintypes.DWORD)] + [
        (name, ctypes.c_size_t) for name in (
            "peak_working_set", "working_set", "peak_paged_pool", "paged_pool",
            "peak_nonpaged_pool", "nonpaged_pool", "private", "peak_private")]


kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
psapi = ctypes.WinDLL("psapi", use_last_error=True)


def processor_times(handle):
    """User and kernel seconds of a process that may have ended."""
    created, ended, kernel, user = (wintypes.FILETIME() for _ in range(4))
    if not kernel32.GetProcessTimes(handle, *map(ctypes.byref, (created, ended, kernel, user))):
        raise ctypes.WinError(ctypes.get_last_error())
    return [((each.dwHighDateTime << 32) | each.dwLowDateTime) / 1e7 for each in (user, kernel)]


def system_times():
    idle, kernel, user = (wintypes.FILETIME() for _ in range(3))
    kernel32.GetSystemTimes(*map(ctypes.byref, (idle, kernel, user)))
    idle, kernel, user = (
        (each.dwHighDateTime << 32) | each.dwLowDateTime for each in (idle, kernel, user))
    return idle, kernel + user


def run(tool, packages, operation, options, core):
    """One process: what it printed, with its memory and processor time."""
    command = [str(tool), "--list", str(packages), "--operation", operation, *options]
    process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               creationflags=HIGH_PRIORITY_CLASS)
    handle = wintypes.HANDLE(int(process._handle))
    if core is not None:
        kernel32.SetProcessAffinityMask(handle, ctypes.c_size_t(1 << core))
    out, error = process.communicate(timeout=TIMEOUT_SECONDS)
    if process.returncode != 0:
        raise SystemExit(f"{' '.join(command)}\nexited with {process.returncode}: "
                         f"{error.decode(errors='replace')[:2000]}")
    memory = MemoryCounters()
    memory.cb = ctypes.sizeof(memory)
    if not psapi.GetProcessMemoryInfo(handle, ctypes.byref(memory), memory.cb):
        raise ctypes.WinError(ctypes.get_last_error())
    user, kernel = processor_times(handle)
    return {**json.loads(out), "userSeconds": user, "kernelSeconds": kernel,
            "peakWorkingSet": memory.peak_working_set, "peakPrivate": memory.peak_private,
            "pageFaults": memory.page_faults}


def summary(runs):
    """The figures of one tool, list and operation over all its processes."""
    samples = [sample for each in runs for sample in each["samplesNs"]]
    result = {
        "packages": runs[0]["packages"], "bytes": runs[0]["bytes"], "result": runs[0]["result"],
        "heap": runs[0]["heap"],
        "peakWorkingSet": min(each["peakWorkingSet"] for each in runs),
        "peakPrivate": min(each["peakPrivate"] for each in runs),
        "userSeconds": statistics.median(each["userSeconds"] for each in runs),
        "kernelSeconds": statistics.median(each["kernelSeconds"] for each in runs),
    }
    if samples:
        samples.sort()
        result |= {"medianNs": statistics.median(samples), "minNs": samples[0],
                   "p90Ns": samples[int(len(samples) * 0.9)], "samples": len(samples)}
    return result


def megabytes(count):
    return f"{count / 1e6:,.1f}"


def table(results, tools, lists, which):
    """`which` names the time to report: `medianNs` or `minNs`."""
    lines = []
    for name in lists:
        rows = {operation: result for (each, operation), result in results.items() if each == name}
        first = next(iter(rows.values()))[tools[0]]
        lines += [f"### {name}: {first['packages']:,} packages, {megabytes(first['bytes'])} MB", "",
                  "| Operation | " + " | ".join(
                      f"{tool} ms | MB/s" + (" | faster" if tool != tools[0] else "")
                      for tool in tools) + " |",
                  "| --- |" + " ---: | ---: |" + " ---: | ---: | ---: |" * (len(tools) - 1)]
        for operation, by_tool in rows.items():
            if "medianNs" not in by_tool[tools[0]]:
                continue
            cells = []
            for tool in tools:
                time_ns = by_tool[tool][which]
                cells += [f"{time_ns / 1e6:,.2f}", f"{first['bytes'] * 1000 / time_ns:,.0f}"]
                if tool != tools[0]:
                    cells.append(f"{by_tool[tools[0]][which] / time_ns:.2f}x")
            lines.append(f"| {operation} | " + " | ".join(cells) + " |")
        load = rows.get("load")
        if load:
            lines += ["", "| Memory beyond the loaded files, MB | " + " | ".join(tools) + " |",
                      "| --- |" + " ---: |" * len(tools)]
            for operation, by_tool in rows.items():
                if operation != "load":
                    lines.append(f"| {operation} | " + " | ".join(megabytes(
                        by_tool[tool]["peakPrivate"] - load[tool]["peakPrivate"])
                        for tool in tools) + " |")
        lines.append("")
    return "\n".join(lines)


def pairs(values):
    result = {}
    for value in values:
        name, separator, path = value.partition("=")
        if not separator or not Path(path).is_file():
            raise SystemExit(f"{value} is not <name>=<existing file>")
        result[name] = Path(path)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--tool", action="append", required=True, metavar="NAME=EXE")
    parser.add_argument("--list", action="append", required=True, metavar="NAME=FILE")
    parser.add_argument("--operations", default=",".join(OPERATIONS))
    parser.add_argument("--rounds", type=int, default=3, help="processes per tool and operation")
    parser.add_argument("--runs", type=int, default=7, help="samples per process")
    parser.add_argument("--batch-ms", type=int, default=30)
    parser.add_argument("--core", type=int, help="run every process on this logical processor")
    parser.add_argument("--fastest", action="store_true",
                        help="report the fastest sample, not the median, for a machine that others use")
    parser.add_argument("--no-memory", action="store_true", help="skip `load` and `keep`")
    parser.add_argument("--out", type=Path, required=True)
    arguments = parser.parse_args()
    tools, lists = pairs(arguments.tool), pairs(arguments.list)
    operations = arguments.operations.split(",")
    if not arguments.no_memory:
        operations = ["load", *operations, "keep"]
    options = ["--runs", str(arguments.runs), "--batch-ms", str(arguments.batch_ms)]

    started, before = time.perf_counter(), system_times()
    runs, own = {}, 0
    for round_ in range(arguments.rounds):
        for name, packages in lists.items():
            for operation in operations:
                # Every tool goes first equally often.
                order = list(tools)[round_ % len(tools):] + list(tools)[:round_ % len(tools)]
                for tool in order:
                    result = run(tools[tool], packages, operation, options, arguments.core)
                    own += result["userSeconds"] + result["kernelSeconds"]
                    runs.setdefault((name, operation), {}).setdefault(tool, []).append(result)
    elapsed, after = time.perf_counter() - started, system_times()
    busy = ((after[1] - before[1]) - (after[0] - before[0])) / 1e7 - own

    failures = []
    for (name, operation), by_tool in runs.items():
        found = {tool: {each["result"] for each in results} for tool, results in by_tool.items()}
        if len(set.union(*found.values())) != 1:
            failures.append(f"{name} {operation}: {found}")
    if failures:
        print("The tools did not decode the same:\n" + "\n".join(failures))
        return 1
    results = {key: {tool: summary(each) for tool, each in by_tool.items()}
               for key, by_tool in runs.items()}
    text = table(results, list(tools), lists, "minNs" if arguments.fastest else "medianNs")
    text += (f"Every result agrees. {elapsed:.0f} s; everything else on the machine used "
             f"{busy / elapsed:.1f} processors meanwhile.\n")
    arguments.out.mkdir(parents=True, exist_ok=True)
    (arguments.out / "speed.md").write_text(text, encoding="utf-8")
    (arguments.out / "speed.json").write_text(json.dumps({
        "options": vars(arguments) | {"out": str(arguments.out)}, "otherProcessors": busy / elapsed,
        "results": [{"list": name, "operation": operation, "tools": by_tool}
                    for (name, operation), by_tool in results.items()],
    }, indent=1), encoding="utf-8")
    print(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
