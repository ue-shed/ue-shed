"""Write small .uasset packages that reach parser code no real package reaches.

    make-synthetic.py --out DIR            write the packages and DIR/list.txt
    make-synthetic.py --check DIR          fail unless DIR holds exactly what would be written
    make-synthetic.py --verify DUMP        fail unless a full dump of list.txt shows what was meant

`canonical-dump --list DIR/list.txt --mode full` writes the dump that --verify reads. Every package
is built from scratch, each shows one thing, and the output depends on nothing but this file.
"""

import argparse
import json
import re
import struct
import sys
from pathlib import Path

CORE = "/Script/CoreUObject"
ENGINE = "/Script/Engine"
GRAPH = "/Script/BlueprintGraph"
THING = "/Script/Fixture.Thing"

CUSTOM_VERSIONS = {
    "Core": (0x375EC13C, 0x06E448FB, 0xB50084F0, 0x262A717E),
    "Editor": (0xE4B068ED, 0xF49442E9, 0xA231DA0B, 0x2E46BB41),
    "Fortnite": (0x29E575DD, 0xE0A34627, 0x9D10D276, 0x232CDCEA),
    "FortniteMain": (0x601D1886, 0xAC644F84, 0xAA16D3DE, 0x0DEAC7D6),
    "FortniteRelease": (0xE7086368, 0x6B234C58, 0x84391B70, 0x16265E91),
    "Framework": (0xCFFC743F, 0x43B04480, 0x939114DF, 0x171D2073),
    "InstancedStruct": (0xE21E1CAA, 0xAF47425E, 0x89BF6AD4, 0x4C44A8BB),
    "Mobile": (0xB02B49B5, 0xBB2044E9, 0xA30432B7, 0x52E40360),
    "MovieScene": (0x7B5AE74C, 0xD2704C10, 0xA9585798, 0x0B212A5A),
    "Niagara": (0xFCF57AFA, 0x50764283, 0xB9A9E658, 0xFFA02D32),
    "PropertyBag": (0x134A157E, 0xD5E249A3, 0x8D4E843C, 0x98FE9E31),
    "Release": (0x9C54D522, 0xA8264FBE, 0x94210746, 0x61B482D0),
    "Rendering": (0x12F88B9F, 0x88754AFC, 0xA67CD90C, 0x383ABD29),
    "SpecialProject": (0x59DA5D52, 0x12324948, 0xB8785978, 0x70B8E98B),
    "UE5Main": (0x697DD581, 0xE64F41AB, 0xAA4A51EC, 0xBEB7B628),
    "UE5Release": (0xD89B5E42, 0x24BD4D46, 0x8412ACA8, 0xDF641779),
}


class Engine:
    """The versions one engine release writes."""

    def __init__(self, name, legacy, ue4, ue5, release, branch, customs):
        self.name, self.legacy, self.ue4, self.ue5 = name, legacy, ue4, ue5
        self.release, self.branch, self.customs = release, branch, customs

    def but(self, name, customs=None, **changes):
        """A copy with other versions. A custom version of None is left out of the package."""
        merged = {**self.customs, **(customs or {})}
        merged = {key: value for key, value in merged.items() if value is not None}
        fields = {
            "legacy": self.legacy, "ue4": self.ue4, "ue5": self.ue5,
            "release": self.release, "branch": self.branch, **changes,
        }
        return Engine(name, customs=merged, **fields)

    def has(self, custom, version):
        return self.customs.get(custom, -1) >= version

    @property
    def legacy_tags(self):
        return self.ue5 < 1012


UE427 = Engine("ue4.27", -7, 522, 0, (4, 27, 2, 18319896), "++UE4+Release-4.27", {
    "Core": 4, "Editor": 40, "Fortnite": 17, "Framework": 37, "FortniteMain": 47, "Mobile": 3,
    "MovieScene": 13, "Niagara": 68, "Release": 43, "Rendering": 45,
})
UE56 = Engine("ue5.6", -9, 522, 1017, (5, 6, 1, 44394996), "++UE5+Release-5.6", {
    "Core": 4, "Editor": 40, "FortniteMain": 207, "FortniteRelease": 17, "Framework": 37,
    "Mobile": 3, "MovieScene": 13, "Niagara": 93, "Release": 44, "Rendering": 49,
    "SpecialProject": 9, "UE5Main": 121, "UE5Release": 56,
})
UE57 = UE56.but("ue5.7", {"FortniteMain": 225, "PropertyBag": 3, "InstancedStruct": 0}, ue5=1018,
                release=(5, 7, 4, 51494982), branch="++UE5+Release-5.7")
UE58 = UE57.but("ue5.8", {
    "FortniteMain": 268, "FortniteRelease": 20, "PropertyBag": 5, "UE5Main": 123, "UE5Release": 68,
}, release=(5, 8, 3, 58210709), branch="++UE5+Release-5.8")
UE50 = UE56.but("ue5.0", {"FortniteMain": 70, "FortniteRelease": 4, "UE5Main": 60,
                          "UE5Release": 40}, legacy=-8, ue5=1006, release=(5, 0, 3, 20979098),
                branch="++UE5+Release-5.0")
ALL = (UE427, UE56, UE57, UE58)
UE5 = (UE56, UE57, UE58)
SOURCE_LAYOUTS = (UE57, UE58)


def pack(form, *values):
    return struct.pack("<" + form, *values)


def i32(*values):
    return pack(f"{len(values)}i", *values)


def u32(*values):
    return pack(f"{len(values)}I", *values)


def f32(*values):
    return pack(f"{len(values)}f", *values)


def f64(*values):
    return pack(f"{len(values)}d", *values)


def u8(*values):
    return bytes(values)


def i64(*values):
    return pack(f"{len(values)}q", *values)


def u64(*values):
    return pack(f"{len(values)}Q", *values)


def guid(seed):
    return u32(seed, seed + 1, seed + 2, seed + 3)


def string(text):
    """An FString: Latin-1 when it fits in ASCII, UTF-16 otherwise."""
    if text == "":
        return i32(0)
    if text.isascii():
        return i32(len(text) + 1) + text.encode("ascii") + b"\0"
    return wide(text)


def wide(text):
    units = text.encode("utf-16-le", "surrogatepass")
    return i32(-(len(units) // 2 + 1)) + units + b"\0\0"


def array(items):
    return i32(len(items)) + b"".join(items)


def parse_type(text):
    """`Map(Name,Struct(Point(/Script/X)))` as nested (name, children) pairs."""
    position = 0

    def node():
        nonlocal position
        start = position
        while position < len(text) and text[position] not in "(),":
            position += 1
        name, children = text[start:position], []
        if position < len(text) and text[position] == "(":
            while text[position] != ")":
                position += 1
                children.append(node())
            position += 1
        return name, children

    return node()


def struct_type(name, module=CORE):
    return f"StructProperty({name}({module}))" if module else f"StructProperty({name})"


class Package:
    """Builds one package. Bodies are made first, so every name exists before the name table."""

    def __init__(self, engine):
        self.engine = engine
        self.name = "/Game/Fixture/Package"
        self.names, self.name_index = [], {}
        self.name_bytes = {}
        self.imports, self.exports = [], []
        self.import_index = {}
        self.set = {}
        self.flags = 0x40000
        self.localization_id = "0123456789ABCDEF"
        self.soft_paths, self.soft_references = [], []
        self.gatherable = []
        self.metadata = None
        self.registry = None
        self.generations = None
        self.chunk_ids, self.preload = [], None
        self.cell_exports = self.cell_imports = self.import_types = 0
        self.extra_packages = []
        self.custom_section = None
        self.data_resources = self.payloads = -1
        self.trailer = b""
        self.cut = None
        self.patches = []
        self.intern("None")
        self.want_status, self.want_error = "ok", None
        self.want_headers, self.want_exports = {}, {}
        self.want_fragments, self.unwanted, self.allow_raw = [], [], False
        self.rejected = False

    # Names, imports and exports.

    def intern(self, text):
        if text not in self.name_index:
            self.name_index[text] = len(self.names)
            self.names.append(text)
        return self.name_index[text]

    def fname(self, text, number=0):
        return i32(self.intern(text), number)

    def import_(self, path, class_path=CORE + ".Class", optional=0):
        """The index of an imported object, `/Script/Module.Object` or a package path."""
        if path in self.import_index:
            return self.import_index[path]
        outer = 0
        package, _, name = path.rpartition(".")
        if package:
            outer = self.import_(package, CORE + ".Package")
        class_package, _, class_name = class_path.rpartition(".")
        return self.add_import(class_package, class_name, outer, name, optional, path)

    def add_import(self, class_package, class_name, outer, name, optional=0, key=None, number=0,
                   package="None"):
        self.imports.append((self.fname(class_package), self.fname(class_name), outer,
                             self.fname(name, number), optional, self.fname(package)))
        index = -len(self.imports)
        if key:
            self.import_index[key] = index
        return index

    def export(self, class_path, name, body=b"", outer=0, super_=0, flags=0x8, number=0,
               template=0, script=None, **fields):
        """Adds an export and returns its index. `body` may be made later through `body()`."""
        class_index = self.import_(class_path) if isinstance(class_path, str) else class_path
        self.exports.append({
            "class": class_index, "super": super_, "template": template, "outer": outer,
            "name": self.fname(name, number), "flags": flags, "body": body,
            "script": script, **fields,
        })
        return len(self.exports)

    def body(self, export, body):
        self.exports[export - 1]["body"] = body

    def ref(self, text, number=0):
        """A name reference as the dump writes it."""
        return [self.intern(text), number]

    # Property streams.

    def type_tree(self, node):
        name, children = node
        return self.fname(name) + i32(len(children)) + b"".join(map(self.type_tree, children))

    def tag(self, name, type_text, payload=b"", index=0, property_guid=None, flags=0, size=None,
            true=False, struct_guid=None, extensions=None, number=0):
        """One property with its tag, in the form the package's engine writes."""
        node = parse_type(type_text)
        size = len(payload) if size is None else size
        out = self.fname(name, number)
        if self.engine.legacy_tags:
            kind, children = node
            child = [each[0] for each in children]
            out += self.fname(kind) + i32(size, index)
            if kind == "StructProperty":
                out += self.fname(child[0]) + (struct_guid or bytes(16))
            elif kind in ("ByteProperty", "EnumProperty", "ArrayProperty", "SetProperty",
                          "OptionalProperty"):
                out += self.fname(child[0] if child else "None")
            elif kind == "MapProperty":
                out += self.fname(child[0]) + self.fname(child[1])
            elif kind == "BoolProperty":
                out += u8(int(true))
            out += u8(1) + property_guid if property_guid else u8(0)
            if self.engine.ue5 == 1011:
                out += extensions or u8(0)
            return out + payload
        flags |= (0x01 if index else 0) | (0x02 if property_guid else 0)
        flags |= (0x04 if extensions else 0) | (0x10 if true else 0)
        out += self.type_tree(node) + i32(size) + u8(flags)
        if flags & 0x01:
            out += i32(index)
        return out + (property_guid or b"") + (extensions or b"") + payload

    def native(self, name, struct_name, payload, module=CORE, **options):
        """A struct whose value its own serializer wrote."""
        return self.tag(name, struct_type(struct_name, module), payload, flags=0x08, **options)

    def stream(self, *tags):
        return b"".join(tags) + self.fname("None")

    def root(self, *tags, extensions=b"\0"):
        """The stream an object starts with; from 1011 the class writes its extensions first."""
        return (extensions if self.engine.ue5 >= 1011 else b"") + self.stream(*tags)

    def struct_array(self, name, struct_name, elements, module=CORE):
        kind = struct_type(struct_name, module)
        data = b"".join(elements)
        inner = b""
        if self.engine.legacy_tags:
            inner = (self.fname(name) + self.fname("StructProperty") + i32(len(data), 0)
                     + self.fname(struct_name) + bytes(16) + u8(0))
            if self.engine.ue5 == 1011:
                inner += u8(0)
        return self.tag(name, f"ArrayProperty({kind})", i32(len(elements)) + inner + data)

    # Text.

    def text(self, source, namespace="", key="", notes=""):
        out = i32(0) + u8(0) + string(namespace) + string(key) + string(source)
        return out + (string(notes) if self.has_notes else b"")

    @property
    def has_notes(self):
        return self.engine.has("FortniteMain", 260) and not self.flags & 0x80000000

    def text_none(self, source=None, always=False):
        """A text without a history. Before Editor version 32 tagged text had no bool."""
        out = i32(0) + pack("b", -1)
        if always or self.engine.has("Editor", 32):
            out += i32(0) if source is None else i32(1) + string(source)
        return out

    def text_table(self, table, key):
        return i32(0) + u8(11) + self.fname(table) + string(key)

    def text_format(self, kind, form, arguments):
        """Kind 1 takes (name, argument) pairs and kind 2 plain arguments."""
        items = [string(each[0]) + each[1] if kind == 1 else each for each in arguments]
        return i32(0) + u8(kind) + form + array(items)

    # Assets.

    def thing(self, *tags, name="Thing", tail=i32(0)):
        """An object of a class the parser has no model for."""
        body = self.root(*tags)
        return self.export(THING, name, body + tail, script=(0, len(body)))

    def asset(self, class_path, body, tags=(), object_guid=None, name="Asset", **options):
        """Properties, then the object GUID, then what the class itself writes."""
        head = self.root(*tags)
        footer = i32(0) if object_guid is None else i32(1) + object_guid
        return self.export(class_path, name, head + footer + body, script=(0, len(head)),
                           **options)

    # What the parser is meant to say.

    def fails(self, kind):
        self.want_status, self.want_error = "error", kind

    def header(self, section, kind):
        self.want_headers[section] = kind

    def outcome(self, export, result, kind=None):
        self.want_exports[export - 1] = (result, kind)

    def expect(self, *values, export=1):
        """Values the dump of an export must hold, as Python data or as JSON text."""
        for value in values:
            text = value if isinstance(value, str) else json.dumps(value, separators=(",", ":"))
            self.want_fragments.append((export - 1, text))

    def lacks(self, *texts, export=1):
        self.unwanted += [(export - 1, text) for text in texts]

    def expect_header(self, section, *values):
        for value in values:
            text = value if isinstance(value, str) else json.dumps(value, separators=(",", ":"))
            self.want_fragments.append((section, text))

    # The file.

    def build(self):
        engine = self.engine
        sections = {}
        soft_paths = b"".join(self.fname(package) + self.fname(asset) + string(sub)
                              for package, asset, sub in self.soft_paths)
        names_ready = engine.ue4 >= 514
        soft_references = b"".join(self.fname(each) if names_ready else string(each)
                                   for each in self.soft_references)
        editor = not self.flags & 0x80000000
        imports = b""
        for package, class_, outer, name, optional, own_package in self.imports:
            imports += package + class_ + i32(outer) + name
            if editor and engine.ue4 >= 520:
                imports += own_package
            if engine.ue5 >= 1003:
                imports += i32(optional)
        names = b""
        for index, text in enumerate(self.names):
            names += self.name_bytes.get(index, string(text))
            if engine.ue4 >= 504:
                names += pack("HH", 0, 0)
        depends = b"".join(array([i32(each) for each in export.get("depends", ())])
                           for export in self.exports)
        exports_size = len(self.export_table([0] * len(self.exports)))
        bodies = b"".join(export["body"] for export in self.exports)
        summary_size = len(self.summary({}, 0, 0))
        position = summary_size
        order = [
            ("Names", names), ("SoftObjectPaths", soft_paths),
            ("GatherableText", b"".join(self.gatherable)), ("MetaData", self.metadata or b""),
            ("Imports", imports), ("Exports", bytes(exports_size)),
            ("Cells", b"\0" * 64 if self.cell_exports or self.cell_imports else b""),
            ("Depends", depends), ("SoftPackageReferences", soft_references),
            ("ImportTypes", b"\0" * 64 if self.import_types else b""),
        ]
        out = b""
        for key, data in order:
            sections[key] = position
            out += data
            position += len(data)
        sections["Registry"] = position
        registry = self.registry_section(position)
        out += registry
        position += len(registry)
        sections["Preload"] = position
        preload = b"" if self.preload is None else i32(*self.preload)
        out += preload
        position += len(preload)
        header_size = position
        offsets = []
        for export in self.exports:
            offsets.append(position)
            position += len(export["body"])
        summary = self.summary(sections, header_size, position)
        assert len(summary) == summary_size
        table = self.export_table(offsets)
        at = sections["Exports"] - summary_size
        out = out[:at] + table + out[at + len(table):]
        data = bytearray(summary + out + bodies + u32(0x9E2A83C1) + self.trailer)
        self.sections, self.offsets = sections, offsets
        for patch in self.patches:
            patch(data)
        return bytes(data if self.cut is None else data[:self.cut])

    def field(self, name, form, value):
        return pack(form, self.set.get(name, value))

    def registry_section(self, position):
        if self.engine.ue4 < 224:
            return b""
        if self.registry is not None:
            return self.registry(position)
        return registry(self, position)

    def summary(self, at, header_size, bulk_offset):
        engine, field = self.engine, self.field
        ue4, ue5, legacy = engine.ue4, engine.ue5, engine.legacy
        editor = not self.flags & 0x80000000

        def table(name, count, section=None):
            offset = at.get(section or name, 0) if count else 0
            return field(name + ".Count", "i", count) + field(name + ".Offset", "i", offset)

        out = field("Tag", "I", 0x9E2A83C1) + field("Legacy", "i", legacy)
        if legacy != -4:
            out += field("LegacyUE3", "i", 864)
        out += field("UE4", "i", ue4)
        if legacy <= -8:
            out += field("UE5", "i", ue5)
        out += field("Licensee", "i", 0)
        total = field("TotalHeaderSize", "i", header_size)
        if ue5 >= 1016:
            out += bytes(range(20)) + total
        if self.custom_section is not None:
            out += self.custom_section
        else:
            versions = sorted(engine.customs.items())
            out += i32(len(versions))
            for key, version in versions:
                out += u32(*CUSTOM_VERSIONS[key]) + i32(version)
                if legacy in (-5, -4, -3):
                    out += string(key)
        if ue5 < 1016:
            out += total
        out += string(self.name) + field("PackageFlags", "I", self.flags)
        out += table("Names", len(self.names))
        if ue5 >= 1008:
            out += table("SoftObjectPaths", len(self.soft_paths))
        if editor and ue4 >= 516:
            out += string(self.localization_id)
        if ue4 >= 459:
            out += table("GatherableText", len(self.gatherable))
        out += table("Exports", len(self.exports)) + table("Imports", len(self.imports))
        if ue5 >= 1015:
            out += table("CellExports", self.cell_exports, "Cells")
            out += table("CellImports", self.cell_imports, "Cells")
        if ue5 >= 1014:
            out += field("MetaDataOffset", "i", at.get("MetaData", 0) if self.metadata else 0)
        out += field("DependsOffset", "i", at.get("Depends", 0))
        if ue4 >= 384:
            out += table("SoftPackageReferences", len(self.soft_references))
        if ue4 >= 510:
            out += field("SearchableNamesOffset", "i", 0)
        out += field("ThumbnailTableOffset", "i", 0)
        if ue5 >= 1018:
            out += table("ImportTypeHierarchies", self.import_types, "ImportTypes")
        if ue5 < 1016:
            out += guid(0x100)
        if editor and ue4 >= 518:
            out += guid(0x200)
            if ue4 < 520:
                out += guid(0x300)
        generations = self.generations
        if generations is None:
            generations = [(len(self.exports), len(self.names))]
        out += field("Generations.Count", "i", len(generations))
        out += b"".join(i32(*each) for each in generations)
        major, minor, patch, change = engine.release
        version = pack("HHHI", major, minor, patch, change) + string(engine.branch)
        out += version if ue4 >= 336 else u32(change)
        if ue4 >= 444:
            out += version
        out += field("CompressionFlags", "I", 0) + field("CompressedChunks.Count", "i", 0)
        out += field("PackageSource", "I", 0x12345678)
        out += array([string(each) for each in self.extra_packages])
        if legacy > -7:
            out += field("NumTextureAllocations", "i", 0)
        out += field("AssetRegistryDataOffset", "i", at.get("Registry", 0))
        out += field("BulkDataStartOffset", "q", bulk_offset)
        if ue4 >= 224:
            out += field("WorldTileInfoOffset", "i", 0)
        if ue4 >= 326:
            out += field("ChunkIds.Count", "i", len(self.chunk_ids)) + i32(*self.chunk_ids)
        if ue4 >= 507:
            out += field("Preload.Count", "i", -1 if self.preload is None else len(self.preload))
            out += field("Preload.Offset", "i", at.get("Preload", 0) if self.preload else 0)
        if ue5 >= 1001:
            out += field("NamesReferencedFromExportDataCount", "i", len(self.names))
        if ue5 >= 1002:
            out += field("PayloadTocOffset", "q", self.payloads)
        if ue5 >= 1009:
            out += field("DataResourceOffset", "i", self.data_resources)
        return out

    def export_table(self, offsets):
        engine, out = self.engine, b""
        for index, (export, offset) in enumerate(zip(self.exports, offsets)):
            def field(name, form, value):
                return self.field(f"Exports[{index}].{name}", form, value)

            size = len(export["body"])
            wide_size = "q" if engine.ue4 >= 511 else "i"
            out += field("Class", "i", export["class"]) + field("Super", "i", export["super"])
            if engine.ue4 >= 508:
                out += i32(export["template"])
            out += field("Outer", "i", export["outer"])
            out += self.set.get(f"Exports[{index}].Name", export["name"])
            out += u32(export["flags"])
            out += field("SerialSize", wide_size, size) + field("SerialOffset", wide_size, offset)
            out += field("Forced", "i", export.get("forced", 0))
            out += field("NotForClient", "i", export.get("not_client", 0))
            out += field("NotForServer", "i", export.get("not_server", 0))
            if engine.ue5 < 1005:
                out += guid(0x400)
            if engine.ue5 >= 1006:
                out += field("Inherited", "i", export.get("inherited", 0))
            out += u32(export.get("package_flags", 0))
            if engine.ue4 >= 365:
                out += field("NotAlwaysLoaded", "i", export.get("not_always", 0))
            if engine.ue4 >= 485:
                out += field("IsAsset", "i", export.get("is_asset", 1))
            if engine.ue5 >= 1003:
                out += field("PublicHash", "i", export.get("public_hash", 0))
            if engine.ue4 >= 507:
                out += i32(*export.get("preload", (-1, 0, 0, 0, 0)))
            if engine.ue5 >= 1010:
                start, end = export["script"] or (0, 0)
                out += field("ScriptStart", "q", start) + field("ScriptEnd", "q", end)
        return out


def bits(values):
    """A TBitArray."""
    words = [0] * ((len(values) + 31) // 32)
    for index, value in enumerate(values):
        words[index // 32] |= int(value) << (index % 32)
    return i32(len(values)) + u32(*words)


def registry(package, position, imports=None, references=None, extra=()):
    """The asset registry section: no tags, then which dependencies the game uses."""
    imports = [False] * len(package.imports) if imports is None else imports
    references = [False] * len(package.soft_references) if references is None else references
    out = i64(position + 12) + i32(0) + bits(imports) + bits(references)
    if package.engine.ue5 >= 1013:
        out += array([package.fname(name) + u32(flags) for name, flags in extra])
    return out


CASES = []


def case(name, *engines):
    def register(function):
        for engine in engines or ALL:
            CASES.append((f"{name}.{engine.name}", engine, function))
        return function
    return register


# Tables.

@case("curve_table/empty")
def _(p):
    p.asset(ENGINE + ".CurveTable", i32(0) + u8(0))
    p.expect('["curve_table"')


def curve_keys(p, struct_name, keys):
    """Keys straight after their count. Engines before 5.4 write an inner tag between the two,
    which the parser rejects; `curve_table/inner_tag` holds that form."""
    return p.tag("Keys", f"ArrayProperty({struct_type(struct_name, ENGINE)})", array(keys))


def rich_key(time, value, interp=2, tangent=1, weight=3):
    return u8(interp, tangent, weight) + f32(time, value, 0.5, 0.25, -0.5, 0.75)


@case("curve_table/simple")
def _(p):
    rows = [p.fname("Row", number) + p.stream(
        p.tag("InterpMode", "ByteProperty(ERichCurveInterpMode(/Script/Engine))",
              p.fname("RCIM_Linear")),
        curve_keys(p, "SimpleCurveKey", keys)
    ) for number, keys in enumerate(([], [f32(0, 1)], [f32(-1.5, 2), f32(3, -0.0)]))]
    p.asset(ENGINE + ".CurveTable", i32(3) + u8(1) + b"".join(rows))
    p.expect('["simple",["bfc00000","40000000"]],["simple",["40400000","80000000"]]')


@case("curve_table/rich")
def _(p):
    row = p.fname("Speed") + p.stream(
        curve_keys(p, "RichCurveKey", [rich_key(0, 1), rich_key(2, 4, 0, 0, 0)]),
        p.tag("DefaultValue", "FloatProperty", f32(7)))
    p.asset(ENGINE + ".CurveTable", i32(1) + u8(2) + row)
    p.expect('["rich",[2,1,3,"00000000","3f800000","3f000000","3e800000","bf000000","3f400000"]]',
             '["rich",[0,0,0,"40000000","40800000"')


@case("curve_table/inner_tag", UE427)
def _(p):
    keys = p.struct_array("Keys", "SimpleCurveKey", [f32(0, 1)], ENGINE)
    p.outcome(p.asset(ENGINE + ".CurveTable", i32(1) + u8(1) + p.fname("Row") + p.stream(keys)),
              "error", "malformed_data")


@case("curve_table/no_keys_property")
def _(p):
    p.asset(ENGINE + ".CurveTable", i32(1) + u8(2) + p.fname("Row") + p.stream(
        p.tag("DefaultValue", "FloatProperty", f32(7))))


@case("curve_table/object_guid")
def _(p):
    p.asset(ENGINE + ".CurveTable", i32(0) + u8(0), object_guid=guid(0x51))


def row_struct(p):
    return p.tag("RowStruct", "ObjectProperty",
                 i32(p.import_("/Script/Fixture.Row", CORE + ".ScriptStruct")))


@case("data_table/rows")
def _(p):
    rows = [p.fname("First") + p.stream(p.tag("Count", "IntProperty", i32(41))),
            p.fname("Second", 3) + p.stream()]
    p.asset(ENGINE + ".DataTable", array(rows), [row_struct(p)], guid(0x61))
    p.expect('["int",41]', "[97,98,99,100]")


@case("data_table/no_row_struct")
def _(p):
    p.asset(ENGINE + ".DataTable", array([p.fname("Row") + p.stream()]))


@case("data_table/empty")
def _(p):
    p.asset(ENGINE + ".DataTable", i32(0), [row_struct(p)])


@case("data_table/composite")
def _(p):
    parents = [p.import_("/Game/Fixture/Parent.Parent", ENGINE + ".DataTable"),
               p.import_("/Game/Fixture/Other.Other", ENGINE + ".CompositeDataTable"), 0]
    p.asset(ENGINE + ".CompositeDataTable",
            array([p.fname("Row") + p.stream(p.tag("Count", "IntProperty", i32(5)))]),
            [row_struct(p), p.tag("ParentTables", "ArrayProperty(ObjectProperty)",
                                  array([i32(each) for each in parents]))])
    p.expect('["int",5]')


# Enums and structs.

def enum_body(p, entries, form, underlying=0):
    out = array([p.fname(name) + i64(value) for name, value in entries]) + u8(form)
    return out + (u8(underlying) if p.engine.has("FortniteMain", 255) else b"")


def display_names(p, names):
    entries = [p.fname(name) + p.text(shown, "", name + "Key") for name, shown in names]
    kind = "MapProperty(NameProperty,TextProperty)"
    return p.tag("DisplayNameMap", kind, i32(0) + array(entries))


for form, form_name in enumerate(("regular", "namespaced", "enum_class")):
    @case(f"enum/{form_name}")
    def _(p, form=form, form_name=form_name):
        entries = [("Kind::Red", 0), ("Kind::Blue", -7), ("Kind::Kind_MAX", 2**40)]
        p.asset(ENGINE + ".UserDefinedEnum", enum_body(p, entries, form, form),
                [display_names(p, [("Red", "Warm red"), ("Blue", "Cold blue")])])
        p.expect(f'"{form_name}"', "Cold blue", "1099511627776")


@case("enum/empty")
def _(p):
    p.asset(ENGINE + ".UserDefinedEnum", enum_body(p, [], 0), object_guid=guid(0x71))


@case("enum/no_display_names")
def _(p):
    p.asset(ENGINE + ".UserDefinedEnum", enum_body(p, [("Kind::A", 0)], 2))


@case("enum/core_enum")
def _(p):
    p.asset(CORE + ".Enum", enum_body(p, [("Kind::A", 0)], 2))


@case("enum/many_display_names")
def _(p):
    names = [(f"E{index}", f"Shown {index}") for index in range(12)]
    p.asset(ENGINE + ".UserDefinedEnum",
            enum_body(p, [("Kind::" + name, i) for i, (name, _) in enumerate(names)] +
                      [("Kind::Hidden", 50)], 2), [display_names(p, names)])
    p.expect("Shown 11")


FIELD_TAILS = {
    "IntProperty": lambda p: b"",
    "NameProperty": lambda p: b"",
    "FloatProperty": lambda p: b"",
    "BoolProperty": lambda p: u8(1, 0, 1, 255, 1, 1),
    "ByteProperty": lambda p: i32(0),
    "EnumProperty": lambda p: i32(0) + struct_field(p, "ByteProperty", "Under"),
    "StructProperty": lambda p: i32(p.import_(CORE + ".Vector", CORE + ".ScriptStruct")),
    "ObjectProperty": lambda p: i32(p.import_(THING)),
    "WeakObjectProperty": lambda p: i32(p.import_(THING)),
    "LazyObjectProperty": lambda p: i32(p.import_(THING)),
    "SoftObjectProperty": lambda p: i32(p.import_(THING)),
    "InterfaceProperty": lambda p: i32(p.import_(THING)),
    "DelegateProperty": lambda p: i32(0),
    "MulticastInlineDelegateProperty": lambda p: i32(0),
    "MulticastSparseDelegateProperty": lambda p: i32(0),
    "ClassProperty": lambda p: i32(p.import_(THING), 0),
    "SoftClassProperty": lambda p: i32(p.import_(THING), 0),
    "FieldPathProperty": lambda p: p.fname("FloatProperty"),
    "ArrayProperty": lambda p: struct_field(p, "IntProperty", "Inner"),
    "SetProperty": lambda p: struct_field(p, "NameProperty", "Inner"),
    "OptionalProperty": lambda p: struct_field(p, "IntProperty", "Inner"),
    "MapProperty": lambda p: struct_field(p, "NameProperty", "Key")
    + struct_field(p, "FloatProperty", "Value"),
}


def struct_field(p, kind, name, metadata=(), tail=None):
    out = p.fname(kind) + p.fname(name) + u32(1)
    out += i32(1) + array([p.fname(key) + string(value) for key, value in metadata]) if metadata \
        else i32(0)
    out += i32(1, 4) + u64(0x10) + pack("H", 0) + p.fname("None") + u8(0)
    return out + (FIELD_TAILS[kind](p) if tail is None else tail)


def struct_body(p, fields, defaults=None, super_=0, children=(), script=(0, 0), flags=0):
    return (i32(super_) + array([i32(each) for each in children]) + array(fields) + i32(*script)
            + (u32(flags) + (p.stream() if defaults is None else defaults)))


@case("struct/every_field_type")
def _(p):
    p.asset(CORE + ".UserDefinedStruct", struct_body(
        p, [struct_field(p, kind, "F" + kind) for kind in FIELD_TAILS]))
    p.expect(p.ref("FMapProperty"))


@case("struct/display_names")
def _(p):
    p.asset(CORE + ".UserDefinedStruct", struct_body(p, [
        struct_field(p, "IntProperty", "Count_1", [("DisplayName", "How many")]),
        struct_field(p, "IntProperty", "Other_2"),
        struct_field(p, "IntProperty", "Tip_3", [("ToolTip", "Only a tip")]),
    ], p.stream(p.tag("Count_1", "IntProperty", i32(9)))), object_guid=guid(0x81))
    p.expect("How many", '["int",9]')


@case("struct/engine_module_class")
def _(p):
    p.asset(ENGINE + ".UserDefinedStruct", struct_body(p, [struct_field(p, "IntProperty", "A")]))
    p.expect('["u_object"')


@case("struct/no_fields")
def _(p):
    p.asset(CORE + ".UserDefinedStruct", struct_body(p, []))


@case("struct/none_fields_and_children")
def _(p):
    p.asset(CORE + ".UserDefinedStruct", struct_body(
        p, [p.fname("None"), struct_field(p, "IntProperty", "Kept")],
        super_=p.import_("/Script/Fixture.Base", CORE + ".ScriptStruct"), children=(0, 0)))
    p.expect(p.ref("Kept"))


@case("struct/unsupported_field")
def _(p):
    p.outcome(p.asset(CORE + ".UserDefinedStruct", struct_body(
        p, [struct_field(p, "VerseValueProperty", "Odd", tail=b"")])),
        "error", "unsupported_capability")


@case("struct/script_storage")
def _(p):
    p.outcome(p.asset(CORE + ".UserDefinedStruct", struct_body(p, [], script=(4, 4))),
              "error", "unsupported_capability")


@case("struct/negative_field_count")
def _(p):
    p.outcome(p.asset(CORE + ".UserDefinedStruct", i32(0, 0, -1)), "error", "malformed_data")


# Other asset kinds.

def string_table(p, entries, metadata=(), namespace="Fixture"):
    out = string(namespace) + i32(len(entries))
    for key, source, notes in entries:
        out += string(key) + string(source) + (string(notes) if p.has_notes else b"")
    out += i32(len(metadata))
    for key, values in metadata:
        out += string(key) + array([p.fname(name) + string(value) for name, value in values])
    return out


@case("string_table/entries")
def _(p):
    p.asset(ENGINE + ".StringTable", string_table(p, [
        ("Hello", "Hello there", "Greeting"), ("Empty", "", ""), ("", "No key", ""),
        ("Wide", "\u4f60\u597d \U0001F600", ""),
    ], [("Hello", [("Speaker", "Guard"), ("Empty", "")]), ("Missing", [])]),
        object_guid=guid(0x91))
    p.expect("Hello there", "\\u4f60\\u597d \\ud83d\\ude00", "Speaker")


@case("string_table/empty")
def _(p):
    p.asset(ENGINE + ".StringTable", string_table(p, [], namespace=""))


@case("data_asset/plain")
def _(p):
    p.asset("/Script/Fixture.ItemDataAsset", b"", [p.tag("Count", "IntProperty", i32(3))])
    p.expect('["data_asset"', '["int",3]')


@case("data_asset/object_guid")
def _(p):
    p.asset("/Script/Fixture.ItemDataAsset", b"", object_guid=guid(0xA1))
    p.expect("[161,162,163,164]")


@case("data_asset/no_footer")
def _(p):
    body = p.root()
    p.export("/Script/Fixture.ItemDataAsset", "Asset", body)


for name, tail in {"nonzero_marker": i32(2), "odd_length": u8(1, 2, 3),
                   "marker_without_guid": i32(0) + bytes(16)}.items():
    @case(f"data_asset/{name}")
    def _(p, tail=tail):
        p.outcome(p.export("/Script/Fixture.ItemDataAsset", "Asset", p.root() + tail),
                  "error", "malformed_data")


@case("object/guid")
def _(p):
    p.thing(p.tag("Count", "IntProperty", i32(3)), tail=i32(1) + guid(0xB1))
    p.expect("[177,178,179,180]")


@case("object/unread_tail")
def _(p):
    p.thing(tail=i32(7) + b"rest")


# Tag flags, GUIDs, indices and extensions.

@case("tag/guid_and_index")
def _(p):
    p.thing(p.tag("Count", "IntProperty", i32(1), index=2, property_guid=guid(0xC1)),
            p.tag("Count", "IntProperty", i32(2), number=4, property_guid=guid(0xC5)))
    p.expect("[193,194,195,196]", "[197,198,199,200]")


@case("tag/extensions", *UE5)
def _(p):
    p.thing(p.tag("Plain", "IntProperty", i32(1), extensions=u8(0)),
            p.tag("Replaced", "IntProperty", i32(2), extensions=u8(2, 3) + i32(1)),
            p.tag("Kept", "IntProperty", i32(4), extensions=u8(2, 1) + i32(0)))


@case("tag/extensions_all_fields", *UE5)
def _(p):
    p.thing(p.tag("Count", "IntProperty", i32(1), index=5, property_guid=guid(0xD1),
                  extensions=u8(2, 200) + i32(1)))


@case("tag/unknown_extension", *UE5)
def _(p):
    p.outcome(p.thing(p.tag("Count", "IntProperty", i32(1), extensions=u8(1))),
              "error", "unsupported_capability")


@case("tag/extension_bad_bool", *UE5)
def _(p):
    p.outcome(p.thing(p.tag("Count", "IntProperty", i32(1), extensions=u8(2, 0) + i32(2))),
              "error", "malformed_data")


@case("tag/class_extensions", *UE5)
def _(p):
    body = p.root(p.tag("Count", "IntProperty", i32(1)), extensions=u8(2, 4))
    p.export(THING, "Thing", body + i32(0))


@case("tag/class_extensions_unknown", *UE5)
def _(p):
    p.outcome(p.export(THING, "Thing", p.root(extensions=u8(1)) + i32(0)),
              "error", "unsupported_capability")


@case("tag/skipped", *UE5)
def _(p):
    p.allow_raw = True
    p.thing(p.tag("Count", "IntProperty", i32(1), flags=0x20))
    p.expect("decoder_rejected")


# Graph nodes, pins and saved text.

def pin_type(p, container=0, terminal=(0, 0, 0), reference=0, weak=0, const=0, wrapper=0,
             precision=0, category="int", member=None):
    out = p.fname(category) + p.fname("None") + i32(0) + u8(container)
    if container == 3:
        out += p.fname("object") + p.fname("None") + i32(p.import_(THING)) + i32(*terminal)
    out += i32(reference, weak)
    out += member or i32(0) + p.fname("None") + bytes(16)
    out += i32(const, wrapper)
    if p.engine.ue5 and p.engine.has("UE5Release", 36):
        out += i32(precision)
    return out


def pin_reference(node=None, seed=0):
    return i32(1) if node is None else i32(0, node) + guid(seed)


def pin(p, node=1, seed=0x10, name="Value", kind=None, friendly=None, default_text=None,
        links=(), sub_pins=(), parent=None, through=None, default="0", tooltip="", direction=0,
        flags=0, own_node=None, own_seed=None):
    empty = p.text_none(always=True)
    out = i32(0, node) + guid(seed)
    out += i32(node if own_node is None else own_node)
    out += guid(seed if own_seed is None else own_seed)
    out += p.fname(name) + (friendly or empty)
    if p.engine.ue5 and p.engine.has("UE5Main", 50):
        out += i32(-1)
    out += string(tooltip) + u8(direction) + (kind or pin_type(p))
    out += default if isinstance(default, bytes) else string(default)
    out += string("0") + i32(0) + (default_text or empty)
    out += array(list(links)) + array(list(sub_pins))
    out += (parent or pin_reference()) + (through or pin_reference())
    return out + guid(0x900) + u32(flags)


def node(p, pins, class_name="K2Node_CallFunction", tail=b"", tags=(), object_guid=None):
    return p.asset(f"{GRAPH}.{class_name}", pins + tail, tags, object_guid, name="Node")


@case("pins/none")
def _(p):
    node(p, i32(0), object_guid=guid(0xE1))
    p.expect("[225,226,227,228]")


@case("pins/null_pin")
def _(p):
    node(p, array([i32(1), pin(p), i32(1)]))


@case("pins/missing_array")
def _(p):
    p.outcome(node(p, b""), "error", "malformed_data")


@case("pins/links")
def _(p):
    node(p, array([pin(
        p, links=[pin_reference(), pin_reference(1, 0x20)],
        sub_pins=[pin_reference(1, 0x30), pin_reference(), pin_reference(1, 0x34)],
        parent=pin_reference(1, 0x40), through=pin_reference(1, 0x50), direction=1, flags=0x1F)]))
    p.expect("[48,49,50,51]", "[64,65,66,67]")


for container, container_name in enumerate(("single", "array", "set", "map")):
    @case(f"pins/container_{container_name}")
    def _(p, container=container):
        node(p, array([pin(p, kind=pin_type(p, container))]))


for name, options in {
    "terminal_const": {"container": 3, "terminal": (1, 0, 0)},
    "terminal_weak": {"container": 3, "terminal": (0, 1, 0)},
    "terminal_wrapper": {"container": 3, "terminal": (0, 0, 1)},
    "reference": {"reference": 1}, "weak": {"weak": 1}, "const": {"const": 1},
    "wrapper": {"wrapper": 1}, "single_precision": {"precision": 1, "category": "real"},
}.items():
    @case(f"pins/{name}")
    def _(p, options=options):
        node(p, array([pin(p, kind=pin_type(p, **options))]))


@case("pins/member_reference")
def _(p):
    member = i32(p.import_(THING)) + p.fname("OnChanged") + guid(0xF1)
    node(p, array([pin(p, kind=pin_type(p, category="delegate", member=member))]))
    p.expect("[241,242,243,244]")


for name, changes in {
    "identity_node_differs": {"own_node": 0}, "identity_guid_differs": {"own_seed": 0x99},
    "bad_direction": {"direction": 2},
}.items():
    @case(f"pins/{name}")
    def _(p, changes=changes):
        p.outcome(node(p, array([pin(p, **changes)])), "error", "malformed_data")


@case("pins/bad_container")
def _(p):
    p.outcome(node(p, array([pin(p, kind=pin_type(p, 4))])), "error", "malformed_data")


def user_pin(p, name, direction=1, default="x", **kind):
    return p.fname(name) + pin_type(p, **kind) + u8(direction) + string(default)


for class_name in ("K2Node_CustomEvent", "K2Node_FunctionEntry", "K2Node_Tunnel",
                   "K2Node_FunctionResult", "K2Node_Event", "K2Node_MacroInstance",
                   "K2Node_Composite", "K2Node_InputKeyEvent"):
    @case(f"pins/user_{class_name}")
    def _(p, class_name=class_name):
        node(p, array([pin(p)]), class_name,
             array([user_pin(p, "Amount"), user_pin(p, "Target", 0, "", container=3),
                    user_pin(p, "Third", 2)]))
        p.expect('"x"')


@case("pins/user_none")
def _(p):
    node(p, i32(0), "K2Node_CustomEvent", i32(0))


@case("pins/user_broken")
def _(p):
    node(p, i32(0), "K2Node_CustomEvent", array([user_pin(p, "Amount", 3)]))


@case("pins/dynamic_cast")
def _(p):
    node(p, i32(0), "K2Node_DynamicCast", u8(2))


def argument(kind, value):
    return u8(kind) + value


FLOAT_BITS = {
    "zero": (0, 0), "negative_zero": (1 << 31, 1 << 63), "one": (0x3F800000, 0x3FF0000000000000),
    "infinity": (0x7F800000, 0x7FF0000000000000),
    "negative_infinity": (0xFF800000, 0xFFF0000000000000),
    "quiet_nan": (0x7FC00000, 0x7FF8000000000000),
    "signalling_nan": (0x7FA00001, 0x7FF0000000000001),
    "negative_nan": (0xFFC00001, 0xFFF8000000000001),
    "smallest": (1, 1), "largest_subnormal": (0x007FFFFF, 0x000FFFFFFFFFFFFF),
    "smallest_normal": (0x00800000, 0x0010000000000000),
    "largest": (0x7F7FFFFF, 0x7FEFFFFFFFFFFFFF),
    "tenth": (0x3DCCCCCD, 0x3FB999999999999A), "third": (0x3EAAAAAB, 0x3FD5555555555555),
    "next_after_one": (0x3F800001, 0x3FF0000000000001),
    "pi": (0xC0490FDB, 0xC00921FB54442D18),
    "past_integers": (0x4B800001, 0x4340000000000001), "power_23": (0x60AD78EC, 0x44B52D02C7E14AF6),
    "ties": (0x4C000004, 0x43E0000000000001), "small": (0x33D6BF95, 0x3E7AD7F29ABCAF48),
}


def argument_node(p, arguments, form=None):
    form = "|".join("{" + name + "}" for name, _ in arguments) if form is None else form
    text = p.text_format(1, p.text(form, "Fixture", "Form"), arguments)
    return node(p, array([pin(p, friendly=text)]))


for name, (single, double) in FLOAT_BITS.items():
    @case(f"pin_text/float_{name}", UE427, UE58)
    def _(p, single=single, double=double):
        argument_node(p, [("Single", argument(2, u32(single))),
                          ("Double", argument(3, u64(double)))])
        p.expect(f'["float","{single:08x}"]', f'["double","{double:016x}"]')


@case("pin_text/integers")
def _(p):
    argument_node(p, [
        ("A", argument(0, i64(-2**63))), ("B", argument(0, i64(2**63 - 1))),
        ("C", argument(1, u64(2**64 - 1))), ("D", argument(0, i64(0))), ("E", argument(1, u64(0)))])
    p.expect("-9223372036854775808|9223372036854775807|18446744073709551615|0|0",
             '["int",-9223372036854775808]', '["uint",18446744073709551615]')


@case("pin_text/gender")
def _(p):
    argument_node(p, [(str(n), argument(5, u64(n))) for n in (0, 1, 2, 2**64 - 1)])
    p.expect("0|1|2|18446744073709551615", '["gender",2]')


@case("pin_text/text_argument")
def _(p):
    argument_node(p, [("Who", argument(4, p.text("Guard", "N", "K"))),
                      ("Table", argument(4, p.text_table("/Game/Table.Table", "Key"))),
                      ("Plain", argument(4, p.text_none("fixed", True)))])
    p.expect("Guard||fixed", '["string_table_entry","/Game/Table.Table","Key"]')


@case("pin_text/replacements_are_replaced_again")
def _(p):
    argument_node(p, [("A", argument(4, p.text("{B}"))), ("B", argument(0, i64(5)))], "{A} {A} {C}")
    p.expect("5 5 {C}")


@case("pin_text/duplicate_and_empty_argument_names")
def _(p):
    argument_node(p, [("", argument(0, i64(1))), ("A", argument(0, i64(2))),
                      ("A", argument(0, i64(3)))], "{}{A}{A}")
    p.expect('"122"')


@case("pin_text/no_arguments")
def _(p):
    # The zero count is followed by another zero, so the second-count probe finds nothing.
    p.outcome(argument_node(p, [], "{A}"), "decoded")
    p.expect('"{A}"')


@case("pin_text/removed_keys_before_arguments")
def _(p):
    form = p.text("{A}")
    text = i32(0) + u8(1) + form + i32(0) + array([string("A") + argument(0, i64(8))])
    node(p, array([pin(p, friendly=text)]))
    p.expect('["int",8]')


for name, history in {"ordered": 2, "number": 4, "generator": 12, "unknown": 77}.items():
    @case(f"pin_text/unsupported_{name}")
    def _(p, history=history):
        p.outcome(node(p, array([pin(p, friendly=i32(0) + u8(history) + bytes(16))])),
                  "error", "unsupported_capability")


@case("pin_text/unsupported_argument")
def _(p):
    p.outcome(argument_node(p, [("A", argument(6, i64(0)))]), "error", "unsupported_capability")


@case("pin_text/bad_table_name")
def _(p):
    p.outcome(node(p, array([pin(p, friendly=i32(0) + u8(11) + i32(9999, 0) + string("K"))])),
              "error", "malformed_data")


def nested_text(p, depth, by_argument):
    text = p.text("end")
    for _ in range(depth):
        if by_argument:
            text = p.text_format(1, p.text("<{A}>"), [("A", argument(4, text))])
        else:
            text = p.text_format(1, text, [("A", argument(0, i64(1)))])
    return text


for name, by_argument in (("format", False), ("argument", True)):
    for depth in (14, 15, 16):
        @case(f"pin_text/nested_{name}_{depth}", UE427, UE58)
        def _(p, depth=depth, by_argument=by_argument):
            export = node(p, array([pin(p, friendly=nested_text(p, depth, by_argument))]))
            if depth > 15:
                p.outcome(export, "error", "resource_limit")


# Package headers.

def full_header(p, body=True):
    """A package that fills every header table its version has."""
    p.soft_paths = [("/Game/Items/Sword", "Sword", ""), ("/Game/Maps/World", "World", "Level.Door"),
                    ("None", "None", "")]
    p.soft_references = ["/Game/Items/Sword", "/Game/Maps/World"]
    p.gatherable = [gatherable(p, "Fixture", "Hello", [("Key", "/Game/A.A:Text", 0, 1)])]
    p.chunk_ids, p.extra_packages = [4, -1, 9], ["/Game/Cook/First", "/Game/Cook/Second"]
    p.generations = [(1, 2), (3, 4)]
    if p.engine.ue4 >= 507:
        p.preload = (1, -1, 0)
    if p.engine.ue5 >= 1014:
        p.metadata = metadata(p, [(0, [("Comment", "Sharp")]), (1, [])], [("Author", "Nobody")])
    if body:
        p.thing(p.tag("Count", "IntProperty", i32(3)))
    p.export(THING, "Second", outer=1 if body else 0, number=7, flags=0x1, not_client=1,
             not_always=1, inherited=1, public_hash=1, is_asset=0, package_flags=5,
             depends=(1, -1))
    p.outcome(len(p.exports), "skipped")


def gatherable(p, namespace, source, sites, metadata_object=i32(0), site_metadata=i32(0, 0)):
    out = string(namespace) + string(source) + metadata_object + i32(len(sites))
    for key, description, editor_only, optional in sites:
        out += string(key) + string(description) + i32(editor_only, optional)
        out += (string("Say it softly") if p.has_notes else b"") + site_metadata
    return out


def metadata(p, objects, root):
    out = i32(len(objects), len(root))
    for index, values in objects:
        out += i32(index) + array([p.fname(name) + string(value) for name, value in values])
    return out + b"".join(p.fname(name) + string(value) for name, value in root)


@case("header/full")
def _(p):
    full_header(p)
    p.expect_header("summary", "[4,-1,9]")
    p.expect_header("gatherable_text", "Hello")
    p.expect_header("dependencies", "/Game/Items/Sword")
    if p.engine.ue5 >= 1014:
        p.expect_header("metadata", "Sharp", "Nobody")


UE4_GATES = (224, 320, 326, 336, 365, 384, 444, 459, 485, 486, 504, 507, 508, 510, 511, 514, 516,
             518,
             520, 521, 522)
for version in sorted({214} | {gate + step for gate in UE4_GATES for step in (-1, 0)}):
    @case(f"version/ue4_{version}", UE427.but("header", ue4=version, legacy=-7))
    def _(p):
        full_header(p, body=p.engine.ue4 == 522)

for version in range(1000, 1019):
    @case(f"version/ue5_{version}",
          UE50.but("header", ue5=version, legacy=-9 if version > 1015 else -8))
    def _(p):
        full_header(p)

for version in range(-9, -1):
    @case(f"version/legacy_{-version}", UE427.but("header", legacy=version))
    def _(p):
        full_header(p)
        if p.engine.legacy == -2:
            p.custom_section = i32(2) + u32(7) + i32(1) + u32(8) + i32(2)


for name, legacy, custom, kind in (
    ("duplicate", -7, i32(2) + (guid(1) + i32(1)) * 2, "malformed_data"),
    ("duplicate_named", -5,
     i32(2) + guid(1) + i32(1) + string("A") + guid(1) + i32(2) + string("B"),
     "malformed_data"),
    ("duplicate_tag", -2, i32(2) + u32(7) + i32(1) + u32(7) + i32(2), "malformed_data"),
    ("negative_count", -7, i32(-1), "malformed_data"),
    ("huge_count", -7, i32(1000001), "malformed_data"),
    ("none", -7, i32(0), None),
):
    @case(f"summary/custom_versions_{name}", UE427.but("header", legacy=legacy))
    def _(p, custom=custom, kind=kind):
        p.custom_section = custom
        if kind:
            p.fails(kind)


@case("version/properties_before_522", UE427.but("header", ue4=521))
def _(p):
    p.outcome(p.thing(), "error", "unsupported_version")


@case("header/editor_only_filtered")
def _(p):
    p.flags = 0x80000000
    full_header(p)


@case("header/exports_past_end")
def _(p):
    # A failed seek reports where the cursor was: behind the last import.
    p.add_import(CORE, "Class", 0, "Thing")
    p.set["Exports.Offset"] = 10**6
    p.fails("malformed_data")


@case("header/no_exports")
def _(p):
    p.import_(THING)


@case("header/no_imports")
def _(p):
    p.export(0, "Classless", b"data")
    p.outcome(1, "skipped")


@case("header/nothing")
def _(p):
    pass


@case("header/no_generations")
def _(p):
    p.generations = []
    p.thing()


@case("header/cell_tables", *UE5)
def _(p):
    p.cell_exports, p.cell_imports = 2, 3
    p.thing()


@case("header/import_type_hierarchies", *SOURCE_LAYOUTS)
def _(p):
    p.import_types = 2
    p.thing()


@case("header/payload_and_data_resources", *UE5)
def _(p):
    p.payloads, p.data_resources = 40, 44
    p.thing()


@case("header/other_offsets")
def _(p):
    p.set.update({"SearchableNamesOffset": 100, "ThumbnailTableOffset": 104,
                  "WorldTileInfoOffset": 108, "CompressionFlags": 3})
    p.thing()


@case("header/preload_empty")
def _(p):
    p.preload = ()
    p.thing()


@case("header/names")
def _(p):
    for text in ("", "caf\u00e9 \U0001F600", "Name_12", "a b"):
        p.intern(text)
    p.names.append("None")
    p.name_bytes[p.intern("Latin")] = i32(6) + b"Lat\xefn\0"
    p.name_bytes[p.intern("OnlyNull")] = i32(1) + b"\0"
    p.name_bytes[p.intern("WideNull")] = i32(-1) + b"\0\0"
    p.name_bytes[p.intern("Inner")] = i32(4) + b"a\0b\0"
    p.name_bytes[p.intern("WideAscii")] = wide("plain")
    p.thing()
    p.expect_header("names", "Lat\\u00efn", "caf\\u00e9 \\ud83d\\ude00", "a\\u0000b")


@case("header/number_suffixes")
def _(p):
    p.export(0, "Thing", number=2**31 - 1)
    p.export(0, "Thing", number=1)
    p.expect_header("exports", "Thing_2147483646", "Thing_0")
    p.outcome(1, "skipped")
    p.outcome(2, "skipped")


@case("header/object_paths")
def _(p):
    p.add_import(CORE, "Package", 0, "NoSlash")
    p.add_import(CORE, "Package", 0, "None")
    p.add_import(CORE, "Object", -2, "UnderNone")
    p.add_import("None", "None", 0, "/Game/Other", 1)
    p.add_import(CORE, "Object", -4, "Deep", number=3)
    p.add_import(CORE, "Object", 0, "Loose", package="/Game/Own")
    p.add_import(CORE, "Object", 1, "UnderExport")
    p.export(0, "Outer")
    p.export(0, "Inner", outer=1)
    p.export(0, "InImport", outer=-4)
    p.expect_header("imports", "/Game/Other.Deep_2")
    for index in (1, 2, 3):
        p.outcome(index, "skipped")


@case("header/export_class_is_export")
def _(p):
    p.export(THING, "Class")
    p.outcome(1, "skipped")
    p.export(1, "Object", p.root() + i32(0))


@case("header/shared_and_overlapping_bodies")
def _(p):
    p.thing(p.tag("Count", "IntProperty", i32(3)))
    p.export(THING, "Same", b"")
    size = len(p.exports[0]["body"])

    def same(data):
        p.set["Exports[1].SerialSize"], p.set["Exports[1].SerialOffset"] = size, p.offsets[0]
        table = p.export_table(p.offsets)
        data[p.sections["Exports"]:p.sections["Exports"] + len(table)] = table
    p.patches.append(same)


@case("header/trailing_bytes")
def _(p):
    p.thing()
    p.trailer = b"after the end"


def deep_outers(count):
    def make(p, imports=False):
        for index in range(count):
            if imports:
                p.add_import(CORE, "Object", -(index + 2) if index + 1 < count else 0, f"I{index}")
            else:
                p.export(0, f"E{index}", outer=index + 2 if index + 1 < count else 0)
                p.outcome(index + 1, "skipped")
        if count > 65:
            p.fails("malformed_data")
    return make


for count in (64, 65, 66, 67, 200):
    @case(f"header/export_outers_{count}", UE58)
    def _(p, count=count):
        deep_outers(count)(p)

    @case(f"header/import_outers_{count}", UE58)
    def _(p, count=count):
        deep_outers(count)(p, True)


# A single wrong value in an otherwise full header. Pairs of them show which check comes first.

BROKEN_FIELDS = {
    "tag_swapped": ("unsupported_capability", {"Tag": 0xC1832A9E}),
    "tag_other": ("unsupported_format", {"Tag": 0x12345678}),
    "legacy_ue3": ("unsupported_format", {"Legacy": 0}),
    "legacy_positive": ("unsupported_format", {"Legacy": 864}),
    "legacy_future": ("unsupported_version", {"Legacy": -10}),
    "legacy_too_old": ("unsupported_version", {"Legacy": -1}),
    "unversioned": ("unsupported_capability", {"UE4": 0, "UE5": 0}),
    "licensee_only": ("unsupported_version", {"UE4": 0, "UE5": 0, "Licensee": 5}),
    "ue4_too_old": ("unsupported_version", {"UE4": 213}),
    "ue4_too_new": ("unsupported_version", {"UE4": 523}),
    "header_size_zero": ("malformed_data", {"TotalHeaderSize": 0}),
    "header_size_negative": ("malformed_data", {"TotalHeaderSize": -1}),
    "header_size_past_end": ("malformed_data", {"TotalHeaderSize": 2**31 - 1}),
    "cooked": ("unsupported_capability", {"PackageFlags": 0x200}),
    "unversioned_properties": ("unsupported_capability", {"PackageFlags": 0x2000}),
    "names_count_negative": ("malformed_data", {"Names.Count": -1}),
    "names_count_limit": ("malformed_data", {"Names.Count": 1000001}),
    "names_count_past_end": ("malformed_data", {"Names.Count": 1000000}),
    "names_offset_negative": ("malformed_data", {"Names.Offset": -1}),
    "names_offset_past_end": ("malformed_data", {"Names.Offset": 2**31 - 1}),
    "exports_count_negative": ("malformed_data", {"Exports.Count": -1}),
    "exports_count_limit": ("malformed_data", {"Exports.Count": 1000001}),
    "exports_count_past_end": ("malformed_data", {"Exports.Count": 5000}),
    "exports_offset_past_end": ("malformed_data", {"Exports.Offset": 2**31 - 1}),
    "imports_count_negative": ("malformed_data", {"Imports.Count": -1}),
    "imports_count_limit": ("malformed_data", {"Imports.Count": 1000001}),
    "imports_count_past_end": ("malformed_data", {"Imports.Count": 5000}),
    "imports_offset_past_end": ("malformed_data", {"Imports.Offset": 2**31 - 1}),
    "gatherable_offset_past_end": ("malformed_data", {"GatherableText.Offset": 2**31 - 1}),
    "depends_offset_negative": ("malformed_data", {"DependsOffset": -1}),
    "soft_references_offset_past_end": (
        "malformed_data", {"SoftPackageReferences.Offset": 2**31 - 1}),
    "thumbnail_offset_negative": ("malformed_data", {"ThumbnailTableOffset": -1}),
    "searchable_names_offset_negative": ("malformed_data", {"SearchableNamesOffset": -1}),
    "generation_count_negative": ("malformed_data", {"Generations.Count": -1}),
    "compressed_chunk_count_negative": ("malformed_data", {"CompressedChunks.Count": -1}),
    "registry_offset_negative": ("malformed_data", {"AssetRegistryDataOffset": -1}),
    "bulk_offset_negative": ("malformed_data", {"BulkDataStartOffset": -1}),
    "world_tile_offset_negative": ("malformed_data", {"WorldTileInfoOffset": -1}),
    "chunk_id_count_negative": ("malformed_data", {"ChunkIds.Count": -1}),
    "preload_count_below_none": ("malformed_data", {"Preload.Count": -2}),
    "preload_offset_past_end": ("malformed_data", {"Preload.Offset": 2**31 - 1}),
    "preload_offset_and_count": ("malformed_data", {"Preload.Offset": -1, "Preload.Count": -2}),
    "export_forced": ("malformed_data", {"Exports[0].Forced": 2}),
    "export_not_for_client": ("malformed_data", {"Exports[0].NotForClient": 2}),
    "export_not_for_server": ("malformed_data", {"Exports[0].NotForServer": 2}),
    "export_not_always_loaded": ("malformed_data", {"Exports[0].NotAlwaysLoaded": 2}),
    "export_is_asset": ("malformed_data", {"Exports[0].IsAsset": 2}),
    "export_size_negative": ("malformed_data", {"Exports[0].SerialSize": -1}),
    "export_offset_negative": ("malformed_data", {"Exports[1].SerialOffset": -1}),
    "export_size_past_end": ("malformed_data", {"Exports[0].SerialSize": 2**40}),
    "export_offset_past_end": ("malformed_data", {"Exports[1].SerialOffset": 2**40}),
    "export_end_overflows_i64": (
        "malformed_data",
        {"Exports[0].SerialSize": 2**63 - 1, "Exports[0].SerialOffset": 2**63 - 1}),
    "export_name_index": ("malformed_data", {"Exports[0].Name": i32(9999, 0)}),
    "export_name_index_negative": ("malformed_data", {"Exports[0].Name": i32(-1, 0)}),
    "export_name_number_negative": ("malformed_data", {"Exports[0].Name": i32(0, -1)}),
    "export_class_past_imports": ("malformed_data", {"Exports[0].Class": -9999}),
    "export_class_past_exports": ("malformed_data", {"Exports[0].Class": 9999}),
    "export_class_minimum": ("malformed_data", {"Exports[0].Class": -2**31}),
    "export_outer_past_exports": ("malformed_data", {"Exports[0].Outer": 9999}),
    "export_outer_past_imports": ("malformed_data", {"Exports[0].Outer": -9999}),
    "export_outer_cycle": ("malformed_data", {"Exports[0].Outer": 2}),
    "export_outer_itself": ("malformed_data", {"Exports[1].Outer": 2}),
    "order_tag_then_legacy": ("unsupported_format", {"Tag": 1, "Legacy": -10}),
    "order_legacy_then_version": ("unsupported_format", {"Legacy": 1, "UE4": 9999}),
    "order_old_then_new": ("unsupported_version", {"UE4": 1, "UE5": 9999}),
    "order_version_then_flags": ("unsupported_version", {"UE4": 523, "PackageFlags": 0x200}),
    "order_flags_then_names": (
        "unsupported_capability", {"PackageFlags": 0x2200, "Names.Count": -1}),
    "order_names_then_exports": ("malformed_data", {"Names.Count": -1, "Exports.Count": -1}),
    "order_header_size_then_tables": (
        "malformed_data", {"TotalHeaderSize": 0, "Names.Offset": 2**31 - 1}),
    "order_exports_then_imports_location": (
        "malformed_data", {"Exports.Offset": 2**31 - 1, "Imports.Offset": 2**31 - 1}),
    "order_imports_then_exports_rows": (
        "malformed_data", {"Imports.Count": 5000, "Exports[0].Forced": 2}),
    "order_export_size_then_offset": (
        "malformed_data", {"Exports[0].SerialSize": -1, "Exports[0].SerialOffset": -2}),
    "order_export_name_then_bool": (
        "malformed_data", {"Exports[0].Name": i32(9999, 0), "Exports[0].Forced": 7}),
    "order_export_bool_then_span": (
        "malformed_data", {"Exports[0].IsAsset": 7, "Exports[0].SerialSize": 2**40}),
    "order_second_row_after_first": (
        "malformed_data", {"Exports[0].SerialSize": 2**40, "Exports[1].Forced": 7}),
    "order_outer_then_class": (
        "malformed_data", {"Exports[0].Outer": 9999, "Exports[0].Class": 8888}),
    "order_chunk_ids_then_preload": (
        "malformed_data", {"ChunkIds.Count": -1, "Preload.Count": -2}),
}
UE5_BROKEN_FIELDS = {
    "soft_paths_offset_past_end": ("malformed_data", {"SoftObjectPaths.Offset": 2**31 - 1}),
    "soft_paths_count_past_end": ("malformed_data", {"SoftObjectPaths.Count": 5000}),
    "soft_paths_count_limit": ("malformed_data", {"SoftObjectPaths.Count": 1000001}),
    "ue5_too_new": ("unsupported_version", {"UE5": 1019}),
    "ue5_below_range": ("unsupported_version", {"UE5": 999}),
    "ue5_negative": ("unsupported_version", {"UE5": -1}),
    "metadata_offset_negative": ("malformed_data", {"MetaDataOffset": -1}),
    "referenced_names_negative": (
        "malformed_data", {"NamesReferencedFromExportDataCount": -1}),
    "payload_offset_below_none": ("malformed_data", {"PayloadTocOffset": -2}),
    "data_resource_offset_below_none": ("malformed_data", {"DataResourceOffset": -2}),
    "cell_exports_past_end": (
        "malformed_data", {"CellExports.Count": 1, "CellExports.Offset": 2**31 - 1}),
    "cell_imports_past_end": (
        "malformed_data", {"CellImports.Count": 1, "CellImports.Offset": 2**31 - 1}),
    "export_inherited": ("malformed_data", {"Exports[0].Inherited": 2}),
    "export_public_hash": ("malformed_data", {"Exports[0].PublicHash": 2}),
    "export_script_start_negative": ("malformed_data", {"Exports[0].ScriptStart": -1}),
    "export_script_end_negative": ("malformed_data", {"Exports[0].ScriptEnd": -1}),
}


def broken_fields(table, *engines):
    for name, (kind, changes) in table.items():
        @case(f"broken/{name}", *engines)
        def _(p, kind=kind, changes=changes):
            full_header(p)
            p.set = {key: value for key, value in changes.items() if key != "UE5" or p.engine.ue5}
            p.fails(kind)


broken_fields(BROKEN_FIELDS, UE427, UE58)
broken_fields(UE5_BROKEN_FIELDS, UE56, UE58)
broken_fields({"import_types_past_end": (
    "malformed_data",
    {"ImportTypeHierarchies.Count": 1, "ImportTypeHierarchies.Offset": 2**31 - 1}),
}, *SOURCE_LAYOUTS)


@case("broken/generation_negative")
def _(p):
    p.generations = [(1, -1), (-1, 1)]
    p.fails("malformed_data")


for name, value in {"one": 1, "negative": -1}.items():
    @case(f"broken/texture_allocations_{name}", UE427.but("header", legacy=-6))
    def _(p, value=value):
        p.set["NumTextureAllocations"] = value
        p.fails("unsupported_capability" if value > 0 else "malformed_data")


@case("broken/compressed_chunk")
def _(p):
    # The package source that follows is read as the start of the one chunk.
    p.extra_packages = ["/Game/Padding"]
    p.set["CompressedChunks.Count"] = 1
    p.fails("unsupported_capability")


for name, data in {
    "no_terminator": i32(3) + b"abc", "wide_no_terminator": i32(-2) + b"a\0b\0",
    "lone_surrogate": i32(-2) + b"\0\xd8\0\0", "swapped_surrogates": i32(-3) + b"\0\xdc\0\xd8\0\0",
    "minimum_length": i32(-2**31), "length_limit": i32(2**24 + 1), "length_past_end": i32(2**24),
    "wide_length_past_end": i32(-2**24), "wide_length_limit": i32(-2**24 - 1),
}.items():
    @case(f"broken/name_{name}", UE427, UE58)
    def _(p, data=data):
        p.name_bytes[p.intern("Broken")] = data
        p.fails("malformed_data")


IMPORT_FIELDS = {"class_package": 0, "class_name": 1, "object_name": 3, "package_name": 5}
for name, field in IMPORT_FIELDS.items():
    @case(f"broken/import_{name}", UE427, UE58)
    def _(p, field=field):
        row = [p.fname("None"), p.fname("None"), 0, p.fname("None"), 0, p.fname("None")]
        row[field] = i32(9999, 0)
        p.imports.append(tuple(row))
        p.fails("malformed_data")


for name, outer in {"itself": -1, "past_imports": -99, "past_exports": 99}.items():
    @case(f"broken/import_outer_{name}")
    def _(p, outer=outer):
        p.add_import(CORE, "Object", outer, "Thing")
        p.fails("malformed_data")


@case("broken/import_optional", *UE5)
def _(p):
    p.add_import(CORE, "Object", 0, "Thing", 2)
    p.fails("malformed_data")


@case("broken/import_outer_cycle_through_export")
def _(p):
    p.add_import(CORE, "Object", 1, "Import")
    p.export(0, "Export", outer=-1)
    p.fails("malformed_data")


@case("broken/import_and_export_cycles")
def _(p):
    p.add_import(CORE, "Object", -1, "Import")
    p.export(0, "Export", outer=1)
    p.fails("malformed_data")


for size in (0, 3, 4, 20, 100, 300):
    @case(f"broken/cut_at_{size}", UE427, UE58)
    def _(p, size=size):
        full_header(p)
        p.cut = size
        p.fails("malformed_data")


# Soft object paths.

@case("soft_paths/table", *UE5)
def _(p):
    p.soft_paths = [
        ("/Game/A", "A", ""), ("/Game/A", "None", "Sub"), ("None", "A", "Sub"),
         ("Relative", "A", ""),
        ("/Game/With space", "A", ""), ("/Game/A", "A", "caf\u00e9"),
         ("/Game/A-b_c", "A", "x.y:z/w")]
    p.thing()
    p.expect_header("soft_object_paths", '"/Game/A.A"', '"/Game/A:Sub"', '"/Game/A-b_c.A:x.y:z/w"')


@case("soft_paths/bad_name_is_empty", *UE5)
def _(p):
    p.soft_paths = [("/Game/A", "A", "")]
    p.thing()
    p.patches.append(lambda data: data.__setitem__(
        slice(p.sections["SoftObjectPaths"], p.sections["SoftObjectPaths"] + 4), i32(9999)))


for name, data in {"no_terminator": i32(2) + b"ab", "minimum_length": i32(-2**31),
                   "lone_surrogate": i32(-2) + b"\0\xd8\0\0",
                    "wide_nulls": i32(-2) + bytes(4)}.items():
    @case(f"soft_paths/subpath_{name}", UE56, UE58)
    def _(p, data=data):
        p.soft_paths = [("/Game/A", "A", "abcdefg")]
        at = 16

        def patch(out):
            start = p.sections["SoftObjectPaths"] + at
            out[start:start + len(data)] = data
        p.patches.append(patch)
        if data[:4] == i32(-2**31) or b"\xd8" in data:
            p.fails("malformed_data")


# Package metadata.

METADATA = {
    "empty": lambda p: metadata(p, [], []),
    "root_only": lambda p: metadata(p, [], [("A", ""), ("B", "\u4fdd\u5b58")]),
    "object_only": lambda p: metadata(p, [(1, [("A", "1"), ("B", "2")])], []),
    "numbered_names_differ": lambda p: i32(0, 2) + p.fname("A", 1) + string("x") + p.fname("A", 2)
    + string("y"),
}
BROKEN_METADATA = {
    "objects_negative": lambda p: i32(-1, 0), "root_negative": lambda p: i32(0, -1),
    "objects_past_end": lambda p: i32(900, 0), "root_past_end": lambda p: i32(0, 900),
    "objects_limit": lambda p: i32(1000001, 0),
    "path_index_negative": lambda p: metadata(p, [(-1, [])], []),
    "path_index_past_end": lambda p: metadata(p, [(9, [])], []),
    "count_negative": lambda p: i32(1, 0, 0, -1), "count_past_end": lambda p: i32(1, 0, 0, 900),
    "duplicate_key": lambda p: metadata(p, [(0, [("A", ""), ("A", "")])], []),
    "duplicate_object": lambda p: metadata(p, [(0, []), (0, [])], []),
    "duplicate_root": lambda p: metadata(p, [], [("A", ""), ("A", "")]),
    "bad_name": lambda p: i32(1, 0, 0, 1, 9999, 0) + string("x"),
    "bad_root_name": lambda p: i32(0, 1, 9999, 0) + string("x"),
    "order_index_then_count": lambda p: i32(1, 0, 9, -1),
}
for table, kind in ((METADATA, None), (BROKEN_METADATA, "malformed_data")):
    for name, make in table.items():
        @case(f"metadata/{name}", UE56, UE58)
        def _(p, make=make, kind=kind):
            p.soft_paths = [("/Game/A", "A", ""), ("/Game/B", "B", "")]
            p.metadata = make(p)
            if kind:
                p.header("metadata", kind)


@case("metadata/offset_past_end", UE56, UE58)
def _(p):
    p.metadata = metadata(p, [], [])
    p.set["MetaDataOffset"] = 2**31 - 1
    p.header("metadata", "malformed_data")


# Dependencies.

def dependency_imports(p, own="/Game/Fixture/Package"):
    p.name = own
    for path in ("/Game/Items/Sword.Sword", "/Game/items/sword.Blade", "/Script/Engine.Actor",
                 "/Script/Fixture.Thing", "/Game/Fixture/Package.Own",
                  "/Script/coreuobject.Object"):
        p.import_(path)
    p.add_import(CORE, "Object", 0, "Loose", package="/Game/Own", number=2)
    p.add_import(CORE, "Object", 0, "None")
    p.add_import(CORE, "Object", 1, "UnderExport")
    p.export(0, "Export")
    p.outcome(1, "skipped")
    p.soft_references = ["/Game/Items/Sword", "/Game/Soft/B", "/Game/Soft/a", "/Game/Soft/B"]


@case("dependencies/flags")
def _(p):
    dependency_imports(p)
    p.registry = lambda at: registry(p, at, [n % 2 for n in range(len(p.imports))], [1, 0, 1, 1],
                                     [("/Game/Built/C", 3), ("/Game/Soft/B", 0)])
    p.intern("/Game/Built/C")
    p.expect_header("dependencies", "/Game/Soft/a")


@case("dependencies/no_registry")
def _(p):
    dependency_imports(p)
    p.set["AssetRegistryDataOffset"] = 0


@case("dependencies/registry_without_flags")
def _(p):
    dependency_imports(p)
    p.registry = lambda at: i64(-1) + i32(0)


@case("dependencies/external_actor")
def _(p):
    dependency_imports(p, "/Game/__ExternalActors__/Maps/World/A/BC/ABCDEF")
    p.import_("/Game/Maps/World.World")
    p.soft_references.append("/Game/maps/world")
    p.registry = lambda at: registry(p, at, [1] * len(p.imports), [1] * 5,
                                     [("/Game/Maps/World", 0), ("/Game/Maps/WorldTwo", 0)])
    p.intern("/Game/Maps/WorldTwo")


@case("dependencies/external_actor_at_root")
def _(p):
    dependency_imports(p, "/Game/__ExternalActors__")


@case("dependencies/old_string_references", UE427.but("header", ue4=513))
def _(p):
    dependency_imports(p)
    p.soft_references = ["/Game/A.A", "/Game/\u00e9.B", "NoDot", ""]


BROKEN_REGISTRIES = {
    "negative_offset": lambda p, at: i64(-2),
    "offset_past_end": lambda p, at: i64(2**62),
    "import_bits_negative": lambda p, at: i64(at + 8) + i32(-1),
    "import_bits_past_end": lambda p, at: i64(at + 8) + i32(1000000),
    "import_bits_limit": lambda p, at: i64(at + 8) + i32(1000001),
    "too_few_imports": lambda p, at: registry(p, at, [1]),
    "too_many_references": lambda p, at: registry(p, at, None, [1] * 33),
}
for name, make in BROKEN_REGISTRIES.items():
    @case(f"dependencies/broken_{name}")
    def _(p, make=make):
        dependency_imports(p)
        p.registry = lambda at: make(p, at)
        p.header("dependencies", "malformed_data")


for name, extra in {"count": i32(-1), "count_past_end": i32(9000), "name": i32(1, 9999, 0, 0),
                    "cut": i32(1, 0)}.items():
    @case(f"dependencies/broken_build_{name}", *UE5)
    def _(p, extra=extra):
        p.registry = lambda at: i64(at + 8) + bits([]) + bits([]) + extra
        p.header("dependencies", "malformed_data")
        p.set["Names.Count"] = 1


@case("dependencies/broken_order_name_before_count_mismatch", *UE5)
def _(p):
    dependency_imports(p)
    p.registry = lambda at: i64(at + 8) + bits([1]) + bits([]) + i32(1, 9999, 0, 0)
    p.header("dependencies", "malformed_data")


@case("dependencies/broken_soft_reference_name")
def _(p):
    p.soft_references = ["/Game/A"]
    p.patches.append(lambda data: data.__setitem__(
        slice(p.sections["SoftPackageReferences"], p.sections["SoftPackageReferences"] + 4),
        i32(9999)))
    p.header("dependencies", "malformed_data")


@case("dependencies/broken_soft_reference_count")
def _(p):
    p.soft_references = ["/Game/A"]
    p.set["SoftPackageReferences.Count"] = 1000001
    p.header("dependencies", "malformed_data")


# Gatherable text.

def text_metadata(*values):
    return i32(len(values)) + b"".join(string(key) + value for key, value in values)


def metadata_nesting(depth):
    value = i32(0)
    for _ in range(depth):
        value = text_metadata(("Inner", i32(4) + value))
    return value


def array_nesting(depth):
    value = i32(2) + string("end")
    for _ in range(depth):
        value = i32(3, 1) + value
    return text_metadata(("Inner", value))


@case("gatherable/sites")
def _(p):
    p.gatherable = [
        gatherable(p, "", "", []),
        gatherable(p, "Name [0123]", "caf\u00e9", [("A", "/Game/A.A:B", 1, 0), ("", "", 0, 1)]),
        gatherable(p, "N", "Meta", [("K", "S", 0, 0)], text_metadata(
            ("Flag", i32(1, 1)), ("Off", i32(1, 0)), ("Text", i32(2) + string("x")),
            ("List", i32(3, 2) + i32(1, 1) + i32(2) + string("")), ("Object", i32(4, 0))),
            text_metadata(("Flag", i32(1, 1))) + text_metadata())]
    p.expect_header("gatherable_text", "Name [0123]", "caf\\u00e9")


for name, make in {
    "bool": lambda: text_metadata(("A", i32(1, 2))),
    "type_zero": lambda: text_metadata(("A", i32(0))),
    "type_five": lambda: text_metadata(("A", i32(5))),
    "count_negative": lambda: i32(-1), "count_past_end": lambda: i32(90000),
    "array_negative": lambda: text_metadata(("A", i32(3, -1))),
}.items():
    @case(f"gatherable/broken_{name}")
    def _(p, make=make):
        p.gatherable = [gatherable(p, "N", "S", [], make())]
        p.header("gatherable_text", "malformed_data")


for name, sites in {"editor_only": (2, 0), "optional": (0, 2), "both": (3, 4)}.items():
    @case(f"gatherable/broken_site_{name}")
    def _(p, sites=sites):
        p.gatherable = [gatherable(p, "N", "S", [("K", "S", *sites)])]
        p.header("gatherable_text", "malformed_data")


@case("gatherable/broken_count_limit")
def _(p):
    p.gatherable = [gatherable(p, "N", "S", [])]
    p.set["GatherableText.Count"] = 1000001
    p.header("gatherable_text", "malformed_data")


@case("gatherable/broken_site_count")
def _(p):
    p.gatherable = [string("N") + string("S") + i32(0, 5000)]
    p.header("gatherable_text", "malformed_data")


for name, nest in (("objects", metadata_nesting), ("arrays", array_nesting)):
    for depth in range(30, 35):
        @case(f"gatherable/nested_{name}_{depth}", UE427, UE58)
        def _(p, nest=nest, depth=depth):
            p.gatherable = [gatherable(p, "N", "S", [], nest(depth))]
            if depth > 32:
                p.header("gatherable_text", "resource_limit")


# Property values. Each entry gives the type, the bytes and what the dump must hold.

def real(p, *values):
    """Vector components: doubles since package version 1004, floats before."""
    return f64(*values) if p.engine.ue5 >= 1004 else f32(*values)


def soft_path(p, package, asset, sub=""):
    if p.engine.ue5 >= 1008:
        p.soft_paths.append((package, asset, sub))
        return i32(len(p.soft_paths) - 1)
    if p.engine.ue5 >= 1007:
        return p.fname(package) + p.fname(asset) + string(sub)
    return p.fname(f"{package}.{asset}") + string(sub)


SCALARS = {
    "int8": ("Int8Property", lambda p: pack("b", -128), '["int",-128]'),
    "int16": ("Int16Property", lambda p: pack("h", -32768), '["int",-32768]'),
    "int32": ("IntProperty", lambda p: i32(-2**31), '["int",-2147483648]'),
    "int64": ("Int64Property", lambda p: i64(-2**63), '["int",-9223372036854775808]'),
    "uint16": ("UInt16Property", lambda p: pack("H", 65535), '["uint",65535]'),
    "uint32": ("UInt32Property", lambda p: u32(2**32 - 1), '["uint",4294967295]'),
    "uint64": ("UInt64Property", lambda p: u64(2**64 - 1), '["uint",18446744073709551615]'),
    "byte": ("ByteProperty", lambda p: u8(255), '["uint",255]'),
    "byte_enum": ("ByteProperty(EKind(/Script/Fixture))", lambda p: p.fname("EKind::A"),
                  lambda p: ["enum", p.ref("EKind::A")]),
    "enum": ("EnumProperty(EKind(/Script/Fixture),ByteProperty)", lambda p: p.fname("EKind::B"),
             lambda p: ["enum", p.ref("EKind::B")]),
    "float": ("FloatProperty", lambda p: u32(0x7FA00001), '["float","7fa00001"]'),
    "float_negative_zero": ("FloatProperty", lambda p: f32(-0.0), '["float","80000000"]'),
    "double": ("DoubleProperty", lambda p: u64(0x7FF0000000000001),
               '["double","7ff0000000000001"]'),
    "name": ("NameProperty", lambda p: p.fname("Tagged", 3),
             lambda p: ["name", p.ref("Tagged", 3)]),
    "string": ("StrProperty", lambda p: string("plain"), '["string","plain"]'),
    "string_empty": ("StrProperty", lambda p: string(""), '["string",""]'),
    "string_wide": ("StrProperty", lambda p: string("\u4fdd\u5b58\U0001F600"),
                    '["string","\\u4fdd\\u5b58\\ud83d\\ude00"]'),
    "string_controls": ("StrProperty", lambda p: string("\"\\\t\n\r\x01\x7f/"), '["string","'),
    "string_latin": ("StrProperty", lambda p: i32(3) + b"\xe9\xff\0",
                     '["string","\\u00e9\\u00ff"]'),
    "object": ("ObjectProperty", lambda p: i32(p.import_(THING)), '["object_ref",["import",'),
    "object_null": ("ObjectProperty", lambda p: i32(0), '["object_ref",["null"]]'),
    "object_export": ("ObjectProperty", lambda p: i32(1), '["object_ref",["export",0]]'),
    "class": ("ClassProperty", lambda p: i32(p.import_(THING)), '["object_ref",["import",'),
    "weak_object": ("WeakObjectProperty", lambda p: i32(1), '["object_ref",["export",0]]'),
    "interface": ("InterfaceProperty", lambda p: i32(1), '["object_ref",["export",0]]'),
    "lazy_object": ("LazyObjectProperty", lambda p: guid(0x11), "[17,18,19,20]"),
    "soft_object": ("SoftObjectProperty", lambda p: soft_path(p, "/Game/A", "A", "Sub"),
                    '["soft_object_path","/Game/A.A:Sub"]'),
    "soft_class": ("SoftClassProperty", lambda p: soft_path(p, "/Game/A", "A_C"),
                   '["soft_object_path","/Game/A.A_C"]'),
    "text": ("TextProperty", lambda p: p.text("Hi", "N", "K", "Note"), '["base","N","K",'),
    "text_none": ("TextProperty", lambda p: p.text_none(), '["text",["",["none"]]]'),
    "text_invariant": ("TextProperty", lambda p: p.text_none("fixed"),
                       '["text",["fixed",["none"]]]'),
    "text_table": ("TextProperty", lambda p: p.text_table("/Game/T.T", "Key"),
                   '["string_table_entry","/Game/T.T","Key"]'),
}


# Enum names in legacy sets and maps, whose tags do not say that the byte is an enum.
NOT_IN_CONTAINERS = {"byte_enum"}


def wanted(p, value):
    p.expect(value(p) if callable(value) else value)


for name, (kind, make, value) in SCALARS.items():
    @case(f"value/{name}")
    def _(p, kind=kind, make=make, value=value):
        p.thing(p.tag("Value", kind, make(p)))
        wanted(p, value)

    @case(f"array/{name}")
    def _(p, kind=kind, make=make, value=value):
        p.thing(p.tag("Empty", f"ArrayProperty({kind})", i32(0)),
                p.tag("Value", f"ArrayProperty({kind})", array([make(p), make(p)])))
        wanted(p, value)

    if not kind.startswith("Interface"):
        @case(f"set/{name}", *(UE5 if name in NOT_IN_CONTAINERS else ALL))
        def _(p, kind=kind, make=make, value=value):
            p.thing(p.tag("Value", f"SetProperty({kind})", array([make(p)]) + array([make(p)])))
            wanted(p, value)

        @case(f"map/{name}", *(UE5 if name in NOT_IN_CONTAINERS else ALL))
        def _(p, kind=kind, make=make, value=value):
            entry = p.fname("Key") + make(p)
            p.thing(p.tag("Value", f"MapProperty(NameProperty,{kind})", i32(0) + array([entry])),
                    p.tag("Removed", f"MapProperty({kind},IntProperty)",
                          array([make(p)]) + array([make(p) + i32(7)])))
            wanted(p, value)


@case("value/bool")
def _(p):
    p.thing(p.tag("Yes", "BoolProperty", true=True), p.tag("No", "BoolProperty"))
    p.expect('["bool",true]', '["bool",false]')


@case("value/bool_containers")
def _(p):
    p.thing(p.tag("A", "ArrayProperty(BoolProperty)", i32(3) + u8(0, 1, 1)),
            p.tag("S", "SetProperty(BoolProperty)", i32(0, 1) + u8(1)),
            p.tag("M", "MapProperty(IntProperty,BoolProperty)", i32(0, 1, 5) + u8(1)))


@case("value/map_replaces_all")
def _(p):
    # UE 5.4 writes -1 for "every key was replaced" instead of a list of removed keys.
    p.thing(p.tag("M", "MapProperty(IntProperty,IntProperty)", i32(-1, 1, 5, 6)))


@case("value/soft_object_without_table", UE58)
def _(p):
    p.thing(p.tag("V", "SoftObjectProperty",
                  p.fname("/Game/A") + p.fname("A") + string("S")),
            p.tag("N", "SoftObjectProperty", p.fname("None") + p.fname("None") + string("")))
    p.expect('["soft_object_path","/Game/A.A:S"]', '["soft_object_path",""]')


@case("value/delegate", UE427, UE56, UE57)
def _(p):
    bound = i32(1) + p.fname("OnEvent")
    p.thing(p.tag("D", "DelegateProperty", bound), p.tag("N", "DelegateProperty",
                                                         i32(0) + p.fname("None")),
            p.tag("I", "MulticastInlineDelegateProperty", array([bound, bound])),
            p.tag("S", "MulticastSparseDelegateProperty", i32(0)),
            p.tag("M", "MulticastDelegateProperty", array([bound])))
    p.expect('"InvocationList"')


@case("value/delegate_payload_flag", UE57.but("delegates262", {"FortniteMain": 262}))
def _(p):
    p.thing(p.tag("D", "DelegateProperty", i32(1) + p.fname("OnEvent") + i32(0)))


@case("value/delegate_after_payload_suffix", UE58)
def _(p):
    p.thing(p.tag("D", "DelegateProperty", i32(1) + p.fname("OnEvent")))


for name, engine, payload in (
    ("payload_present", UE57.but("delegates262", {"FortniteMain": 262}),
     lambda p: i32(1) + p.fname("OnEvent") + i32(1)),
    ("payload_suffix", UE58, lambda p: i32(1) + p.fname("OnEvent[bHasPayload]")),
    ("bad_object", UE58, lambda p: i32(99) + p.fname("OnEvent")),
    ("bad_name", UE58, lambda p: i32(1, 9999, 0)),
):
    @case(f"undecoded/delegate_{name}", engine)
    def _(p, payload=payload):
        p.allow_raw = True
        p.thing(p.tag("D", "DelegateProperty", payload(p)),
                p.tag("M", "MulticastInlineDelegateProperty", i32(1) + payload(p)))
        p.expect('["raw",')


@case("value/field_path")
def _(p):
    p.thing(p.tag("F", "FieldPathProperty",
                  array([p.fname("Inner"), p.fname("Outer")]) + i32(p.import_(THING))),
            p.tag("E", "FieldPathProperty", i32(0, 0)))


@case("value/field_path_without_owner",
      UE427.but("early", {"FortniteMain": 32, "Release": 29}))
def _(p):
    p.allow_raw = True
    p.thing(p.tag("F", "FieldPathProperty", array([p.fname("Inner")]) + i32(0)),
            p.tag("G", "FieldPathProperty", array([p.fname("Inner")])))


for name, engine in (("main", UE427.but("main33", {"FortniteMain": 33, "Release": 29})),
                     ("release", UE427.but("release30", {"FortniteMain": 32, "Release": 30}))):
    @case(f"value/field_path_owner_since_{name}", engine)
    def _(p):
        p.thing(p.tag("F", "FieldPathProperty", array([p.fname("Inner")]) + i32(1)))


OPTIONALS = {
    "unset": ("IntProperty", lambda p: i32(0)), "int": ("IntProperty", lambda p: i32(1, 5)),
    "false": ("BoolProperty", lambda p: i32(1) + u8(0)),
    "true": ("BoolProperty", lambda p: i32(1) + u8(1)),
    "text": ("TextProperty", lambda p: i32(1) + p.text("Hi")),
    "text_format": ("TextProperty", lambda p: i32(1) + p.text_format(2, p.text("<{0}>"), [
        argument(4, p.text("in"))])),
    "struct": (struct_type("IntPoint"), lambda p: i32(1, 3, 4)),
    "nested": ("OptionalProperty(IntProperty)", lambda p: i32(1, 1, 5)),
    "array": ("ArrayProperty(IntProperty)", lambda p: i32(1, 2, 8, 9)),
}
for name, (kind, make) in OPTIONALS.items():
    @case(f"optional/{name}", *UE5)
    def _(p, kind=kind, make=make):
        p.thing(p.tag("Value", f"OptionalProperty({kind})", make(p)))
        p.expect('["IsSet",["bool",')

for name, kind, make in (("bad_flag", "IntProperty", lambda p: i32(2, 5)),
                         ("bad_bool", "BoolProperty", lambda p: i32(1) + u8(2)),
                         ("unknown_type", "VerseProperty", lambda p: i32(1, 5)),
                         ("cut", "IntProperty", lambda p: i32(1))):
    @case(f"undecoded/optional_{name}", *UE5)
    def _(p, kind=kind, make=make):
        p.allow_raw = True
        p.thing(p.tag("Value", f"OptionalProperty({kind})", make(p)))
        p.expect('["raw",')


@case("undecoded/optional_before_1012", UE50)
def _(p):
    p.allow_raw = True
    p.thing(p.tag("Value", "OptionalProperty(IntProperty)", i32(1, 5)))
    p.expect('["raw",')


# Structs.

STRUCTS = {
    "vector": ("Vector", CORE, lambda p: real(p, 1, -0.0, 3), '["vector",['),
    "rotator": ("Rotator", CORE, lambda p: real(p, 1, 2, 3), '["rotator",['),
    "vector2d": ("Vector2D", CORE, lambda p: real(p, 1, 2), '["double","4000000000000000"]'),
    "vector4": ("Vector4", CORE, lambda p: real(p, 1, 2, 3, 4), '"W"'),
    "quat": ("Quat", CORE, lambda p: real(p, 0, 0, 0, 1), '"W"'),
    "plane": ("Plane", CORE, lambda p: real(p, 0, 0, 0, 1), '"W"'),
    "box": ("Box", CORE, lambda p: real(p, 1, 2, 3, 4, 5, 6) + u8(1), '"IsValid",["uint",1]'),
    "box2d": ("Box2D", CORE, lambda p: real(p, 1, 2, 3, 4) + u8(0), '"bIsValid",["uint",0]'),
    "matrix": ("Matrix", CORE, lambda p: real(p, *range(16)), '"WPlane"'),
    "int_point": ("IntPoint", CORE, lambda p: i32(-3, 4), '["int_point",[-3,4]]'),
    "guid": ("Guid", CORE, lambda p: guid(0x21), '["guid",[33,34,35,36]]'),
    "color": ("Color", CORE, lambda p: u8(1, 2, 3, 4), '["color",[3,2,1,4]]'),
    "linear_color": ("LinearColor", CORE, lambda p: f32(0, 0.5, 1, 2), '["linear_color",['),
    "date_time": ("DateTime", CORE, lambda p: i64(637134336000000000),
                  '["date_time",637134336000000000]'),
    "frame_number": ("FrameNumber", CORE, lambda p: i32(-9), '["int",-9]'),
    "soft_object_path": ("SoftObjectPath", CORE, lambda p: soft_path(p, "/Game/A", "A"),
                         '["soft_object_path","/Game/A.A"]'),
    "soft_class_path": ("SoftClassPath", CORE, lambda p: soft_path(p, "/Game/A", "A_C"),
                        '["soft_object_path","/Game/A.A_C"]'),
    "slate_vector": ("DeprecateSlateVector2D", "/Script/SlateCore", lambda p: f32(1, 2),
                     '["float","40000000"]'),
    "per_platform_float": ("PerPlatformFloat", CORE, lambda p: i32(0) + f32(1) + array(
        [p.fname("Console") + f32(2)]), '"PerPlatform"'),
    "per_platform_int": ("PerPlatformInt", CORE, lambda p: i32(1, 7),
                         '"OverridesSerialized",["bool",false]'),
    "per_platform_bool": ("PerPlatformBool", CORE, lambda p: i32(0, 1, 1) + p.fname("Console")
                          + i32(0), '"PerPlatform"'),
    "material_expression": ("ExpressionInput", ENGINE, lambda p: material_input(p, b""),
                            '"MaskA"'),
    "material_scalar": ("ScalarMaterialInput", ENGINE,
                        lambda p: material_input(p, i32(1) + f32(0.5)),
                         '"UseConstant",["bool",true]'),
    "material_vector": ("VectorMaterialInput", ENGINE,
                        lambda p: material_input(p, i32(0) + f32(1, 2, 3)), '"UseConstant"'),
    "material_vector2": ("Vector2MaterialInput", ENGINE,
                         lambda p: material_input(p, i32(0) + f32(1, 2)), '"UseConstant"'),
    "material_shading_model": ("ShadingModelMaterialInput", ENGINE,
                               lambda p: material_input(p, i32(0, 5)), '["uint",5]'),
    "material_color": ("ColorMaterialInput", ENGINE, lambda p: material_input(
        p, i32(1) + (f32(1, 2, 3, 4) if p.engine.ue5 else u8(1, 2, 3, 4))), "color"),
    "material_attributes": ("MaterialAttributesInput", ENGINE, lambda p: material_input(p, b""),
                            '"MaskA"'),
    "sampling": ("SkeletalMeshSamplingLODBuiltData", ENGINE, lambda p: i32(2) + f32(1, 0.5)
                 + i32(1, -4) + f32(9), '"TotalWeight"'),
    "gameplay_tags": ("GameplayTagContainer", "/Script/GameplayTags",
                      lambda p: array([p.fname("Tag.A"), p.fname("Tag.B")]), '"GameplayTags"'),
}
UE5_STRUCTS = {
    "vector3f": ("Vector3f", CORE, lambda p: f32(1, 2, 3), '["float","40400000"]'),
    "vector4f": ("Vector4f", CORE, lambda p: f32(1, 2, 3, 4), '["float","40800000"]'),
    "box2f": ("Box2f", CORE, lambda p: f32(1, 2, 3, 4) + u8(1), '"bIsValid"'),
    "int_vector2": ("IntVector2", CORE, lambda p: i32(8, 9), '["int",9]'),
    "per_platform_frame_rate": ("PerPlatformFrameRate", CORE, lambda p: i32(0, 30, 1) + array(
        [p.fname("Console") + i32(60, 1)]), '"Denominator"'),
    "material_substrate": ("SubstrateMaterialInput", ENGINE,
                           lambda p: material_input(p, i32(0, 6)), '["uint",6]'),
    "spline_none": ("Spline", ENGINE, lambda p: u8(0), '"Implementation",["uint",0]'),
    "spline_legacy": ("Spline", ENGINE, lambda p: u8(1) + interp_curve(3, 2) + interp_curve(4, 1)
                      + interp_curve(3, 0) + interp_curve(1, 2), '"ReparamTable"'),
    "key_handle_map": ("KeyHandleMap", ENGINE, lambda p: b"", '["native_struct",[]]'),
    "locator_none": ("UniversalObjectLocatorFragment", "/Script/UniversalObjectLocator",
                     lambda p: p.fname("None"), '"FragmentTypeID"'),
    **{f"locator_{name}": ("UniversalObjectLocatorFragment", "/Script/UniversalObjectLocator",
                           lambda p, name=name: p.fname(name) + p.stream(
                               p.tag("Path", "StrProperty", string("Here"))), '"Payload"')
       for name in ("subobj", "uobj", "actor", "asset", "animinst")},
    "gpu_common_reference": ("NiagaraVariableCommonReference", "/Script/NiagaraCore",
                             lambda p: p.fname("Var") + i32(1), '"UnderlyingType"'),
}
SOURCE_STRUCTS = {
    "int_vector": ("IntVector", CORE, lambda p: i32(1, 2, 3), '["int",3]'),
}


def material_input(p, constant):
    return i32(1, 2) + p.fname("Input") + i32(1, 1, 0, 0, 1) + constant


def interp_curve(components, points):
    kind = f32 if components == 1 else f64
    each = f32(0.5) + kind(*range(components * 3)) + u8(2)
    return i32(points) + each * points + i32(1) + f32(4)


for table, engines in ((STRUCTS, ALL), (UE5_STRUCTS, UE5), (SOURCE_STRUCTS, SOURCE_LAYOUTS)):
    for name, (struct_name, module, make, value) in table.items():
        engines_here = tuple(e for e in engines if name != "gameplay_tags" or e is not UE56)

        @case(f"struct_value/{name}", *engines_here)
        def _(p, struct_name=struct_name, module=module, make=make, value=value):
            p.thing(p.native("Value", struct_name, make(p), module))
            wanted(p, value)

        @case(f"struct_array/{name}", *engines_here)
        def _(p, name=name, struct_name=struct_name, module=module, make=make):
            kind = struct_type(struct_name, module)
            if p.engine.legacy_tags:
                p.allow_raw = True
                p.thing(p.struct_array("Value", struct_name, [make(p), make(p)], module))
                return
            p.rejected = name in ("date_time", "key_handle_map")
            p.thing(p.tag("Value", f"ArrayProperty({kind})", array([make(p), make(p)]), flags=8))

        @case(f"struct_map/{name}", *engines_here)
        def _(p, name=name, struct_name=struct_name, module=module, make=make):
            kind = struct_type(struct_name, module)
            p.allow_raw = p.engine.legacy_tags
            p.rejected = not p.allow_raw and name in ("date_time", "key_handle_map")
            p.thing(p.tag("Value", f"MapProperty(IntProperty,{kind})",
                          i32(0) + array([i32(4) + make(p)]), flags=8),
                    p.tag("Set", f"SetProperty({kind})", i32(0) + array([make(p)]), flags=8))

        @case(f"undecoded/struct_{name}_cut", *(e for e in engines_here if e in (UE427, UE58)))
        def _(p, struct_name=struct_name, module=module, make=make):
            data = make(p)
            tag = p.native("Value", struct_name, data[:-1] if data else b"\0", module)
            p.thing(tag)
            p.rejected = True


@case("struct_value/tagged")
def _(p):
    inner = p.stream(p.tag("A", "IntProperty", i32(5)))
    p.thing(p.tag("Value", struct_type("Custom", "/Script/Fixture"), inner),
            p.struct_array("Many", "Custom", [inner, p.stream(), inner], "/Script/Fixture"))
    p.expect('["int",5]')


@case("struct_value/tagged_containers", *UE5)
def _(p):
    inner = p.stream(p.tag("A", "IntProperty", i32(5)))
    kind = struct_type("Custom", "/Script/Fixture")
    p.thing(p.tag("Map", f"MapProperty({kind},{kind})", i32(0, 1) + inner + inner),
            p.tag("Set", f"SetProperty({kind})", i32(0, 1) + inner))


@case("struct_value/with_struct_guid", *UE5)
def _(p):
    # A user-defined struct names its GUID as a second parameter of the struct type.
    inner = p.stream(p.tag("A", "IntProperty", i32(5)))
    kind = "StructProperty(S_Item(/Game/S_Item),00000001-0002-0003-0004-000500060007)"
    p.thing(p.tag("Value", kind, inner), p.tag("Bad", kind.replace("00000001-", "zz-"), inner))


@case("struct_value/legacy_struct_guid", UE427)
def _(p):
    inner = p.stream(p.tag("A", "IntProperty", i32(5)))
    p.thing(p.tag("Value", "StructProperty(S_Item)", inner, struct_guid=guid(0x31)),
            p.tag("Vector", "StructProperty(Vector)", p.stream(), struct_guid=guid(0x31)))
    p.expect("[49,50,51,52]")


@case("struct_value/row_handle")
def _(p):
    inner = p.stream(p.tag("DataTable", "ObjectProperty", i32(1)),
                     p.tag("RowName", "NameProperty", p.fname("Row")))
    kind = struct_type("DataTableRowHandle", ENGINE)
    p.thing(p.tag("Value", kind, inner), p.tag("Empty", kind, p.stream()),
            p.tag("NoTable", kind, p.stream(p.tag("RowName", "NameProperty", p.fname("Row")))))
    p.expect('["data_table_row_handle",')


for name, tags in {
    "table_type": lambda p: [p.tag("DataTable", "IntProperty", i32(1))],
    "row_type": lambda p: [p.tag("RowName", "IntProperty", i32(1))],
}.items():
    @case(f"struct_value/row_handle_wrong_{name}")
    def _(p, tags=tags):
        p.rejected = True
        p.thing(p.tag("Value", struct_type("DataTableRowHandle", ENGINE), p.stream(*tags(p))))


for kind in range(4):
    @case(f"struct_value/frame_range_{kind}")
    def _(p, kind=kind):
        p.rejected = kind == 3
        p.thing(p.native("Value", "MovieSceneFrameRange", u8(kind) + i32(5) + u8(1) + i32(-6),
                         "/Script/MovieScene"))


WRONG_SIZES = {"IntPoint": 8, "Guid": 16, "Color": 4, "LinearColor": 16, "DateTime": 8,
               "MovieSceneFrameRange": 10, "Vector": 24, "Box": 49, "Box2D": 33, "RichCurveKey": 27}
FLOAT_SIZES = {"Vector": 12, "Box": 25, "Box2D": 17}
for struct_name, size in WRONG_SIZES.items():
    for change in (-1, 1):
        @case(f"undecoded/size_{struct_name}_{'short' if change < 0 else 'long'}")
        def _(p, struct_name=struct_name, size=size, change=change):
            p.rejected = True
            module = {"MovieSceneFrameRange": "/Script/MovieScene", "RichCurveKey": ENGINE}
            size = size if p.engine.ue5 >= 1004 else FLOAT_SIZES.get(struct_name, size)
            p.thing(p.native("Value", struct_name, bytes(size + change),
                             module.get(struct_name, CORE)))


@case("undecoded/box_validity")
def _(p):
    p.rejected = True
    p.thing(p.native("Value", "Box", real(p, 1, 2, 3, 4, 5, 6) + u8(2)))


for name, kind, payload in (
    ("unknown_type", "VerseProperty", b"\1\2\3"), ("unknown_struct", "native", b"\1\2\3"),
    ("set_removed_negative", "SetProperty(IntProperty)", i32(-1, 0)),
    ("set_count_negative", "SetProperty(IntProperty)", i32(0, -1)),
    ("map_removed_below_all", "MapProperty(IntProperty,IntProperty)", i32(-2, 0)),
    ("map_count_negative", "MapProperty(IntProperty,IntProperty)", i32(0, -1)),
    ("array_count_negative", "ArrayProperty(IntProperty)", i32(-1)),
    ("array_count_past_end", "ArrayProperty(IntProperty)", i32(5, 1)),
    ("array_count_limit", "ArrayProperty(IntProperty)", i32(1000001)),
    ("array_trailing", "ArrayProperty(IntProperty)", i32(1, 1, 1)),
    ("array_unknown", "ArrayProperty(VerseProperty)", i32(1, 1)),
    ("map_unknown_key", "MapProperty(VerseProperty,IntProperty)", i32(0, 1, 1, 1)),
    ("map_unknown_value", "MapProperty(IntProperty,VerseProperty)", i32(0, 1, 1, 1)),
    ("set_unknown", "SetProperty(VerseProperty)", i32(0, 1, 1)),
    ("int_short", "IntProperty", b"\1\2"), ("int_long", "IntProperty", i32(1, 2)),
    ("byte_long", "ByteProperty", b"\1\2"), ("int64_short", "Int64Property", i32(1)),
    ("bool_payload", "BoolProperty", b"\1"), ("name_number", "NameProperty", i32(0, -1)),
    ("string_no_terminator", "StrProperty", i32(2) + b"ab"),
    ("string_bad_utf16", "StrProperty", i32(-2) + b"\0\xd8\0\0"),
    ("string_trailing", "StrProperty", string("a") + b"\0"),
    ("text_history", "TextProperty", i32(0) + u8(4) + bytes(8)),
    ("text_cut", "TextProperty", i32(0)), ("text_bad_table", "TextProperty",
                                           i32(0) + u8(11) + i32(9999, 0) + string("K")),
    ("text_bad_bool", "TextProperty", i32(0) + u8(255) + i32(2)),
    ("soft_cut", "SoftObjectProperty", b"\1"),
    ("field_path_count", "FieldPathProperty", i32(-1, 0)),
    ("field_path_name", "FieldPathProperty", i32(1, 9999, 0, 0)),
    ("field_path_owner", "FieldPathProperty", i32(0, 99)),
    ("delegate_count", "MulticastInlineDelegateProperty", i32(-1)),
    ("no_parameters", "ArrayProperty", i32(0)),
):
    @case(f"undecoded/{name}")
    def _(p, name=name, kind=kind, payload=payload):
        p.rejected = name != "no_parameters" or not p.engine.legacy_tags
        if kind == "native":
            kind = struct_type("Unknown", "/Script/Fixture")
        p.thing(p.tag("Value", kind, payload, flags=0x08 if "Unknown" in kind else 0),
                p.tag("After", "IntProperty", i32(6)))


# Damage the parser hands on as it stands.
for name, kind, payload, value in (
    ("bool_two_in_array", "ArrayProperty(BoolProperty)", i32(1) + u8(2), '["bool",true]'),
    ("name_index", "NameProperty", i32(9999, 0), "[9999,0]"),
    ("object_past_exports", "ObjectProperty", i32(99), '"object_ref"'),
    ("object_past_imports", "ObjectProperty", i32(-99), '"object_ref"'),
):
    @case(f"accepted/{name}")
    def _(p, kind=kind, payload=payload, value=value):
        p.thing(p.tag("Value", kind, payload))
        p.expect(value)


@case("undecoded/unknown_struct_in_containers")
def _(p):
    p.allow_raw = True
    kind = struct_type("Unknown", "/Script/Fixture")
    p.thing(p.tag("A", f"ArrayProperty({kind})", i32(1, 7), flags=8),
            p.tag("S", f"SetProperty({kind})", i32(0, 1, 7), flags=8),
            p.tag("M", f"MapProperty({kind},{kind})", i32(0, 1, 7, 7), flags=8))
    p.expect('["raw",')


# Tagged text with formats.

def text_argument(p, source):
    return argument(4, p.text(source))


TEXT_FORMATS = {
    "named": (1, "<{A}> {B}", lambda p: [("A", text_argument(p, "{B}")),
                                         ("B", text_argument(p, "two"))], "<{B}> two"),
    "ordered": (2, "<{0}> {1} {0}", lambda p: [text_argument(p, "a"), text_argument(p, "b")],
                "<a> b a"),
    "named_no_arguments": (1, "plain", lambda p: [], "plain"),
    "ordered_no_arguments": (2, "plain", lambda p: [], "plain"),
    "empty_format": (2, "", lambda p: [], '["text",["",["ordered_format"'),
    "escapes": (2, "`{0`} `` `|", lambda p: [], "{0} ` |"),
    "pipe_literal": (2, "{0}|{1}|",
                     lambda p: [text_argument(p, "a"), text_argument(p, "b")], "a|b|"),
    "pipe_word": (2, "a |word x", lambda p: [], "a |word x"),
    "unused_argument": (1, "x", lambda p: [("A", text_argument(p, "a"))], '"x"'),
    "wide_argument_name": (1, "{\u4fdd}", lambda p: [("\u4fdd", text_argument(p, "\u5b58"))],
                           "\\u5b58"),
    "none_argument": (2, "[{0}]", lambda p: [argument(4, p.text_none("fixed"))], "[fixed]"),
    "eleven_arguments": (2, "{10}",
                         lambda p: [text_argument(p, f"v{n}") for n in range(11)], "v10"),
}
UNDECODED_FORMATS = {
    "missing_name": (1, "{Z}", lambda p: [("A", text_argument(p, "a"))]),
    "missing_index": (2, "{3}", lambda p: [text_argument(p, "a")]),
    "leading_zero": (2, "{00}", lambda p: [text_argument(p, "a")]),
    "signed_index": (2, "{+0}", lambda p: [text_argument(p, "a")]),
    "huge_index": (2, "{99999999999999999999999}", lambda p: [text_argument(p, "a")]),
    "empty_braces": (2, "{}", lambda p: [text_argument(p, "a")]),
    "open_brace": (2, "a{0", lambda p: [text_argument(p, "a")]),
    "close_brace": (2, "a}", lambda p: []),
    "nested_brace": (2, "{{0}}", lambda p: [text_argument(p, "a")]),
    "escape_at_end": (2, "a`", lambda p: []), "escape_letter": (2, "`n", lambda p: []),
    "modifier": (2, "{0}|plural(one=a,other=b)", lambda p: [text_argument(p, "a")]),
    "modifier_first": (2, "|gender(a,b)", lambda p: []),
    "duplicate_names": (1, "{A}", lambda p: [("A", text_argument(p, "a"))] * 2),
    "table_argument": (2, "{0}", lambda p: [argument(4, p.text_table("/Game/T.T", "K"))]),
    "history_argument": (2, "x", lambda p: [argument(4, i32(0) + u8(4) + bytes(8))]),
    **{f"argument_type_{kind}": (2, "{0}", lambda p, kind=kind, size=size: [
        argument(kind, bytes(size))])
        for kind, size in ((0, 8), (1, 8), (2, 4), (3, 8), (5, 8), (6, 8))},
}
for name, (kind, form, make, value) in TEXT_FORMATS.items():
    @case(f"text_format/{name}")
    def _(p, kind=kind, form=form, make=make, value=value):
        text = p.text_format(kind, p.text(form, "N", "K"), make(p))
        p.thing(p.tag("Value", "TextProperty", text))
        p.expect(value if value.startswith('"') or value.startswith("[") and "text" in value
                 else f'["text",["{value}"' if name != "wide_argument_name" else value)

for name, (kind, form, make) in UNDECODED_FORMATS.items():
    @case(f"text_format/undecoded_{name}")
    def _(p, kind=kind, form=form, make=make):
        p.allow_raw = True
        text = p.text_format(kind, p.text(form, "N", "K"), make(p))
        p.thing(p.tag("Value", "TextProperty", text))
        p.expect(f'["unsupported_text_history",{kind}]')


@case("text_format/in_containers")
def _(p):
    text = p.text_format(2, p.text("<{0}>"), [text_argument(p, "in")])
    p.thing(p.tag("A", "ArrayProperty(TextProperty)", array([text, p.text("x")])),
            p.tag("S", "SetProperty(TextProperty)", i32(0) + array([text])),
            p.tag("M", "MapProperty(TextProperty,TextProperty)", i32(0) + array([text + text])))
    p.expect("<in>")


@case("text_format/table_format")
def _(p):
    p.allow_raw = True
    p.thing(p.tag("V", "TextProperty", p.text_format(2, p.text_table("/Game/T.T", "K"), [])))
    p.expect('["unsupported_text_history",2]')


@case("text_format/trailing_byte")
def _(p):
    p.rejected = True
    p.thing(p.tag("V", "TextProperty", p.text_format(2, p.text("a"), []) + b"\0"))


for depth in (14, 15, 16):
    @case(f"text_format/nested_{depth}", UE427, UE58)
    def _(p, depth=depth):
        text = p.text("end")
        for _ in range(depth):
            text = p.text_format(2, p.text("<{0}>"), [argument(4, text)])
        p.allow_raw = depth > 15
        p.thing(p.tag("V", "TextProperty", text))
        p.expect('["unsupported_text_history",2]' if depth > 15 else "<" * depth + "end")


@case("text_format/tag_without_text_bool", UE427.but("old_editor", {"Editor": 31}))
def _(p):
    p.thing(p.tag("V", "TextProperty", p.text_none()))
    p.expect('["none"]')


# Streams and tags that are damaged.

def nested_structs(p, depth, leaf):
    for _ in range(depth):
        leaf = p.stream(p.tag("In", struct_type("Custom", "/Script/Fixture"), leaf))
    return leaf


for depth in (61, 62, 63, 64, 65, 66):
    @case(f"depth/structs_{depth}", UE427, UE58)
    def _(p, depth=depth):
        p.rejected = depth > 64
        body = nested_structs(p, depth, p.stream(p.tag("A", "IntProperty", i32(5))))
        body = (b"\0" if p.engine.ue5 >= 1011 else b"") + body
        p.export(THING, "Thing", body + i32(0))

for depth in (62, 63, 64, 65, 66):
    @case(f"depth/type_tree_{depth}", UE58)
    def _(p, depth=depth):
        p.rejected = depth > 63
        p.thing(p.tag("A", "ArrayProperty(" * depth + "IntProperty" + ")" * depth, i32(0)))

    # From 64 on the type is refused before any value is read.
    @case(f"depth/array_values_{depth}", UE58)
    def _(p, depth=depth):
        p.rejected = depth > 63
        p.thing(p.tag("A", "ArrayProperty(" * depth + "IntProperty" + ")" * depth,
                      i32(1) * depth + i32(5)))

for name, body in {
    "empty": lambda p: b"", "cut_name": lambda p: b"\0" * 5,
    "no_terminator": lambda p: p.root(p.tag("A", "IntProperty", i32(1)))[:-8],
    "size_negative": lambda p: p.root(p.tag("A", "IntProperty", i32(1), size=-1)),
    "size_past_end": lambda p: p.root(p.tag("A", "IntProperty", i32(1), size=9999)),
    "size_huge": lambda p: p.root(p.tag("A", "IntProperty", i32(1), size=2**31 - 1)),
    "name_index": lambda p: p.root(i32(9999, 0)), "name_number": lambda p: p.root(i32(1, -1)),
    "type_index": lambda p: p.root(p.fname("A") + i32(9999, 0) + bytes(40)),
    "numbered_none": lambda p: p.root(p.fname("None", 1) + bytes(8)),
    # Before complete type names these numbers are the payload's size.
    "type_children_negative": lambda p: p.root(p.fname("A") + p.fname("IntProperty") + i32(-1)),
    "type_children_past_end": lambda p: p.root(p.fname("A") + p.fname("IntProperty") + i32(10**6)),
    "cut_in_tag": lambda p: p.root(p.tag("A", "IntProperty", i32(1)))[:20],
    "array_index_negative": lambda p: p.root(p.tag("A", "IntProperty", i32(1), index=-1)),
    "cut_guid": lambda p: p.root(p.tag("A", "IntProperty", property_guid=guid(1)))[:-15],
}.items():
    @case(f"stream/{name}")
    def _(p, name=name, body=body):
        p.rejected = name not in ("empty", "array_index_negative")
        export = p.export(THING, "Thing", body(p))
        if name == "empty":
            p.outcome(export, "skipped")


# Functions and their scripts.

def function_body(script, flags=0, size=None, fields=(), children=(), event=True):
    out = i32(0) + array([i32(each) for each in children]) + array(fields)
    out += i32(len(script), len(script) if size is None else size) + script + u32(flags)
    if flags & 0x40:
        out += pack("h", 3)
    return out + (i32(0, 0) if event else b"")


def field_path(p, *names):
    owned = p.engine.has("Release", 30) or p.engine.has("FortniteMain", 33)
    return array([p.fname(name) for name in names]) + (i32(0) if owned else b"")


NOTHING, END = u8(0x0B), u8(0x53)


def ansi(text):
    return u8(0x1F) + text.encode("latin-1") + b"\0"


def utf16(text):
    return u8(0x34) + text.encode("utf-16-le", "surrogatepass") + b"\0\0"


def script_text(source):
    return u8(0x29, 1) + ansi(source) + ansi("Key") + ansi("Space")


SCRIPT_BARE = (0x0B, 0x53, 0x16, 0x30, 0x32, 0x66, 0x3A, 0x3C, 0x3E, 0x40, 0x25, 0x26, 0x27, 0x28,
               0x2A, 0x2D, 0x17, 0x15, 0x4D, 0x4A, 0x5A, 0x5E, 0x50, 0x73)


def script_operations():
    """Every instruction by its byte, as a function that writes it with its operands."""
    one, two = NOTHING, NOTHING * 2
    lwc = lambda p, wide_size, size: bytes(wide_size if p.engine.ue5 >= 1004 else size)
    table = {code: lambda p: b"" for code in SCRIPT_BARE}
    table.update({code: lambda p: i32(0) + one for code in (0x52, 0x54, 0x55, 0x13, 0x2E)})
    table.update({code: lambda p: two for code in (0x5F, 0x60, 0x14, 0x44, 0x43, 0x5C, 0x62, 0x6B)})
    table.update({code: lambda p: field_path(p, "A", "B") + one for code in (0x64, 0x42)})
    table.update({code: lambda p: bytes(4) for code in (0x06, 0x4C, 0x5B, 0x0C, 0x1D, 0x1E, 0x20)})
    table.update({code: lambda p: one for code in (0x4E, 0x51, 0x04, 0x5D, 0x67, 0x6D, 0x4F, 0x72)})
    table.update({code: lambda p: field_path(p, "A") for code in (0, 1, 2, 0x48, 0x6C, 0x33)})
    table.update({code: lambda p: i32(0) + two + u8(0x16) for code in (0x68, 0x46, 0x1C, 0x63)})
    table.update({code: lambda p: p.fname("Call") + two + u8(0x16) for code in (0x45, 0x1B)})
    table.update(
        {code: lambda p: one + i32(9) + field_path(p) + one for code in (0x12, 0x19, 0x1A)})
    table.update({code: lambda p: bytes(8) for code in (0x35, 0x36, 0x37)})
    table.update({code: lambda p: p.fname("Name") for code in (0x21, 0x4B)})
    table.update({code: lambda p: lwc(p, 24, 12) for code in (0x22, 0x23)})
    table.update({code: lambda p: u8(5) for code in (0x24, 0x2C)})
    table.update({code: lambda p: i32(9) + one for code in (0x07, 0x18)})
    table.update({
        0x38: lambda p: u8(1) + one, 0x0F: lambda p: field_path(p, "A") + two,
        0x1F: lambda p: b"caf\xe9\0", 0x34: lambda p: utf16("\u4f60\U0001F600")[1:],
        0x29: lambda p: u8(0), 0x41: lambda p: bytes(12), 0x2B: lambda p: lwc(p, 80, 40),
        0x2F: lambda p: i32(0, 8) + two + u8(0x30), 0x31: lambda p: two + u8(0x32),
        0x39: lambda p: one + i32(1) + one + u8(0x3A),
        0x3B: lambda p: one + i32(1) + two + u8(0x3C),
        0x65: lambda p: field_path(p, "A") + i32(1) + one + u8(0x66),
        0x3D: lambda p: field_path(p, "A") + i32(1) + one + u8(0x3E),
        0x3F: lambda p: field_path(p, "A") + field_path(p, "B") + i32(1) + two + u8(0x40),
        0x11: lambda p: field_path(p, "A") + u8(1), 0x09: lambda p: bytes(3) + one,
        0x61: lambda p: p.fname("Call") + two,
        0x69: lambda p: pack("H", 2) + i32(9) + one + (one + i32(9) + one) * 2 + one,
        0x70: lambda p: i32(1, 9) + one + u8(0x71) + bytes(5), 0x71: lambda p: bytes(5),
    })
    return table


for code, operands in sorted(script_operations().items()):
    @case(f"script/operation_{code:02x}", UE427, UE50, UE58)
    def _(p, code=code, operands=operands):
        # The text after the instruction is found only if its operands were read exactly.
        script = u8(code) + operands(p) + script_text("after") + END
        p.asset(CORE + ".Function", function_body(script))
        p.expect('["after",')

for code in sorted(set(range(0x78)) - set(script_operations())) + [0xFF]:
    @case(f"script/unknown_{code:02x}", UE58)
    def _(p, code=code):
        p.outcome(p.asset(CORE + ".Function", function_body(u8(code) + bytes(16) + END)),
                  "error", "unsupported_capability")

SCRIPT_TEXTS = {
    "empty": lambda p: (0, b""), "localized": lambda p: (1, ansi("Hi") + ansi("K") + utf16("N")),
    "notes": lambda p: (2, ansi("Hi") + ansi("K") + ansi("N") + ansi("Note")),
    "invariant": lambda p: (3 - (not p.has_notes), ansi("Fixed")),
    "literal": lambda p: (4 - (not p.has_notes), utf16("\u4f60")),
    "table": lambda p: (5 - (not p.has_notes), i32(0) + ansi("/Game/T.T") + ansi("Key")),
}
for name, make in SCRIPT_TEXTS.items():
    @case(f"script/text_{name}", *((UE58,) if name == "notes" else (UE427, UE57, UE58)))
    def _(p, make=make):
        kind, operands = make(p)
        p.asset(CORE + ".Function", function_body(u8(0x29, kind) + operands
                                                  + script_text("after") + END))
        p.expect('["after",')

for name, script in {
    "text_type": u8(0x29, 9), "text_operand": u8(0x29, 1) + NOTHING,
    "text_bad_utf16": u8(0x29, 1) + b"\x34\0\xd8\0\0", "text_cut": u8(0x29, 1, 0x1F) + b"a",
    "bad_utf16": b"\x34\0\xd8\0\0" + END, "no_end": NOTHING, "end_missing_parameters": u8(0x1C),
    "field_names_negative": u8(0) + i32(-1), "field_names_65": u8(0) + i32(65) + bytes(600) + END,
    "cut_skip": u8(0x37, 1, 2), "cut_operand": u8(0x38),
}.items():
    @case(f"script/broken_{name}", UE427, UE58)
    def _(p, script=script):
        p.outcome(p.asset(CORE + ".Function", function_body(script)), "error", "malformed_data")

for depth in (510, 511, 512):
    @case(f"script/depth_{depth}", UE58)
    def _(p, depth=depth):
        export = p.asset(CORE + ".Function", function_body(u8(4) * depth + NOTHING + END))
        if depth > 511:
            p.outcome(export, "error", "malformed_data")

    @case(f"script/list_depth_{depth}", UE58)
    def _(p, depth=depth):
        opened, closed = (u8(0x1C) + i32(0)) * depth, u8(0x16) * depth
        export = p.asset(CORE + ".Function", function_body(opened + closed + END))
        if depth > 511:
            p.outcome(export, "error", "malformed_data")


@case("script/none")
def _(p):
    p.asset(CORE + ".Function", function_body(b""))


@case("script/field_names_64", UE58)
def _(p):
    p.asset(CORE + ".Function", function_body(u8(0) + field_path(p, *["A"] * 64) + END))


@case("script/network_function")
def _(p):
    p.asset(CORE + ".Function", function_body(END, flags=0x40, children=(0,), fields=[
        struct_field(p, "IntProperty", "Amount")]))


for name, make in {
    "object_guid": lambda p: dict(body=function_body(END), object_guid=guid(1)),
    "storage_negative": lambda p: dict(body=function_body(b"", size=-1)),
    "storage_past_end": lambda p: dict(body=function_body(b"", size=999)),
    "trailing": lambda p: dict(body=function_body(END) + b"\0"),
    "cut": lambda p: dict(body=function_body(END, event=False)),
}.items():
    @case(f"script/function_{name}")
    def _(p, make=make):
        p.outcome(p.asset(CORE + ".Function", **make(p)), "error", "malformed_data")


# Generated classes.

def class_body(p, functions=(), flags=0x1234, within=0, config="Engine", made_by=0, interfaces=(),
               order=0, dummy="None", cooked=0, default=0, fields=(), script=(0, 0), super_=0):
    out = i32(super_, 0) + array(fields) + i32(*script)
    out += array([p.fname(name) + i32(index) for name, index in functions])
    out += u32(flags) + i32(within) + (config if isinstance(config, bytes) else p.fname(config))
    out += i32(made_by) + array([i32(*each) for each in interfaces])
    return out + i32(order) + p.fname(dummy) + i32(cooked, default)


GENERATED_CLASSES = (ENGINE + ".BlueprintGeneratedClass", ENGINE + ".AnimBlueprintGeneratedClass",
                     "/Script/UMG.WidgetBlueprintGeneratedClass")
for class_path in GENERATED_CLASSES:
    @case(f"class/{class_path.rpartition('.')[2]}")
    def _(p, class_path=class_path):
        base = p.import_(THING)
        p.asset(class_path, class_body(
            p, [("Run", base), ("Stop", 0)], within=base, interfaces=[(base, 0, 1), (0, 8, 0)],
            fields=[struct_field(p, "IntProperty", "Amount")], default=1, order=1),
            object_guid=guid(0xC1))
        p.expect('"FuncMap"', '"Interfaces"', p.ref("Amount"), '["uint",4660]')

for name, options in {
    "bad_function_name": dict(functions=None), "bad_function": dict(functions=[("Run", 99)]),
    "bad_within": dict(within=-99), "bad_config": dict(config=i32(9999, 0)),
    "bad_creator": dict(made_by=99), "bad_interface": dict(interfaces=[(99, 0, 0)]),
    "interface_flag": dict(interfaces=[(0, 0, 2)]), "order_flag": dict(order=2),
    "dummy_name": dict(dummy="Other"), "cooked": dict(cooked=1), "bad_default": dict(default=99),
    "script": dict(script=(4, 4)),
}.items():
    @case(f"class/{name}", UE427, UE58)
    def _(p, options=options):
        body = class_body(p, **{**options, "functions": options.get("functions") or ()})
        if "functions" in options and options["functions"] is None:
            body = body[:16 + 4] + i32(1, 9999, 0, 0) + body[24:]
        p.asset(ENGINE + ".BlueprintGeneratedClass", body)
        p.lacks('"FuncMap"')

for name, change in {"core3": {"Core": 3}, "framework28": {"Framework": 28}}.items():
    @case(f"class/{name}", UE427.but("old", change))
    def _(p):
        p.asset(ENGINE + ".BlueprintGeneratedClass", class_body(p))
        p.lacks('"FuncMap"')


@case("class/filtered")
def _(p):
    p.flags |= 0x80000000
    p.asset(ENGINE + ".BlueprintGeneratedClass", class_body(p))
    p.lacks('"FuncMap"')


LEGACY = (UE427, UE50)
PROPERTY_GUIDS = {
    "kept": (lambda p: i32(0, 1) + p.fname("Amount") + guid(0xD1), True),
    "replaces_all": (lambda p: i32(-1, 1) + p.fname("Amount") + guid(0xD1), True),
    "removed": (lambda p: i32(1) + p.fname("Old") + i32(1) + p.fname("Amount") + guid(0xD1), True),
    "removed_below_all": (lambda p: i32(-2, 0), False),
    "bad_removed_name": (lambda p: i32(1, 9999, 0, 1) + p.fname("Amount") + guid(1), False),
    "bad_name": (lambda p: i32(0, 1, 9999, 0) + guid(1), False),
    "trailing": (lambda p: i32(0, 1) + p.fname("Amount") + guid(1) + b"\0", False),
    "removed_past_end": (lambda p: i32(9999, 0), False),
}
for name, (payload, decoded) in PROPERTY_GUIDS.items():
    @case(f"class/property_guids_{name}", *LEGACY)
    def _(p, payload=payload, decoded=decoded):
        p.allow_raw = not decoded
        p.asset(ENGINE + ".BlueprintGeneratedClass", class_body(p), [
            p.tag("PropertyGuids", "MapProperty(NameProperty,StructProperty)", payload(p))])
        p.expect("[209,210,211,212]" if decoded else '["raw",')


# Actors and components.

def instance(p, class_path, tail=b"", tags=(), marker=i32(0), flags=0x8, **options):
    head = p.root(*tags)
    return p.export(class_path, "Instance", head + marker + tail, script=(0, len(head)),
                    flags=flags, **options)


def label(p, cooked=0):
    return i32(cooked) if p.engine.has("SpecialProject", 4) else b""


def modified(p, *members):
    if not p.engine.has("FortniteRelease", 4):
        return b""
    return array([i32(parent) + (p.fname(name) if isinstance(name, str) else i32(*name)) + guid(1)
                  for parent, name in members])


@case("actor/plain")
def _(p):
    instance(p, ENGINE + ".Actor", label(p) + b"more")
    if p.engine.ue5:
        p.expect('"ActorLabelIsCooked",["bool",false]')


@case("actor/guid")
def _(p):
    instance(p, ENGINE + ".Actor", guid(0xE1) + label(p), marker=i32(1))
    p.expect("[225,226,227,228]")


@case("actor/guid_marker")
def _(p):
    p.outcome(instance(p, ENGINE + ".Actor", label(p), marker=i32(2)), "error", "malformed_data")


@case("actor/cooked_label", *UE5)
def _(p):
    p.outcome(instance(p, ENGINE + ".Actor", label(p, 1)), "error", "unsupported_format")


@case("actor/bad_label", *UE5)
def _(p):
    p.outcome(instance(p, ENGINE + ".Actor", label(p, 2)), "error", "malformed_data")


for version in (1, 2, 3, 4):
    @case("actor/special_project",
          UE58.but(f"special{version}", {"SpecialProject": version}))
    def _(p):
        instance(p, ENGINE + ".Actor", label(p))
        instance(p, ENGINE + ".SceneComponent", modified(p) + (
            i32(0) if p.engine.has("SpecialProject", 2) else b""),
            [p.tag("bComputeBoundsOnceForGame", "BoolProperty", true=True)])


@case("actor/default_object")
def _(p):
    instance(p, ENGINE + ".Actor", b"tail", flags=0x18)


@case("actor/marker_cut")
def _(p):
    p.outcome(p.export(ENGINE + ".Actor", "Instance", p.root()), "error", "malformed_data")


for name, depth in (("child", 1), ("grandchild", 3), ("depth_63", 63), ("depth_64", 64)):
    @case(f"actor/blueprint_{name}", UE427, UE58)
    def _(p, depth=depth):
        parent = p.import_(ENGINE + ".Actor")
        for index in range(depth):
            parent = p.export(ENGINE + ".BlueprintGeneratedClass", f"Class{index}_C",
                              p.root() + i32(0) + class_body(p, super_=parent), super_=parent)
        actor = instance(p, parent, label(p))
        if p.engine.ue5 and depth < 64:
            p.expect('"ActorLabelIsCooked"', export=actor)
        else:
            p.lacks('"ActorLabelIsCooked"', export=actor)


for name, make in {
    "parent_missing": lambda p: p.export(ENGINE + ".BlueprintGeneratedClass", "A_C", p.root()
                                         + i32(0) + class_body(p)),
    "class_of_other_kind": lambda p: p.export(THING, "A_C", p.root() + i32(0),
                                              super_=p.import_(ENGINE + ".Actor")),
    "imported": lambda p: p.import_("/Game/Fixture/Other.Other_C",
                                    ENGINE + ".BlueprintGeneratedClass"),
}.items():
    @case(f"actor/blueprint_{name}", UE427, UE58)
    def _(p, make=make):
        instance(p, make(p), label(p))


@case("component/plain")
def _(p):
    instance(p, ENGINE + ".ActorComponent",
             modified(p, (p.import_(THING), "Speed"), (0, "Size")) + b"more")
    if p.engine.ue5:
        p.expect('"UCSModifiedProperties"', p.ref("Speed"))


for name, members in {"bad_parent": [(99, "Speed")], "bad_name": [(0, (9999, 0))],
                      "bad_parent_and_name": [(0, (9999, 0)), (99, "Speed")]}.items():
    @case(f"component/{name}", *UE5)
    def _(p, members=members):
        p.outcome(instance(p, ENGINE + ".ActorComponent", modified(p, *members)),
                  "error", "malformed_data")

for name, count in (("count_negative", -1), ("count_past_end", 9), ("count_limit", 1000001)):
    @case(f"component/{name}", UE58)
    def _(p, count=count):
        p.outcome(instance(p, ENGINE + ".ActorComponent", i32(count)), "error", "malformed_data")


def static_bounds(p, kind="BoolProperty", **options):
    return p.tag("bComputeBoundsOnceForGame", kind, **options)


@case("component/static_bounds")
def _(p):
    tail = modified(p) + (i32(0) if p.engine.ue5 else b"")
    instance(p, ENGINE + ".SceneComponent", tail, [static_bounds(p, true=True)])
    instance(p, ENGINE + ".SceneComponent", modified(p), [static_bounds(p)])
    if p.engine.ue5:
        p.expect('"StaticBoundsIsCooked",["bool",false]')


@case("component/static_bounds_cooked", *UE5)
def _(p):
    p.outcome(instance(p, ENGINE + ".SceneComponent", modified(p) + i32(1),
                       [static_bounds(p, true=True)]), "error", "unsupported_format")


@case("component/static_bounds_not_a_bool", *UE5)
def _(p):
    p.outcome(instance(p, ENGINE + ".SceneComponent", modified(p),
                       [static_bounds(p, "IntProperty", payload=i32(1))]),
              "error", "malformed_data")


def lod(colors=None, painted=(), strip=(0, 0), flag=None, count=None, inner_strip=(0, 0)):
    out = u8(*strip) + guid(0xF1)
    if flag is not None or colors is not None:
        out += u8(1 if flag is None else flag)
    else:
        out += u8(0)
    if colors is not None:
        out += u8(*inner_strip) + i32(4, len(colors) if count is None else count)
        out += u32(4) + array([u8(*each) for each in colors])
    return out + array([f64(*position) + f64(*normal) + u8(*color)
                        for position, normal, color in painted])


PAINTED = (((1, 2, 3), (0, 0, 1, 1), (1, 2, 3, 4)),)


def mesh_tail(p, lods=(), paint_cooked=0, cooked=0, has_data=1, instances=1, custom=2, nodes=1,
              kind="StaticMeshComponent"):
    engine = p.engine
    out = modified(p) + array(list(lods))
    if engine.has("FortniteMain", 166):
        out += i32(paint_cooked)
    if kind == "StaticMeshComponent":
        return out
    if engine.has("FortniteMain", 11) or engine.has("Editor", 24):
        out += i32(cooked)
    if engine.has("FortniteMain", 115):
        out += i32(has_data)
    if has_data:
        out += u32(128) + array([f64(*range(16))] * instances)
        if engine.has("Rendering", 40):
            out += u32(4) + array([f32(0.5)] * custom)
    if kind.startswith("Hier"):
        out += u32(64) + array([bytes(range(64))] * nodes)
    return out


MESHES = ("StaticMeshComponent", "InstancedStaticMeshComponent",
          "HierarchicalInstancedStaticMeshComponent")
MESH_ENGINES = (UE50, *UE5)
for kind in MESHES:
    @case(f"mesh/{kind}", *MESH_ENGINES)
    def _(p, kind=kind):
        lods = [lod(), lod([(1, 2, 3, 4), (5, 6, 7, 8)], PAINTED)]
        instance(p, f"{ENGINE}.{kind}", mesh_tail(p, lods, kind=kind) + b"more")
        p.expect('"OverrideVertexColors"', '"PaintedVertices"')
        if kind != MESHES[0]:
            p.expect('"PerInstanceSMData"', '"PerInstanceSMCustomData"')

    @case(f"mesh/{kind}_empty", *MESH_ENGINES)
    def _(p, kind=kind):
        instance(p, f"{ENGINE}.{kind}",
                 mesh_tail(p, kind=kind, instances=0, custom=0, nodes=0))
        p.expect('"LODData"')

HIERARCHICAL = MESHES[2]


@case("mesh/no_instance_data", *MESH_ENGINES[1:])
def _(p):
    instance(p, f"{ENGINE}.{HIERARCHICAL}", mesh_tail(p, kind=HIERARCHICAL, has_data=0))
    p.expect('"HasSkipSerializationPropertiesData",["bool",false]')


for name, make in {
    "stripped": lambda p: dict(lods=[lod(strip=(1, 0))]),
    "class_stripped": lambda p: dict(lods=[lod(strip=(0, 1))]),
    "color_flag": lambda p: dict(lods=[lod(flag=2)]),
    "colors_stripped": lambda p: dict(lods=[lod([(1, 2, 3, 4)], inner_strip=(1, 0))]),
    "color_count": lambda p: dict(lods=[lod([(1, 2, 3, 4)], count=2)]),
    "color_count_zero": lambda p: dict(lods=[lod([])]),
    "paint_cooked": lambda p: dict(paint_cooked=1), "cooked": lambda p: dict(cooked=1),
    "bad_has_data": lambda p: dict(has_data=2),
}.items():
    @case(f"mesh/opaque_{name}", UE58)
    def _(p, make=make):
        instance(p, f"{ENGINE}.{HIERARCHICAL}", mesh_tail(p, kind=HIERARCHICAL, **make(p)))
        p.lacks('"LODData"')

for name, old, new in (("instances", u32(128), u32(64)), ("custom", u32(4, 2), u32(8, 2)),
                       ("nodes", u32(64), u32(65))):
    @case(f"mesh/opaque_stride_{name}", UE58)
    def _(p, old=old, new=new):
        tail = mesh_tail(p, kind=HIERARCHICAL)
        before, found, after = tail.rpartition(old)
        assert found
        instance(p, f"{ENGINE}.{HIERARCHICAL}", before + new + after)
        p.lacks('"LODData"')

MESH_VERSIONS = {
    "rendering25": (UE58, {"Rendering": 25}, '"LODData"', None),
    "rendering26": (UE58, {"Rendering": 26}, '"PerInstanceSMCustomData"', '"PerInstanceSMData"'),
    "rendering39": (UE58, {"Rendering": 39}, '"PerInstanceSMCustomData"', '"ClusterTree"'),
    "rendering40": (UE58, {"Rendering": 40}, None, '"PerInstanceSMCustomData"'),
    "main10": (UE50, {"FortniteMain": 10, "Editor": 23}, '"RenderDataIsCooked"', '"ClusterTree"'),
    "main11": (UE50, {"FortniteMain": 11, "Editor": 23}, None, '"RenderDataIsCooked"'),
    "editor24": (UE50, {"FortniteMain": 10, "Editor": 24}, None, '"RenderDataIsCooked"'),
    "main114": (UE58, {"FortniteMain": 114}, '"MeshPaintTextureIsCooked"', '"ClusterTree"'),
    "main115": (UE58, {"FortniteMain": 115}, '"MeshPaintTextureIsCooked"', '"ClusterTree"'),
    "main165": (UE58, {"FortniteMain": 165}, '"MeshPaintTextureIsCooked"', '"ClusterTree"'),
    "main166": (UE58, {"FortniteMain": 166}, None, '"MeshPaintTextureIsCooked"'),
    "mobile0": (UE58, {"Mobile": 0}, '"LODData"', None),
    "mobile1": (UE58, {"Mobile": 1}, None, '"ClusterTree"'),
    "release13": (UE58, {"Release": 13}, '"LODData"', None),
    "release14": (UE58, {"Release": 14}, None, '"ClusterTree"'),
    "ue5_1003": (UE50, {}, '"LODData"', None), "ue5_1004": (UE50, {}, None, '"ClusterTree"'),
}
for name, (engine, customs, absent, present) in MESH_VERSIONS.items():
    package_version = {"ue5": int(name[4:])} if name.startswith("ue5_") else {}

    @case("mesh/versions", engine.but(name, customs, **package_version))
    def _(p, absent=absent, present=present):
        for kind in MESHES:
            instance(p, f"{ENGINE}.{kind}", mesh_tail(p, [lod()], kind=kind))
        if absent:
            p.lacks(absent, export=3)
        if present:
            p.expect(present, export=3)


@case("mesh/legacy_lods", UE427)
def _(p):
    for lods in (i32(0), i32(1) + b"unread", i32(0) + b"more"):
        instance(p, ENGINE + ".StaticMeshComponent", lods)
    for kind in (*MESHES[1:], "SplineMeshComponent"):
        instance(p, f"{ENGINE}.{kind}", b"unread")
    p.expect('"LODData",["array",[]]')


@case("mesh/legacy_lods_cut", UE427)
def _(p):
    p.outcome(instance(p, ENGINE + ".StaticMeshComponent"), "error", "malformed_data")


def morph(strip=(0, 0), cooked=0, stripped=0, vertices=2, sections=(0, 1), generated=0, models=1,
          source="Fixture.fbx"):
    model = i32(stripped) + array([f32(1, 2, 3, 0, 0, 1) + i32(7)] * vertices) + i32(100)
    model += i32(len(sections), *sections) + i32(generated) + string(source)
    return u8(*strip) + i32(cooked) + array([model] * models)


for name, options in {"plain": {}, "no_models": {"models": 0}, "generated": {"generated": 1},
                      "empty": {"vertices": 0, "sections": (), "source": ""}}.items():
    @case(f"morph/{name}", *SOURCE_LAYOUTS)
    def _(p, options=options):
        instance(p, ENGINE + ".MorphTarget", morph(**options))
        p.expect('"MorphLODModels"')

for name, options in {"stripped": {"strip": (1, 0)}, "cooked": {"cooked": 1},
                      "vertices_stripped": {"stripped": 1}, "bad_flag": {"generated": 2}}.items():
    @case(f"morph/opaque_{name}", UE58)
    def _(p, options=options):
        instance(p, ENGINE + ".MorphTarget", morph(**options))
        p.lacks('"MorphLODModels"')


@case("morph/opaque_trailing", UE58)
def _(p):
    instance(p, ENGINE + ".MorphTarget", morph() + b"\0")
    p.lacks('"MorphLODModels"')


for name, change in {"editor22": {"Editor": 22}, "main210": {"FortniteMain": 210},
                     "main211": {"FortniteMain": 211}, "special7": {"SpecialProject": 7},
                     "special8": {"SpecialProject": 8}}.items():
    @case("morph/versions", UE57.but(name, change))
    def _(p, name=name):
        instance(p, ENGINE + ".MorphTarget", morph())
        known = name in ("main211", "special8")
        (p.expect if known else p.lacks)('"MorphLODModels"')


for name, tail in {
    "none": lambda p: i32(0),
    "two": lambda p: i32(2) + p.stream(p.tag("Count", "IntProperty", i32(4))) + p.stream(),
    "opaque": lambda p: i32(3) + p.stream(), "guid_marker": lambda p: i32(5),
}.items():
    @case(f"niagara_system/{name}", UE427, UE427.but("niagara50", {"Niagara": 50}),
          UE427.but("niagara51", {"Niagara": 51}), UE58)
    def _(p, name=name, tail=tail):
        marker = i32(2) if name == "guid_marker" else i32(0)
        instance(p, "/Script/Niagara.NiagaraSystem", tail(p), marker=marker)
        known = p.engine.ue5 == 0 and p.engine.has("Niagara", 51) and name in ("none", "two")
        (p.expect if known else p.lacks)('"EmitterCompiledData"')


# Skeletons and animations.

def skeleton(p, bones=2, poses=None, lookups=None):
    filtered = p.flags & 0x80000000
    out = i32(bones)
    for index in range(max(bones, 0)):
        out += p.fname(f"Bone{index}") + i32(index - 1)
        out += b"" if filtered else string(f"Bone {index}")
    if p.engine.ue5 < 1018:
        return out
    poses = bones if poses is None else poses
    if lookups is None:
        lookups = [(f"Bone{index}", index) for index in range(bones)]
    return out + array([f64(*range(10))] * poses) + array([p.fname(name) + i32(index)
                                                           for name, index in lookups])


@case("skeleton/bones", *UE5)
def _(p):
    p.asset(ENGINE + ".Skeleton", skeleton(p) + b"more", object_guid=guid(0x101))
    p.expect(p.ref("Bone1"))


@case("skeleton/no_bones", *UE5)
def _(p):
    p.asset(ENGINE + ".Skeleton", skeleton(p, 0))


@case("skeleton/filtered", *UE5)
def _(p):
    p.flags |= 0x80000000
    p.asset(ENGINE + ".Skeleton", skeleton(p))


@case("skeleton/legacy", *LEGACY)
def _(p):
    p.outcome(p.asset(ENGINE + ".Skeleton", skeleton(p)), "error", "unsupported_version")


for name, options in {
    "negative_bones": {"bones": -1, "poses": 0, "lookups": ()}, "pose_count": {"poses": 1},
    "lookup_count": {"lookups": [("Bone0", 0)]},
    "lookup_index": {"lookups": [("Bone0", 0), ("Bone1", 2)]},
    "lookup_negative": {"lookups": [("Bone0", -1), ("Bone1", 1)]},
    "lookup_name": {"lookups": [("Bone0", 0), ("Other", 1)]},
    "lookup_twice": {"lookups": [("Bone0", 0), ("Bone0", 0)]},
}.items():
    @case(f"skeleton/{name}", UE58)
    def _(p, options=options):
        p.outcome(p.asset(ENGINE + ".Skeleton", skeleton(p, **options)), "error", "malformed_data")


def animation(strip=(0, 0), tracks=0, compressed=0):
    out = guid(0x111) + u8(*strip)
    return out + (b"" if strip[0] & 1 else i32(tracks)) + u32(compressed)


for name, options in {"plain": {}, "stripped": {"strip": (1, 0)},
                      "class_stripped": {"strip": (0, 2)}}.items():
    @case(f"animation/{name}", *SOURCE_LAYOUTS)
    def _(p, options=options):
        p.asset(ENGINE + ".AnimSequence", animation(**options))
        p.expect("[273,274,275,276]")

for name, body, kind in (
    ("tracks_negative", animation(tracks=-1), "malformed_data"),
    ("tracks", animation(tracks=1), "unsupported_capability"),
    ("compressed", animation(compressed=1), "unsupported_capability"),
    ("compressed_flag", animation(compressed=2), "malformed_data"),
    ("trailing", animation() + b"\0", "malformed_data"),
    ("tracks_and_flag", animation(tracks=1, compressed=2), "unsupported_capability"),
):
    @case(f"animation/{name}", *SOURCE_LAYOUTS)
    def _(p, body=body, kind=kind):
        p.outcome(p.asset(ENGINE + ".AnimSequence", body), "error", kind)


@case("animation/old_version", UE427, UE56)
def _(p):
    p.outcome(p.asset(ENGINE + ".AnimSequence", animation()), "error", "unsupported_version")


for name, flags in (("cooked", 0x200), ("filtered", 0x80000000)):
    @case(f"animation/{name}", UE58)
    def _(p, name=name, flags=flags):
        p.flags |= flags
        export = p.asset(ENGINE + ".AnimSequence", animation())
        if name == "filtered":
            p.outcome(export, "error", "unsupported_capability")
        else:
            p.fails("unsupported_capability")


# Structs with their own serializers.

def key(size, value, *rest):
    """One curve key of a channel: value, tangents and weights, then its modes."""
    return (f32(value) if size == 28 else f64(value)) + f32(1, 2, 3, 4) + u8(1, 0, 0, 0, 2, 3, 0, 0)


def channel(p, double=False, times=(0, 10), values=(1, 2), numerator=24000, denominator=1,
            show=None):
    size = 32 if double else 28
    out = u8(1, 2) + u32(4) + array([i32(time) for time in times])
    out += u32(size) + array([key(size, value) for value in values])
    out += (f64 if double else f32)(5) + i32(1, numerator, denominator)
    show = p.engine.ue5 and p.engine.has("FortniteMain", 53) if show is None else show
    return out + (i32(1) if show else b"")


CHANNELS = (("MovieSceneFloatChannel", False), ("MovieSceneDoubleChannel", True))
for struct_name, double in CHANNELS:
    engines = UE5 if double else ALL

    @case(f"channel/{struct_name}", *engines)
    def _(p, struct_name=struct_name, double=double):
        p.thing(p.native("V", struct_name, channel(p, double), "/Script/MovieScene"),
                p.native("E", struct_name, channel(p, double, (), ()), "/Script/MovieScene"))
        p.expect('"TickDenominator"')

    @case(f"channel/{struct_name}_without_show_curve",
          UE50.but("main52", {"FortniteMain": 52}), UE50.but("main53", {"FortniteMain": 53}),
          UE50.but("scene12", {"FortniteMain": 52, "MovieScene": 12}))
    def _(p, struct_name=struct_name, double=double):
        p.thing(p.native("V", struct_name, channel(p, double), "/Script/MovieScene"))
        shown = p.engine.has("FortniteMain", 53)
        (p.expect if shown else p.lacks)('"ShowCurve"')
        p.expect('"TickDenominator"')

    @case(f"channel/{struct_name}_unknown_version",
          UE50.but("old", {"FortniteMain": 52, "MovieScene": 11}),
          UE427.but("old_ue4", {"MovieScene": 11}))
    def _(p, struct_name=struct_name, double=double):
        p.rejected = True
        p.thing(p.native("V", struct_name, channel(p, double), "/Script/MovieScene"))

    for name, options in {
        "counts_differ": {"values": (1,)}, "unordered": {"times": (10, 0)},
        "same_time": {"times": (4, 4)}, "denominator_zero": {"denominator": 0},
        "denominator_negative": {"denominator": -1},
    }.items():
        @case(f"channel/{struct_name}_{name}", *(UE427, UE58)[double:],
              UE50.but("main52", {"FortniteMain": 52}))
        def _(p, struct_name=struct_name, double=double, name=name, options=options):
            p.rejected = name != "same_time"
            p.thing(p.native("V", struct_name, channel(p, double, **options),
                             "/Script/MovieScene"))


@case("channel/double_in_ue4", UE427)
def _(p):
    p.rejected = True
    p.thing(p.native("V", "MovieSceneDoubleChannel", channel(p, True), "/Script/MovieScene"))


@case("channel/cut", UE427, UE50.but("main52", {"FortniteMain": 52}), UE58)
def _(p):
    p.rejected = True
    p.thing(p.native("V", "MovieSceneFloatChannel", channel(p)[:-1], "/Script/MovieScene"))


@case("channel/stride", UE427, UE58)
def _(p):
    p.rejected = True
    data = channel(p).replace(u32(28), u32(32), 1)
    p.thing(p.native("V", "MovieSceneFloatChannel", data, "/Script/MovieScene"))


@case("rich_curve_key/plain")
def _(p):
    p.thing(p.native("V", "RichCurveKey", rich_key(1, 2), ENGINE))
    p.expect('"ArriveTangent"')


PIN_TYPES = {
    "plain": lambda p: pin_type(p), "array": lambda p: pin_type(p, 1),
    "set": lambda p: pin_type(p, 2), "map": lambda p: pin_type(p, 3, (0, 1, 0)),
    "flags": lambda p: pin_type(p, 0, reference=1, weak=1, const=1, wrapper=1, precision=1),
    "member": lambda p: pin_type(p, member=i32(p.import_(THING)) + p.fname("Run") + guid(0x121)),
}
BAD_PIN_TYPES = {
    "container": lambda p: pin_type(p, 4), "flag": lambda p: pin_type(p, reference=2),
    "category": lambda p: i32(9999, 0) + pin_type(p)[8:],
    "object": lambda p: pin_type(p)[:16] + i32(99) + pin_type(p)[20:],
    "member": lambda p: pin_type(p, member=i32(99) + p.fname("Run") + guid(1)),
    "terminal_object": lambda p: pin_type(p, 3)[:37] + i32(99) + pin_type(p, 3)[41:],
    "cut": lambda p: pin_type(p)[:-1], "cut_prefix": lambda p: pin_type(p)[:9],
    "cut_terminal": lambda p: pin_type(p, 3)[:30],
}
for table, group in ((PIN_TYPES, "pin_type"), (BAD_PIN_TYPES, "undecoded/pin_type")):
    for name, make in table.items():
        @case(f"{group}{'/' if table is PIN_TYPES else '_'}{name}", *ALL,
              UE50.but("release35", {"UE5Release": 35}), UE50.but("release36", {"UE5Release": 36}))
        def _(p, make=make, table=table):
            p.rejected = table is BAD_PIN_TYPES
            p.thing(p.native("V", "EdGraphPinType", make(p), ENGINE))
            if table is PIN_TYPES:
                p.expect('"PinCategory"')

for name, engine in {
    "framework30": UE58.but("old", {"Framework": 30}),
    "release31": UE58.but("old", {"Release": 31}),
    "no_release_stream": UE58.but("old", {"UE5Release": None}),
}.items():
    @case(f"undecoded/pin_type_{name}", engine)
    def _(p):
        p.rejected = True
        p.thing(p.native("V", "EdGraphPinType", pin_type(p), ENGINE))


# Property bags and instanced structs.

def bag_field(p, name, kind=3, containers=(), type_object=0, metadata=None, meta_class=0,
              key_kind=0, key_object=0, seed=0x131):
    name = p.fname(name) if isinstance(name, str) else i32(*name)
    out = i32(type_object) + guid(seed) + name + u8(kind) + u8(len(containers), *containers)
    if metadata is None:
        out += i32(0)
    else:
        entries = [(p.fname(each) if isinstance(each, str) else i32(*each)) + string(value)
                   for each, value in metadata]
        out += i32(1) + array(entries) + i32(meta_class)
    if p.engine.customs.get("PropertyBag") == 5:
        out += u64(2**63 + 1) + u8(key_kind) + i32(key_object)
    return out


def bag(p, fields, tags=(), size=None, extra=b""):
    value = p.stream(*tags) + extra
    return i32(1) + array(fields) + i32(len(value) if size is None else size) + value


def bag_property(p, payload):
    return p.native("V", "InstancedPropertyBag", payload)


@case("property_bag/values", *SOURCE_LAYOUTS)
def _(p):
    fields = [bag_field(p, "Count"), bag_field(p, "Names", 7, (1,), seed=1),
              bag_field(p, "Item", 12, (2, 1), p.import_(THING), seed=2),
              bag_field(p, "Shown", 1, (), 0, [("Tip", "A tip"), ("None", "")], 1)]
    p.thing(bag_property(p, bag(p, fields, [p.tag("Count", "IntProperty", i32(5))])),
            bag_property(p, i32(0)), bag_property(p, bag(p, [])))
    p.expect('["int",5]', "A tip")


for kind in range(22):
    @case(f"property_bag/kind_{kind:02}", *SOURCE_LAYOUTS)
    def _(p, kind=kind):
        p.rejected = kind > (17 if p.engine.customs["PropertyBag"] == 3 else 20)
        p.thing(bag_property(p, bag(p, [bag_field(p, "A", kind)])))


@case("property_bag/map", UE58)
def _(p):
    p.thing(bag_property(p, bag(p, [bag_field(p, "A", 3, (3,), key_kind=7,
                                              key_object=p.import_(THING))])))
    p.expect('["string","map"]')


BAD_BAGS = {
    "flag": lambda p: i32(2), "cut": lambda p: i32(1),
    "fields_negative": lambda p: i32(1, -1), "fields_past_end": lambda p: i32(1, 9),
    "fields_limit": lambda p: i32(1, 1000001),
    "same_name": lambda p: bag(p, [bag_field(p, "A"), bag_field(p, "A", seed=9)]),
    "bad_name": lambda p: bag(p, [bag_field(p, (9999, 0))]),
    "type_object": lambda p: bag(p, [bag_field(p, "A", type_object=99)]),
    "three_containers": lambda p: bag(p, [bag_field(p, "A", containers=(1, 1, 1))]),
    "container_0": lambda p: bag(p, [bag_field(p, "A", containers=(0,))]),
    "container_4": lambda p: bag(p, [bag_field(p, "A", containers=(4,))]),
    "metadata_name": lambda p: bag(p, [bag_field(p, "A", metadata=[((9999, 0), "x")])]),
    "meta_class": lambda p: bag(p, [bag_field(p, "A", metadata=[], meta_class=99)]),
    "size_negative": lambda p: bag(p, [], size=-1), "size_past_end": lambda p: bag(p, [], size=99),
    "size_short": lambda p: bag(p, [], size=4), "trailing": lambda p: bag(p, [], extra=b"\0"),
    "after": lambda p: bag(p, []) + b"\0",
    "name_and_kind": lambda p: bag(p, [bag_field(p, (9999, 0), 99)]),
    "kind_and_containers": lambda p: bag(p, [bag_field(p, "A", 99, (1, 1, 1))]),
    "object_and_kind": lambda p: bag(p, [bag_field(p, "A", 99, type_object=99)]),
}
for name, make in BAD_BAGS.items():
    @case(f"undecoded/property_bag_{name}", *SOURCE_LAYOUTS)
    def _(p, make=make):
        p.rejected = True
        p.thing(bag_property(p, make(p)))


@case("undecoded/property_bag_container_3", UE57)
def _(p):
    p.rejected = True
    p.thing(bag_property(p, bag(p, [bag_field(p, "A", containers=(3,))])))


for name, options in {"key_kind": {"key_kind": 21}, "key_object": {"key_object": 99}}.items():
    @case(f"undecoded/property_bag_{name}", UE58)
    def _(p, options=options):
        p.rejected = True
        p.thing(bag_property(p, bag(p, [bag_field(p, "A", **options)])))

for version in (None, 2, 4, 6):
    @case("undecoded/property_bag_version", UE58.but(f"bag{version}", {"PropertyBag": version}))
    def _(p):
        p.rejected = True
        p.thing(bag_property(p, i32(0)))


@case("undecoded/property_bag_package_version", UE427, UE50, UE56)
def _(p):
    p.rejected = True
    p.thing(bag_property(p, i32(0)))


def instanced(struct_index, payload, size=None):
    return i32(struct_index, len(payload) if size is None else size) + payload


def script_struct(p, path):
    return p.import_(path, CORE + ".ScriptStruct")


INSTANCED = {
    "null": lambda p: instanced(0, b""),
    "int_point": lambda p: instanced(script_struct(p, CORE + ".IntPoint"), i32(3, 4)),
    "guid": lambda p: instanced(script_struct(p, CORE + ".Guid"), guid(0x141)),
    "vector": lambda p: instanced(script_struct(p, CORE + ".Vector"), f64(1, 2, 3)),
    "vector2f": lambda p: instanced(script_struct(p, CORE + ".Vector3f"), f32(1, 2, 3)),
    "pin_type": lambda p: instanced(script_struct(p, ENGINE + ".EdGraphPinType"), pin_type(p)),
    "frame_number": lambda p: instanced(script_struct(p, CORE + ".FrameNumber"), i32(7)),
    "slate_vector": lambda p: instanced(
        script_struct(p, "/Script/SlateCore.DeprecateSlateVector2D"), f32(1, 2)),
    "soft_path": lambda p: instanced(
        script_struct(p, CORE + ".SoftObjectPath"), soft_path(p, "/Game/A", "A")),
    "soft_class": lambda p: instanced(
        script_struct(p, CORE + ".SoftClassPath"), soft_path(p, "/Game/A", "A_C")),
    "rich_curve_key": lambda p: instanced(
        script_struct(p, ENGINE + ".RichCurveKey"), rich_key(1, 2)),
    "property_bag": lambda p: instanced(
        script_struct(p, CORE + ".InstancedPropertyBag"), bag(p, [bag_field(p, "A")])),
    "instanced": lambda p: instanced(
        script_struct(p, "/Script/CoreUObject.InstancedStruct"),
        instanced(script_struct(p, CORE + ".IntPoint"), i32(3, 4))),
    "tagged": lambda p: instanced(script_struct(p, "/Script/Fixture.Row"),
                                  p.stream(p.tag("Count", "IntProperty", i32(5)))),
}
for name, make in INSTANCED.items():
    @case(f"instanced_struct/{name}", *SOURCE_LAYOUTS)
    def _(p, make=make):
        p.thing(p.native("V", "InstancedStruct", make(p)),
                p.tag("A", f"ArrayProperty({struct_type('InstancedStruct')})",
                      array([make(p)] * 2), flags=8))
        p.expect('["instanced_struct",')

BAD_INSTANCED = {
    "null_with_payload": lambda p: instanced(0, b"\1\2"),
    "size_negative": lambda p: instanced(0, b"", -1),
    "size_past_end": lambda p: instanced(0, b"", 9),
    "bad_type": lambda p: instanced(99, b""),
    "bad_type_and_size": lambda p: instanced(99, b"", -1),
    "too_long": lambda p: instanced(script_struct(p, CORE + ".IntPoint"), i32(3, 4, 5)),
    "cut": lambda p: instanced(script_struct(p, CORE + ".IntPoint"), i32(3)),
    "unknown": lambda p: instanced(script_struct(p, "/Script/Fixture.Row"), b"\1\2\3"),
    "tagged_trailing": lambda p: instanced(script_struct(p, "/Script/Fixture.Row"),
                                           p.stream() + b"\0"),
    "tagged_empty": lambda p: instanced(script_struct(p, "/Script/Fixture.Row"), b""),
}
for name, make in BAD_INSTANCED.items():
    @case(f"undecoded/instanced_struct_{name}", UE58)
    def _(p, make=make):
        p.rejected = True
        p.thing(p.native("V", "InstancedStruct", make(p)))


@case("undecoded/instanced_struct_version", UE427, UE50, UE56,
      UE58.but("instanced1", {"InstancedStruct": 1}),
      UE58.but("instanced_none", {"InstancedStruct": None}))
def _(p):
    p.rejected = True
    p.thing(p.native("V", "InstancedStruct", instanced(0, b"")))


for depth in (31, 32, 33, 62, 63, 64, 65):
    @case(f"depth/instanced_structs_{depth}", UE58)
    def _(p, depth=depth):
        kind = script_struct(p, CORE + ".InstancedStruct")
        value = instanced(0, b"")
        for _ in range(depth - 1):
            value = instanced(kind, value)
        p.rejected = depth > 64
        p.thing(p.native("V", "InstancedStruct", value))

    @case(f"depth/property_bags_{depth}", UE58)
    def _(p, depth=depth):
        value = i32(0)
        for _ in range(depth - 1):
            value = bag(p, [], [bag_property(p, value)])
        p.rejected = depth > 64
        p.thing(bag_property(p, value))


# Structs whose short name is known under another module.

for struct_name in ("PerPlatformFloat", "PerPlatformInt", "ExpressionInput", "ScalarMaterialInput",
                    "SkeletalMeshSamplingLODBuiltData", "GameplayTagContainer", "EdGraphPinType",
                    "Spline", "KeyHandleMap", "UniversalObjectLocatorFragment",
                    "NiagaraVariableCommonReference", "Vector3f", "MovieSceneFrameRange"):
    @case(f"undecoded/other_module_{struct_name}", UE58)
    def _(p, struct_name=struct_name):
        p.rejected = True
        p.thing(p.native("V", struct_name, bytes(range(1, 24)), "/Script/Fixture"))


# Niagara's shader parameters and variables.

SHADER = "/Script/NiagaraShader"


def shader_function(p, extra=b""):
    out = p.fname("Sample") + string("Sample_1")
    out += array([p.fname("Key") + p.fname("Value")])
    if p.engine.ue5 and p.engine.has("Niagara", 77):
        out += array([p.fname("In") + i32(0)]) + array([p.fname("Out") + i32(1)])
    if p.engine.ue5 and p.engine.has("Niagara", 91):
        out += pack("H", 0x1234)
    return out + extra


def shader_parameters(p):
    out = string("Symbol") + string("ClassName")
    return out + (array([shader_function(p)] * 2) if p.engine.has("Niagara", 55) else b"")


SHADER_ENGINES = [*ALL] + [
    engine.but(f"{engine.name}_niagara{version}", {"Niagara": version})
    for engine, versions in ((UE427, (None, 54, 55, 68)),
                             (UE57, (None, 54, 55, 76, 77, 90, 91, 93)))
    for version in versions]


@case("niagara_shader/parameters", *SHADER_ENGINES)
def _(p):
    p.thing(p.native("V", "NiagaraDataInterfaceGPUParamInfo", shader_parameters(p), SHADER),
            p.native("F", "NiagaraDataInterfaceGeneratedFunction", shader_function(p), SHADER))
    p.expect('"DataInterfaceHLSLSymbol"', '"Specifiers"')


@case("undecoded/niagara_shader_version", UE427.but("niagara69", {"Niagara": 69}),
      UE58.but("niagara94", {"Niagara": 94}))
def _(p):
    p.rejected = True
    p.thing(p.native("V", "NiagaraDataInterfaceGPUParamInfo", shader_parameters(p), SHADER))


for name, make in {
    "definition": lambda p: i32(9999, 0) + shader_function(p)[8:],
    "specifier_key": lambda p: p.fname("A") + string("B") + i32(1, 9999, 0) + p.fname("C")
    + bytes(10),
    "specifier_value": lambda p: p.fname("A") + string("B") + i32(1) + p.fname("C")
    + i32(9999, 0) + bytes(10),
    "variadic_name": lambda p: p.fname("A") + string("B") + i32(0, 1, 9999, 0, 0, 0) + bytes(2),
    "variadic_object": lambda p: p.fname("A") + string("B") + i32(0, 1) + p.fname("C")
    + i32(99, 0) + bytes(2),
    "trailing": lambda p: shader_function(p, b"\0"), "cut": lambda p: shader_function(p)[:-1],
}.items():
    @case(f"undecoded/niagara_function_{name}", UE58)
    def _(p, make=make):
        p.rejected = True
        p.thing(p.native("V", "NiagaraDataInterfaceGeneratedFunction", make(p), SHADER))


NIAGARA = "/Script/Niagara"
VARIABLES = ("NiagaraVariableBase", "NiagaraVariable", "NiagaraVariableWithOffset")


def variable(p, kind="NiagaraVariable", name="Speed", data=b"\1\2", type_tags=None):
    if type_tags is None:
        type_tags = [p.tag("UnderlyingType", "UInt16Property", pack("H", 2))]
    out = (p.fname(name) if isinstance(name, str) else i32(*name)) + p.stream(*type_tags)
    if kind == "NiagaraVariable":
        out += i32(len(data)) + data
    return out + (i32(72) if kind == "NiagaraVariableWithOffset" else b"")


for kind in VARIABLES:
    @case(f"undecoded/niagara_{kind}_without_owner", UE50)
    def _(p, kind=kind):
        p.rejected = True
        p.thing(p.native("V", kind, variable(p, kind), NIAGARA))

    @case(f"niagara_variable/{kind}", *ALL, UE427.but("niagara64", {"Niagara": 64}))
    def _(p, kind=kind):
        each = variable(p, kind)
        spec = struct_type(kind, NIAGARA)
        p.thing(p.native("V", kind, each, NIAGARA),
                p.struct_array("A", kind, [each, each], NIAGARA) if p.engine.legacy_tags else
                p.tag("A", f"ArrayProperty({spec})", array([each, each]), flags=8),
                p.native("Again", kind, each, NIAGARA))
        p.expect('"TypeDefHandle"')

    @case(f"niagara_variable/{kind}_containers", *UE5)
    def _(p, kind=kind):
        each, spec = variable(p, kind), struct_type(kind, NIAGARA)
        p.thing(p.tag("M", f"MapProperty({spec},{spec})", i32(0, 1) + each + each, flags=8),
                p.tag("S", f"SetProperty({spec})", i32(0, 1) + each, flags=8))
        p.expect('"TypeDefHandle"')

    @case(f"niagara_variable/{kind}_tagged", UE427.but("niagara63", {"Niagara": 63}),
          UE58.but("ue5_niagara63", {"Niagara": 63}))
    def _(p, kind=kind):
        p.thing(p.tag("V", struct_type(kind, NIAGARA), p.stream(p.tag(
            "Name", "NameProperty", p.fname("Speed")))))
        p.lacks('"TypeDefHandle"')

    @case(f"undecoded/niagara_{kind}_name", UE427, UE50, UE58)
    def _(p, kind=kind):
        p.rejected = True
        p.thing(p.native("V", kind, variable(p, kind, (9999, 0)), NIAGARA))

    @case(f"undecoded/niagara_{kind}_cut", UE427, UE50, UE58)
    def _(p, kind=kind):
        p.rejected = True
        p.thing(p.native("V", kind, variable(p, kind)[:-1], NIAGARA))


for count in (-1, 9, 1000001):
    @case(f"undecoded/niagara_data_{count}", UE427, UE58)
    def _(p, count=count):
        p.rejected = True
        p.thing(p.native("V", "NiagaraVariable", variable(p, data=b"")[:-4] + i32(count), NIAGARA))

for depth in (30, 31, 32, 33, 62, 63, 64, 65):
    @case(f"depth/niagara_variables_{depth}", UE427, UE58)
    def _(p, depth=depth):
        # What lies past the limit is an undecoded value, an error or a tagged reading.
        p.allow_raw = True
        value = variable(p, "NiagaraVariableBase", type_tags=[])
        for _ in range(depth - 1):
            value = variable(p, "NiagaraVariableBase", type_tags=[
                p.native("In", "NiagaraVariableBase", value, NIAGARA)])
        p.thing(p.native("V", "NiagaraVariableBase", value, NIAGARA))


# Containers whose struct names the older tags leave out, known from the class that owns them.

def layer(p):
    return p.stream(p.tag("Layer", "NameProperty", p.fname("Grass")))


STRUCT, NAME, OBJECT, TEXT = "StructProperty", "NameProperty", "ObjectProperty", "TextProperty"
OWNED = {
    "layers": ("/Script/Landscape.LandscapeComponent", "LayersData", STRUCT, STRUCT,
               lambda p: guid(0x151), layer),
    "overrides": ("/Script/Niagara.NiagaraComponent", "InstanceParameterOverrides", STRUCT, STRUCT,
                  lambda p: variable(p, VARIABLES[0]), layer),
    "bound_pins": ("/Script/NiagaraEditor.NiagaraNodeFunctionCall", "BoundPinNames", STRUCT, NAME,
                   lambda p: guid(0x151), lambda p: p.fname("Pin")),
    "assignment_pins": ("/Script/NiagaraEditor.NiagaraNodeAssignment", "BoundPinNames", STRUCT,
                        NAME, lambda p: guid(0x151), lambda p: p.fname("Pin")),
    "script_variables": ("/Script/NiagaraEditor.NiagaraGraph", "VariableToScriptVariable", STRUCT,
                         OBJECT, variable, lambda p: i32(1)),
    "default_pins": ("/Script/NiagaraEditor.NiagaraNodeParameterMapGet",
                     "PinOutputToPinDefaultPersistentId", STRUCT, STRUCT,
                     lambda p: guid(0x151), lambda p: guid(0x161)),
}
STRUCT_OWNED = {
    "bindings": ("LevelSequenceBindingReferences", "BindingIdToReferences", STRUCT, STRUCT,
                 lambda p: guid(0x151), layer),
    "redirects": ("NiagaraUserRedirectionParameterStore", "UserParameterRedirects", STRUCT, STRUCT,
                  variable, variable),
    "guid_mapping": ("NiagaraParameterStore", "ParameterGuidMapping", STRUCT, STRUCT, variable,
                     lambda p: guid(0x151)),
    "redirected_guid_mapping": ("NiagaraUserRedirectionParameterStore", "ParameterGuidMapping",
                                STRUCT, STRUCT, variable, lambda p: guid(0x151)),
    "inputs": ("NiagaraFunctionSignature", "InputDescriptions", STRUCT, TEXT,
               lambda p: variable(p, VARIABLES[0]), lambda p: p.text("Hint")),
    "outputs": ("NiagaraFunctionSignature", "OutputDescriptions", STRUCT, TEXT,
                lambda p: variable(p, VARIABLES[0]), lambda p: p.text("Hint")),
}


def owned(p, owner, field, body, kind="MapProperty", inner=""):
    """The container `field` in an object of class `owner` or in a struct of that name."""
    tag = p.tag(field, f"{kind}({inner})", body)
    if owner.startswith("/"):
        tail = modified(p) if owner.endswith("Component") else b""
        return instance(p, owner, tail, [tag])
    return p.thing(p.tag("Owner", struct_type(owner, NIAGARA), p.stream(tag)))


for name, (owner, field, key_kind, value_kind, make_key, make_value) in {
        **OWNED, **STRUCT_OWNED}.items():
    @case(f"legacy_owner/{name}", *LEGACY)
    def _(p, owner=owner, field=field, inner=f"{key_kind},{value_kind}", make_key=make_key,
          make_value=make_value):
        entry = make_key(p) + make_value(p)
        owned(p, owner, field, i32(0) + array([entry, entry]), inner=inner)
        p.expect('["map",[[')

    @case(f"legacy_owner/{name}_removed", *LEGACY)
    def _(p, owner=owner, field=field, inner=f"{key_kind},{value_kind}", make_key=make_key,
          make_value=make_value):
        entry = make_key(p) + make_value(p)
        owned(p, owner, field, array([make_key(p)]) + array([entry]), inner=inner)
        p.expect('["map",[[')

    for damage, change in {
        "removed_below_all": lambda key, value: i32(-2, 0),
        "trailing": lambda key, value: i32(0, 1) + key + value + b"\0",
        "cut": lambda key, value: i32(0, 2) + key + value,
        "removed_past_end": lambda key, value: i32(9999, 0),
        "count_negative": lambda key, value: i32(0, -1),
    }.items():
        @case(f"legacy_owner/{name}_{damage}", UE427)
        def _(p, owner=owner, field=field, inner=f"{key_kind},{value_kind}", make_key=make_key,
              make_value=make_value, change=change):
            p.rejected = True
            owned(p, owner, field, change(make_key(p), make_value(p)), inner=inner)

for name, (owner, field, inner, entry) in {
    "bad_name": ("/Script/NiagaraEditor.NiagaraNodeFunctionCall", "BoundPinNames",
                 f"{STRUCT},{NAME}", lambda p: guid(1) + i32(9999, 0)),
    "bad_object": ("/Script/NiagaraEditor.NiagaraGraph", "VariableToScriptVariable",
                   f"{STRUCT},{OBJECT}", lambda p: variable(p) + i32(99)),
    "bad_text": ("NiagaraFunctionSignature", "InputDescriptions", f"{STRUCT},{TEXT}",
                 lambda p: variable(p, VARIABLES[0]) + i32(0) + u8(4) + bytes(12)),
    "bad_stream": ("/Script/Landscape.LandscapeComponent", "LayersData", f"{STRUCT},{STRUCT}",
                   lambda p: guid(1) + i32(9999, 0)),
    "other_field": ("/Script/Landscape.LandscapeComponent", "OtherData", f"{STRUCT},{STRUCT}",
                    lambda p: guid(1) + layer(p)),
    "other_value": ("/Script/Landscape.LandscapeComponent", "LayersData", f"{STRUCT},{NAME}",
                    lambda p: guid(1) + p.fname("A")),
}.items():
    @case(f"legacy_owner/{name}", *LEGACY)
    def _(p, owner=owner, field=field, inner=inner, entry=entry):
        p.rejected = True
        owned(p, owner, field, i32(0) + array([entry(p)]), inner=inner)


@case("legacy_owner/null_object", *LEGACY)
def _(p):
    owned(p, "/Script/NiagaraEditor.NiagaraGraph", "VariableToScriptVariable",
          i32(0, 1) + variable(p) + i32(0), inner=f"{STRUCT},{OBJECT}")


@case("legacy_owner/tagged_variables", UE427.but("niagara63", {"Niagara": 63}))
def _(p):
    owned(p, "/Script/NiagaraEditor.NiagaraGraph", "VariableToScriptVariable",
          i32(0, 1) + layer(p) + i32(0), inner=f"{STRUCT},{OBJECT}")


@case("legacy_owner/guid_set", *LEGACY)
def _(p):
    owned(p, "LevelSequenceBindingReferences", "AnimSequenceInstances",
          i32(1) + guid(1) + i32(1) + guid(0x171), "SetProperty", STRUCT)
    p.expect("[369,370,371,372]")


@case("legacy_owner/guid_set_removed_negative", *LEGACY)
def _(p):
    p.rejected = True
    owned(p, "LevelSequenceBindingReferences", "AnimSequenceInstances",
          i32(-1, 1) + guid(1), "SetProperty", STRUCT)


@case("legacy_owner/current_tags", *UE5)
def _(p):
    guid_kind, layer_kind = struct_type("Guid"), struct_type("Layer", "/Script/Landscape")
    owned(p, "/Script/Landscape.LandscapeComponent", "LayersData",
          i32(0, 1) + guid(1) + layer(p), inner=f"{guid_kind},{layer_kind}")


for depth in (60, 61, 62, 63, 64):
    @case(f"depth/legacy_owner_{depth}", UE427)
    def _(p, depth=depth):
        # Recovery stops at the depth limit and leaves the container as it was.
        p.allow_raw = True
        tag = p.tag("BindingIdToReferences", f"MapProperty({STRUCT},{STRUCT})",
                    i32(0, 1) + guid(1) + layer(p))
        value = p.stream(p.tag("Owner", struct_type("LevelSequenceBindingReferences"),
                               p.stream(tag)))
        p.export(THING, "Thing", nested_structs(p, depth, value) + i32(0))


RECORD_OWNERS = {
    "/Script/NiagaraEditor.NiagaraScriptVariable": [("Variable", False, 1)],
    "/Script/NiagaraEditor.NiagaraNodeInput": [("Input", False, 1)],
    "/Script/NiagaraEditor.NiagaraNodeOutput": [("Outputs", True, 1)],
    "/Script/NiagaraEditor.NiagaraNodeAssignment": [("AssignmentTargets", True, 1)],
    "/Script/NiagaraEditor.NiagaraNodeSelect": [("OutputVars", True, 1)],
    "/Script/Niagara.NiagaraParameterCollection": [("Parameters", True, 1)],
    "NiagaraFunctionSignature": [("Inputs", True, 1), ("Outputs", True, 0), ("Outputs", True, 1),
                                 ("NoDefaultValueInputs", True, 0)],
    "NiagaraVMExecutableData": [("BakedRapidIterationParameters", True, 1),
                                ("StaticVariablesWritten", True, 1), ("Attributes", True, 0),
                                ("AttributesWritten", True, 0)],
    "NiagaraParameters": [("Parameters", True, 1)],
    "VMExternalFunctionBindingInfo": [("VariadicInputs", True, 0), ("VariadicOutputs", True, 0)],
    "NiagaraParameterStore": [("SortedParameterOffsets", True, 2)],
    "NiagaraUserRedirectionParameterStore": [("SortedParameterOffsets", True, 2)],
    "NiagaraVariableAttributeBinding": [("ParamMapVariable", False, 0), ("RootVariable", False, 1)],
    "NiagaraCompilerTag": [("Variable", False, 1)], "NiagaraVariableInfo": [("Variable", False, 1)],
}


def record(p, owner, field, many, kind, change=lambda data: data):
    each = change(variable(p, kind))
    tag = p.struct_array(field, kind, [each, each]) if many else p.native(field, kind, each)
    if owner.startswith("/"):
        return instance(p, owner, b"", [tag])
    return p.thing(p.tag("Owner", struct_type(owner, NIAGARA), p.stream(tag)))


for owner, fields in RECORD_OWNERS.items():
    for field, many, kind in fields:
        name = f"{owner.rpartition('.')[2]}_{field}_{kind}"

        @case(f"legacy_record/{name}", *LEGACY)
        def _(p, owner=owner, field=field, many=many, kind=kind):
            record(p, owner, field, many, VARIABLES[kind])
            p.expect('"TypeDefHandle"')

        @case(f"legacy_record/{name}_wrong_kind", UE50)
        def _(p, owner=owner, field=field, many=many, kind=kind):
            p.allow_raw = True
            record(p, owner, field, many, VARIABLES[(kind + 2) % 3])

        @case(f"legacy_record/{name}_cut", UE50)
        def _(p, owner=owner, field=field, many=many, kind=kind):
            p.allow_raw = True
            record(p, owner, field, many, VARIABLES[kind], lambda data: data[:-1])

for name, make in {
    "not_an_array": lambda p: p.tag("Outputs", "IntProperty", i32(5)),
    "of_other_type": lambda p: p.tag("Outputs", "ArrayProperty(IntProperty)", i32(1, 5)),
    "count_past_end": lambda p: p.tag("Outputs", f"ArrayProperty({STRUCT})", i32(9)),
    "bad_inner_tag": lambda p: p.tag("Outputs", f"ArrayProperty({STRUCT})", i32(1, 9999, 0)),
    "trailing": lambda p: p.struct_array("Outputs", VARIABLES[1], [variable(p) + b"\0"]),
    "no_inner_tag": lambda p: p.tag("Outputs", f"ArrayProperty({STRUCT})", array([variable(p)])),
}.items():
    @case(f"legacy_record/outputs_{name}", *LEGACY)
    def _(p, make=make):
        p.allow_raw = True
        instance(p, "/Script/NiagaraEditor.NiagaraNodeOutput", b"", [make(p)])


# Counts at and past the limits of one table.

LIMIT = 1000000


@case("limit/pins", UE58)
def _(p):
    p.outcome(p.asset(GRAPH + ".K2Node_CallFunction", i32(LIMIT)), "error", "resource_limit")


@case("limit/pins_past", UE58)
def _(p):
    p.outcome(p.asset(GRAPH + ".K2Node_CallFunction", i32(LIMIT + 1)), "error", "malformed_data")


for field in ("Exports", "Imports", "Names"):
    for name, count in (("at", LIMIT), ("past", LIMIT + 1), ("largest", 2**31 - 1)):
        @case(f"limit/{field.lower()}_{name}", UE427, UE58)
        def _(p, field=field, count=count):
            p.set[field + ".Count"] = count
            p.thing()
            p.fails("malformed_data")


for class_name, limit_kind in (("DataTable", None), ("CompositeDataTable", None),
                               ("CurveTable", None), ("StringTable", None),
                               ("UserDefinedEnum", None), ("Skeleton", None)):
    for name, count in (("negative", -1), ("past_end", 99), ("at", LIMIT), ("past", LIMIT + 1)):
        @case(f"limit/{class_name}_{name}", UE58)
        def _(p, class_name=class_name, count=count):
            head = string("") if class_name == "StringTable" else b""
            tail = u8(1) if class_name == "CurveTable" else b""
            p.outcome(p.asset(f"{ENGINE}.{class_name}", head + i32(count) + tail),
                      "error", "malformed_data")

for kind in ("IntProperty", "NameProperty", "StrProperty", "TextProperty", STRUCT, "BoolProperty"):
    for name, count in (("at", LIMIT), ("past", LIMIT + 1)):
        @case(f"limit/array_{kind}_{name}", UE427, UE58)
        def _(p, kind=kind, count=count):
            p.rejected = True
            inner = struct_type("Vector") if kind == STRUCT else kind
            head = p.tag("V", inner) if kind == STRUCT and p.engine.legacy_tags else b""
            p.thing(p.tag("V", f"ArrayProperty({inner})", i32(count) + head))

for name, body in {
    "units_at": i32(16 * 2**20), "units_past": i32(16 * 2**20 + 1),
    "wide_units_at": i32(-16 * 2**20), "wide_units_past": i32(-16 * 2**20 - 1),
    "smallest": i32(-2**31), "largest": i32(2**31 - 1),
}.items():
    @case(f"limit/string_{name}", UE427, UE58)
    def _(p, body=body):
        p.rejected = True
        p.thing(p.tag("V", "StrProperty", body))


# Damaged tables, curves, enums and structs.

for name, make in {
    "mode_3": lambda p: i32(0) + u8(3), "mode_255": lambda p: i32(0) + u8(255),
    "bad_mode_and_rows": lambda p: i32(-1) + u8(3), "trailing": lambda p: i32(0) + u8(0, 0),
    **{f"{name}_{mode}": lambda p, mode=mode, keys=keys: i32(1) + u8(mode) + p.fname("Row")
       + p.stream(keys(p, ("SimpleCurveKey", "RichCurveKey")[mode - 1]))
       for mode in (1, 2) for name, keys in {
           "keys_type": lambda p, kind: p.tag("Keys", "IntProperty", i32(1)),
           "keys_negative": lambda p, kind: p.tag(
               "Keys", f"ArrayProperty({struct_type(kind, ENGINE)})", i32(-1)),
           "keys_past_end": lambda p, kind: p.tag(
               "Keys", f"ArrayProperty({struct_type(kind, ENGINE)})", i32(3) + bytes(8)),
           "keys_limit": lambda p, kind: p.tag(
               "Keys", f"ArrayProperty({struct_type(kind, ENGINE)})", i32(LIMIT + 1)),
           "keys_trailing": lambda p, kind: p.tag(
               "Keys", f"ArrayProperty({struct_type(kind, ENGINE)})", i32(0, 0)),
       }.items()},
}.items():
    @case(f"curve_table/broken_{name}", UE58)
    def _(p, make=make):
        p.outcome(p.asset(ENGINE + ".CurveTable", make(p)), "error", "malformed_data")


@case("curve_table/rows_without_mode")
def _(p):
    p.asset(ENGINE + ".CurveTable", i32(1) + u8(0) + p.fname("Row") + p.stream())


for name, tags in {
    "row_struct_type": lambda p: [p.tag("RowStruct", "IntProperty", i32(1))],
    "row_struct_null": lambda p: [p.tag("RowStruct", "ObjectProperty", i32(0))],
    "row_struct_bad": lambda p: [p.tag("RowStruct", "ObjectProperty", i32(99))],
    "parents_type": lambda p: [p.tag("ParentTables", "IntProperty", i32(1))],
    "parents_of_ints": lambda p: [p.tag("ParentTables", "ArrayProperty(IntProperty)", i32(1, 1))],
    "parents_bad": lambda p: [p.tag("ParentTables", "ArrayProperty(ObjectProperty)", i32(1, 99))],
}.items():
    @case(f"data_table/{name}")
    def _(p, tags=tags):
        p.asset(ENGINE + ".CompositeDataTable", i32(0), tags(p))


for name, body in {"trailing": lambda p: i32(0) + b"\0", "row_name": lambda p: i32(1, 9999, 0),
                   "row_cut": lambda p: i32(2) + p.fname("A") + p.stream()}.items():
    @case(f"data_table/broken_{name}")
    def _(p, body=body):
        p.outcome(p.asset(ENGINE + ".DataTable", body(p)), "error", "malformed_data")

for name, form, under in (("form", 3, 0), ("underlying", 2, 8), ("form_and_underlying", 3, 8)):
    @case(f"enum/broken_{name}", UE58)
    def _(p, form=form, under=under):
        p.outcome(p.asset(ENGINE + ".UserDefinedEnum", enum_body(p, [], form, under)),
                  "error", "malformed_data")

for under in range(8):
    @case(f"enum/underlying_{under}", UE58)
    def _(p, under=under):
        p.asset(ENGINE + ".UserDefinedEnum", enum_body(p, [("Kind::A", 0)], 2, under))

for name, tag in {
    "not_a_map": lambda p: p.tag("DisplayNameMap", "IntProperty", i32(1)),
    "of_strings": lambda p: p.tag("DisplayNameMap", "MapProperty(NameProperty,StrProperty)",
                                  i32(0, 1) + p.fname("A") + string("x")),
    "of_int_keys": lambda p: p.tag("DisplayNameMap", "MapProperty(IntProperty,TextProperty)",
                                   i32(0, 1, 1) + p.text("x")),
}.items():
    @case(f"enum/display_names_{name}")
    def _(p, tag=tag):
        p.asset(ENGINE + ".UserDefinedEnum", enum_body(p, [("Kind::A", 0)], 2), [tag(p)])

for depth in (62, 63, 64, 65, 66):
    @case(f"depth/struct_fields_{depth}", UE58)
    def _(p, depth=depth):
        field = struct_field(p, "IntProperty", "Inner")
        for _ in range(depth):
            field = struct_field(p, "ArrayProperty", "Inner", tail=field)
        export = p.asset(CORE + ".UserDefinedStruct", struct_body(p, [field]))
        if depth > 63:
            p.outcome(export, "error", "malformed_data")

for name, field in {
    "metadata_negative": lambda p: p.fname("IntProperty") + p.fname("A") + u32(1) + i32(1, -1),
    "type_name": lambda p: i32(9999, 0) + bytes(60), "name": lambda p: p.fname("IntProperty"),
}.items():
    @case(f"struct/broken_field_{name}")
    def _(p, field=field):
        p.outcome(p.asset(CORE + ".UserDefinedStruct", struct_body(p, [field(p)])),
                  "error", "malformed_data")


# Soft paths that point past their table, and struct arrays with a wrong inner tag.

for name, index in (("negative", -1), ("past_end", 1)):
    @case(f"undecoded/soft_path_index_{name}", UE58)
    def _(p, index=index):
        p.rejected = True
        soft_path(p, "/Game/A", "A")
        p.thing(p.tag("V", "SoftObjectProperty", i32(index)),
                p.tag("A", "ArrayProperty(SoftObjectProperty)", i32(1, index)))

for name, make in {"package": lambda p: i32(9999, 0) + p.fname("A") + string(""),
                   "asset": lambda p: p.fname("/Game/A") + i32(9999, 0) + string("")}.items():
    @case(f"undecoded/soft_path_{name}", UE50.but("ue5_1007", ue5=1007), UE58)
    def _(p, make=make):
        p.rejected = True
        p.thing(p.tag("V", "SoftObjectProperty", make(p)))


@case("undecoded/soft_path_old_name", UE427)
def _(p):
    p.rejected = True
    p.thing(p.tag("V", "SoftObjectProperty", i32(9999, 0) + string("")))


for name, make in {
    "not_a_struct": lambda p: p.tag("V", f"ArrayProperty({STRUCT})",
                                    i32(1) + p.tag("V", "IntProperty", i32(5))),
    "trailing": lambda p: p.struct_array("V", "IntPoint", [i32(1, 2) + b"\0"]),
    "after": lambda p: p.tag("V", f"ArrayProperty({STRUCT})",
                             i32(1) + p.tag("V", "StructProperty(IntPoint)", i32(1, 2)) + b"\0"),
    "none": lambda p: p.tag("V", f"ArrayProperty({STRUCT})", i32(1) + p.fname("None")),
    "missing": lambda p: p.tag("V", f"ArrayProperty({STRUCT})", i32(0)),
}.items():
    @case(f"legacy_array/{name}", *LEGACY)
    def _(p, make=make):
        p.allow_raw = True
        p.thing(make(p))


@case("value/uint8_property", *UE5)
def _(p):
    p.thing(p.tag("V", "UInt8Property", u8(200)))
    p.expect('["uint",200]')


for kind in ("ArrayProperty", "SetProperty", "MapProperty", "MapProperty(IntProperty)",
             "OptionalProperty", "StructProperty", "EnumProperty", "ByteProperty"):
    @case(f"undecoded/without_parameters_{re.sub('[()]', '_', kind)}", UE58)
    def _(p, kind=kind):
        p.rejected = kind.startswith(("Array", "Set", "Map"))
        p.allow_raw = True
        p.thing(p.tag("V", kind, i32(0, 0)))


# The same class and row shapes again and again, which the parser reads by comparing headers.

def item(p, number, extra=False):
    tags = [p.tag("Count", "IntProperty", i32(number)),
            p.tag("Where", struct_type("Custom", "/Script/Fixture"),
                  p.stream(p.tag("X", "FloatProperty", f32(number)))),
            p.tag("Place", struct_type("Vector"), real(p, number, 1, 2), flags=8),
            p.tag("When", struct_type("DateTime"), i64(number), flags=8),
            p.tag("Id", struct_type("Guid"), guid(number), flags=8),
            p.tag("Label", "TextProperty", p.text(f"Row {number}")),
            p.tag("On", "BoolProperty", true=number % 3 == 0)]
    if extra:
        tags.insert(1, p.tag("Extra", "NameProperty", p.fname("More")))
    return tags


for name, shapes in {
    "same": [False] * 12, "alternating": [False, True] * 8, "late_change": [False] * 9 + [True] * 3,
    "one_odd": [False] * 5 + [True] + [False] * 5,
}.items():
    @case(f"repeated/rows_{name}")
    def _(p, shapes=shapes):
        rows = [p.fname("Row", number + 1) + p.stream(*item(p, number, extra))
                for number, extra in enumerate(shapes)]
        p.asset(ENGINE + ".DataTable", array(rows), [row_struct(p)])
        p.expect(f"Row {len(shapes) - 1}")

    @case(f"repeated/objects_{name}")
    def _(p, shapes=shapes):
        for number, extra in enumerate(shapes):
            p.thing(*item(p, number, extra), name=f"Thing{number}")
        p.expect(f"Row {len(shapes) - 1}", export=len(shapes))

    @case(f"repeated/structs_{name}")
    def _(p, shapes=shapes):
        p.thing(p.struct_array("Items", "Item", [
            p.stream(*item(p, number, extra)) for number, extra in enumerate(shapes)],
            "/Script/Fixture"))
        p.expect(f"Row {len(shapes) - 1}")


for name, change in {
    "size": lambda p, tags: tags[:5] + [p.tag("Label", "TextProperty", p.text("Longer than all"))],
    "damaged": lambda p, tags: tags[:2] + [p.tag("Place", struct_type("Vector"), b"\1", flags=8)],
    "shorter": lambda p, tags: tags[:3], "empty": lambda p, tags: [],
    "index": lambda p, tags: [p.tag("Count", "IntProperty", i32(5), index=2)] + tags[1:],
    "guid": lambda p, tags: [p.tag("Count", "IntProperty", i32(5), property_guid=guid(3))]
    + tags[1:],
    "type": lambda p, tags: [p.tag("Count", "Int64Property", i64(5))] + tags[1:],
}.items():
    @case(f"repeated/changed_{name}")
    def _(p, name=name, change=change):
        p.allow_raw = True
        rows = [item(p, number) for number in range(8)]
        rows[5] = change(p, rows[5])
        p.asset(ENGINE + ".DataTable", array([
            p.fname("Row", number) + p.stream(*tags) for number, tags in enumerate(rows)]))
        for number, tags in enumerate(rows):
            p.thing(*tags, name=f"Thing{number}")
        if name == "damaged" and p.engine.ue5:
            for export in (1, 7):
                p.outcome(export, "error", "malformed_data")


# Display names are found by the whole entry name, not by the part after the `::`.

for count in (2, 12):
    @case(f"enum/display_names_by_full_name_{count}")
    def _(p, count=count):
        names = [(f"Kind::E{index}", f"Shown {index}") for index in range(count)]
        twice = [*names, ("Kind::E0", "Second")]
        p.asset(ENGINE + ".UserDefinedEnum",
                enum_body(p, [*((name, i) for i, (name, _) in enumerate(names)), ("Kind::X", 99)],
                          2), [display_names(p, twice)])
        p.expect('],1,"Shown 1"]', '],99,null]')


for name, tail in {
    "metadata_name": lambda p: string("") + i32(0, 1) + string("K") + i32(1, 9999, 0) + string("v"),
    "metadata_cut": lambda p: string("") + i32(0, 2) + string("K") + i32(0),
    "metadata_negative": lambda p: string("") + i32(0, -1),
    "metadata_values_negative": lambda p: string("") + i32(0, 1) + string("K") + i32(-1),
    "trailing": lambda p: string_table(p, []) + b"\0",
}.items():
    @case(f"string_table/broken_{name}")
    def _(p, tail=tail):
        p.outcome(p.asset(ENGINE + ".StringTable", tail(p)), "error", "malformed_data")


@case("string_table/same_key_twice")
def _(p):
    p.asset(ENGINE + ".StringTable", string_table(
        p, [("A", "First", ""), ("A", "Second", "")],
        [("A", [("Speaker", "One")]), ("A", [("Speaker", "Two"), ("Speaker", "Three")])]))


for mode, kind in ((1, "simple"), (2, "rich")):
    @case(f"curve_table/no_keys_{kind}")
    def _(p, mode=mode):
        p.asset(ENGINE + ".CurveTable", i32(1) + u8(mode) + p.fname("Row") + p.stream())


# Structs again, under their older module and with damaged parts.

@case("struct_value/per_platform_engine_module", *UE5)
def _(p):
    for name in ("float", "int", "bool"):
        struct_name, _, make, _ = STRUCTS["per_platform_" + name]
        p.thing(p.native("V", struct_name, make(p), ENGINE), name=struct_name)
        p.expect('"OverridesSerialized"', export=len(p.exports))


@case("undecoded/per_platform_frame_rate_engine_module", *UE5)
def _(p):
    p.rejected = True
    p.thing(p.native("V", "PerPlatformFrameRate", i32(0, 30, 1, 0), ENGINE))


@case("undecoded/per_platform_name")
def _(p):
    p.rejected = True
    p.thing(p.native("V", "PerPlatformFloat", i32(0) + f32(1) + i32(1, 9999, 0) + f32(2)))


@case("undecoded/gameplay_tag_name")
def _(p):
    p.rejected = True
    p.thing(p.native("V", "GameplayTagContainer", i32(1, 9999, 0), "/Script/GameplayTags"))


@case("undecoded/gameplay_tag_name_in_array", *SOURCE_LAYOUTS)
def _(p):
    p.rejected = True
    kind = struct_type("GameplayTagContainer", "/Script/GameplayTags")
    p.thing(p.tag("V", f"ArrayProperty({kind})", i32(1, 1, 9999, 0), flags=8))


for name, change in {"name": {"Framework": 31}, "string": {"Framework": 30}}.items():
    @case(f"struct_value/material_input_{name}", UE427.but("framework", change))
    def _(p, name=name):
        label = p.fname("Input") if name == "name" else string("Input")
        p.thing(p.native("V", "ExpressionInput",
                         i32(1, 2) + label + i32(1, 1, 0, 0, 1), ENGINE))
        p.expect('"MaskA"')


@case("undecoded/material_input_string", UE427.but("framework30", {"Framework": 30}))
def _(p):
    p.rejected = True
    p.thing(p.native("V", "ExpressionInput", i32(1, 2, 99) + b"Input", ENGINE))


@case("undecoded/material_input_expression")
def _(p):
    p.rejected = True
    p.thing(p.native("V", "ExpressionInput",
                     i32(99, 2) + p.fname("Input") + i32(1, 1, 0, 0, 1), ENGINE))


@case("value/soft_path_without_asset", UE50.but("ue5_1007", ue5=1007), UE58)
def _(p):
    for asset, sub in (("None", ""), ("None", "Part"), ("A", ""), ("A", "Part")):
        p.thing(p.tag("V", "SoftObjectProperty",
                      p.fname("/Game/A") + p.fname(asset) + string(sub)), name=asset + sub)


# A good element followed by a damaged one, in each kind of container.

for table, engines in ((STRUCTS, ALL), (UE5_STRUCTS, UE5), (SOURCE_STRUCTS, SOURCE_LAYOUTS)):
    for name, (struct_name, module, make, _) in table.items():
        if name in ("key_handle_map", "date_time"):
            continue

        @case(f"second_element/{name}", UE427, UE58)
        def _(p, struct_name=struct_name, module=module, make=make):
            p.allow_raw = True
            kind, each = struct_type(struct_name, module), make(p)
            if p.engine.legacy_tags:
                p.thing(p.struct_array("A", struct_name, [each, each[:-1]], module))
                return
            for index, tag in enumerate((
                    p.tag("A", f"ArrayProperty({kind})", i32(2) + each + each[:-1], flags=8),
                    p.tag("S", f"SetProperty({kind})", i32(0, 2) + each + each[:-1], flags=8),
                    p.tag("M", f"MapProperty(IntProperty,{kind})",
                          i32(0, 2, 7) + each + i32(8) + each[:-1], flags=8),
                    p.tag("K", f"MapProperty({kind},IntProperty)",
                          i32(0, 2) + each + i32(7) + each[:-1], flags=8),
                    p.tag("T", f"ArrayProperty({kind})", array([each]) + b"\0", flags=8))):
                p.thing(tag, name=f"Thing{index}")
                p.want_exports[index] = None


for kind in VARIABLES:
    @case(f"second_element/{kind}", UE58)
    def _(p, kind=kind):
        p.allow_raw = True
        each, spec = variable(p, kind), struct_type(kind, NIAGARA)
        for index, body in enumerate((each[:-1], variable(p, kind, (9999, 0)), b"")):
            p.thing(p.tag("A", f"ArrayProperty({spec})", i32(2) + each + body, flags=8),
                    name=f"Thing{index}")
            p.want_exports[index] = None


for depth in (59, 60, 61, 62, 63, 64):
    for engine in (UE427, UE58):
        @case(f"depth/structs_in_sets_{depth}", engine)
        def _(p, depth=depth):
            p.allow_raw = True
            inner = p.stream(p.tag("A", "IntProperty", i32(5)))
            kind = STRUCT if p.engine.legacy_tags else struct_type("Custom", "/Script/Fixture")
            leaf = p.stream(p.tag("S", f"SetProperty({kind})", i32(0, 1) + inner))
            body = nested_structs(p, depth, leaf)
            export = p.export(THING, "Thing", (b"\0" if p.engine.ue5 else b"") + body + i32(0))
            p.want_exports[export - 1] = None

    @case(f"depth/repeated_vectors_{depth}", UE58)
    def _(p, depth=depth):
        p.allow_raw = True
        place = p.stream(p.tag("Place", struct_type("Vector"), f64(1, 2, 3)))
        leaf = p.stream(p.struct_array("Items", "Item", [place] * 3, "/Script/Fixture"))
        export = p.export(THING, "Thing", b"\0" + nested_structs(p, depth, leaf) + i32(0))
        p.want_exports[export - 1] = None


# Repetition where the headers match but a value does not, and more shapes than are remembered.

def references(p, *indices, count=None):
    return p.tag("Refs", "ArrayProperty(ObjectProperty)",
                 i32(len(indices) if count is None else count, *indices))


REPEATED_VALUES = {
    "references": lambda p, n: references(p, *[1] * (n % 4)),
    "references_short": lambda p, n: references(p, 1, count=2 if n == 5 else None),
    "references_long": lambda p, n: references(p, 1, 1, count=1 if n == 5 else None),
    "references_negative": lambda p, n: references(p, 1, count=-1 if n == 5 else None),
    "references_cut": lambda p, n: p.tag("Refs", "ArrayProperty(ObjectProperty)",
                                         b"\1" if n == 5 else i32(1, 1)),
    "strings": lambda p, n: p.tag("V", "StrProperty", string("x" * n)),
    "strings_damaged": lambda p, n: p.tag("V", "StrProperty",
                                          i32(9) + b"ab" if n == 5 else string("a")),
    "names": lambda p, n: p.tag("V", "NameProperty", i32(-1 if n == 5 else 0, 0)),
    "enums": lambda p, n: p.tag("V", "EnumProperty(Kind(/Script/Fixture),ByteProperty)",
                                i32(-1 if n == 5 else 0, 0)),
    "skipped": lambda p, n: p.tag("V", "IntProperty", b"", flags=0x20),
    "bytes": lambda p, n: p.tag("V", "ByteProperty", u8(n)),
    "uint32": lambda p, n: p.tag("V", "UInt32Property", u32(n)),
    "int64": lambda p, n: p.tag("V", "Int64Property", i64(-n)),
    "uint64": lambda p, n: p.tag("V", "UInt64Property", u64(2**64 - 1 - n)),
    "doubles": lambda p, n: p.tag("V", "DoubleProperty", f64(n / 3)),
    "colors": lambda p, n: p.native("V", "Color", u8(n, 1, 2, 3)),
    "linear_colors": lambda p, n: p.native("V", "LinearColor", f32(n, 1, 2, 3)),
    "points": lambda p, n: p.native("V", "IntPoint", i32(n, -n)),
    "rotators": lambda p, n: p.native("V", "Rotator", real(p, n, 1, 2)),
    "guids": lambda p, n: p.native("V", "Guid", guid(n)),
    "nested_rows": lambda p, n: p.struct_array("V", "Item", [
        p.stream(p.tag("X", "IntProperty", i32(each))) for each in range(n)], "/Script/Fixture"),
}
for name, make in REPEATED_VALUES.items():
    @case(f"repeated/{name}")
    def _(p, name=name, make=make):
        p.allow_raw = True
        rows = [make(p, number) for number in range(9)]
        p.asset(ENGINE + ".DataTable", array([
            p.fname("Row", number) + p.stream(tag) for number, tag in enumerate(rows)]))
        p.thing(p.struct_array("Items", "Item", [p.stream(tag) for tag in rows],
                               "/Script/Fixture"))
        for number, tag in enumerate(rows):
            p.thing(tag, name=f"Thing{number}")
        if name in ("references_short", "references_long", "references_negative",
                    "references_cut", "strings_damaged", "names", "enums"):
            for index in (0, 1, 7):
                p.want_exports[index] = None


def shape(p, number, width=1):
    return p.stream(*(p.tag(f"Field{number}_{each}", "IntProperty", i32(each))
                      for each in range(width)))


for name, shapes in {"five": [*range(5)] * 3, "twelve": [*range(12)] * 2,
                     "returning": [0, 1, 2, 3, 0, 4, 0, 5, 0, 1, 6, 0]}.items():
    @case(f"repeated/shapes_{name}")
    def _(p, shapes=shapes):
        rows = [shape(p, number) for number in shapes]
        p.asset(ENGINE + ".DataTable", array([
            p.fname("Row", number) + row for number, row in enumerate(rows)]))
        p.thing(p.struct_array("Items", "Item", rows, "/Script/Fixture"))
        for number, row in enumerate(rows):
            head = (b"\0" if p.engine.ue5 else b"") + row
            p.export(THING, f"Thing{number}", head + i32(0), script=(0, len(head)))


@case("repeated/many_struct_types", UE58)
def _(p):
    inner = p.stream(p.tag("X", "IntProperty", i32(5)))
    for number in range(2):
        p.thing(*(p.struct_array(f"V{each}", f"Type{each}", [inner, inner], "/Script/Fixture")
                  for each in range(70)), name=f"Thing{number}")


@case("repeated/mixed_classes")
def _(p):
    for number in range(3):
        for class_path in (THING, ENGINE + ".Actor", "/Script/Fixture.ItemDataAsset"):
            p.export(class_path, f"Object{number}{len(p.exports)}",
                     p.root(p.tag("Count", "IntProperty", i32(number))) + i32(0)
                     + (label(p) if class_path.endswith("Actor") else b""))


@case("undecoded/gameplay_second_tag_negative", *SOURCE_LAYOUTS)
def _(p):
    p.rejected = True
    kind = struct_type("GameplayTagContainer", "/Script/GameplayTags")
    p.thing(p.tag("V", f"ArrayProperty({kind})", i32(1, 2) + p.fname("A") + i32(-1, 0), flags=8))


@case("undecoded/instanced_struct_trailing_vector", *SOURCE_LAYOUTS)
def _(p):
    p.rejected = True
    p.thing(p.native("V", "InstancedStruct",
                     instanced(script_struct(p, CORE + ".Vector"), f64(1, 2, 3, 4))))


for depth in (20, 21, 22, 31, 32, 33, 62, 63, 64):
    @case(f"depth/instanced_rows_{depth}", UE58)
    def _(p, depth=depth):
        p.allow_raw = True
        kind = script_struct(p, "/Script/Fixture.Row")
        value = instanced(0, b"")
        for _ in range(depth):
            value = instanced(kind, p.stream(p.native("In", "InstancedStruct", value)))
        p.thing(p.native("V", "InstancedStruct", value))
        p.want_exports[0] = None


@case("struct_value/row_handle_with_other_field")
def _(p):
    p.thing(p.tag("V", struct_type("DataTableRowHandle", ENGINE), p.stream(
        p.tag("Other", "IntProperty", i32(1)), p.tag("RowName", "NameProperty", p.fname("Row")))))
    p.expect('["struct",', p.ref("Other"))
    p.lacks('["data_table_row_handle",')


@case("array/uint8_property", *UE5)
def _(p):
    p.thing(p.tag("V", "ArrayProperty(UInt8Property)", i32(3) + u8(1, 2, 200)))
    p.expect('["uint",200]')


@case("value/delegate_with_binary_flag", UE57, UE58)
def _(p):
    p.allow_raw = True
    p.thing(p.tag("D", "DelegateProperty", i32(1) + p.fname("OnEvent"), flags=8),
            p.tag("M", "MulticastInlineDelegateProperty", i32(1, 1) + p.fname("OnEvent"), flags=8))


@case("pins/filtered", UE427, UE58)
def _(p):
    p.flags |= 0x80000000
    p.outcome(node(p, i32(0)), "error", "unsupported_capability")


@case("pins/filtered_and_old", UE56.but("ue5_1014", ue5=1014))
def _(p):
    p.flags |= 0x80000000
    p.outcome(node(p, i32(0)), "error", "unsupported_capability")


@case("pins/default_value_bad_utf16", UE427, UE58)
def _(p):
    p.outcome(node(p, array([pin(p, default=i32(-2) + b"\0\xd8\0\0")])), "error", "malformed_data")


@case("legacy_owner/tagged_keys", UE427.but("niagara63", {"Niagara": 63}))
def _(p):
    # Before Niagara version 64 the variable is an ordinary struct, but the GUID is not.
    owned(p, "NiagaraParameterStore", "ParameterGuidMapping",
          i32(0, 1) + layer(p) + guid(0x151), inner=f"{STRUCT},{STRUCT}")
    p.expect("[337,338,339,340]")


# A recovered container holds plain texts only, so a formatted one leaves the whole container raw.
for name, make in {
    "text_format": lambda p: p.text_format(2, p.text("{0}"), [text_argument(p, "a")]),
    "text_format_with_modifier": lambda p: p.text_format(
        2, p.text("{0}|plural(one=a,other=b)"), [text_argument(p, "a")]),
}.items():
    @case(f"legacy_owner/{name}", *LEGACY)
    def _(p, make=make):
        p.rejected = True
        owned(p, "NiagaraFunctionSignature", "InputDescriptions",
              i32(0, 1) + variable(p, VARIABLES[0]) + make(p), inner=f"{STRUCT},{TEXT}")
        p.expect('["legacy_container_element_without_type_information"]')


@case("limit/repeated_references_past", UE58)
def _(p):
    # As many bytes as the count asks for, so that only the limit rejects it.
    rows = [references(p, 1), references(p, 1), references(p, *[1] * (LIMIT + 1))]
    p.outcome(p.asset(ENGINE + ".DataTable", array([
        p.fname("Row", n) + p.stream(row) for n, row in enumerate(rows)])),
        "error", "malformed_data")


for width in (655, 656):
    @case(f"repeated/wide_{width}", UE58)
    def _(p, width=width):
        # 25 bytes a header and 8 for the end: the first row fits in 16 KiB, the second does not.
        row = shape(p, 0, width)
        p.asset(ENGINE + ".DataTable", array([p.fname("Row", n) + row for n in range(3)]))


for name, kind, body in (
        ("value", STRUCT, lambda p: bytes(4)),
        ("array", f"ArrayProperty({STRUCT})", lambda p: i32(1, 7)),
        ("array_second_bad", f"ArrayProperty({STRUCT})", lambda p: i32(2) + p.stream() + i32(7)),
        ("set", f"SetProperty({STRUCT})", lambda p: i32(0, 1, 7)),
        ("map", f"MapProperty({STRUCT},{STRUCT})", lambda p: i32(0, 1, 7, 8))):
    for flags in (0, 8):
        @case(f"undecoded/unnamed_struct_{name}_flags{flags}", UE57, UE58)
        def _(p, kind=kind, body=body, flags=flags):
            p.rejected = True
            p.thing(p.tag("V", kind, body(p), flags=flags))


# Two rules that meet in one value.

@case("combined/element_without_bytes", *SOURCE_LAYOUTS)
def _(p):
    # The only struct that is saved as nothing: the value starts where its key starts.
    kind = struct_type("KeyHandleMap", ENGINE)
    p.thing(p.tag("V", f"MapProperty({kind},StrProperty)", i32(0, 1) + string("hello"), flags=8))
    p.expect('["map",[[["native_struct",[]],["string","hello"]]]]')


@case("combined/declined_in_array_and_optional", *SOURCE_LAYOUTS)
def _(p):
    # Under a filter that declines `N`, only the array's element becomes a raw value.
    kind = struct_type("Payload", "/Script/Fixture")
    inner = p.stream(p.tag("N", "IntProperty", i32(7)))
    p.thing(p.tag("A", f"ArrayProperty({kind})", array([inner])),
            p.tag("O", f"OptionalProperty({kind})", i32(1) + inner))


@case("combined/failure_after_removed_element", *SOURCE_LAYOUTS)
def _(p):
    p.rejected = True
    kind = struct_type("Vector3f")
    p.thing(p.tag("S", f"SetProperty({kind})", i32(1) + f32(1, 2, 3) + i32(-1), flags=8))
    p.expect("Property.S.Elements.Count", '"decoder_rejected"')


@case("combined/text_retry_that_fails", *SOURCE_LAYOUTS)
def _(p):
    # The first history stays the reason, and the next property gets its own budget.
    p.allow_raw = True
    kind = struct_type("Vector3f")
    text = p.text_format(2, p.text("<{0}>"), [text_argument(p, "in")])
    p.thing(p.tag("M", f"MapProperty({kind},{TEXT})",
                  i32(0, 2) + f32(1, 2, 3) + text + f32(4, 5, 6) + i32(0) + u8(77), flags=8),
            p.tag("After", TEXT, text))
    p.expect('["unsupported_text_history",2]', '"<in>"')


@case("combined/raw_then_error", *SOURCE_LAYOUTS)
def _(p):
    # What made the first value raw must not turn the next failure into a raw value too.
    kind = struct_type("Unknown", "/Script/Fixture")
    p.outcome(p.thing(p.tag("N", f"ArrayProperty({kind})", array([p.stream()]), flags=8),
                      p.tag("Bad", "IntProperty", u8(1))), "error", "malformed_data")
    p.expect("Property.Bad.Int32")


@case("combined/fallback_exclusion", *SOURCE_LAYOUTS)
def _(p):
    # Both structs fall back to tags, but a failure there is final for the second.
    p.allow_raw = True
    for name, result in (("PostProcessSettings", ("decoded", None)),
                         ("AnimNotifyEvent", ("error", "malformed_data"))):
        kind = struct_type(name, ENGINE)
        p.outcome(p.thing(p.tag("V", f"ArrayProperty({kind})", i32(1, 7), flags=8), name=name),
                  *result)
    p.expect("Property.V[0].Tag.Name.Number", export=2)


@case("combined/short_scalar_alias", *SOURCE_LAYOUTS)
def _(p):
    # A text filter declines `Vector3d` by name, and then nobody notices that it is cut.
    p.outcome(p.thing(p.tag("X", struct_type("Vector3d"), u8(7))), "error", "malformed_data")


@case("combined/formatted_text_in_optional", *SOURCE_LAYOUTS)
def _(p):
    text = p.text_format(2, p.text("ok"), [])
    p.thing(p.tag("A", f"ArrayProperty(OptionalProperty({TEXT}))", i32(2, 1) + text + i32(0)))
    p.expect('"ordered_format"', '["bool",false]')


@case("combined/removed_values_of_unknown_type", *SOURCE_LAYOUTS)
def _(p):
    p.rejected = True
    p.thing(p.tag("S", "SetProperty(VerseProperty)", i32(1, 7, 0)))
    p.thing(p.tag("M", "MapProperty(VerseProperty,IntProperty)", i32(1, 7, 0)), name="Map")
    p.expect("Property.S.ElementsToRemove[0]")
    p.expect("Property.M.KeysToRemove[0]", export=2)


@case("combined/second_channel_bad", *SOURCE_LAYOUTS)
def _(p):
    kind = struct_type("MovieSceneDoubleChannel", "/Script/MovieScene")
    p.outcome(p.thing(p.tag("M", f"MapProperty(IntProperty,{kind})",
                            i32(0, 2, 7) + channel(p, True) + i32(8)
                            + channel(p, True, denominator=0), flags=8)),
              "error", "malformed_data")
    p.expect("Property.M.Entries[1].Value", "denominator must be positive")


@case("combined/bag_with_bad_value_and_trailing_byte", UE58)
def _(p):
    # The stream's end is checked before any value is.
    p.rejected = True
    p.thing(bag_property(p, bag(p, [], [p.tag("N", "IntProperty", u8(7))], extra=u8(1))))
    p.expect("trailing bytes in property-bag value")


@case("combined/pin_type_in_instance_in_bag", UE58)
def _(p):
    # The struct's layout is found by an object path and not by a type name.
    p.thing(bag_property(p, bag(p, [], [
        p.native("Item", "InstancedStruct", INSTANCED["pin_type"](p))])))
    p.expect('"instanced_struct"', '"PinCategory"')


@case("combined/second_user_pin_bad", UE58)
def _(p):
    # The whole suffix goes back into the tail, with the pin that was read.
    export = node(p, array([pin(p, default_text=p.text("base"))]), "K2Node_CustomEvent",
                  array([user_pin(p, "First"), user_pin(p, "Second", 3)]))
    p.expect('"base"', export=export)
    p.lacks('"First"', export=export)


for seed in (0, 1):
    @case(f"combined/inner_struct_guid_{seed}", UE50)
    def _(p, seed=seed):
        # A struct with a GUID is a Blueprint's own, whatever its name says.
        p.rejected = seed == 1
        inner = p.tag("Outputs", "StructProperty(NiagaraVariable)", variable(p),
                      struct_guid=guid(1) if seed else bytes(16))
        p.asset("/Script/NiagaraEditor.NiagaraNodeOutput", b"", [
            p.tag("Outputs", f"ArrayProperty({STRUCT})", i32(1) + inner)], name="Node")
        p.expect('"legacy_decoder_rejected"' if seed else '"TypeDefHandle"')


def build_all():
    seen = {}
    for name, engine, function in CASES:
        package = Package(engine)
        function(package)
        path = name + ".uasset"
        if path in seen:
            raise SystemExit(f"two cases are named {name}")
        seen[path] = (package, package.build())
    return seen


def files(out, built):
    """Every file the output directory holds, by relative path."""
    result = {path: data for path, (_, data) in built.items()}
    lines = [str((out / path).resolve()) for path in built]
    result["list.txt"] = ("\n".join(lines) + "\n").encode()
    return result


def check(out, wanted):
    problems = [f"missing or different: {path}" for path, data in wanted.items()
                if not (out / path).is_file() or (out / path).read_bytes() != data]
    known = {(out / path).resolve() for path in wanted}
    problems += [f"not written by this script: {path}" for path in sorted(out.rglob("*.uasset"))
                 if path.resolve() not in known]
    return problems


def verify(dump, built):
    """Compares a full dump with what each case said it means."""
    packages, headers, exports, ended = {}, {}, {}, False
    with open(dump, encoding="utf-8") as lines:
        for line in lines:
            row = json.loads(line)
            if row[0] == "package":
                packages[row[1]] = row
            elif row[0] == "header":
                headers[row[1], row[2]] = (row, line)
            elif row[0] == "export":
                exports[row[1], row[2]] = (row, line)
            ended = ended or row[0] == "end"
    problems = [] if ended else ["the dump has no end line"]
    if len(packages) != len(built):
        problems.append(f"{len(packages)} packages in the dump, {len(built)} built")
    for number, (path, (package, _)) in enumerate(built.items()):
        def report(message):
            problems.append(f"{number} {path}: {message}")

        row = packages.get(number)
        if row is None:
            report("not in the dump")
            continue
        if not row[2].replace("\\", "/").endswith(path):
            report(f"the dump has {row[2]} here")
        status, error = row[-3], row[-2]
        if (status, error) != (package.want_status, package.want_error):
            detail = headers.get((number, "parse_error"), ("", ""))[1][:400]
            report(f"status {status} {error}, wanted {package.want_status} {package.want_error}"
                   f" {detail}")
            continue
        if status != "ok":
            continue
        for section in ("summary", "names", "soft_object_paths", "imports", "exports", "metadata",
                        "dependencies", "gatherable_text"):
            header, line = headers[number, section]
            wanted = package.want_headers.get(section)
            if (header[3] == "error", header[4]) != (wanted is not None, wanted):
                report(f"{section} is {header[3]} {header[4]}, wanted {wanted}: {line[:400]}")
        for index in range(len(package.exports)):
            export, line = exports[number, index]
            wanted = package.want_exports.get(index, ("decoded", None))
            if package.rejected:
                if export[4] != "error" and '["raw",' not in line:
                    report(f"export {index} was accepted: {line[:600]}")
                continue
            if wanted is None:
                continue
            if (export[4], export[5]) != wanted:
                report(f"export {index} is {export[4]} {export[5]}, wanted {wanted}: {line[:600]}")
            elif export[4] == "decoded" and '["raw",' in line and not package.allow_raw:
                reasons = re.findall(r'\["raw",.{0,160}', line)
                report(f"export {index} holds undecoded values: {reasons[0]}")
        for index, text in package.unwanted:
            if text in exports[number, index][1]:
                report(f"export {index} holds {text}: {exports[number, index][1][:1500]}")
        for where, text in package.want_fragments:
            line = (headers if isinstance(where, str) else exports)[number, where][1]
            if text not in line:
                report(f"{where} does not hold {text}: {line[:1500]}")
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--out", type=Path)
    action.add_argument("--check", type=Path)
    action.add_argument("--verify", type=Path)
    arguments = parser.parse_args()
    built = build_all()
    if arguments.verify:
        problems = verify(arguments.verify, built)
    elif arguments.check:
        problems = check(arguments.check, files(arguments.check, built))
    else:
        problems = []
        for path, data in files(arguments.out, built).items():
            target = arguments.out / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
    for problem in problems:
        print(problem)
    size = sum(len(data) for _, data in built.values())
    print(f"{len(built)} packages, {size} bytes, {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
