"""Generates `schema_table.blood`: the engine's classes and native layouts as constant tables.

The JSON under `crates/uasset-parser/source-models` is the source. Everything the Rust parser works
out from it on first use is worked out here, by the rules of `CompiledLayout` in `native.rs`, and a
model that breaks one of those rules is refused instead of written. The JSON also describes structs
and reflected fields; no reader uses them, so they are left out.
"""

import json
from dataclasses import dataclass
from pathlib import Path

from blood_source import Pool, integers, key_of, place, rotate_left, text_slicer

SCHEMA_VERSION = 9
# Stated in `schema.blood` as well.
ENGINE = "5.7"
PROPERTY_BAG_ENGINE = "5.8"
MAX_ANCESTRY = 64
MAX_LAYOUT_DEPTH = 32
MAX_RECORD_FIELDS = 256
# A layout is found by its node, whose position the tables and ids keep in a `u16`.
MAX_NODES = 1 << 16

# The fields of math structs, which no JSON names: the axes and then the planes of a matrix.
MATH_NAMES = ["X", "Y", "Z", "W", "XPlane", "YPlane", "ZPlane", "WPlane"]

# In the order of the Blood enums, whose variants are numbered by position.
STEPS = [
	"tagged_properties", "object_guid", "data_table_rows", "curve_table_rows", "enum_data",
	"struct_definition", "struct_flags", "struct_default_instance", "skeleton_reference_bones",
	"animation_skeleton_guid", "anim_sequence_uncooked_data", "string_table_data",
]
LAYOUT_KINDS = [
	"string", "name", "int64", "int32", "float", "double", "bool", "u_int8", "padding", "record",
	"array", "sized_array", "map",
]
SCALAR_SIZES = {
	"string": 4, "name": 8, "int64": 8, "int32": 4, "float": 4, "double": 8, "bool": 4, "u_int8": 1,
}
ANY_BYTES = {"int64", "int32", "float", "double", "u_int8", "padding"}

# Records that Rust's `RecordShapes::Core` reads as one value, in the order of `RecordShape`.
SHAPES = [
	(["A", "B", "C", "D"], "int32"),
	(["B", "G", "R", "A"], "u_int8"),
	(["X", "Y", "Z"], "double"),
]

# Older packages lack one field of these records; Rust compiles them again without it.
REDUCED = [
	("FEdGraphPinTypeSuffix", "bSerializeAsSinglePrecisionFloat"),
	("FMovieSceneDoubleChannel", "ShowCurve"),
	("FMovieSceneFloatChannel", "ShowCurve"),
]


def only(value: dict, *keys: str) -> None:
	"""A key this generator does not know could change what the data means."""
	if set(value) != set(keys):
		raise ValueError(f"expected keys {sorted(keys)}, found {sorted(value)}")


def integer(value: object) -> int:
	"""JSON's `true` is an `int` to Python; Rust reads neither it nor `4.0` as an integer."""
	if type(value) is not int:
		raise ValueError(f"expected an integer, found {value!r}")
	return value


@dataclass
class Node:
	"""One node of a native layout, in the order a decoder meets them."""

	kind: str
	name: str
	size: int = 0
	fixed: bool = True
	any_bytes: bool = False
	shape: int = 0
	children: int = 0
	values: int = 0
	skip: int = 1


def compile_layout(layout: dict, name: str, depth: int, nodes: list[Node]) -> Node:
	if depth > MAX_LAYOUT_DEPTH:
		raise ValueError("native layout exceeds the nesting limit")
	kind = layout["kind"]
	node = Node(kind, name)
	place_at = len(nodes)
	nodes.append(node)

	def child(value: dict, child_name: str = "") -> Node:
		node.children += 1
		# Rust panics on padding anywhere else: only a record knows how to leave it out.
		if value["kind"] == "padding" and kind != "record":
			raise ValueError("native padding is only allowed in a record")
		return compile_layout(value, child_name, depth + 1, nodes)

	if kind in SCALAR_SIZES:
		only(layout, "kind")
		node.size = SCALAR_SIZES[kind]
		node.fixed = kind != "string"
	elif kind == "padding":
		only(layout, "kind", "bytes")
		node.size = integer(layout["bytes"])
		if not 0 < node.size < 256:
			raise ValueError("native padding must be 1..=255 bytes")
	elif kind == "record":
		only(layout, "kind", "fields")
		fields = layout["fields"]
		names = [value["name"] for value in fields]
		if not 1 <= len(fields) <= MAX_RECORD_FIELDS:
			raise ValueError("a native record needs 1..=256 fields")
		if "" in names or len(set(names)) != len(names):
			raise ValueError("native record field names must be nonempty and unique")
		parts = []
		for value in fields:
			only(value, "name", "layout")
			parts.append(child(value["layout"], value["name"]))
		node.size = sum(part.size for part in parts)
		node.fixed = all(part.fixed for part in parts)
		node.values = sum(part.kind != "padding" for part in parts)
		node.any_bytes = all(part.any_bytes for part in parts)
		for index, (shape_names, shape_kind) in enumerate(SHAPES, start=1):
			if names == shape_names and all(part.kind == shape_kind for part in parts):
				node.shape = index
	elif kind == "array":
		only(layout, "kind", "element")
		child(layout["element"])
		node.size, node.fixed = 4, False
	elif kind == "sized_array":
		only(layout, "kind", "element", "stride")
		element = child(layout["element"])
		if element.size != integer(layout["stride"]) or not element.fixed:
			raise ValueError("native sized array stride disagrees with its layout")
		node.size, node.fixed = 8, False
	elif kind == "map":
		only(layout, "kind", "key", "value")
		child(layout["key"])
		child(layout["value"])
		node.size, node.fixed = 4, False
	else:
		raise ValueError(f"unknown native layout kind {kind!r}")
	if kind in ANY_BYTES:
		node.any_bytes = True
	node.skip = len(nodes) - place_at
	return node


def without(layout: dict, name: str) -> dict:
	kept = [value for value in layout["fields"] if value["name"] != name]
	if len(kept) + 1 != len(layout["fields"]):
		raise ValueError(f"the record has no field {name!r} to leave out")
	return {"kind": "record", "fields": kept}


def required(text: str) -> str:
	if not isinstance(text, str):
		raise ValueError(f"expected a string, found {text!r}")
	if not text:
		raise ValueError("an empty string stands for a missing one in the tables")
	return text


def object_of(pairs: list[tuple[str, object]]) -> dict:
	result = dict(pairs)
	if len(result) != len(pairs):
		names = [name for name, _ in pairs]
		raise ValueError(f"duplicate key {next(name for name in names if names.count(name) > 1)!r}")
	return result


def load(path: Path, engine: str) -> dict:
	model = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=object_of)
	only(model, "schema_version", "engine_version", "classes", "structs", "native_layouts")
	if integer(model["schema_version"]) != SCHEMA_VERSION:
		raise ValueError(f"{path.name}: schema version is not {SCHEMA_VERSION}")
	if model["engine_version"] != engine:
		raise ValueError(f"{path.name}: engine version is not {engine}")
	return model


def layouts_of(model: dict) -> list[tuple[str, dict]]:
	"""By name in byte order, as Rust's `BTreeMap` holds them."""
	return sorted(model["native_layouts"].items(), key=lambda item: item[0].encode())


def supers(classes: list[dict]) -> list[int]:
	"""The position plus one of each class's super, 0 for none."""
	paths = [required(value["path"]) for value in classes]
	if len(set(paths)) != len(paths):
		raise ValueError("two classes have the same path")
	result = []
	for value in classes:
		base = value["super_path"]
		if base is not None and base not in paths:
			raise ValueError(f"{value['path']}: super {base} is not in the model")
		result.append(0 if base is None else paths.index(base) + 1)
	for start in range(len(classes)):
		at, steps = start + 1, 0
		while at:
			at, steps = result[at - 1], steps + 1
			if steps > MAX_ANCESTRY:
				raise ValueError(f"{paths[start]}: more than {MAX_ANCESTRY} ancestors, or a cycle")
	return result


def starts(lists: list[list]) -> list[int]:
	"""Where each list begins once they are joined, and where the last one ends."""
	result = [0]
	for values in lists:
		result.append(result[-1] + len(values))
	return result


def pack(node: Node) -> int:
	if node.size >= 1 << 12 or node.skip >= 1 << 12:
		raise ValueError("a native layout is too large for its packed node")
	flags = int(node.fixed) << 4 | int(node.any_bytes) << 5 | node.shape << 6
	return LAYOUT_KINDS.index(node.kind) | flags | node.size << 8 | node.skip << 20


def type_key(path: str) -> int:
	module, name = path.split(".", 1)
	return key_of(name.encode()) ^ rotate_left(key_of(module.encode()), 32)


def slots(name: str, keys: list[int], bits: int, doc: str) -> str:
	seed, table = place(keys, bits)
	return (
		integers(f"{name}_SLOTS", "u8", table, doc)
		+ f"priv const {name}_SEED: u64 = {seed}\n"
		+ f"priv const {name}_SHIFT: u64 = {64 - bits}\n"
	)


HEADER = """\
// Generated by blood/tools/generate.py from the JSON in crates/uasset-parser/source-models.
// Do not edit.

/// The engine model behind `schema.blood`, which explains the tables and is the only file to read
/// them.
///
/// A span is a string's start in its text in the low 24 bits and its length in the high 8; 0 is no
/// string.
namespace uasset.schema

"""


def generate(models: Path) -> str:
	model = load(models / "ue57-data-assets.json", ENGINE)
	bags = load(models / "ue58-property-bags.json", PROPERTY_BAG_ENGINE)
	if bags["classes"]:
		raise ValueError("the property-bag model has classes, which no table holds")
	classes = model["classes"]
	for value in classes:
		only(value, "path", "cpp_name", "super_path", "fields", "serialization")

	steps = [[STEPS.index(step["kind"]) for step in value["serialization"]] for value in classes]
	row_structs = []
	for value in classes:
		properties = {""}
		for step in value["serialization"]:
			if step["kind"] == "data_table_rows":
				only(step, "kind", "row_struct_property")
				properties.add(required(step["row_struct_property"]))
			else:
				only(step, "kind")
		if len(properties) > 2:
			raise ValueError(f"{value['path']}: two different row struct properties")
		row_structs.append(max(properties))

	engine = layouts_of(model)
	reduced = [(name, without(dict(engine)[name], omitted)) for name, omitted in REDUCED]
	bag = layouts_of(bags)
	nodes: list[Node] = []
	roots = []
	for name, layout in engine + reduced + bag:
		if layout["kind"] == "padding":
			raise ValueError(f"{name}: a layout cannot be padding alone")
		roots.append(len(nodes))
		compile_layout(layout, required(name), 0, nodes)
	if len(nodes) > MAX_NODES:
		raise ValueError(f"{len(nodes)} layout nodes are more than an id can address")
	typed = [index for index, (name, _) in enumerate(engine) if "." in name]

	names = Pool(
		[value["path"] for value in classes]
		+ row_structs
		+ [node.name for node in nodes]
		+ [omitted for _, omitted in REDUCED]
		+ MATH_NAMES
	)
	# A `Text` of a document keeps only 16 bits of a name's place.
	if len(names.data) > 1 << 16:
		raise ValueError(f"the names take {len(names.data)} bytes, more than a document's text can point into")
	def named(text: str) -> int:
		return names.span(text) if text else 0

	out = [
		HEADER,
		f"priv const CLASS_COUNT: u64 = {len(classes)}\n"
		f"priv const LAYOUT_COUNT: u64 = {len(engine)}\n",
		text_slicer("name_text", names.data, "Class paths, layout names and the names of layout fields."),
		text_slicer("name_bytes", names.data, "The same as bytes.", as_bytes=True),
		integers("CLASS_PATHS", "u32", [named(value["path"]) for value in classes], "Span of each class's path, in the order of the JSON."),
		integers("CLASS_SUPERS", "u8", supers(classes), "Each class's super as its position plus one, 0 for none."),
		integers("CLASS_STEPS", "u8", starts(steps), "Where each class's steps start in `STEPS`; the next entry is where they end."),
		integers("CLASS_ROW_STRUCTS", "u32", [named(text) for text in row_structs], "Span of the property that names a data table's row struct, 0 for classes without rows."),
		integers("STEPS", "u8", [step for values in steps for step in values], "`SaveStep` by position."),
		slots("CLASS", [key_of(value["path"].encode()) for value in classes], 7, "Position plus one of the class whose path has this hash, 0 for none."),
		integers("LAYOUTS", "u16", roots, f"Root node of each layout: {len(engine)} of UE 5.7, then the {len(reduced)} with a field left out, then {len(bag)} of UE 5.8."),
		integers("REDUCED_FIELDS", "u32", [named(omitted) for _, omitted in REDUCED], "Span of the field left out of each such layout."),
		slots("LAYOUT", [key_of(name.encode()) for name, _ in engine], 7, "Position plus one of the UE 5.7 layout whose name has this hash, 0 for none."),
		slots("TYPED", [type_key(engine[index][0]) for index in typed], 6, "The same by module and type name, as a position in `TYPED`."),
		integers("TYPED", "u8", typed, "The layouts whose name has a dot, as positions in `LAYOUTS`."),
		integers("NODES", "u32", [pack(node) for node in nodes], "The packed nodes that `schema.blood` describes at `Layout`."),
		integers("NODE_NAMES", "u32", [named(node.name) for node in nodes], "Span of the field or layout name of each node, 0 for elements, keys and values."),
		integers("MATH_NAMES", "u32", [named(name) for name in MATH_NAMES], "Span of X, Y, Z and W, then of XPlane, YPlane, ZPlane and WPlane."),
		integers("NODE_CHILDREN", "u8", [node.children for node in nodes], "How many children each node has."),
		integers("NODE_VALUES", "u8", [node.values for node in nodes], "How many of a record's fields are not padding."),
	]
	return out[0] + "\n".join(out[1:])
