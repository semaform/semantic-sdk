"""Collects the documents and expressions that are judged."""

import hashlib
import json
from dataclasses import dataclass, field

from clone import Repository, Stop

LISTS = ["compliance/expressions/valid.txt", "compliance/expressions/invalid.txt"]
FOLDERS = ["compliance", "examples"]
OUR_DOCUMENTS = ["crates/semaform-model/tests/cases/", "crates/semaform-expr/tests/names/"]
OUR_LISTS = [
    "crates/semaform-expr/tests/tools/edge_cases.txt",
    "crates/semaform-expr/tests/tools/examples.txt",
]
OTHER_KIND = "is neither YAML nor JSON"
FORMATS = {"json": "json", "yaml": "yaml", "yml": "yaml"}


@dataclass
class Input:
    """A document or expression, with every place that has it.

    The same bytes as JSON and as YAML are two inputs, since the format decides how they are
    read. An origin is `base`, `commit` or `ours`.
    """

    kind: str
    format: str
    content: bytes
    paths: list[tuple[str, str]] = field(default_factory=list)

    @property
    def hash(self) -> str:
        return hashlib.sha256(self.content).hexdigest()

    @property
    def key(self) -> tuple[str, str, str]:
        return self.kind, self.format, self.hash

    @property
    def is_at_base(self) -> bool:
        """Ours count too: they were there before the change of Ossie."""
        return any(origin != "commit" for origin, _ in self.paths)


def format_of(path: str) -> str | None:
    name = path.rsplit("/", 1)[-1]
    return FORMATS.get(name.rsplit(".", 1)[-1].lower()) if "." in name else None


def expressions(content: bytes, name: str) -> list[bytes]:
    """The lines of a list, without empty ones and comments."""
    try:
        lines = content.decode().split("\n")
    except UnicodeDecodeError:
        raise Stop(f"{name} is not UTF-8") from None
    lines = [line.removesuffix("\r") for line in lines]
    return [line.encode() for line in lines if line.strip() and not line.startswith("#")]


def why_no_model(content: bytes, format: str) -> str | None:
    # Here, so that a missing package is reported by `check_packages`.
    import yaml

    try:
        text = content.decode()
        # Without types, so that no value is refused.
        if format == "json":
            data = json.loads(text.removeprefix("\ufeff"), parse_int=str, parse_float=str)
        else:
            data = yaml.load(text, Loader=yaml.BaseLoader)
    except (ValueError, yaml.YAMLError, RecursionError):
        return f"cannot be read as {format.upper()}"
    return None if isinstance(data, dict) and "datasets" in data else "has no `datasets`"


def _of_ossie(clone: Repository, at: str) -> tuple[list[tuple[str, str, bytes, str]], list[tuple[str, str]]]:
    found, left_out = [], []
    for name in LISTS:
        content = clone.read(at, name)
        lines = expressions(content, name) if content is not None else []
        if not lines:
            raise Stop(f"{name} is not there or has no expression at {at}, so nothing can be compared")
        found += [("expression", "sql", line, name) for line in lines]
    for folder in FOLDERS:
        models = 0
        for path in clone.files(at):
            format = format_of(path)
            if not path.startswith(f"{folder}/") or path in LISTS:
                continue
            if format is None:
                left_out.append((path, OTHER_KIND))
                continue
            content = clone.read(at, path)
            why = why_no_model(content, format)
            if why:
                left_out.append((path, why))
            else:
                found.append(("document", format, content, path))
                models += 1
        if not models:
            raise Stop(f"`{folder}` has no model at {at}, so nothing can be compared")
        links = [path for path in clone.others(at) if path.startswith(f"{folder}/")]
        left_out += [(path, "is a link or a submodule") for path in links]
    return found, left_out


def _of_ours(sdk: Repository, at: str | None) -> list[tuple[str, str, bytes, str]]:
    found = []
    for name in OUR_LISTS:
        content = sdk.read(at, name)
        if content is None:
            raise Stop(f"{name} is not there")
        found += [("expression", "sql", line, name) for line in expressions(content, name)]
    for path in sdk.files(at):
        folder, _, name = path.rpartition("/")
        is_case = f"{folder}/" in OUR_DOCUMENTS and format_of(name)
        if is_case and name != "upstream.json" and not name.endswith(".expect.json"):
            found.append(("document", format_of(name), sdk.read(at, path), path))
    return found


def collect(
    clone: Repository, base: str, commit: str, sdk: Repository, sdk_commit: str | None
) -> tuple[list[Input], list[tuple[str, str, str]]]:
    """All inputs in the order of their keys.

    Then the files that are none: the path, the reason, and the origins as `base and commit`.
    """
    inputs: dict[tuple[str, str, str], Input] = {}
    left_out: dict[tuple[str, str], list[str]] = {}

    def add(origin: str, found: list[tuple[str, str, bytes, str]]) -> None:
        for kind, format, content, path in found:
            new = Input(kind, format, content)
            it = inputs.setdefault(new.key, new)
            if (origin, path) not in it.paths:
                it.paths.append((origin, path))

    for origin, at in [("base", base), ("commit", commit)]:
        found, others = _of_ossie(clone, at)
        add(origin, found)
        for it in others:
            left_out.setdefault(it, []).append(origin)
    add("ours", _of_ours(sdk, sdk_commit))
    for it in inputs.values():
        it.paths.sort()
    return [inputs[key] for key in sorted(inputs)], sorted((*it, " and ".join(at)) for it, at in left_out.items())
