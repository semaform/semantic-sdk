"""Sorts the verdicts, by the rules in docs/ossie.md."""

from dataclasses import dataclass

from inputs import LISTS, Input
from judges import ACCEPTED, NOT_JUDGED, REFUSED, Verdict

AGREED, NEW, KNOWN = "agreed", "new difference", "known difference"


@dataclass(frozen=True)
class Row:
    """An input with what Ossie says at both commits, and what our crates say."""

    input: Input
    base: Verdict
    commit: Verdict
    ours: Verdict


def group(row: Row) -> str:
    """The one group of an input. The first that fits counts."""
    if NOT_JUDGED in (row.base.says, row.commit.says, row.ours.says):
        return NOT_JUDGED
    if row.commit.says == row.ours.says:
        return AGREED
    if not row.input.is_at_base or row.base.says != row.commit.says:
        return NEW
    return KNOWN


def ossie_changed(row: Row) -> bool:
    return {row.base.says, row.commit.says} == {ACCEPTED, REFUSED}


def contradictions(row: Row) -> list[str]:
    """Who does not agree with Ossie's own lists of expressions at COMMIT."""
    valid, invalid = LISTS
    found = []
    for name, wrong, verb in [(valid, REFUSED, "refuse"), (invalid, ACCEPTED, "accept")]:
        if ("commit", name) in row.input.paths:
            if row.commit.says == wrong:
                found.append(f"Ossie {verb}s it")
            if row.ours.says == wrong:
                found.append(f"we {verb} it")
    return found
