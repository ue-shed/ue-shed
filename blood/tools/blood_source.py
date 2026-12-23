"""Shared pieces of the generators: writing Blood constants, and the hash the lookups use."""

from collections.abc import Iterable
from pathlib import Path


MASK = (1 << 64) - 1
MAX_SEEDS = 1_000_000


def rotate_left(value: int, by: int) -> int:
	return (value << by | value >> (64 - by)) & MASK


def key_of(text: bytes) -> int:
	"""Must stay equal to `name_key` in `sym.blood`."""
	size = len(text)
	if size >= 8:
		head = int.from_bytes(text[:8], "little")
		tail = int.from_bytes(text[-8:], "little")
		middle = int.from_bytes(text[size // 2 - 4 : size // 2 + 4], "little")
	elif size >= 4:
		head = int.from_bytes(text[:4], "little")
		tail = int.from_bytes(text[-4:], "little")
		middle = 0
	elif size > 0:
		head = text[0] | text[size // 2] << 8 | text[-1] << 16
		tail = middle = 0
	else:
		head = tail = middle = 0
	return (head ^ rotate_left(tail, 23) ^ rotate_left(middle, 43)) + size & MASK


def slot_of(key: int, seed: int, bits: int) -> int:
	return (key * seed & MASK) >> (64 - bits)


def place(keys: list[int], bits: int) -> tuple[int, list[int]]:
	"""Finds an odd multiplier that gives every key its own slot in a table of `1 << bits`, trying a
	fixed sequence so that the result is always the same. Returns it with the table, which holds
	each key's position plus one, and 0 where a slot is empty."""
	if len(set(keys)) != len(keys):
		raise ValueError("two names agree in length and in their first, middle and last eight bytes")
	state = 0x9E3779B97F4A7C15
	for _ in range(MAX_SEEDS):
		state = state * 0xD1342543DE82EF95 + 0x632BE59BD9B4E019 & MASK
		seed = state | 1
		slots = [0] * (1 << bits)
		for index, key in enumerate(keys, start=1):
			slot = slot_of(key, seed, bits)
			if slots[slot]:
				break
			slots[slot] = index
		else:
			return seed, slots
	raise ValueError("no multiplier separates the names; give the table more bits")


class Pool:
	"""One text blob. Equal strings share their place, and a string inside another costs nothing."""

	def __init__(self, texts: Iterable[str]) -> None:
		self.data = b""
		# Longest first, so that a short string can be found inside an earlier one.
		for text in sorted(set(texts), key=lambda text: (-len(text.encode()), text)):
			encoded = text.encode()
			if encoded not in self.data:
				self.data += encoded

	def at(self, text: str) -> int:
		return self.data.index(text.encode())

	def span(self, text: str) -> int:
		"""Start and length in one `u32`: the start in the low 24 bits, the length above them."""
		start, size = self.at(text), len(text.encode())
		if start >= 1 << 24 or size >= 1 << 8:
			raise ValueError(f"{text!r} does not fit a packed span")
		return start | size << 24


def integers(name: str, kind: str, values: list[int], doc: str) -> str:
	"""A constant array of integers, sixteen to a line."""
	limit = {"u8": 1 << 8, "u16": 1 << 16, "u32": 1 << 32}[kind]
	if any(not 0 <= value < limit for value in values):
		raise ValueError(f"{name}: a value does not fit {kind}")
	lines = [f"/// {line}" for line in doc.splitlines()]
	lines.append(f"priv const {name}: [{kind}; {len(values)}] = [")
	for start in range(0, len(values), 16):
		lines.append("    " + ", ".join(str(value) for value in values[start : start + 16]) + ",")
	lines.append("]")
	return "\n".join(lines) + "\n"


def text_slicer(name: str, data: bytes, doc: str, as_bytes: bool = False) -> str:
	"""A function that lends the piece of one text blob that a span names, as text or as bytes. Blood lets a function
	return a slice of a literal, but not of a constant."""
	if any(byte < 0x20 or byte > 0x7E or byte in b'"\\$' for byte in data):
		raise ValueError(f"{name}: only plain ASCII text can be written unescaped")
	lines = [f"/// {line}" for line in doc.splitlines()]
	lines += [
		f"priv fn {name}(span: u32) -> {'[u8]' if as_bytes else 'view str'} {{",
		f'    let all: {"[u8]" if as_bytes else "view str"} = {"b" if as_bytes else ""}"{data.decode()}"',
		"    let from: u64 = (span & 0xFF_FFFF).to_u64()",
		"    all[from..from + (span >> 24).to_u64()]",
		"}",
	]
	return "\n".join(lines) + "\n"


def read_lines(path: Path) -> list[str]:
	return [line for line in path.read_text(encoding="utf-8").splitlines() if line]
