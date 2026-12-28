"""Prints the functions that the specification's tables list, one on each line.

Usage: python3 -I list_functions.py <ossie>/core-spec/expression_language.md

`AGG` and `DATE_PART` are described in the text and not in a table.
"""

import re
import sys

# The sections whose tables list functions, from the first to the one that ends them.
FIRST, LAST = "## Aggregation Functions", "## Type Conversion Functions"
# These tables list words that the grammar knows.
OTHER = ("Current Date/Time", "Boolean Functions")
FORMAT_CODE = re.compile(r"^\| `[A-Z0-9]+`(?: \(`HH`\)| / `PM`)? \| [^`|]*\|$")
OPERATORS = {"LIKE", "ILIKE"}

names = set()
section = None
is_inside = False
for line in open(sys.argv[1], encoding="utf-8"):
    line = line.strip()
    if line.startswith("## "):
        is_inside = line == FIRST or (is_inside and line != LAST)
    if line.startswith("#"):
        section = line.lstrip("# ")
    if not is_inside or not line.startswith("| `") or FORMAT_CODE.match(line):
        continue
    if section.startswith(OTHER):
        continue
    first = line.split("|")[1]
    names |= {name.upper() for name in re.findall(r"`([A-Za-z_][A-Za-z_0-9]*)`", first)}
print("\n".join(sorted(names - OPERATORS)))
