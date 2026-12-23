"""Finds string literals in the Rust parser that look like they belong in `symbols.txt`.

A literal that production code compares, and that could be one entry of a package's name table,
must be listed either in `symbols.txt` or, with a reason, in `not_symbols.txt`. The exit status is
1 when one is in neither list, or when a listed string no longer occurs in the source.

	python find_symbols.py          report problems
	python find_symbols.py --all    also print the literals that are never visibly compared

`--all` matters after a larger change to the Rust code: a literal handed to a helper that compares
it there is not visibly compared where it is written.
"""

import argparse
import json
import re
import sys
from pathlib import Path
from typing import NamedTuple

TOOLS = Path(__file__).resolve().parent
CRATE = TOOLS.parents[1] / "crates" / "uasset-parser"

TOKEN = re.compile(
	r"""
	(?P<skip>\s+|//[^\n]*|/\*.*?\*/)
	|(?P<raw>b?r(?P<hashes>\#*)"(?P<raw_text>.*?)"(?P=hashes))
	|(?P<text>b?"(?P<body>(?:\\.|[^"\\])*)")
	|(?P<char>b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[^}]*\}|.)|[^'\\])')
	|(?P<word>[A-Za-z_][A-Za-z0-9_]*)
	|(?P<op>==|!=|=>|&&|\|\||::|\#\[|.)
	""",
	re.VERBOSE | re.DOTALL,
)

# One name-table entry: an identifier or a package path. Text with a `.` is an object path, which
# Rust compares with a path it assembled from several names.
NAME = re.compile(r"/?[A-Za-z_][A-Za-z0-9_]*(?:/[A-Za-z0-9_]+)*\Z")

AFFIX_CALLS = {"starts_with", "ends_with", "strip_prefix", "strip_suffix"}
COMPARE_CALLS = {"contains", "eq_ignore_ascii_case", "eq"}


class Token(NamedTuple):
	kind: str
	text: str
	line: int


class Use(NamedTuple):
	text: str
	where: str
	compared: bool
	affix: bool


def tokens_of(source: str) -> list[Token]:
	out: list[Token] = []
	line = 1
	for match in TOKEN.finditer(source):
		kind = match.lastgroup
		value = match.group(0)
		if match.group("raw") is not None:
			out.append(Token("text", match.group("raw_text"), line))
		elif match.group("text") is not None:
			out.append(Token("text", match.group("body"), line))
		elif match.group("skip") is None:
			out.append(Token("word" if match.group("word") else "op", value, line))
		line += value.count("\n")
	return out


def closing(tokens: list[Token], at: int) -> int:
	"""Index of the bracket that closes the one at `at`."""
	depth = 0
	for index in range(at, len(tokens)):
		token = tokens[index]
		if token.kind == "op":
			if token.text in ("(", "[", "{", "#["):
				depth += 1
			elif token.text in (")", "]", "}"):
				depth -= 1
				if depth == 0:
					return index
	return len(tokens) - 1


def without_tests(tokens: list[Token]) -> list[Token]:
	"""Drops every item, field or statement behind `#[cfg(test)]`."""
	out: list[Token] = []
	at = 0
	while at < len(tokens):
		if tokens[at].text != "#[" or tokens[at].kind != "op":
			out.append(tokens[at])
			at += 1
			continue
		end = closing(tokens, at)
		attribute = "".join(token.text for token in tokens[at + 1 : end])
		if attribute != "cfg(test)":
			out.extend(tokens[at : end + 1])
			at = end + 1
			continue
		at = end + 1
		while at < len(tokens):
			token = tokens[at]
			if token.kind == "op" and token.text in ("(", "[", "#["):
				at = closing(tokens, at) + 1
			elif token.kind == "op" and token.text == "{":
				at = closing(tokens, at) + 1
				break
			elif token.kind == "op" and token.text in (";", ","):
				at += 1
				break
			elif token.kind == "op" and token.text == "}":
				break
			else:
				at += 1
	return out


def in_pattern(tokens: list[Token], at: int) -> bool:
	"""Whether the literal at `at` is part of a match arm: only pattern tokens lead to its `=>`."""
	depth = 0
	for index in range(at + 1, min(at + 200, len(tokens))):
		token = tokens[index]
		if token.kind == "text":
			continue
		if token.text == "=>":
			return True
		if token.text == "if":
			return depth <= 0
		if token.text in ("(", "["):
			depth += 1
		elif token.text in (")", "]"):
			depth -= 1
		elif token.kind == "op" and token.text not in ("|", ",", "::", ".", "&", "=") and not token.text.isdigit():
			return False
	return False


def call_around(tokens: list[Token], at: int) -> str:
	"""Name of the call or macro whose parentheses directly hold the literal at `at`."""
	depth = 0
	for index in range(at - 1, max(at - 400, 0), -1):
		text = tokens[index].text
		if tokens[index].kind != "op":
			continue
		if text in (")", "]", "}"):
			depth += 1
		elif text in ("(", "[", "{", "#["):
			if depth:
				depth -= 1
				continue
			before = tokens[index - 1]
			if text == "(" and before.text == "!":
				return tokens[index - 2].text + "!"
			if text == "(" and before.kind == "word" and before.text != "Some":
				return before.text
			if text == "{" or (text == "[" and before.kind == "word"):
				return ""
		elif text == ";" and depth == 0:
			return ""
	return ""


def is_compared(tokens: list[Token], at: int) -> bool:
	start, end = at, at
	while tokens[start - 1].text == "(" and tokens[start - 2].text == "Some" and tokens[end + 1].text == ")":
		start, end = start - 2, end + 1
	before, after = tokens[start - 1].text, tokens[end + 1].text
	if {before, after} & {"==", "!=", "|"}:
		return True
	call = call_around(tokens, at)
	if call:
		return call == "matches!" or call in COMPARE_CALLS
	return in_pattern(tokens, at)


def in_name_list(tokens: list[Token], at: int) -> bool:
	"""Whether the literal sits in a `const` or `static` list, which exists to be searched."""
	depth = 0
	for index in range(at - 1, max(at - 2000, 0), -1):
		token = tokens[index]
		if token.kind == "text":
			continue
		if token.text == "}" and token.kind == "op":
			return False
		if token.text == ";" and depth == 0:
			return False
		if token.text == "]":
			depth += 1
		elif token.text in ("[", "#["):
			depth = max(depth - 1, 0)
		elif token.text in ("const", "static"):
			return True
	return False


def uses_in(path: Path, root: Path) -> list[Use]:
	tokens = without_tests(tokens_of(path.read_text(encoding="utf-8")))
	# Neighbours are read freely below.
	edge = [Token("op", "", 0)] * 3
	tokens = edge + tokens + edge
	uses = []
	for at, token in enumerate(tokens):
		if token.kind != "text":
			continue
		uses.append(
			Use(
				token.text,
				f"{path.relative_to(root).as_posix()}:{token.line}",
				is_compared(tokens, at) or in_name_list(tokens, at),
				call_around(tokens, at) in AFFIX_CALLS,
			)
		)
	return uses


def model_names(crate: Path) -> list[Use]:
	"""Names that Rust compares because a source model contains them, not a literal."""
	uses = []
	for path in sorted((crate / "source-models").glob("*.json")):
		model = json.loads(path.read_text(encoding="utf-8"))
		where = f"source-models/{path.name}"
		for key in model["native_layouts"]:
			if key.startswith("/Script/"):
				module, name = key.split(".", 1)
				uses.append(Use(module, where, True, False))
				uses.append(Use(name, where, True, False))
		for schema in model["classes"]:
			for operation in schema["serialization"]:
				if "row_struct_property" in operation:
					uses.append(Use(operation["row_struct_property"], where, True, False))
	return uses


def read_list(path: Path) -> list[str]:
	return [line for line in path.read_text(encoding="utf-8").splitlines() if line]


def read_reasons(path: Path) -> dict[str, str]:
	reasons = {}
	for line in read_list(path):
		text, separator, reason = line.partition("\t")
		if not separator or not reason:
			sys.exit(f"{path.name}: expected `string<TAB>reason`, found {line!r}")
		reasons[text] = reason
	return reasons


class Report(NamedTuple):
	uses: list[Use]
	unclear: dict[str, list[str]]
	problems: list[str]
	summary: str


def examine(crate: Path) -> Report:
	source = crate / "src"
	uses: list[Use] = []
	for path in sorted(source.rglob("*.rs")):
		if path.name != "test_support.rs":
			uses.extend(uses_in(path, source))
	uses.extend(model_names(crate))

	symbols = set(read_list(TOOLS / "symbols.txt"))
	excused = read_reasons(TOOLS / "not_symbols.txt")
	seen = {use.text for use in uses}

	problems = []
	for text in sorted(symbols & excused.keys()):
		problems.append(f"in both lists: {text}")
	for text in sorted((symbols | excused.keys()) - seen):
		problems.append(f"listed, but no longer in the Rust source: {text}")

	missing: dict[str, list[str]] = {}
	unclear: dict[str, list[str]] = {}
	for use in uses:
		if not NAME.match(use.text) or use.text in symbols or use.text in excused or use.affix:
			continue
		(missing if use.compared else unclear).setdefault(use.text, []).append(use.where)
	for text, where in sorted(missing.items()):
		problems.append(f"compared, but in neither list: {text}  ({', '.join(where[:4])})")
		unclear.pop(text, None)
	summary = f"{len(symbols)} symbols, {len(excused)} excused, {len(problems)} problems"
	return Report(uses, unclear, problems, summary)


def main() -> int:
	parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
	parser.add_argument("--crate", type=Path, default=CRATE)
	parser.add_argument("--all", action="store_true")
	arguments = parser.parse_args()

	report = examine(arguments.crate)
	if arguments.all:
		print("# Literals that are never visibly compared")
		for text, where in sorted(report.unclear.items()):
			print(f"{text}  ({', '.join(where[:4])})")
		print("# Prefix and suffix checks, which a symbol cannot answer")
		for use in report.uses:
			if use.affix:
				print(f"{use.text}  ({use.where})")
	for problem in report.problems:
		print(problem)
	print(report.summary, file=sys.stderr)
	return 1 if report.problems else 0


if __name__ == "__main__":
	sys.exit(main())
