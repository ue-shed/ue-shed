#!/usr/bin/env python3
"""Write a deterministic mutation list for canonical-dump from a list of packages.

The seeded part ports `mutations` and `packages` of
crates/uasset-inspection/tests/malformed_packages.rs: the same files, order, seeds and changes.
The structured part aims at fields found by walking the package header. Output lines are
`<path>` (the unchanged package) and `<path>\\t<trunc|xor|u32>\\t<args>`; see
blood/uasset/docs/canonical-dump.md. Nothing but the list is written.
"""

import argparse
import struct
import sys
from pathlib import Path

MASK64 = (1 << 64) - 1
SEED = 0x9E37_79B9_7F4A_7C15
SIZE_LIMIT = 400 * 1024
EXTREMES = (0xFFFF_FFFF, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFE, 0x0010_0000)
SEEDED_PER_PACKAGE = 48 + 160 + 24 * len(EXTREMES)

# The quick profile's packages, by path suffix: small files that together cover every decoded
# asset family, native data, both legacy tag formats (4.27 and 5.3) and pins from four engines.
QUICK = (
    "Generated/4.27/Content/Legacy/DA_LegacyText.uasset",
    "Generated/4.27/Content/Legacy/DT_LegacyText.uasset",
    "Generated/4.27/Content/Legacy/ST_LegacyText.uasset",
    "Generated/5.3/Content/Legacy/DA_LegacyText.uasset",
    "Generated/5.3/Content/Legacy/DT_LegacyText.uasset",
    "Generated/5.3/Content/Legacy/ST_LegacyText.uasset",
    "graph-pin-text/4.27/BP_Keys.uasset",
    "graph-pin-text/5.6/BP_Keys.uasset",
    "graph-pin-text/5.8/BP_Keys.uasset",
    "parser-coverage/5.7/DA_CoverageBatch.uasset",
    "Fixture/Animation/A_FixtureMotion.uasset",
    "Fixture/Animation/SK_Fixture.uasset",
    "Fixture/Audits/Textures/T_Audit_World_128.uasset",
    "Fixture/Authoring/CDT_Scalars.uasset",
    "Fixture/Authoring/DT_Containers.uasset",
    "Fixture/Authoring/DT_Structs.uasset",
    "Fixture/Authoring/DT_Text.uasset",
    "Fixture/Blueprints/BP_GraphFixture.uasset",
    "Fixture/Input/IMC_Fixture.uasset",
    "Fixture/Localization/ST_Localization.uasset",
    "Fixture/Offline/L_OfflineWorld.umap",
    "Fixture/ParserNative/BP_MeshComponents.uasset",
    "Fixture/ParserNative/CV_Eval.uasset",
    "Fixture/ParserNative/CV_Native.uasset",
    "Fixture/ParserNative/DA_Native.uasset",
    "Fixture/ParserNative/LS_Discrete.uasset",
    "Fixture/Text/DA_TextOccurrences.uasset",
    "Fixture/Text/E_TextDisplayNames.uasset",
)
# Every n-th variant is kept in the quick profile, starting at a different one per package.
# The seeded stride is coprime to 48, 160 and 24, so every kind of change is kept.
QUICK_SEEDED_STRIDE = 11
QUICK_STRUCTURED_STRIDE = 4

# Single changes found by sweeping every byte of the fixtures, each kept because it reaches a
# value that no fixture and no other quick mutation reaches. They are part of both profiles.
TARGETED = {
    # EdGraphPinType: container_type array and set, is_reference, is_weak_pointer and
    # is_uobject_wrapper, all in one saved pin
    "graph-pin-text/4.27/BP_Keys.uasset": [
        ("xor", 28508, 1),
        ("xor", 28508, 2),
        ("xor", 28509, 1),
        ("xor", 28513, 1),
        ("xor", 28549, 1),
    ],
    # Allocation limit, from a count of 1,000,000 pins
    "graph-pin-text/5.6/BP_Keys.uasset": [("u32", 40329, 1_000_000)],
    # An empty GatherableText.sites
    "Generated/4.27/Content/Legacy/DA_LegacyText.uasset": [("xor", 924, 2)],
    # GatherableTextSite.is_editor_only and is_optional
    "Generated/4.27/Content/Legacy/DT_LegacyText.uasset": [("xor", 1699, 1), ("xor", 1703, 1)],
    # PackageSummary.preload_dependencies
    "Generated/4.27/Content/Legacy/ST_LegacyText.uasset": [("xor", 300, 253)],
    # Import.import_optional
    "Generated/5.3/Content/Legacy/DA_LegacyText.uasset": [("xor", 1268, 1)],
    # Export.forced_export and generate_public_hash
    "Generated/5.3/Content/Legacy/ST_LegacyText.uasset": [("xor", 1344, 1), ("xor", 1372, 1)],
    # PackageSummary.chunk_ids
    "Fixture/Animation/SK_Fixture.uasset": [("xor", 404, 3)],
    # PackageDependency.build
    "Fixture/Authoring/DT_RightReferences.uasset": [("xor", 1685, 1)],
    # EdGraphPinType.serialize_as_single_precision_float
    "Fixture/Blueprints/BP_ReviewFixture.uasset": [("xor", 50010, 1)],
    # ClassSerializationControlExtensions.overridable_operation
    "Fixture/ParserNative/BS_Defaults.uasset": [("u32", 1002, 2)],
    # A resource limit raised by the parser itself: property-bag nesting
    "Fixture/ParserNative/DA_Native.uasset": [("u32", 7788, 1_000_000)],
    # Cooked data in an uncooked package (unsupported format), then DecodedUObject.object_guid
    "Fixture/ParserNative/LS_SavedDetails.uasset": [("xor", 10433, 1), ("xor", 10602, 1)],
    # RangeBoundKind::Open
    "Fixture/Sequences/LS_TextTimeline.uasset": [("xor", 5844, 3)],
    # EnumEntry.display_name and EnumCppForm::EnumClass
    "Fixture/Text/E_TextDisplayNames.uasset": [("xor", 1858, 12), ("xor", 2110, 3)],
}


class Sequence:
    """xorshift64*, as in malformed_packages.rs."""

    def __init__(self, seed):
        self.state = seed

    def next(self):
        self.state ^= self.state >> 12
        self.state = (self.state ^ (self.state << 25)) & MASK64
        self.state ^= self.state >> 27
        return (self.state * 0x2545_F491_4F6C_DD1D) & MASK64


def seeded(length, seed):
    sequence = Sequence(seed | 1)
    for step in range(48):
        yield ("trunc", length * step // 48)
    for _ in range(160):
        offset = sequence.next() % length
        yield ("xor", offset, 1 << (sequence.next() % 8))
    for value in EXTREMES:
        for _ in range(24):
            yield ("u32", (sequence.next() % max(length - 4, 1)) & ~3, value)


class Header:
    """The offsets of the header fields the structured mutations target."""

    def __init__(self, data):
        self.data = data
        self.at = 0
        self.fields = {}
        self.strings = []
        self.names = []
        self.exports = []
        self.imports = []
        self.walk()

    def unpack(self, code):
        (value,) = struct.unpack_from("<" + code, self.data, self.at)
        self.at += struct.calcsize("<" + code)
        return value

    def field(self, name, code="i"):
        self.fields[name] = self.at
        return self.unpack(code)

    def string(self, name=None):
        start = self.at
        if name:
            self.fields[name] = start
        length = self.unpack("i")
        size = length if length >= 0 else -2 * length
        if size > len(self.data) - self.at:
            raise ValueError(f"string at {start} is too long")
        self.strings.append((start, length))
        self.at += size

    def table(self, name):
        return self.field(name + ".count"), self.field(name + ".offset")

    def bounded(self, what, count, start, size):
        """`count`, once `count` entries of at least `size` bytes at `start` fit in the file."""
        if count < 0 or (count and not 0 <= start <= len(self.data) - count * size):
            raise ValueError(f"{count} {what} at {start} do not fit in the file")
        return count

    def counted(self, name, size):
        count = self.field(name + ".count")
        return self.bounded(name, count, self.at, size)

    def walk(self):
        self.field("tag", "I")
        legacy = self.field("legacy_version")
        if legacy > -6:
            raise ValueError(f"legacy file version {legacy} is not walked")
        self.field("ue3")
        self.ue4 = ue4 = self.field("ue4")
        self.ue5 = ue5 = self.field("ue5") if legacy <= -8 else 0
        self.field("licensee")
        if ue4 != 522:
            raise ValueError(f"UE4 file version {ue4} is not walked")
        if ue5 >= 1016:
            self.at += 20
            self.header_size = self.field("total_header_size")
        for index in range(self.counted("custom_versions", 20)):
            self.field(f"custom_version{index}.key", "I")
            self.at += 12
            self.unpack("i")
        if ue5 < 1016:
            self.header_size = self.field("total_header_size")
        self.string("package_name")
        editor = not self.field("package_flags", "I") & 0x8000_0000
        names = self.table("names")
        if ue5 >= 1008:
            self.table("soft_object_paths")
        if editor:
            self.string("localization_id")
        gatherable = self.table("gatherable_text")
        exports = self.table("exports")
        imports = self.table("imports")
        if ue5 >= 1015:
            self.table("cell_exports")
            self.table("cell_imports")
        metadata = self.field("metadata_offset") if ue5 >= 1014 else 0
        self.field("depends_offset")
        self.table("soft_package_references")
        self.field("searchable_names_offset")
        self.field("thumbnail_table_offset")
        if ue5 >= 1018:
            self.table("import_type_hierarchies")
        self.at += 16 if ue5 < 1016 else 0
        self.at += 16 if editor else 0
        generations = self.counted("generations", 8)
        self.at += 8 * generations
        for engine in ("saved_by_engine", "compatible_engine"):
            self.at += 10
            self.string(engine + ".branch")
        self.field("compression_flags", "I")
        self.field("compressed_chunks.count")
        self.field("package_source", "I")
        for _ in range(self.counted("packages_to_cook", 4)):
            self.string()
        if legacy > -7:
            self.field("texture_allocations")
        registry = self.field("asset_registry_offset")
        self.field("bulk_data_start_offset", "q")
        self.field("world_tile_info_offset")
        self.field("chunk_ids.count")
        self.walk_tables(names, imports, exports, editor)
        if metadata:
            self.fields["metadata.object_count"] = metadata
            self.fields["metadata.root_count"] = metadata + 4
        if gatherable[0] > 0:
            self.fields["gatherable.first"] = gatherable[1]
        if registry > 0:
            self.fields["asset_registry.dependencies"] = registry

    def walk_tables(self, names, imports, exports, editor):
        ue5 = self.ue5
        self.at = names[1]
        for _ in range(self.bounded("names", *names, 8)):
            self.names.append(self.at)
            self.string()
            self.at += 4
        import_size = 28 + (8 if editor else 0) + (4 if ue5 >= 1003 else 0)
        count = self.bounded("imports", *imports, import_size)
        self.imports = [imports[1] + index * import_size for index in range(count)]
        # The boolean fields' offsets, then the entry size, follow the versioned export layout.
        flags = [44, 48, 52]
        size = 56 + (16 if ue5 < 1005 else 0)
        if ue5 >= 1006:
            flags.append(size)
            size += 4
        size += 4
        for _ in range(3 if ue5 >= 1003 else 2):
            flags.append(size)
            size += 4
        size += 20
        self.script_offsets = size if ue5 >= 1010 else None
        size += 16 if ue5 >= 1010 else 0
        self.export_flags = flags
        for index in range(self.bounded("exports", *exports, size)):
            start = exports[1] + index * size
            serial_size, serial_offset = struct.unpack_from("<qq", self.data, start + 28)
            self.exports.append((start, serial_size, serial_offset))


def wide_strings(data):
    """Offsets of plausible wide FStrings with at least two units: (length offset, units)."""
    found = []
    at = 0
    while at + 8 <= len(data):
        (length,) = struct.unpack_from("<i", data, at)
        if -512 <= length <= -3 and at + 4 - 2 * length <= len(data):
            units = struct.unpack_from(f"<{-length}H", data, at + 4)
            if units[-1] == 0 and all(unit >= 0x20 for unit in units[:-1]):
                try:
                    struct.pack(f"<{-length - 1}H", *units[:-1]).decode("utf-16-le")
                except UnicodeDecodeError:
                    at += 1
                    continue
                found.append((at, -length))
                at += 4 - 2 * length
                continue
        at += 1
    return found


def spread(values, count):
    """At most `count` of `values`, evenly spaced, including the first and last."""
    if len(values) <= count:
        return list(values)
    if count == 1:
        return [values[0]]
    return [values[index * (len(values) - 1) // (count - 1)] for index in range(count)]


def structured(data):
    """Mutations aimed at named header fields and at the start and end of export payloads."""
    length = len(data)
    header = Header(data)
    fields = header.fields

    def write(offset, value):
        return ("u32", offset, value & 0xFFFF_FFFF)

    yield from (("trunc", at) for at in (0, header.header_size, length - 1))
    if header.exports:
        yield ("trunc", header.exports[0][2])

    yield write(fields["tag"], 0xC183_2A9E)
    yield write(fields["tag"], 0)
    for version in (0, -1, -2, -3, -4, -5, -6, -7, -8, -10):
        yield write(fields["legacy_version"], version)
    for version in (0, 213, 214, 521, 523):
        yield write(fields["ue4"], version)
    if "ue5" in fields:
        for version in (0, 999, 1000, 1003, 1004, 1009, 1010, 1011, 1012, 1015, 1018, 1019):
            yield write(fields["ue5"], version)
    for flag in (0x200, 0x2000, 0x8000_0000):
        (flags,) = struct.unpack_from("<I", data, fields["package_flags"])
        yield write(fields["package_flags"], flags ^ flag)

    for name, offset in fields.items():
        if name.endswith(".count") or name.endswith("_count"):
            for value in (0, -1, 1_000_000, 0x7FFF_FFFF):
                yield write(offset, value)
        elif name.endswith("offset"):
            for value in (0, -1, length, length - 2):
                yield write(offset, value)
    for name in ("compression_flags", "total_header_size", "gatherable.first"):
        if name in fields:
            yield write(fields[name], 0x7FFF_FFFF)
    if "asset_registry.dependencies" in fields:
        for value in (0, 0xFFFF_FFFF, length - 2):
            yield write(fields["asset_registry.dependencies"], value)

    header_strings = [offset for offset, _ in header.strings if offset < fields["names.count"]]
    for offset in header_strings[:1] + spread(header.names, 2):
        for value in (0, 1, -1, -2, -0x8000_0000, 0x7FFF_FFFF, 0x0100_0001):
            yield write(offset, value)
        # An ANSI terminator that is not a null byte.
        (size,) = struct.unpack_from("<i", data, offset)
        if size > 0:
            yield ("xor", offset + 4 + size - 1, 1)

    for start in spread(header.imports, 2):
        yield write(start, 0xFFFF_FFFF)
        yield write(start, header_count(data, fields, "names"))
        yield write(start + 4, 0x8000_0000)
        for outer in (0x7FFF_FFFF, 0x8000_0000, 1):
            yield write(start + 16, outer)
    if header.ue5 >= 1003 and header.imports:
        yield write(header.imports[0] + (36 if fields_editor(data, fields) else 28), 2)

    for start, size, offset in spread(header.exports, 3):
        for index_field in (0, 4, 8, 12):
            for value in (0x7FFF_FFFF, 0x8000_0000, 0):
                yield write(start + index_field, value)
        yield write(start + 16, 0xFFFF_FFFF)
        yield write(start + 28, size + length)
        yield write(start + 28, max(size - 1, 0))
        yield write(start + 28, 0)
        yield write(start + 32, 0x8000_0000)
        yield write(start + 36, length)
        yield write(start + 36, length + 1)
        yield write(start + 40, 0x7FFF_FFFF)
        if header.script_offsets is not None:
            for script in (0, 8):
                yield write(start + header.script_offsets + script, size + 1)
                yield write(start + header.script_offsets + script + 4, 0x8000_0000)
        if size:
            yield ("trunc", offset + size // 2)
        # The first tag's name, type and following words, then the end of the payload.
        for word in range(0, min(size - 3, 48), 4):
            for value in (0, 2, 0xFFFF_FFFF):
                yield write(offset + word, value)
        if size >= 8:
            for value in (2, 0xFFFF_FFFF):
                yield write(offset + size - 4, value)
                yield write(offset + size - 8, value)
    if header.exports:
        for flag in header.export_flags:
            yield write(header.exports[0][0] + flag, 2)

    for offset, units in spread(wide_strings(data), 3):
        text = offset + 4
        # A lone low surrogate, a high surrogate before an ordinary unit, a high surrogate
        # before the terminator (the first half of a pair), a valid pair, a bad terminator.
        yield write(text, 0x0041_DC00)
        yield write(text, 0x0041_D800)
        yield write(text + 2 * (units - 2), 0x0000_D83D)
        yield write(text, 0xDE00_D83D)
        yield write(text + 2 * (units - 2), 0x0041_0041)


def header_count(data, fields, table):
    (count,) = struct.unpack_from("<i", data, fields[table + ".count"])
    return count


def fields_editor(data, fields):
    (flags,) = struct.unpack_from("<I", data, fields["package_flags"])
    return not flags & 0x8000_0000


def sort_key(path):
    # Rust orders paths by component, each compared as bytes.
    return [part.encode("utf-8") for part in Path(path).parts]


def suffix_in(path, table):
    path = path.replace("\\", "/")
    return next((suffix for suffix in table if path.endswith("/" + suffix)), None)


def variants(path, data, index, profile):
    """The unchanged package, then its mutations without repeating a seeded one."""
    quick = profile == "quick"
    chosen = []
    extra = []
    if not quick or suffix_in(path, QUICK):
        if data and len(data) < SIZE_LIMIT:
            chosen = list(seeded(len(data), SEED ^ index))
        try:
            extra = list(structured(data))
        except (ValueError, struct.error) as error:
            print(f"{path}: no structured mutations: {error}", file=sys.stderr)
        if quick:
            chosen = chosen[index % QUICK_SEEDED_STRIDE :: QUICK_SEEDED_STRIDE]
            extra = list(dict.fromkeys(extra))
            extra = extra[index % QUICK_STRUCTURED_STRIDE :: QUICK_STRUCTURED_STRIDE]
    extra += TARGETED.get(suffix_in(path, TARGETED), [])
    seen = set(chosen)
    yield ()
    yield from chosen
    yield from (mutation for mutation in dict.fromkeys(extra) if mutation not in seen)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--list", required=True, type=Path, help="one package path per line")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--profile", choices=("quick", "full"), required=True)
    arguments = parser.parse_args()

    paths = arguments.list.read_bytes().decode("utf-8").replace("\r\n", "\n").split("\n")
    if paths[-1] == "":
        paths.pop()
    if any(not path or "\t" in path for path in paths):
        parser.error("the package list must hold one path per line and nothing else")
    paths.sort(key=sort_key)
    # The Rust test numbers only the packages it uses, so larger ones take no index.
    index = 0
    matched = set()
    lines = []
    for path in paths:
        data = Path(path).read_bytes()
        small = len(data) < SIZE_LIMIT
        wanted = {suffix_in(path, table) for table in (QUICK, TARGETED)} - {None}
        if arguments.profile == "full" or wanted:
            matched |= wanted
            for mutation in variants(path, data, index, arguments.profile):
                lines.append("\t".join([path, *map(str, mutation)]))
        index += small
    if arguments.profile == "quick" and (missing := {*QUICK, *TARGETED} - matched):
        parser.error("packages missing from the list: " + ", ".join(sorted(missing)))
    with arguments.out.open("w", encoding="utf-8", newline="\n") as stream:
        stream.writelines(line + "\n" for line in lines)
    print(f"{len(lines)} lines from {len(paths)} packages", file=sys.stderr)


if __name__ == "__main__":
    main()
