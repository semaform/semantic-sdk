"""Compares what our crates say after a move of the pin with a record from before. See moved.sh."""

import argparse
import sys
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

HERE = Path(__file__).resolve().parent
# `python3 -I` leaves this folder out.
sys.path.insert(0, str(HERE))

import record as records  # noqa: E402
from clone import Clone, Repository, Stop  # noqa: E402
from groups import NEW, Row, group  # noqa: E402
from inputs import Input  # noqa: E402
from judges import (  # noqa: E402
    ACCEPTED,
    NOT_JUDGED,
    Key,
    Ours,
    Verdict,
    ask_upstream,
    build,
    check_packages,
)
from pin import pin  # noqa: E402
from record import Line, Record, to_json  # noqa: E402
from report import code, name_of  # noqa: E402

ROOT = HERE.parents[1]
# What decides what our crates say.
SOURCES = ["crates/semaform-model/", "crates/semaform-expr/", "ossie/judge/", "Cargo.toml", "Cargo.lock"]
HEADER = """\
# What the move changed, for ossie/moved.sh. Write the name of a reason at the end of each
# finding, and at the end of the file a line for each reason: reason, its name, a sentence.
# The fields are separated by tabs.
"""


@dataclass(frozen=True)
class Finding:
    key: Key
    what: str
    before: str
    after: str


def check_record(sdk: Repository, file: Path) -> Record:
    """The record, if it is the approved one for the move on this branch."""
    try:
        path = file.resolve().relative_to(sdk.path).as_posix()
    except ValueError:
        raise Stop(f"{file} is not in {sdk.path}") from None
    main = sdk.resolve("refs/remotes/origin/main")
    start = sdk.fork_point("HEAD", main)
    # Where this branch began, and what is there now, since the record can be another one by now.
    for at in (start, main):
        approved = sdk.read(at, path)
        if approved is None:
            raise Stop(f"{path} is not there at {at} of origin/main. Merge it first")
        if approved != sdk.read(None, path) or approved != sdk.read("HEAD", path):
            raise Stop(f"{path} is not as it was at {at} of origin/main")
    found = records.read(approved)
    for at in (start, main):
        if pin(sdk, at) == found.commit:
            raise Stop(
                f"origin/main already has {found.commit} at {at}. "
                "This check is for the branch of a move, before it is merged"
            )
    for at in (start, main, found.sdk_commit):
        # A commit that is not in the history may not be there at all.
        if at == found.sdk_commit and not sdk.is_ancestor(at, start):
            raise Stop(f"{at} of the record is not in the history of {start}")
        if pin(sdk, at) != found.base:
            raise Stop(f"{at} has the pin {pin(sdk, at)}, and the record compares from {found.base}")
    for at in (start, main):
        changed = sdk.changed(found.sdk_commit, at, *SOURCES)
        if changed:
            raise Stop(f"{changed[0]} has changed since the record was made. Make a new one on main")
    if pin(sdk, None) != found.commit:
        raise Stop(f"this branch supports {pin(sdk, None)}, and the record is for {found.commit}")
    return found


def _text(says: str, diagnostics: tuple[tuple[str, str, int], ...]) -> str:
    return f"{says} {to_json(diagnostics)}" if diagnostics else says


def _ours(line: Line, now: Verdict) -> str | None:
    """What changed for our crates, that had a verdict before."""
    if now.says == NOT_JUDGED:
        return "coverage lost, ours"
    if now.says != line.ours:
        return f"now {now.says}"
    if now.says != ACCEPTED:
        return "other diagnostics" if now.diagnostics != line.diagnostics else None
    old, new = (
        Counter({(name, severity): number for name, severity, number in it})
        for it in (line.diagnostics, now.diagnostics)
    )
    changes = {(True, False): "warning added", (False, True): "warning gone", (True, True): "warning replaced"}
    return changes.get((bool(new - old), bool(old - new)))


def findings(line: Line, commit_now: Verdict, ours_now: Verdict) -> list[Finding]:
    """What the move changed for one input, by the table in docs/ossie.md."""
    found = []

    def add(what: str, before: str, after: str) -> None:
        found.append(Finding(line.key, what, before, after))

    now = _text(ours_now.says, ours_now.diagnostics)
    never = {"BASE": line.base, "COMMIT": line.commit, "ours": line.ours}
    never = [name for name, says in never.items() if says == NOT_JUDGED]
    if never:
        says_now = {"BASE": "not asked again", "COMMIT": commit_now.says, "ours": now}
        add("never judged", ", ".join(never), ", ".join(f"{it}: {says_now[it]}" for it in never))
    if line.commit != NOT_JUDGED and commit_now.says != line.commit:
        what = "coverage lost, Ossie" if commit_now.says == NOT_JUDGED else "Ossie differs"
        add(what, line.commit, commit_now.says)
    if line.ours != NOT_JUDGED:
        before = _text(line.ours, line.diagnostics)
        what = _ours(line, ours_now)
        if what:
            add(what, before, now)
        it = Input(line.key[0], line.key[1], b"", list(line.paths))
        row = Row(it, Verdict(line.base), Verdict(line.commit), Verdict(line.ours))
        if group(row) == NEW and ours_now.says == line.ours:
            add("not followed", f"Ossie: {line.commit}, ours: {line.ours}", f"ours: {ours_now.says}")
    return sorted(found, key=lambda it: it.what)


def _fields(it: Finding) -> list[str]:
    return ["finding", *it.key, it.what, it.before, it.after]


def draft(found: list[Finding]) -> str:
    return HEADER + "".join("\t".join([*_fields(it), ""]) + "\n" for it in found)


class Reasons:
    """The file with a reason for each finding."""

    def __init__(self, file: Path) -> None:
        # The name of the reason of each finding, and the sentence of each reason.
        self.names: dict[Finding, str] = {}
        self.sentences: dict[str, str] = {}
        self.problems: list[str] = []
        try:
            text = file.read_text("utf-8") if file.exists() else ""
        except (OSError, UnicodeDecodeError) as error:
            raise Stop(f"{file} cannot be read: {error}") from None
        for number, line in enumerate(text.split("\n"), 1):
            fields = line.split("\t")
            if not line.strip() or line.startswith("#"):
                continue
            if fields[0] == "finding" and len(fields) == 8:
                it = Finding((fields[1], fields[2], fields[3]), *fields[4:7])
                if it in self.names:
                    self.problems.append(f"line {number} of the reasons is there twice")
                self.names[it] = fields[7].strip()
            elif fields[0] == "reason" and len(fields) == 3:
                if fields[1] in self.sentences:
                    self.problems.append(f"the reason {code(fields[1])} is there twice")
                self.sentences[fields[1]] = fields[2].strip()
            else:
                raise Stop(f"line {number} of {file} is neither a finding nor a reason")

    def of(self, it: Finding) -> str | None:
        return self.sentences.get(self.names.get(it, "")) or None

    def check(self, found: list[Finding], names: dict[Key, str]) -> list[str]:
        """Everything that does not fit."""
        problems = list(self.problems)
        for it in found:
            if not self.names.get(it):
                problems.append(f"no reason for `{it.what}`, {it.after}: {names[it.key]}")
        for it in self.names:
            if it not in found:
                name = names.get(it.key, it.key[2])
                problems.append(f"not found any more: `{it.what}`, {it.after}: {name}")
        used = {name for name in self.names.values() if name}
        problems += [f"the reason {code(it)} is not there" for it in sorted(used - self.sentences.keys())]
        problems += [f"the reason {code(it)} is not used" for it in sorted(self.sentences.keys() - used)]
        problems += [f"the reason {code(it)} is empty" for it, text in self.sentences.items() if not text]
        return problems


def show(
    record: Record,
    packages: dict[str, str],
    found: list[Finding],
    names: dict[Key, str],
    ours: dict[Key, Verdict],
    reasons: Reasons,
) -> str:
    lines = [
        "# What the move of Ossie changes for us",
        "",
        f"From {code(record.base)} to {code(record.commit)}, against the record of {code(record.sdk_commit)}.",
        f"{len(record.lines)} inputs were judged again.",
        "",
    ]
    if packages != record.tools:
        old = ", ".join(f"{name} {version}" for name, version in record.tools.items())
        lines += [f"**The tools are other ones than in the record:** {code(old)}", ""]
    for what in sorted({it.what for it in found}):
        lines += [f"## {what}", ""]
        for it in found:
            if it.what == what:
                message = ours[it.key].message.split("\n")[0]
                lines += [f"- {names[it.key]}", f"  - before: {code(it.before)}", f"  - now: {code(it.after)}"]
                lines += [f"  - our message: {code(message)}"] if message else []
                lines += [f"  - reason: {code(reasons.of(it) or 'no reason')}"]
        lines.append("")
    if not found:
        lines += ["Nothing changed.", ""]
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(prog="moved.sh", allow_abbrev=False)
    parser.add_argument("clone", metavar="CLONE", type=Path)
    parser.add_argument("record", metavar="RECORD", type=Path)
    parser.add_argument("--draft", action="store_true")
    options = parser.parse_args()

    packages = check_packages(ROOT / "ossie/requirements.txt")
    sdk, clone = Repository(ROOT), Clone(options.clone)
    record = check_record(sdk, options.record)
    file = options.record.resolve().with_suffix(".reasons.tsv")
    if options.draft and file.exists():
        raise Stop(f"{file} is there already, and a draft never changes it")
    reasons = Reasons(file)
    clone.check(record.base, record.commit)
    inputs = records.contents(record, clone, sdk)

    ours = Ours(build(ROOT), clone.read(record.commit, "examples/minimal.yaml") or b"")
    ours.try_out()
    ossie_now = ask_upstream(clone, record.commit, "Ossie's validator at COMMIT", inputs)
    ours_now = ours.judge(inputs)
    found = [it for line in record.lines for it in findings(line, ossie_now[line.key], ours_now[line.key])]
    found.sort(key=lambda it: (it.what, it.after, it.before, it.key))

    names = {it.key: name_of(it) for it in inputs}
    sys.stdout.buffer.write(show(record, packages, found, names, ours_now, reasons).encode())
    sys.stdout.flush()
    if options.draft and found:
        records.write_new(file, draft(found).encode())
        print(f"moved.sh: wrote {file}. Now give each finding a reason", file=sys.stderr)
        return 1
    problems = reasons.check(found, names)
    for it in problems:
        print(f"moved.sh: {it}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Stop as stop:
        print(f"moved.sh: {stop}", file=sys.stderr)
        sys.exit(2)
