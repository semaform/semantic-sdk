"""Writes and reads the record of a comparison: a line with the verdicts for each input.

First are lines `# name: value`, then one with the names of the columns. Fields are separated by
tabs, and lists are JSON. The contents of the inputs are not in it. They are in Git.
"""

import json
import os
import re
import tempfile
from dataclasses import dataclass
from pathlib import Path

from clone import Clone, Repository, Stop
from groups import Row
from inputs import Input, expressions
from judges import ACCEPTED, NOT_JUDGED, REFUSED

COMMITS = {"base": "ossie base", "commit": "ossie commit", "sdk_commit": "sdk"}
COLUMNS = ["kind", "format", "hash", "paths", "base", "commit", "ours", "diagnostics"]
KINDS = {("document", "json"), ("document", "yaml"), ("expression", "sql")}
ORIGINS = ("base", "commit", "ours")
VERDICTS = (ACCEPTED, REFUSED, NOT_JUDGED)
SEVERITIES = ("error", "warning")


@dataclass(frozen=True)
class Line:
    key: tuple[str, str, str]
    # Origin and path.
    paths: tuple[tuple[str, str], ...]
    base: str
    commit: str
    ours: str
    # Ours: code, severity and number.
    diagnostics: tuple[tuple[str, str, int], ...]


@dataclass(frozen=True)
class Record:
    # The commits of Ossie, and that of our crates.
    base: str
    commit: str
    sdk_commit: str
    tools: dict[str, str]
    lines: list[Line]


def line_of(row: Row) -> Line:
    it = row.input
    return Line(it.key, tuple(it.paths), row.base.says, row.commit.says, row.ours.says, row.ours.diagnostics)


def to_json(value: object) -> str:
    return json.dumps(value, separators=(",", ":"))


def write(record: Record) -> bytes:
    lines = [f"# {name}: {getattr(record, field)}" for field, name in COMMITS.items()]
    lines.append(f"# inputs: {len(record.lines)}")
    lines += [f"# {name}: {version}" for name, version in record.tools.items()]
    lines.append("\t".join(COLUMNS))
    for it in record.lines:
        fields = [*it.key, to_json(it.paths), it.base, it.commit, it.ours, to_json(it.diagnostics)]
        lines.append("\t".join(fields))
    return ("\n".join(lines) + "\n").encode()


def read(content: bytes) -> Record:
    try:
        lines = content.decode().split("\n")
    except UnicodeDecodeError:
        raise Stop("the record is not UTF-8") from None
    head, number = {}, 0
    while number < len(lines) and lines[number].startswith("# "):
        name, _, value = lines[number][2:].partition(": ")
        head[name] = value
        number += 1
    if number == len(lines) or lines[number].split("\t") != COLUMNS:
        raise Stop(f"the record has other columns than {', '.join(COLUMNS)}")
    commits = {}
    for field, name in COMMITS.items():
        commits[field] = head.pop(name, "")
        if not re.fullmatch("[0-9a-f]{40}", commits[field]):
            raise Stop(f"the record does not say the commit `{name}`")
    count = head.pop("inputs", "")
    if not count.isdecimal():
        raise Stop("the record does not say how many inputs it has")
    if lines[-1]:
        raise Stop("the end of the record is missing")
    found: list[Line] = []
    for number, text in enumerate(lines[number + 1 : -1], number + 2):
        try:
            line = _line(text)
        except (ValueError, TypeError):
            raise Stop(f"line {number} of the record cannot be read") from None
        # In order, so that none is there twice.
        if found and line.key <= found[-1].key:
            raise Stop(f"line {number} of the record is there twice or not in order")
        found.append(line)
    # A record that was cut off would say that less was judged.
    if len(found) != int(count):
        raise Stop(f"the record has {len(found)} inputs, and says that it has {count} inputs")
    return Record(**commits, tools=head, lines=found)


def _line(text: str) -> Line:
    kind, format, hash, paths, base, commit, ours, diagnostics = text.split("\t")
    paths = tuple((origin, path) for origin, path in json.loads(paths))
    diagnostics = tuple((code, severity, count) for code, severity, count in json.loads(diagnostics))
    is_good = (
        (kind, format) in KINDS
        and re.fullmatch("[0-9a-f]{64}", hash)
        and paths
        and all(origin in ORIGINS and isinstance(path, str) for origin, path in paths)
        and all(it in VERDICTS for it in (base, commit, ours))
        and all(
            isinstance(code, str) and severity in SEVERITIES and type(count) is int and count > 0
            for code, severity, count in diagnostics
        )
    )
    if not is_good:
        raise ValueError
    return Line((kind, format, hash), paths, base, commit, ours, diagnostics)


def write_new(file: Path, content: bytes) -> None:
    """Writes a file that is not there yet, and all of it or nothing."""
    try:
        with tempfile.TemporaryDirectory(dir=file.parent) as temporary:
            whole = Path(temporary) / file.name
            whole.write_bytes(content)
            # Unlike a rename, this fails if there is a file.
            os.link(whole, file)
    except FileExistsError:
        raise Stop(f"{file} is there already, and is never overwritten") from None
    except OSError as error:
        raise Stop(f"cannot write {file}: {error.strerror}") from None


def contents(record: Record, clone: Clone, sdk: Repository) -> list[Input]:
    """The inputs of a record as they were, from the commits that it names."""
    places = {"base": (clone, record.base), "commit": (clone, record.commit), "ours": (sdk, record.sdk_commit)}
    lists: dict[tuple[str, str], dict[str, bytes]] = {}

    def find(line: Line, origin: str, path: str) -> bytes:
        kind, format, hash = line.key
        repository, at = places[origin]
        if (origin, path) not in lists:
            content = repository.read(at, path)
            if content is None:
                raise Stop(f"{path} of the record is not there at {at}")
            every = expressions(content, path) if kind == "expression" else [content]
            lists[origin, path] = {Input(kind, format, it).hash: it for it in every}
        if hash not in lists[origin, path]:
            raise Stop(f"{path} at {at} does not have the {kind} {hash} of the record")
        return lists[origin, path][hash]

    found = []
    for line in record.lines:
        content = [find(line, origin, path) for origin, path in line.paths]
        found.append(Input(line.key[0], line.key[1], content[0], list(line.paths)))
    return found
