"""Compares an answer with results.tsv, as exactly as the line of the case promises."""

import json
import math
import re
from decimal import Decimal
from fractions import Fraction

from views import GUARD

RIGHT, WRONG, NOTED = "right", "wrong", "noted"
FLOATING = 1e-9
# Data exceptions, and RAISE_ERROR. SQL that Databricks does not accept has other states.
OF_DATA = re.compile(r"22...|P0001")
FAMILIES = {
    "text": "STRING",
    "boolean": "BOOLEAN",
    "date": "DATE",
    "timestamp": "TIMESTAMP_NTZ",
    "double": "DOUBLE",
    "float": "DOUBLE",
    "other": "VARIANT",
}


def failed(case, expected, answer):
    """What a statement that failed says about a value."""
    first = answer.message.split("\n")[0][:300]
    if not OF_DATA.fullmatch(answer.state):
        return WRONG, f"not accepted: {first}"
    if GUARD in answer.message:
        return WRONG, f"the guard refuses a reader with ANSI mode: {first}"
    if expected == "error":
        return RIGHT, first
    if expected == "open":
        return NOTED, f"fails: {first}"
    return WRONG, f"fails: {first}"


def value(case, expected, found, type):
    """Whether a value is what the file says, with the reason if it is not."""
    if not fits(found, type, case.type):
        return WRONG, f"{found!r} is {type}, and not {case.type}"
    # What an estimate gives is not promised, so it is written down and not judged.
    if expected == "open" or (case.error == "estimate" and expected not in (None, "error")):
        return NOTED, f"{found!r}"
    is_right = found is None if expected is None else found is not None and agrees(case, expected, found)
    return (RIGHT if is_right else WRONG), f"{found!r}"


def agrees(case, expected, found):
    if expected == "error":
        return False
    if case.error == "floating":
        expected, found = float(fraction(expected)), float(found)
        return math.isfinite(found) and abs(found - expected) <= FLOATING * abs(expected)
    if case.type.startswith("decimal"):
        far = abs(fraction(found) - fraction(expected))
        return far <= (0 if case.error == "none" else fraction(case.error))
    if case.type in ("double", "float"):
        return float(found) == float(fraction(expected))
    if case.type == "timestamp":
        return instant(found) == instant(expected)
    if case.type == "other":
        return document(found) == document(expected)
    return found == expected


def fraction(text):
    """`1.5`, `1e300`, and `12.020075/3` as in the file."""
    above, _, below = text.partition("/")
    return Fraction(above) / Fraction(below or 1)


def document(text):
    """JSON without its spaces and the order of its keys. `1`, `1.0` and `true` stay different."""
    # An array is read as a list, so it never equals one of these tuples.
    return json.loads(text, parse_int=lambda it: ("int", it), parse_float=lambda it: ("float", Decimal(it)))


def instant(text):
    """A TIMESTAMP_NTZ comes as 2024-01-15T10:30:00.000."""
    whole, _, digits = text.replace("T", " ").partition(".")
    return whole, digits.rstrip("0")


def fits(found, type, word):
    """An integer can stand for a DECIMAL with room for it. The Rust tests allow the same."""
    if word == "null":
        return found is None
    if not word.startswith("decimal"):
        return type == FAMILIES[word]
    if type not in ("INT", "BIGINT") and not type.startswith("DECIMAL"):
        return False
    if found is None:
        return True
    precision, scale = (int(it) for it in word[len("decimal(") : -1].split(","))
    size = abs(Fraction(found)) * 10**scale
    return size.denominator == 1 and size < 10**precision
