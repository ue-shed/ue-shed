"""Writes the generated files of the Blood parser, or checks that they are current.

	python generate.py            write them
	python generate.py --check    compare them byte for byte and run the symbol finder,
	                              exit 1 when either finds something
"""

import argparse
import sys
from pathlib import Path

import find_symbols
import model_dump
import schema_table
import sym_table

HERE = Path(__file__).resolve().parent


def main() -> int:
	parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
	parser.add_argument("--check", action="store_true", help="compare instead of writing")
	parser.add_argument("--out", type=Path, default=HERE.parent / "uasset", help="the package's folder")
	parser.add_argument(
		"--models",
		type=Path,
		default=HERE.parents[1] / "crates" / "uasset-parser" / "source-models",
		help="the folder with the engine models",
	)
	parser.add_argument("--dump", type=Path, help="also write the model as text, to compare with another dump")
	options = parser.parse_args()
	files = {
		"sym.blood": sym_table.generate(HERE / "symbols.txt"),
		"schema_table.blood": schema_table.generate(options.models),
		"schema_digest_tests.blood": model_dump.generate(options.models),
	}
	if options.dump:
		options.dump.write_bytes(model_dump.dump(options.models).encode())
	stale = []
	for name, text in files.items():
		path = options.out / name
		data = text.encode()
		if options.check:
			if not path.is_file() or path.read_bytes() != data:
				stale.append(name)
		else:
			path.write_bytes(data)
	problems = find_symbols.examine(find_symbols.CRATE).problems if options.check else []
	if stale:
		problems.append(f"out of date: {', '.join(stale)}; run python {Path(__file__).name}")
	if problems:
		print("\n".join(problems), file=sys.stderr)
		return 1
	print(f"{'current' if options.check else 'written'}: {', '.join(files)}")
	return 0


if __name__ == "__main__":
	sys.exit(main())
