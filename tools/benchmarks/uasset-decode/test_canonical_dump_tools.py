"""Tests for compare-dumps.py, run-dump.py and the header walk of make-mutations.py.

Run with `python -m unittest test_canonical_dump_tools`. Every way an incomplete, crashed or
altered dump once passed the comparison is kept here. Set CANONICAL_DUMP to a built tool to also
run it through the driver.
"""

import hashlib
import importlib.util
import json
import os
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
PASS, DIFFERENT, INVALID, INCOMPLETE, SELECTION = range(5)
SECTIONS = (
    "summary names soft_object_paths imports exports metadata dependencies gatherable_text"
).split()

# A dump tool with the real options, whose "packages" are the list's paths. FAKE_PLAN maps an index
# to what goes wrong there; the key "run" is about the whole process.
FAKE_TOOL = '''
import hashlib, json, os, sys, time
arguments = sys.argv[1:]
option = lambda name, default: (
    arguments[arguments.index(name) + 1] if name in arguments else default)
plan = json.loads(os.environ.get("FAKE_PLAN", "{}"))
lines = open(option("--list", None), encoding="utf-8").read().split("\\n")[:-1]
start, end = int(option("--start", 0)), int(option("--end", len(lines)))
if plan.get("run") == "never starts":
    sys.exit(3)
if plan.get("run") == "never resumes" and start:
    sys.exit(3)
out = sys.stdout.buffer
def write(text):
    out.write(text.encode("ascii"))
def crash():
    out.flush()
    os._exit(7)
filter = "text" if "--text-filter" in arguments else "all"
write('["dump",2,"%s"]\\n' % filter)
out.flush()
for index in range(start, end):
    fault = plan.get(str(index))
    if fault == "crash early":
        crash()
    if fault == "hang":
        time.sleep(60)
    if fault == "skip":
        continue
    if fault == "wrong index":
        write('["package",%d,"p",null,5,"","panic",null,null]\\n' % (index + 1))
    value = '["skipped"]'
    digest = hashlib.sha256(value.encode()).hexdigest()
    body = hashlib.sha256(lines[index].encode()).hexdigest()
    write('["package",%d,%s,null,5,"%s","panic",null,null]\\n'
          % (index, json.dumps(lines[index]), body))
    if fault == "crash late":
        write('["header",%d,"summ' % index)
        crash()
    if fault in ("print forever", "print lines forever"):
        while True:
            write("[" if fault == "print forever" else '["header",%d]\\n' % index)
            out.flush()
            time.sleep(0.01)
    if fault == "leave quietly":
        out.flush()
        os._exit(0)
    write('["end",%d,"%s"]\\n' % (index, "maybe" if fault == "end otherwise" else "done"))
    if fault == "end twice":
        write('["end",%d,"done"]\\n' % index)
    out.flush()
if plan.get("run") == "writes on":
    write("[1")
if plan.get("run") == "dies at exit":
    crash()
'''


def value_fields(value):
    return [len(value), hashlib.sha256(value.encode()).hexdigest()]


def line(*fields, value=None):
    text = json.dumps(fields, separators=(",", ":"))
    return (text if value is None else f"{text[:-1]},{value}]") + "\n"


def package(index, path, exports=2, full=False, mark="0"):
    """A complete package's lines."""
    digest = hashlib.sha256(path.encode()).hexdigest()
    lines = [line("package", index, path, None, 42790, digest, "ok", None, exports)]
    for section in SECTIONS:
        value = f'["ok",["{section}"]]'
        fields = ("header", index, section, "ok", None, *value_fields(value))
        lines.append(line(*fields, value=value if full else None))
    for export in range(exports):
        value = f'["decoded",[{mark},{export}]]'
        fields = ("export", index, export, "/S.C", "decoded", None, *value_fields(value))
        lines.append(line(*fields, value=value if full else None))
    lines.append(line("end", index, "done"))
    return lines


DUMP = '["dump",2,"all"]\n'


class Folder(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def write(self, name, text):
        path = self.folder / name
        path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))
        return str(path)

    def script(self, name, *arguments, plan=None):
        environment = {**os.environ, "FAKE_PLAN": json.dumps(plan or {})}
        return subprocess.run(
            [sys.executable, "-B", str(HERE / name), *map(str, arguments)],
            capture_output=True, text=True, env=environment, timeout=60,
        )


class CompareTests(Folder):
    def setUp(self):
        super().setUp()
        self.list = self.write("list.txt", "a\nb\n")
        self.first = package(0, "a")
        self.second = package(1, "b")
        self.good = DUMP + "".join(self.first + self.second)

    def compare(self, expected, first, second=None, *options, paths=None):
        listed = self.list if paths is None else self.write("other.txt", paths)
        a = self.write("a.jsonl", first)
        b = self.write("b.jsonl", first if second is None else second)
        result = self.script("compare-dumps.py", listed, a, b, *options)
        self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
        self.assertEqual("PASS" in result.stdout, expected == PASS, result.stdout)
        return result.stdout + result.stderr

    def full(self, mark="0"):
        return DUMP + "".join(package(0, "a", full=True) + package(1, "b", full=True, mark=mark))

    def test_complete_equal_dumps_pass_in_any_mode(self):
        self.compare(PASS, self.good)
        self.compare(PASS, self.full())
        self.compare(PASS, self.good, self.full())
        self.compare(PASS, self.full(), self.good)

    def test_a_parse_error_is_a_complete_package(self):
        value = '["error",["package_error","malformed_data",0,"p","d",null]]'
        body = [
            line("package", 0, "a", None, 2, "0" * 64, "error", "malformed_data", None),
            line("header", 0, "parse_error", "error", "malformed_data", *value_fields(value)),
            line("end", 0, "done"),
        ]
        self.compare(PASS, DUMP + "".join(body), paths="a\n")
        self.compare(INCOMPLETE, DUMP + body[0] + body[2], paths="a\n")

    def test_paths_and_mutations_must_be_those_of_the_list(self):
        self.compare(INVALID, self.good, paths="a\nc\n")
        self.compare(INVALID, self.good, paths="a\nb\ttrunc\t5\n")
        self.compare(INVALID, self.good, paths="")
        self.compare(INVALID, self.good, paths="a\n\nb\n")
        name = 'é "\\ 😀\x7f'
        body = package(0, name)
        body[0] = body[0].replace("\x7f", "\\u007f").replace("null", '["xor",7,255]', 1)
        self.compare(PASS, DUMP + "".join(body), paths=name + "\txor\t7\t255\r\n")

    def test_dumps_without_every_package_do_not_pass(self):
        self.compare(INCOMPLETE, DUMP)
        self.compare(INCOMPLETE, DUMP + "".join(self.first))
        self.compare(INCOMPLETE, DUMP + "".join(self.second))
        self.compare(INCOMPLETE, self.good, DUMP + "".join(self.first))
        self.compare(INVALID, "")
        self.compare(INVALID, "".join(self.first + self.second))

    def test_packages_without_done_do_not_pass(self):
        self.compare(INCOMPLETE, DUMP + "".join(self.first + self.second[:-1]))
        self.compare(INCOMPLETE, DUMP + "".join(self.first[:-1] + self.second))
        for kept in (1, 5, 11):
            killed = self.first[:kept] + [line("end", 0, "killed")]
            text = DUMP + "".join(killed) + DUMP + "".join(self.second)
            self.assertIn("killed", self.compare(INCOMPLETE, text))
            self.compare(INCOMPLETE, self.good, text)
        early = DUMP + line("end", 0, "killed") + DUMP + "".join(self.second)
        self.compare(INCOMPLETE, early)

    def test_missing_records_do_not_pass(self):
        big = package(0, "a", exports=19)
        self.compare(INCOMPLETE, DUMP + big[0] + big[-1], paths="a\n")
        for at in range(1, len(self.first) - 1):
            missing = self.first[:at] + self.first[at + 1 :]
            self.compare(INCOMPLETE, DUMP + "".join(missing + self.second))

    def test_matching_panics_and_unreadable_files_do_not_pass(self):
        end = line("end", 0, "done")
        panic = line("package", 0, "a", None, 5, "0" * 64, "panic", None, None) + end
        self.compare(INCOMPLETE, DUMP + panic, paths="a\n")
        unreadable = line("package", 0, "a", None, None, None, "unreadable", None, None) + end
        output = self.compare(INCOMPLETE, DUMP + unreadable, paths="a\n")
        self.assertIn("cannot be read", output)
        panicked = value_fields('["panic"]')
        for at, record in (
            (6, line("header", 0, "metadata", "panic", None, *panicked)),
            (9, line("export", 0, 0, "/S.C", "panic", None, *panicked)),
        ):
            body = self.first[:at] + [record] + self.first[at + 1 :]
            self.compare(INCOMPLETE, DUMP + "".join(body + self.second))

    def test_reordered_repeated_and_extra_records_are_invalid(self):
        for at in (1, 9):
            body = list(self.first)
            body[at], body[at + 1] = body[at + 1], body[at]
            self.compare(INVALID, self.good, DUMP + "".join(body + self.second))
            body = self.first[: at + 1] + self.first[at:]
            self.compare(INVALID, self.good, DUMP + "".join(body + self.second))
        self.compare(INVALID, self.good, DUMP + "".join(self.second + self.first))
        extra = package(0, "a", exports=3)[-2]
        body = self.first[:-1] + [extra] + self.first[-1:]
        self.compare(INVALID, DUMP + "".join(body + self.second))

    def test_bytes_that_only_parse_equal_do_not_pass(self):
        for old, new in (
            ("42790", "42790.0"),
            ("42790", "042790"),
            ('["package",0', '["package",false'),
            (',"ok",null,2]', ',"ok",null,2,0]'),
            ('["export",0,1', '["export",0,true'),
            ('["export",0,1', '["export",0, 1'),
            ('"/S.C"', '"/S.\\u0043"'),
            ('["end",0,"done"]', '["end",0,"done",1]'),
            ("\n", "\r\n"),
            ('"ok",null,', '"ok","malformed_data",'),
            ('"names","ok"', '"names","error"'),
            ("a", "\u00e9"),
        ):
            altered = self.good.replace(old, new, 1)
            self.assertNotEqual(altered, self.good)
            self.compare(INVALID, self.good, altered)
            self.compare(INVALID, altered)
        self.compare(INVALID, self.good[:-1])

    def test_full_values_must_match_their_size_and_hash(self):
        full = self.full()
        self.compare(INVALID, full.replace('["ok",["names"]]', '["ok",null]', 1))
        self.compare(INVALID, self.good, full.replace('["ok",["names"]]', '["ok",null]', 1))
        junk = self.good.replace('"]\n["end"', '",' + "{" * 9000 + ']\n["end"', 1)
        self.compare(INVALID, junk)
        self.compare(INVALID, self.good, junk)
        for value in ("{" * 9000, '["skipped",0]', "7"):
            old = '["decoded",[0,0]]'
            head = ",".join(map(json.dumps, value_fields(value)))
            before = ",".join(map(json.dumps, value_fields(old)))
            text = full.replace(f"{before},{old}", f"{head},{value}", 1)
            self.assertNotEqual(text, full)
            self.compare(INVALID, text)
        mixed = DUMP + "".join(self.first + package(1, "b", full=True))
        self.compare(INVALID, mixed)

    def test_dump_lines_are_only_repeated_by_a_resumed_run(self):
        self.compare(INVALID, self.good + DUMP)
        self.compare(INVALID, DUMP + self.good)
        self.compare(INVALID, DUMP + "".join(self.first) + DUMP + "".join(self.second))
        killed = DUMP + line("end", 0, "killed")
        self.compare(INVALID, killed + DUMP)
        self.compare(INVALID, killed + '["dump",2,"text"]\n' + "".join(self.second))
        self.compare(INVALID, self.good, self.good.replace('"all"', '"text"'))
        self.compare(INVALID, self.good.replace('"dump",2', '"dump",1'))

    def test_the_input_hash_separates_files_of_equal_size(self):
        other = self.good.replace(hashlib.sha256(b"a").hexdigest(), "1" * 64)
        self.assertIn("input sha256", self.compare(DIFFERENT, self.good, other))

    def test_differences_are_grouped_by_class_and_result(self):
        other = DUMP + "".join(self.first + package(1, "b", mark="1"))
        output = self.compare(DIFFERENT, self.good, other)
        self.assertIn("2  /S.C: decoded -> decoded", output)
        self.compare(DIFFERENT, self.full(), self.full(mark="1"))
        self.compare(DIFFERENT, self.good, self.full(mark="1"))
        killed = DUMP + line("end", 0, "killed") + DUMP + "".join(package(1, "b", mark="1"))
        output = self.compare(DIFFERENT, self.good, killed)
        self.assertIn("DIFFERENT, and INCOMPLETE", output)

    def test_a_selection_is_never_a_pass(self):
        whole = DUMP + "".join(self.second)
        export = DUMP + self.second[0] + self.second[10] + self.second[-1]
        for selection in (whole, export, self.good):
            output = self.compare(SELECTION, selection, None, "--diagnose-selection")
            self.assertIn("not a pass", output)
        self.compare(INCOMPLETE, whole)
        self.compare(INCOMPLETE, export)
        self.compare(INCOMPLETE, DUMP, None, "--diagnose-selection")
        self.compare(INCOMPLETE, whole, self.good, "--diagnose-selection")
        other = DUMP + "".join(package(1, "b", mark="1"))
        self.compare(DIFFERENT, whole, other, "--diagnose-selection")

    def test_blocks_longer_than_a_read_are_joined(self):
        value = '["decoded","' + "x" * (9 << 20) + '"]'
        record = line("export", 0, 0, None, "decoded", None, *value_fields(value), value=value)
        body = package(0, "a", exports=1, full=True)
        text = DUMP + "".join([*body[:-2], record, body[-1], *package(1, "b", full=True)])
        self.compare(PASS, text)


class DriverTests(Folder):
    COUNT = 9

    def setUp(self):
        super().setUp()
        self.tool = self.write("fake.py", FAKE_TOOL)
        self.list = self.write("list.txt", "".join(f"p{i}\n" for i in range(self.COUNT)))

    def drive(self, expected, plan=None, processes=3, options=(), timeout=2, compared=INCOMPLETE):
        out = self.folder / "out"
        result = self.script(
            "run-dump.py", "--tool", self.tool, "--list", self.list, "--processes", processes,
            "--out", out, "--timeout", timeout, *(["--", *options] if options else []), plan=plan,
        )
        self.assertEqual(result.returncode, expected, result.stderr)
        dump = out / "dump.jsonl"
        if expected == 2:
            self.assertFalse(dump.exists())
            return result.stderr
        text = dump.read_text(encoding="ascii")
        ends = [json.loads(one)[1:] for one in text.splitlines() if one.startswith('["end"')]
        self.assertEqual([index for index, _ in ends], list(range(self.COUNT)))
        self.killed = [index for index, state in ends if state == "killed"]
        checked = self.script("compare-dumps.py", self.list, dump, dump)
        # The fake tool only writes packages that cannot pass, but its dump must be well formed.
        self.assertEqual(checked.returncode, compared, checked.stdout + checked.stderr)
        return text

    def test_the_split_does_not_change_the_dump(self):
        dumps = {self.drive(0, processes=count) for count in (1, 2, 4, 9, 20)}
        self.assertEqual(len(dumps), 1)
        self.assertEqual(self.killed, [])

    def test_crashes_anywhere_are_recorded_and_resumed(self):
        plan = {"0": "crash early", "1": "crash late", "4": "leave quietly", "8": "crash early"}
        for processes in (1, 3, 9):
            text = self.drive(1, plan, processes)
            self.assertEqual(self.killed, [0, 1, 4, 8])
            self.assertNotIn('"summ', text)
        self.drive(1, {str(index): "crash early" for index in range(self.COUNT)})
        self.assertEqual(self.killed, list(range(self.COUNT)))

    def test_a_hang_counts_as_killed(self):
        self.drive(1, {"0": "hang", "4": "print forever", "8": "hang"})
        self.assertEqual(self.killed, [0, 4, 8])
        # Whole lines are no progress either; these are none of the format's.
        self.drive(1, {"4": "print lines forever"}, compared=INVALID)
        self.assertEqual(self.killed, [4])

    def test_a_tool_that_fails_outside_a_package_leaves_no_dump(self):
        self.drive(0)
        self.assertIn("did not start", self.drive(2, {"run": "never starts"}))
        plan = {"run": "never resumes", "1": "crash early"}
        self.assertIn("did not start", self.drive(2, plan, processes=1))
        self.assertIn("after its last package", self.drive(2, {"run": "dies at exit"}))
        self.tool = str(self.folder / "absent.exe")
        self.assertIn("cannot start", self.drive(2))

    def test_a_package_out_of_step_leaves_no_dump(self):
        # A skipped package was once lost without a word when a later one ended the range.
        for fault in ("skip", "wrong index", "end otherwise", "end twice"):
            for index in ("0", "4", "8"):
                for processes in (1, 3):
                    with self.subTest(fault=fault, index=index, processes=processes):
                        # At the end of a range, a skipped package looks like a process that left.
                        last = fault == "skip" and index == "8"
                        self.drive(1 if last else 2, {index: fault}, processes)
                        if last:
                            self.assertEqual(self.killed, [8])
        self.assertIn("wrote on", self.drive(2, {"run": "writes on"}))

    def test_the_timeout_must_be_a_number_of_seconds(self):
        for timeout in (0, -1, "inf", "nan", 86401):
            self.assertIn("--timeout", self.drive(2, timeout=timeout))

    def test_options_reach_the_tool_except_the_drivers_own(self):
        self.assertTrue(self.drive(0, options=["--text-filter"]).startswith('["dump",2,"text"]'))
        self.assertIn("cannot be passed", self.drive(2, options=["--start", "1"]))

    @unittest.skipUnless(os.environ.get("CANONICAL_DUMP"), "CANONICAL_DUMP is not set")
    def test_the_rust_tool(self):
        tool = os.environ["CANONICAL_DUMP"]
        a = self.write("a.bin", b"")
        listed = self.write("real.txt", f"{a}\n{a}\ttrunc\t0\n")
        out = self.folder / "real"
        result = self.script(
            "run-dump.py", "--tool", tool, "--list", listed, "--processes", 2, "--out", out,
            "--", "--mode", "full",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        dump = out / "dump.jsonl"
        compared = self.script("compare-dumps.py", listed, dump, dump)
        self.assertEqual(compared.returncode, PASS, compared.stdout + compared.stderr)
        for arguments in (["--package", "0", "--export", "0"], ["--start", "2"], ["--end", "3"]):
            run = subprocess.run([tool, "--list", listed, *arguments], capture_output=True)
            self.assertNotEqual(run.returncode, 0, arguments)
            self.assertNotIn(b'["end"', run.stdout)


class HeaderWalkTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location("mutations", HERE / "make-mutations.py")
        cls.module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.module)
        fixture = HERE.parents[2] / "fixtures/graph-pin-text/5.6/BP_Keys.uasset"
        cls.data = fixture.read_bytes()
        cls.fields = cls.module.Header(cls.data).fields

    def patched(self, name, value):
        data = bytearray(self.data)
        struct.pack_into("<i", data, self.fields[name], value)
        return bytes(data)

    def test_empty_tables_still_get_structured_mutations(self):
        whole = len(list(self.module.structured(self.data)))
        for name in ("exports.count", "imports.count"):
            some = len(list(self.module.structured(self.patched(name, 0))))
            self.assertTrue(100 < some < whole, name)

    def test_counts_are_bounded_by_the_file_before_anything_is_built(self):
        for name in ("exports.count", "imports.count", "names.count", "custom_versions.count",
                     "generations.count", "packages_to_cook.count"):
            for value in (0x7FFF_FFFF, -1):
                with self.assertRaises(ValueError, msg=name):
                    list(self.module.structured(self.patched(name, value)))


if __name__ == "__main__":
    unittest.main()
