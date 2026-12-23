"""What the generators refuse, and that their output depends on nothing but the meaning of the input.

	python -m unittest test_generators
"""

import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from collections.abc import Callable
from pathlib import Path

import model_dump
import schema_table
import sym_table

TOOLS = Path(__file__).resolve().parent
CRATE = TOOLS.parents[1] / "crates" / "uasset-parser"
MODELS = CRATE / "source-models"
ENGINE = "ue57-data-assets.json"
BAGS = "ue58-property-bags.json"

INT = {"kind": "int32"}
BYTE = {"kind": "u_int8"}


def record(*layouts: dict) -> dict:
	fields = [{"name": f"F{index}", "layout": layout} for index, layout in enumerate(layouts)]
	return {"kind": "record", "fields": fields}


class Folder(unittest.TestCase):
	def setUp(self) -> None:
		folder = tempfile.TemporaryDirectory()
		self.addCleanup(folder.cleanup)
		self.folder = Path(folder.name)


class Models(Folder):
	def setUp(self) -> None:
		super().setUp()
		for name in (ENGINE, BAGS):
			shutil.copy(MODELS / name, self.folder)

	def edit(self, name: str, change: Callable[[dict], None]) -> None:
		path = self.folder / name
		model = json.loads(path.read_text(encoding="utf-8"))
		change(model)
		path.write_text(json.dumps(model), encoding="utf-8")

	def edit_text(self, name: str, old: str, new: str) -> None:
		path = self.folder / name
		text = path.read_text(encoding="utf-8")
		self.assertIn(old, text)
		path.write_text(text.replace(old, new, 1), encoding="utf-8")

	def refuses(self, message: str) -> None:
		with self.assertRaisesRegex(ValueError, message):
			schema_table.generate(self.folder)

	def refuses_layout(self, layout: dict, message: str) -> None:
		self.edit(ENGINE, lambda model: model["native_layouts"].update(FTest=layout))
		self.refuses(message)

	def test_order_of_keys_does_not_matter(self) -> None:
		def reverse(value: object) -> object:
			if isinstance(value, dict):
				return {key: reverse(value[key]) for key in reversed(value)}
			return [reverse(item) for item in value] if isinstance(value, list) else value

		for name in (ENGINE, BAGS):
			model = json.loads((MODELS / name).read_text(encoding="utf-8"))
			(self.folder / name).write_text(json.dumps(reverse(model)), encoding="utf-8")
		self.assertEqual(schema_table.generate(self.folder), schema_table.generate(MODELS))
		self.assertEqual(model_dump.dump(self.folder), model_dump.dump(MODELS))

	def test_duplicate_key(self) -> None:
		self.edit_text(ENGINE, '"schema_version"', '"schema_version": 9, "schema_version"')
		self.refuses("duplicate key")

	def test_duplicate_layout(self) -> None:
		self.edit_text(BAGS, '"native_layouts": {', '"native_layouts": {"FPropertyBagMetadata": {"kind": "bool"},')
		self.refuses("duplicate key")

	def test_float_for_an_integer(self) -> None:
		self.refuses_layout({"kind": "sized_array", "stride": 4.0, "element": INT}, "integer")

	def test_float_padding(self) -> None:
		self.refuses_layout(record(INT, {"kind": "padding", "bytes": 1.5}), "integer")

	def test_float_schema_version(self) -> None:
		self.edit(ENGINE, lambda model: model.update(schema_version=9.0))
		self.refuses("integer")

	def test_bool_for_an_integer(self) -> None:
		self.refuses_layout({"kind": "sized_array", "stride": True, "element": BYTE}, "integer")

	def test_bool_padding(self) -> None:
		self.refuses_layout(record(INT, {"kind": "padding", "bytes": True}), "integer")

	def test_engine_version_of_each_model(self) -> None:
		self.edit(ENGINE, lambda model: model.update(engine_version="5.8"))
		self.refuses("engine version")
		shutil.copy(MODELS / ENGINE, self.folder)
		self.edit(BAGS, lambda model: model.update(engine_version="5.7"))
		self.refuses("engine version")

	def test_more_nodes_than_an_id_can_address(self) -> None:
		"""Every root still fits a `u16`; only nodes inside the last layout do not."""
		large = record(*[record(*[BYTE] * 15)] * 255)

		def fill(model: dict) -> None:
			kept = {name: model["native_layouts"][name] for name, _ in schema_table.REDUCED}
			model["native_layouts"] = kept | {f"FLarge{index:02}Test": large for index in range(15)}

		self.edit(ENGINE, fill)
		self.edit(BAGS, lambda model: model["native_layouts"].update(FTest1=large, FTest2=large))
		self.refuses("nodes")

	def test_layouts_rust_cannot_compile(self) -> None:
		nested = INT
		for _ in range(33):
			nested = {"kind": "array", "element": nested}
		padding = {"kind": "padding", "bytes": 3}
		for layout, message in [
			(record(), "1..=256 fields"),
			(record(*[INT] * 257), "1..=256 fields"),
			(record(INT, {"kind": "padding", "bytes": 0}), "1..=255 bytes"),
			({"kind": "sized_array", "stride": 5, "element": INT}, "stride"),
			({"kind": "sized_array", "stride": 4, "element": {"kind": "string"}}, "stride"),
			({"kind": "array", "element": padding}, "only allowed in a record"),
			(padding, "padding alone"),
			(nested, "nesting limit"),
			({"kind": "int32", "extra": 1}, "expected keys"),
			({"kind": "record", "fields": record(INT)["fields"] * 2}, "nonempty and unique"),
		]:
			with self.subTest(message=message):
				self.refuses_layout(layout, message)


class Symbols(unittest.TestCase):
	def refuses(self, *texts: str) -> None:
		with self.assertRaisesRegex(ValueError, "VARIANTS"):
			sym_table.check(list(texts))

	def test_text_that_gives_no_variant(self) -> None:
		self.refuses("---")

	def test_text_that_starts_with_a_digit(self) -> None:
		self.refuses("3DVector")

	def test_reserved_word(self) -> None:
		self.refuses("Self")

	def test_two_texts_with_one_variant(self) -> None:
		self.refuses("Some Name", "Some_Name")


class Gate(Folder):
	def test_check_runs_the_symbol_finder(self) -> None:
		"""In a copy, a newly compared name fails the check although every file is current."""
		tools, crate = self.folder / "blood" / "tools", self.folder / "crates" / "uasset-parser"
		shutil.copytree(TOOLS, tools, ignore=shutil.ignore_patterns("__pycache__"))
		for part in ("src", "source-models"):
			shutil.copytree(CRATE / part, crate / part)
		(self.folder / "blood" / "uasset").mkdir()

		def generate(*arguments: str) -> subprocess.CompletedProcess[str]:
			command = [sys.executable, "-B", str(tools / "generate.py"), *arguments]
			return subprocess.run(command, capture_output=True, text=True, check=False)

		self.assertEqual(generate().returncode, 0)
		self.assertEqual(generate("--check").returncode, 0)
		with (crate / "src" / "metadata.rs").open("a", encoding="utf-8") as source:
			source.write('\nfn added(name: &str) -> bool { name == "BrandNewName" }\n')
		result = generate("--check")
		self.assertEqual(result.returncode, 1)
		self.assertIn("BrandNewName", result.stdout + result.stderr)


if __name__ == "__main__":
	unittest.main()
