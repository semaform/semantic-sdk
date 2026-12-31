"""Reads the cases of semaform-dialect. The Rust tests read the same files."""

from dataclasses import dataclass
from pathlib import Path

FOLDER = Path(__file__).resolve().parents[2] / "crates/semaform-dialect/tests/cases"
# Databricks keeps six digits of a second.
NOT_LOADED = "nanoseconds"
# `\s` is a space at the end of a cell, where an editor would remove it.
ESCAPES = {"s": " ", "t": "\t", "n": "\n", "v": "\v", "f": "\f", "\\": "\\"}


@dataclass(frozen=True)
class Case:
    id: str
    kind: str
    sql: str
    type: str
    error: str
    rules: tuple


@dataclass(frozen=True)
class Outcome:
    set: str
    row: str | None
    value: str | None


def lines(name):
    return split((FOLDER / name).read_bytes().decode())


def split(text):
    # A cell can hold other characters that Python would end a line at.
    text = text.replace("\r\n", "\n")
    return [it.split("\t") for it in text.split("\n") if it and not it.startswith("#")]


def unescape(cell):
    if cell == r"\N":
        return None
    text, characters = "", iter(cell)
    for it in characters:
        text += ESCAPES[next(characters)] if it == "\\" else it
    return text


def written():
    """The cases that have SQL, by id. The others are refused, so there is nothing to run."""
    kinds = {id: kind for id, kind, _ in lines("cases.tsv")}
    return {
        id: Case(id, kinds[id], sql, type, error, tuple(rules.split(" ")))
        for id, sql, type, error, rules in lines("databricks.tsv")
        if not sql.startswith("DIA0")
    }


def guard():
    """What the dialect writes before and after the SQL of each case."""
    [found] = lines("databricks-guard.tsv")
    before, after = found
    return before, after


def outcomes():
    """What each case gives, by id."""
    found = {}
    for id, set, row, value, _ in lines("results.tsv"):
        row = None if row == "-" else row
        found.setdefault(id, []).append(Outcome(set, row, unescape(value)))
    return found


def columns():
    """The names and types of the columns of `orders`."""
    return [(name, type) for dataset, name, type in lines("columns.tsv") if dataset == "orders"]


def rows(cells=None):
    """Set, number and values of each row of `orders` that Databricks can keep."""
    return [
        (set, row, [unescape(it) for it in values])
        for set, row, *values in cells or lines("rows/orders.tsv")
        if row != "-" and set != NOT_LOADED
    ]


def sessions():
    """The parameters of each session, by its name."""
    found = {}
    for name, parameter, value in lines("databricks-sessions.tsv"):
        found.setdefault(name, []).append((parameter, value))
    return found
