#!/usr/bin/env python3
"""Run a canonical-dump tool over a package list in several processes and join the output.

    run-dump.py --tool <tool> --list <file> --processes <n> --out <folder> [--timeout <seconds>]
                [-- <tool options, such as --text-filter or --mode full>]

A package that ends the process, or that takes longer than the timeout, is recorded as killed and
the run goes on after it. The rules are in blood/uasset/docs/canonical-dump.md. The joined dump is
<folder>/dump.jsonl. Exit codes: 0 every package done; 1 the dump holds killed packages; 2 the tool
did not start or broke the format, and there is no joined dump.
"""

import argparse
import os
import re
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

DUMP_LINE = re.compile(rb'\["dump",[0-9]+,"[a-z]+"\]\n')
# The lines that carry a package through the stream; everything else is the comparer's business.
STEP = re.compile(rb'^\["(package|end)",(0|[1-9][0-9]{0,17})(?:,"done"\]$|,)', re.M)
RESERVED = ("--list", "--start", "--end", "--package", "--export", "--coverage")
# What a package costs besides its bytes, so that a list of small files is split by count.
PACKAGE_COST = 32 * 1024


class DriverError(Exception):
    """The tool could not be run as agreed; no package is to blame."""


def read_paths(path):
    text = Path(path).read_bytes().decode("utf-8")
    lines = text.split("\n")
    if lines[-1] == "":
        lines.pop()
    if not lines:
        raise DriverError(f"{path}: the list is empty")
    return [line.removesuffix("\r").split("\t")[0] for line in lines]


def split(paths, count):
    """At most `count` contiguous ranges of about equal cost, together the whole list."""
    sizes = {}
    for path in paths:
        if path not in sizes:
            try:
                sizes[path] = os.stat(path).st_size
            except OSError:
                sizes[path] = 0
    costs = [sizes[path] + PACKAGE_COST for path in paths]
    total = sum(costs)
    ranges, start, done = [], 0, 0
    for index, cost in enumerate(costs):
        done += cost
        if done * count >= total * (len(ranges) + 1):
            ranges.append((start, index + 1))
            start = index + 1
    return ranges


class Attempt:
    """One process, its output copied to `out`, and how far it got."""

    def __init__(self, command, out, errors, timeout, start, end, cancelled):
        self.dumped = None
        self.next = start
        self.end = end
        self.opened = False
        self.broken = None
        self.timed_out = False
        self.moved = time.monotonic()
        self.head = b""
        self.line = b""
        self.failure = None
        self.finished = threading.Event()
        try:
            process = subprocess.Popen(
                command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=errors
            )
        except OSError as error:
            raise DriverError(f"cannot start {command[0]}: {error}") from error
        reader = threading.Thread(target=self.copy, args=(process.stdout, out), daemon=True)
        try:
            reader.start()
            # The clock restarts with every finished package, not with every byte: a process
            # stuck in a loop that prints is stuck all the same.
            while not self.finished.is_set():
                left = self.moved + timeout - time.monotonic()
                if left <= 0:
                    self.timed_out = True
                    break
                if self.broken or cancelled.is_set():
                    break
                self.finished.wait(min(left, 0.2))
        finally:
            # Never leave a process behind. After a failed copy nothing empties its pipe.
            if self.timed_out or self.failure or not self.finished.is_set():
                process.kill()
            else:
                try:
                    process.wait(timeout)
                except subprocess.TimeoutExpired:
                    self.timed_out = True
                    process.kill()
            process.wait()
            reader.join(30)
        if reader.is_alive():
            raise DriverError(f"something {command[0]} started still holds its output open")
        if cancelled.is_set():
            raise DriverError("cancelled")
        self.code = process.returncode
        if self.failure:
            raise DriverError(f"cannot save the output of {command[0]}: {self.failure}")

    def copy(self, stream, out):
        try:
            while chunk := stream.read1(1 << 20):
                out.write(chunk)
                if self.dumped is None:
                    self.head += chunk
                    if b"\n" not in self.head:
                        continue
                    self.dumped = self.head[: self.head.index(b"\n") + 1]
                    chunk, self.head = self.head, b""
                    self.moved = time.monotonic()
                self.scan(chunk)
        except Exception as error:  # Reported by the thread that waits for this one.
            self.failure = error
        finally:
            self.finished.set()

    def scan(self, chunk):
        # Only the start of an unfinished line is kept: the lines that matter are short.
        first = chunk.find(b"\n") + 1
        if first == 0:
            self.line = (self.line + chunk)[:128]
            return
        last = chunk.rfind(b"\n") + 1
        self.steps((self.line + chunk[: min(first, 128)])[:128])
        self.steps(chunk[first:last])
        self.line = chunk[last:][:128]

    def steps(self, lines):
        """Follows packages one by one, so that a skipped or repeated one is noticed."""
        for match in STEP.finditer(lines):
            index = int(match[2])
            ended = match[1] == b"end"
            if index != self.next or index >= self.end or ended != self.opened:
                self.broken = self.broken or (
                    f"{match[0].decode()}... came where package {self.next} was due"
                )
                return
            self.opened = not ended
            if ended:
                if not match[0].endswith(b'"done"]'):
                    self.broken = f"package {index} has an end line without \"done\""
                    return
                self.next += 1
                self.moved = time.monotonic()

    def ending(self):
        if self.timed_out:
            return "timed out"
        code = self.code
        return f"exit code {code}" + (f" (0x{code & 0xFFFFFFFF:08x})" if abs(code) > 255 else "")


def trim(path, offset):
    """Drops an unfinished last line written since `offset`."""
    with path.open("r+b") as stream:
        stream.seek(0, os.SEEK_END)
        end = stream.tell()
        while end > offset:
            start = max(offset, end - (1 << 16))
            stream.seek(start)
            newline = stream.read(end - start).rfind(b"\n")
            if newline >= 0:
                end = start + newline + 1
                break
            end = start
        stream.truncate(end)


def run_part(command, options, start, end, path, timeout, killed, prologues, cancelled):
    """Dumps one range into `path`, resuming after every package that ends the process."""
    path.write_bytes(b"")
    with path.with_suffix(".err").open("wb") as errors:
        while start < end:
            offset = path.stat().st_size
            selection = ["--start", str(start), "--end", str(end)]
            with path.open("ab") as out:
                attempt = Attempt(
                    [*command, *options, *selection], out, errors, timeout, start, end, cancelled
                )
            where = f"{selection[1]}..{end} ({attempt.ending()}, see {errors.name})"
            if attempt.dumped is None:
                raise DriverError(f"the tool did not start: no dump line for {where}")
            if not DUMP_LINE.fullmatch(attempt.dumped):
                raise DriverError(f"the first line is not a dump line for {where}")
            prologues.add(attempt.dumped)
            if attempt.broken:
                raise DriverError(f"{attempt.broken}, for {where}")
            following = attempt.next
            if following == end:
                if attempt.line:
                    raise DriverError(f"the tool wrote on after its last package, for {where}")
                if attempt.code or attempt.timed_out:
                    raise DriverError(f"the tool failed after its last package, for {where}")
                return
            trim(path, offset)
            with path.open("ab") as out:
                out.write(b'["end",%d,"killed"]\n' % following)
            killed.append((following, attempt.ending()))
            start = following + 1


def join(parts, target):
    """One dump line, then every part without its own; resumed runs keep theirs."""
    temporary = target.with_suffix(".partial")
    with temporary.open("wb") as out:
        for position, part in enumerate(parts):
            with part.open("rb") as stream:
                prologue = stream.readline()
                if position == 0:
                    out.write(prologue)
                shutil.copyfileobj(stream, out, 1 << 20)
    temporary.replace(target)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--tool", required=True, help="the dump tool; a .py file runs in Python")
    parser.add_argument("--list", required=True)
    parser.add_argument("--processes", type=int, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument(
        "--timeout", type=float, default=60, help="seconds a single package may take (60)"
    )
    parser.add_argument("options", nargs="*", help="options for the tool, after --")
    arguments = parser.parse_args()
    target = arguments.out / "dump.jsonl"
    # A dump left from an earlier run must not be taken for this one's.
    target.unlink(missing_ok=True)
    if arguments.processes < 1 or not 0 < arguments.timeout <= 86400:
        parser.error("--processes must be positive and --timeout between 0 and 86400")
    for option in arguments.options:
        if option.split("=")[0] in RESERVED:
            parser.error(f"{option} cannot be passed through")

    if os.name == "nt":
        import ctypes

        # Children inherit this: a crash ends the process instead of opening a dialog.
        ctypes.windll.kernel32.SetErrorMode(0x0001 | 0x0002)

    command = [arguments.tool]
    if arguments.tool.endswith(".py"):
        command.insert(0, sys.executable)
    options = [*arguments.options, "--list", arguments.list]

    failures, killed, prologues, completed = [], [], set(), []
    cancelled = threading.Event()

    def work(position, start, end):
        try:
            run_part(command, options, start, end, parts[position], arguments.timeout,
                     killed, prologues, cancelled)
            completed.append(position)
        except Exception as error:  # A worker that dies unnoticed would leave a hole.
            failures.append(str(error) or repr(error))

    started = time.monotonic()
    try:
        arguments.out.mkdir(parents=True, exist_ok=True)
        ranges = split(read_paths(arguments.list), arguments.processes)
        parts = [arguments.out / f"part{position}.jsonl" for position in range(len(ranges))]
        threads = [
            threading.Thread(target=work, args=(position, *bounds))
            for position, bounds in enumerate(ranges)
        ]
        for thread in threads:
            thread.start()
        try:
            for thread in threads:
                while thread.is_alive():
                    thread.join(0.2)
        except KeyboardInterrupt:
            cancelled.set()
            for thread in threads:
                thread.join()
            raise
        if not failures and len(completed) != len(ranges):
            failures.append(f"only {len(completed)} of {len(ranges)} ranges were finished")
        if len(prologues) > 1:
            failures.append(f"the processes wrote different dump lines: {sorted(prologues)}")
        if not failures:
            join(parts, target)
    except (DriverError, OSError, UnicodeDecodeError) as error:
        failures.append(str(error))
    if failures:
        for failure in failures:
            print(f"error: {failure}", file=sys.stderr)
        return 2
    for index, ending in sorted(killed):
        print(f"killed: package {index}, {ending}", file=sys.stderr)
    elapsed = time.monotonic() - started
    print(
        f"{ranges[-1][1]} packages in {len(ranges)} processes, {len(killed)} killed, "
        f"{elapsed:.1f} s: {target}",
        file=sys.stderr,
    )
    return 1 if killed else 0


if __name__ == "__main__":
    sys.exit(main())
