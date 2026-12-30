"""Writes the report, in Markdown. Text from Ossie is only ever shown as code."""

import json
import re
import shlex
import unicodedata
from dataclasses import dataclass

from clone import Clone, Repository, Stop
from groups import AGREED, KNOWN, NEW, Row, contradictions, group, ossie_changed
from inputs import Input
from judges import NOT_JUDGED, Verdict

SCHEMA = "core-spec/ossie-schema.json"
# Shown with all their changes.
SHOWN = [SCHEMA, "core-spec/grammar/OssieExpression.g4"]
# These say what an expression means, so they are named also if they are unchanged.
MEANING = [
    "core-spec/expression_language.md",
    "core-spec/relational_semantics.md",
    "core-spec/spec.md",
    "core-spec/wide_table_semantics.md",
]
TO_READ = ["compliance", "examples", "validation"]
REFERENCE = "crates/semaform-expr/tests/reference.tsv"
NO_REASON = "no reason is written"
NAMES = {"base": "BASE", "commit": "COMMIT", "ours": "ours"}


@dataclass(frozen=True)
class Head:
    """What was compared, and with what."""

    base: str
    commit: str
    # The versions of the format.
    base_version: str
    commit_version: str
    sdk: str
    sdk_has_changes: bool
    packages: dict[str, str]


def version_of(clone: Clone, commit: str) -> str:
    """The version of the format. Stops if a file that the report is about is not there."""
    for name in SHOWN + MEANING:
        if clone.read(commit, name) is None:
            raise Stop(f"{name} is not there at {commit}, so its changes cannot be shown")
    try:
        found = json.loads(clone.read(commit, SCHEMA))["properties"]["version"]["const"]
    except (ValueError, KeyError, TypeError):
        found = None
    if not isinstance(found, str):
        raise Stop(f"{SCHEMA} does not say the version of the format at {commit}")
    return found


def code(text: str) -> str:
    """A code span on one line, whatever is in the text."""
    text = "".join(
        f"\\u{ord(it):04x}" if unicodedata.category(it) in ("Cc", "Cf", "Zl", "Zp") else it for it in text
    )
    fence = "`" * (_longest_run(text) + 1)
    pad = " " if "`" in text or text != text.strip() else ""
    return f"{fence}{pad}{text}{pad}{fence}"


def _longest_run(text: str) -> int:
    return max((len(it) for it in re.findall("`+", text)), default=0)


def _block(text: str, language: str) -> list[str]:
    fence = "`" * max(3, _longest_run(text) + 1)
    return [f"{fence}{language}", text.rstrip("\n"), fence, ""]


def _count(number: int, one: str, many: str | None = None) -> str:
    return f"{number} {one if number == 1 else many or one + 's'}"


def _short(commit: str) -> str:
    return code(commit[:7])


def _where(it: Input) -> str:
    """Each path once, with the commits that have it."""
    origins: dict[str, list[str]] = {}
    for origin, path in it.paths:
        origins.setdefault(path, []).append(NAMES[origin])
    return ", ".join(f"{code(path)} ({' and '.join(at)})" for path, at in origins.items())


def name_of(it: Input) -> str:
    """What an input is called: an expression by itself, and a document by its places."""
    return f"{code(it.content.decode())} in {_where(it)}" if it.kind == "expression" else _where(it)


def _order(row: Row) -> tuple:
    it = row.input
    return it.kind, it.paths[0][1], it.content if it.kind == "expression" else b"", it.key


def _said(verdict: Verdict) -> str:
    codes = ", ".join(f"{name} {severity} × {number}" for name, severity, number in verdict.diagnostics)
    message = verdict.message.split("\n")[0]
    return verdict.says + (f" [{codes}]" if codes else "") + (f": {code(message)}" if message else "")


def _all_verdicts(row: Row) -> list[str]:
    return [
        f"  - Ossie at BASE: {_said(row.base)}",
        f"  - Ossie at COMMIT: {_said(row.commit)}",
        f"  - ours: {_said(row.ours)}",
    ]


def _or_nothing(lines: list[str]) -> list[str]:
    return [*(lines or ["Nothing."]), ""]


class Reasons:
    """What is written in our repository about a difference."""

    def __init__(self, sdk: Repository, at: str | None, base: str) -> None:
        self.sdk, self.at = sdk, at
        self.grammar = {}
        self.grammar_is_of = "a commit that is not named"
        for line in (sdk.read(at, REFERENCE) or b"").decode().split("\n"):
            verdict, _, rest = line.partition("\t")
            if line.startswith("# ossie: "):
                of = line.removeprefix("# ossie: ")
                self.grammar_is_of = "BASE" if of == base else _short(of)
            if verdict in ("OK", "BAD"):
                self.grammar[rest.split("\t")[0]] = verdict

    def of(self, row: Row) -> str:
        if row.input.kind == "expression":
            text = row.input.content.decode()
            # As Reference.java writes it.
            for it, escaped in [("\\", "\\\\"), ("\t", "\\t"), ("\n", "\\n"), ("\r", "\\r")]:
                text = text.replace(it, escaped)
            verdict = self.grammar.get(text)
            says = {"OK": "accepts", "BAD": "refuses"}.get(verdict)
            return f"Ossie's grammar at {self.grammar_is_of} {says} it" if says else NO_REASON
        found = [self._of_case(path) for origin, path in row.input.paths if origin == "ours"]
        return "; ".join(code(it) for it in found if it) or NO_REASON

    def _of_case(self, path: str) -> str | None:
        expected = self.sdk.read(self.at, path.rsplit(".", 1)[0] + ".expect.json")
        if expected is not None:
            return json.loads(expected).get("reason")
        lines = self.sdk.read(self.at, path).decode(errors="replace").split("\n")
        return next((it.partition("differs:")[2].strip() for it in lines if it.startswith("#! differs:")), None)


def write(
    head: Head,
    clone: Clone,
    sdk: Repository,
    at: str | None,
    rows: list[Row],
    left_out: list[tuple[str, str, str]],
) -> str:
    """The report. `at` is the commit of ours that was judged, or `None` for the working tree."""
    base, commit = head.base, head.commit
    rows = sorted(rows, key=_order)
    groups = {name: [it for it in rows if group(it) == name] for name in (NOT_JUDGED, AGREED, NEW, KNOWN)}
    changed = [it for it in rows if ossie_changed(it)]
    contradicted = [it for it in rows if contradictions(it)]
    files = clone.changed(base, commit, "core-spec/")
    to_read = clone.commits(base, commit, *TO_READ)

    lines = ["# What changed in Ossie", ""]
    if head.base_version != head.commit_version:
        lines += [
            f"**The version of the format changed from {code(head.base_version)} to "
            f"{code(head.commit_version)}.** Our loader refuses every document of the new version for "
            "that reason alone.",
            "",
        ]
    versions = ", ".join(f"{name} {version}" for name, version in head.packages.items())
    state = "with a working tree that had changes" if head.sdk_has_changes else "with a clean working tree"
    lines += [
        f"- BASE, our pin: {code(base)} of {clone.date(base)}, format {code(head.base_version)}",
        f"- COMMIT: {code(commit)} of {clone.date(commit)}, format {code(head.commit_version)}",
        f"- Between them: {_count(len(clone.commits(base, commit)), 'commit')}",
        f"- Our crates: {code(head.sdk)}, {state}",
        f"- Tools: {versions}",
        "",
        "## Summary",
        "",
    ]
    not_judged = len(groups[NOT_JUDGED])
    new_agreed = sum(not it.input.is_at_base for it in groups[AGREED])

    def total(what: str, number: int, text: str) -> str:
        return f"- {what}: {text if number else 'nothing'}"

    lines += [
        f"- Inputs: {len(rows)}. **{not_judged or 'None'} could not be judged**",
        total("Changes in the format", len(files), _count(len(files), "changed file")),
        total("New differences", len(groups[NEW]), _count(len(groups[NEW]), "new difference")),
        total("Ossie changed its verdict", len(changed), _count(len(changed), "changed verdict")),
        total("Lists that contradict a judge", len(contradicted), _count(len(contradicted), "expression")),
        f"- Agreed: {_count(len(groups[AGREED]), 'input')}, {new_agreed} of them new at COMMIT",
        total("Other changes to read", len(to_read), _count(len(to_read), "commit")),
        total("Known differences", len(groups[KNOWN]), _count(len(groups[KNOWN]), "known difference")),
        "",
        "## Changes in the format",
        "",
        *_format(clone, base, commit, files),
        "## Verdicts",
        "",
        "### New differences",
        "",
    ]
    lines += _or_nothing([line for it in groups[NEW] for line in [f"- {name_of(it.input)}", *_all_verdicts(it)]])
    lines += ["### Ossie changed its verdict", ""]
    lines += _or_nothing([line for it in changed for line in [f"- {name_of(it.input)}", *_all_verdicts(it)]])
    lines += ["### Lists that contradict a judge", ""]
    lines += _or_nothing([f"- {name_of(it.input)}: {', '.join(contradictions(it))}" for it in contradicted])
    lines += ["## Other changes to read", ""]
    lines += _or_nothing([f"- {_short(it)} {code(title)}" for it, _, title in to_read])
    lines += ["## Not compared", "", *_not_compared(clone, base, commit, left_out)]
    lines += ["### Not judged", ""]
    lines += _or_nothing(
        [line for it in groups[NOT_JUDGED] for line in [f"- {name_of(it.input)}", *_all_verdicts(it)]]
    )
    lines += ["## Known differences", ""]
    reasons = Reasons(sdk, at, base)
    lines += _or_nothing(
        [
            f"- {name_of(it.input)}: Ossie {it.commit.says} it, we {it.ours.says} it; {reasons.of(it)}"
            for it in groups[KNOWN]
        ]
    )
    return "\n".join(lines).rstrip("\n") + "\n"


def _format(clone: Clone, base: str, commit: str, changed: list[str]) -> list[str]:
    lines = [] if changed else ["Unchanged.", ""]
    for name in sorted({*changed, *MEANING}):
        if name not in changed:
            lines += [f"- {code(name)}: unchanged"]
            continue
        added, removed = clone.counts(base, commit, name)
        lines += [f"- {code(name)}: {added} added, {removed} removed"]
        lines += [f"  - {_short(it)} {code(title)}" for it, _, title in clone.commits(base, commit, name)]
        if name not in SHOWN:
            command = ["git", "diff", base[:7], commit[:7], "--", name]
            lines += [f"  - {code(shlex.join(command))}"]
    lines.append("")
    for name in SHOWN:
        if name in changed:
            lines += [f"All changes of {code(name)}:", "", *_block(clone.diff(base, commit, name), "diff")]
    return lines


def _not_compared(clone: Clone, base: str, commit: str, left_out: list[tuple[str, str, str]]) -> list[str]:
    covered = {"core-spec", *TO_READ}
    origins = {"base": "BASE", "commit": "COMMIT", "base and commit": "BASE and COMMIT"}
    others = sorted({*clone.top(base), *clone.top(commit)} - covered, key=lambda it: (it != "extensions", it))
    return [
        "The meaning of expressions, and the results of compliance queries. A meaning can change",
        "without any verdict changing, so the changed documents above have to be read.",
        "",
        "At the top of Ossie's repository, with the number of commits that touch it:",
        "",
        *_or_nothing([f"- {code(it)}: {len(clone.commits(base, commit, it))}" for it in others]),
        "Files in `compliance` and `examples` that are no models:",
        "",
        *_or_nothing([f"- {code(path)}: {why} ({origins[at]})" for path, why, at in left_out]),
    ]
