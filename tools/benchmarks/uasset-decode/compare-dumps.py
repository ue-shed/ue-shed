#!/usr/bin/env python3
"""Decide whether two canonical dumps prove that two parsers agree on a package list.

    compare-dumps.py <list> <first> <second>

A pass needs both dumps to hold every line of the list, in order, complete and ended by "done", with
no crash and no unreadable file, and every byte to be equal. The format is defined by
blood/uasset/docs/canonical-dump.md. Exit codes: 0 pass; 1 different; 2 a list or dump that breaks
the format; 3 nothing different, but incomplete, crashed or unreadable packages; 4 an identical
selection under --diagnose-selection, which is never a pass.
"""

import argparse
import hashlib
import json
import re
import sys
from collections import Counter

PASS, DIFFERENT, INVALID, INCOMPLETE, SELECTION = range(5)
VERSION = 2
CHUNK = 1 << 22

SECTIONS = (
    b"summary",
    b"names",
    b"soft_object_paths",
    b"imports",
    b"exports",
    b"metadata",
    b"dependencies",
    b"gatherable_text",
)
FALLIBLE = SECTIONS[5:]

INT = rb"(?:0|[1-9][0-9]*)"
# Only characters that have no literal form may be written as \u escapes.
ESCAPE = (
    rb'\\(?:["\\]|u(?:00(?:[0189a-f][0-9a-f]|7f)|0[1-9a-f][0-9a-f]{2}|[1-9a-f][0-9a-f]{3}))'
)
STRING = rb'"[^"\\\n]*(?:' + ESCAPE + rb'[^"\\\n]*)*"'
KIND = (
    rb'"(?:malformed_data|resource_limit|unsupported_format|unsupported_version'
    rb'|unsupported_capability)"'
)
HASH = rb'"[0-9a-f]{64}"'
SIZED = INT + b"," + HASH


def constant(result):
    """The bytes and hash fields of a value that is only its result, such as `["panic"]`."""
    value = b'["' + result + b'"]'
    return b'%d,"%s"' % (len(value), hashlib.sha256(value).hexdigest().encode())


# What follows a record's name: result, error kind, byte count and hash.
PANIC = b'"panic",null,' + constant(b"panic")
FAILED = b'"error",' + KIND + b"," + SIZED
HEADER = rb'\["header",(' + INT + rb'),"([a-z_]+)",(?:"ok",null,' + SIZED + b"|" + FAILED
HEADER += b"|" + PANIC + b")"
EXPORT = rb'\["export",(' + INT + b"),(" + INT + b"),(?:null|" + STRING + b"),"
EXPORT += rb'(?:"decoded",null,' + SIZED + rb'|"skipped",null,' + constant(b"skipped")
EXPORT += b"|" + FAILED + b"|" + PANIC + b")"
# Whole lines of a hash dump, and the same up to where a full dump's value begins.
HEADER_LINES = re.compile(rb"^" + HEADER + rb"\]$", re.M)
EXPORT_LINES = re.compile(rb"^" + EXPORT + rb"\]$", re.M)
HEADER_START = re.compile(HEADER)
EXPORT_START = re.compile(EXPORT)
PACKAGE_TAIL = re.compile(
    b"(?:" + INT + b"," + HASH + b',(?:"ok",null,(' + INT + b')|"(error)",' + KIND
    + b',null|"(panic)",null,null)|null,null,"(unreadable)",null,null)' + rb"\]"
)
END_LINE = re.compile(rb'\["end",(' + INT + rb'),"(done|killed)"\]\n')
DUMP_LINE = re.compile(rb'\["dump",(' + INT + rb'),"(all|text)"\]\n')
INDEX = re.compile(rb'\["(?:package|header|export|end)",(' + INT + rb")[,\]]")
PRINTABLE = bytes([10, *range(32, 127)])
PANICKED = b"," + PANIC


class Invalid(Exception):
    """A list or dump that breaks the format, so nothing can be concluded from it."""


def canonical_string(text):
    def escape(match):
        character = match[0]
        if character in '"\\':
            return "\\" + character
        units = character.encode("utf-16-be")
        return "".join(f"\\u{units[at]:02x}{units[at + 1]:02x}" for at in range(0, len(units), 2))

    return '"' + re.sub(r'[^ !#-\[\]-~]', escape, text) + '"'


def list_prefix(index, line):
    """How the package line for a list line must begin."""
    path, *mutation = line.split("\t")
    numbers = mutation[1:]
    known = {"trunc": 1, "xor": 2, "u32": 2}
    if not path or (mutation and known.get(mutation[0]) != len(numbers)):
        raise Invalid(f"list line index {index}: not a path or a path and one mutation")
    if not all(re.fullmatch("[0-9]+", number) for number in numbers):
        raise Invalid(f"list line index {index}: a mutation argument is not a decimal number")
    change = "null"
    if mutation:
        change = f'["{mutation[0]}",' + ",".join(str(int(number)) for number in numbers) + "]"
    return f'["package",{index},{canonical_string(path)},{change},'.encode("ascii")


def read_list(path):
    with open(path, "rb") as stream:
        text = stream.read().decode("utf-8")
    lines = text.split("\n")
    if lines[-1] == "":
        lines.pop()
    if not lines:
        raise Invalid(f"{path}: the list is empty")
    lines = [line.removesuffix("\r") for line in lines]
    return lines, [list_prefix(index, line) for index, line in enumerate(lines)]


class Dump:
    """Reads a dump as one block of raw bytes per package, without splitting it into lines."""

    def __init__(self, path):
        self.path = path
        self.stream = open(path, "rb")
        self.buffer = b""
        self.eof = False
        self.full = None
        self.last = -1
        prologue = self.take_line()
        match = DUMP_LINE.fullmatch(prologue)
        if not match:
            raise self.invalid("the first line is not a dump line")
        if int(match[1]) != VERSION:
            raise self.invalid(f"format version {int(match[1])}, expected {VERSION}")
        self.prologue = prologue

    def invalid(self, message):
        return Invalid(f"{self.path}: {message}")

    def fill(self):
        chunk = self.stream.read(CHUNK)
        if chunk:
            self.buffer += chunk
        else:
            self.eof = True

    def take_line(self):
        while b"\n" not in self.buffer and not self.eof:
            self.fill()
        at = self.buffer.find(b"\n") + 1
        line, self.buffer = self.buffer[:at], self.buffer[at:]
        return line

    def blocks(self):
        """Yields (index, raw bytes) per package; the bytes include the end line if there is one."""
        killed = False
        position = 0
        while True:
            # Find the end line that closes this block; `searched` avoids rescanning long values.
            searched = position
            while True:
                if self.buffer.startswith(b'["end",', position):
                    mark = position
                else:
                    mark = self.buffer.find(b'\n["end",', searched)
                    mark += mark >= 0
                stop = self.buffer.find(b"\n", mark) if mark >= 0 else -1
                if stop >= 0 or self.eof:
                    break
                self.buffer, searched = self.buffer[position:], searched - position
                position = 0
                searched = max(searched, len(self.buffer) - 8)
                if mark >= 0:
                    searched = 0
                self.fill()
            block = self.buffer[position : stop + 1] if stop >= 0 else self.buffer[position:]
            position += len(block)
            if not block:
                return
            if not block.endswith(b"\n"):
                raise self.invalid("the last line is not complete")
            if block.startswith(b'["dump",'):
                # Only a run resumed after a killed package starts again with its prologue.
                if not killed or not block.startswith(self.prologue):
                    raise self.invalid(f"unexpected dump line after package {self.last}")
                block = block[len(self.prologue) :]
                if not block:
                    raise self.invalid("nothing follows the last dump line")
            yield from self.split(block)
            killed = block.endswith(b',"killed"]\n')

    def split(self, block):
        """Separates packages without an end line from the one whose end line closes the block."""
        if block.translate(None, PRINTABLE):
            raise self.invalid(f"bytes that are not printable ASCII after package {self.last}")
        if b'\n["dump",' in block:
            raise self.invalid(f"unexpected dump line after package {self.last}")
        starts = [0]
        at = block.find(b'\n["package",')
        while at >= 0:
            starts.append(at + 1)
            at = block.find(b'\n["package",', at + 1)
        for start, stop in zip(starts, [*starts[1:], len(block)]):
            raw = block[start:stop]
            match = INDEX.match(raw)
            if not match:
                raise self.invalid(f"unknown line after package {self.last}: {raw[:80]!r}")
            index = int(match[1])
            if index <= self.last:
                raise self.invalid(f"package {index} follows package {self.last}")
            self.last = index
            yield index, raw

    def lines(self, index, region, start, whole):
        """The matches of a region's lines, after checking each value of a full dump."""
        count = region.count(b"\n")
        if count == 0:
            return []
        if self.full is None:
            first = region[: region.index(b"\n")]
            self.full = not whole.match(first)
        if not self.full:
            found = whole.findall(region)
            if len(found) == count:
                return found
            bad = next(line for line in region.split(b"\n") if not whole.fullmatch(line))
            raise self.invalid(f"package {index}: malformed line {bad[:160]!r}")
        found = []
        for line in region[:-1].split(b"\n"):
            match = start.match(line)
            if not match or line[match.end() : match.end() + 1] != b"," or line[-1:] != b"]":
                raise self.invalid(f"package {index}: malformed line {line[:160]!r}")
            self.check_value(index, match[0], line[match.end() + 1 : -1])
            found.append(match.groups())
        return found

    def check_value(self, index, head, value):
        result, _, size, digest = head.rsplit(b",", 3)
        result = result[result.rindex(b",") + 1 :]
        if int(size) != len(value) or digest[1:-1].decode() != hashlib.sha256(value).hexdigest():
            raise self.invalid(f"package {index}: a value does not match its size and hash")
        try:
            tag = json.loads(value)[0]
        except RecursionError:
            tag = result[1:-1].decode()  # Nested too deeply for Python; the hash still covers it.
        except (ValueError, TypeError, LookupError):
            tag = None
        if tag != result[1:-1].decode():
            raise self.invalid(f"package {index}: a value is not JSON for its result")

    def check(self, index, raw, prefix, partial):
        """Validates one package's bytes; returns why it cannot count towards a pass, or None."""
        ended = None
        at = raw.rfind(b"\n", 0, -1) + 1
        if raw.startswith(b'["end",', at):
            match = END_LINE.fullmatch(raw, at)
            if not match or int(match[1]) != index:
                raise self.invalid(f"package {index}: malformed end line {raw[at:at + 80]!r}")
            ended = match[2]
            raw = raw[:at]
        if raw.startswith(b'["package",'):
            line = raw[: raw.index(b"\n") + 1]
            if not line.startswith(prefix):
                raise self.invalid(f"package {index}: not the path or mutation of the list line")
            package = PACKAGE_TAIL.fullmatch(line, len(prefix), len(line) - 1)
            if not package:
                raise self.invalid(f"package {index}: malformed package line {line[-160:]!r}")
            raw = raw[len(line) :]
        else:
            package = None
        if package is None:
            if raw or ended == b"done":
                raise self.invalid(f"package {index}: records without a package line")
            return "killed before its package line"

        exports, failed, panicked, unreadable = package.groups()
        at = 0 if raw.startswith(b'["export",') else raw.find(b'\n["export",') + 1
        if at == 0 and not raw.startswith(b'["export",'):
            at = len(raw)
        headers = self.lines(index, raw[:at], HEADER_START, HEADER_LINES)
        found = self.lines(index, raw[at:], EXPORT_START, EXPORT_LINES)
        number = b"%d" % index
        if any(record[0] != number for record in headers + found):
            raise self.invalid(f"package {index}: a record names another package")
        # A panicking section or export is the only result this substring can mean.
        crashed = PANICKED in raw

        sections = [section for _, section in headers]
        wanted = [b"parse_error"] if failed else SECTIONS if exports is not None else ()
        self.ordered(index, "header", sections, wanted)
        self.shaped(index, raw[:at], sections)
        numbers = [export for _, export in found]
        total = int(exports or 0)
        if not (len(numbers) == total and numbers == decimal_range(total)):
            self.ascending(index, [int(export) for export in numbers], total)

        if ended is None:
            return "no end line"
        if ended == b"killed":
            return "killed"
        if unreadable:
            return "unreadable: the list names a file that cannot be read"
        if panicked or crashed:
            return "panic"
        if partial:
            return None
        if len(sections) != len(wanted):
            return f"{len(sections)} of {len(wanted)} header lines"
        if len(numbers) != total:
            return f"{len(numbers)} of {total} export lines"
        return None

    def ordered(self, index, what, got, wanted):
        positions = [wanted.index(name) if name in wanted else -1 for name in got]
        if -1 in positions or positions != sorted(set(positions)):
            raise self.invalid(f"package {index}: unexpected, repeated or reordered {what} lines")

    def ascending(self, index, got, total):
        if any(a >= b for a, b in zip(got, got[1:])) or (got and got[-1] >= total):
            raise self.invalid(f"package {index}: unexpected, repeated or reordered export lines")

    def shaped(self, index, region, sections):
        """Only three sections can fail, and a parse error is always an error."""
        if b'"error",' not in region and b'"panic",' not in region and b"parse_error" not in region:
            return
        for line, section in zip(region.split(b"\n"), sections):
            result = line[line.index(section) + len(section) + 2 :].split(b",", 1)[0]
            allowed = (b'"error"',) if section == b"parse_error" else (b'"ok"',)
            if section in FALLIBLE:
                allowed = (b'"ok"', b'"error"', b'"panic"')
            if result not in allowed:
                raise self.invalid(f"package {index}: section {section.decode()} is {result!r}")


DECIMALS = []


def decimal_range(count):
    while len(DECIMALS) < count:
        DECIMALS.append(b"%d" % len(DECIMALS))
    return DECIMALS[:count]


def records(raw):
    """A package's lines by key: the fields after the key, then the raw text without the value,
    then the raw value of a full dump."""
    found = {}
    decoder = json.JSONDecoder()
    for line in raw.decode("ascii").splitlines():
        kind = line[2 : line.index('"', 2)]
        kept = {"header": 7, "export": 8}.get(kind)
        fields, at = [], 1
        while line[at - 1] != "]" and (kept is None or len(fields) < kept):
            field, at = decoder.raw_decode(line, at)
            fields.append(field)
            at += 1
        value = line[at:-1] if kept else ""
        key = (kind, fields[2]) if kept else (kind, None)
        found[key] = (fields[3:] if kept else fields[2:], line[: at - 1], value)
    return found


def outcome(record, kind):
    """`(class or section, result/error kind)` of a record."""
    if record is None:
        return "missing"
    fields = record[0]
    result, error = {"package": fields[4:6], "header": fields[:2], "export": fields[1:3]}[kind]
    return f"{result}/{error}" if error else result


class Report:
    def __init__(self, lines, limit):
        self.lines = lines
        self.limit = limit
        self.packages = Counter()
        self.records = Counter()
        self.groups = Counter()
        self.reasons = Counter()
        self.notes = []
        self.unlisted = 0

    def note(self, text):
        if len(self.notes) < self.limit:
            self.notes.append(text)
        else:
            self.unlisted += 1

    def incomplete(self, index, first, second):
        """Neither side of such a package says anything about the other's values."""
        self.packages["incomplete"] += 1
        self.reasons[f"first: {first or 'complete'}; second: {second or 'complete'}"] += 1
        self.note(
            f"package {index} incomplete: first {first or 'complete'}, "
            f"second {second or 'complete'}\n    {self.lines[index]}"
        )

    def different(self, index, first, second, compare_values):
        """Notes and groups the unequal records; False when only one side printed its values."""
        old, new = records(first), records(second)
        differences = 0
        for key in dict.fromkeys([*old, *new]):
            a, b = old.get(key), new.get(key)
            if a and b and a[1] == b[1] and (a[2] == b[2] or not compare_values):
                continue
            differences += 1
            kind, name = key
            if kind == "end":
                continue
            before, after = outcome(a, kind), outcome(b, kind)
            label = {"package": "package line", "header": f"header {name}"}.get(kind)
            if label is None:
                label = str((a or b)[0][0])
                if a and b and a[0][0] != b[0][0]:
                    label += f" / {b[0][0]}"
            self.groups[(label, before, after)] += 1
            self.records[kind] += 1
            detail = f"{before} -> {after}"
            if kind == "package" and a and b:
                names = ("path", "mutation", "size", "input sha256", "status", "error", "exports")
                changed = [n for n, x, y in zip(names, a[0], b[0]) if x != y]
                detail += " in " + ", ".join(changed)
            elif a and b and before == after:
                detail += f", {a[0][-2]} -> {b[0][-2]} value bytes"
            where = f"export {name} [{label}]" if kind == "export" else label
            self.note(f"package {index} {where}: {detail}\n    {self.lines[index]}")
        if differences:
            self.packages["different"] += 1
        return differences > 0

    def print(self, group_limit):
        total = sum(self.packages.values())
        states = ("identical", "different", "incomplete")
        print(f"{total} packages: " + ", ".join(f"{self.packages[s]} {s}" for s in states))
        if self.records:
            kinds = ("package", "header", "export")
            print("different lines: " + ", ".join(f"{self.records[k]} {k}" for k in kinds))
        for title, counts in (
            ("incomplete, crashed or unreadable packages", self.reasons),
            ("different lines by export class or header section, first -> second", self.groups),
        ):
            if not counts:
                continue
            print(f"\n{title}:")
            for name, count in counts.most_common(group_limit):
                text = name if isinstance(name, str) else f"{name[0]}: {name[1]} -> {name[2]}"
                print(f"{count:8}  {text}")
            if len(counts) > group_limit:
                print(f"          and {len(counts) - group_limit} more groups")
        if self.notes:
            print(f"\nfirst {len(self.notes)} problems ({self.unlisted} more):")
            for text in self.notes:
                print(text)


def compare(lines, prefixes, first, second, report, selection):
    if first.prologue != second.prologue:
        raise Invalid(f"the dumps used different filters: {first.prologue!r}, {second.prologue!r}")
    left, right = first.blocks(), second.blocks()
    a, b = next(left, None), next(right, None)
    expected = 0
    while a or b:
        index = min(side[0] for side in (a, b) if side)
        if index >= len(lines):
            raise Invalid(f"package {index} is outside the list of {len(lines)} lines")
        if not selection:
            for absent in range(expected, index):
                report.incomplete(absent, "missing", "missing")
        expected = index + 1
        one = a[1] if a and a[0] == index else None
        two = b[1] if b and b[0] == index else None
        if one is not None:
            a = next(left, None)
        if two is not None:
            b = next(right, None)
        reasons = ["missing" if raw is None else None for raw in (one, two)]
        if one is not None:
            reasons[0] = first.check(index, one, prefixes[index], selection)
        if two is not None:
            # The same bytes need one check, as long as both dumps are known to be of one mode.
            if one == two and first.full == second.full:
                reasons[1] = reasons[0]
            else:
                reasons[1] = second.check(index, two, prefixes[index], selection)
        if any(reasons):
            report.incomplete(index, *reasons)
        elif one == two:
            report.packages["identical"] += 1
        elif not report.different(index, one, two, first.full == second.full):
            report.packages["identical"] += 1
    if not selection:
        for absent in range(expected, len(lines)):
            report.incomplete(absent, "missing", "missing")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("list", help="the package list both dumps were made from")
    parser.add_argument("first")
    parser.add_argument("second")
    parser.add_argument(
        "--diagnose-selection",
        action="store_true",
        help="compare dumps made with --package, --export, --start or --end; never a pass",
    )
    parser.add_argument("--limit", type=int, default=20, help="problems to list")
    parser.add_argument("--groups", type=int, default=50, help="groups to list")
    arguments = parser.parse_args()

    # Paths in the list may hold characters the console cannot print.
    sys.stdout.reconfigure(errors="backslashreplace")
    sys.stderr.reconfigure(errors="backslashreplace")
    try:
        lines, prefixes = read_list(arguments.list)
        report = Report(lines, arguments.limit)
        first, second = Dump(arguments.first), Dump(arguments.second)
        compare(lines, prefixes, first, second, report, arguments.diagnose_selection)
    except (Invalid, OSError, UnicodeDecodeError) as error:
        print(f"INVALID: {error}", file=sys.stderr)
        return INVALID
    report.print(arguments.groups)
    if report.packages["different"]:
        print("\nDIFFERENT" + (", and INCOMPLETE" if report.packages["incomplete"] else ""))
        return DIFFERENT
    if report.packages["incomplete"] or not report.packages["identical"]:
        print("\nINCOMPLETE: no difference found, but not every package was compared")
        return INCOMPLETE
    if arguments.diagnose_selection:
        print("\nSELECTION IDENTICAL: this is not a pass for the list")
        return SELECTION
    print("\nPASS: every package of the list is complete and identical")
    return PASS


if __name__ == "__main__":
    sys.exit(main())
