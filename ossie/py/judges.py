"""Asks Ossie's validator at a commit, and our crates, what they accept."""

import json
import os
import platform
import re
import subprocess
import sys
import tempfile
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from importlib.metadata import PackageNotFoundError, version
from pathlib import Path

from clone import Clone, Stop
from inputs import Input

ACCEPTED, REFUSED, NOT_JUDGED = "accepted", "refused", "not judged"
SECONDS = 60
Key = tuple[str, str, str]


@dataclass(frozen=True)
class Verdict:
    says: str
    # The first error, or why there is no verdict.
    message: str = ""
    # Code, severity and number. Only our crates have codes.
    diagnostics: tuple[tuple[str, str, int], ...] = ()


def check_packages(requirements: Path) -> dict[str, str]:
    """The versions of Python and the packages, which have to be the listed ones."""
    lines = [line.split("#")[0].strip() for line in requirements.read_text().splitlines()]
    needed = dict(sorted(line.split("==") for line in lines if line))
    found, wrong = {"python": platform.python_version()}, []
    for name, wanted in needed.items():
        try:
            found[name] = version(name)
        except PackageNotFoundError:
            found[name] = "missing"
        if found[name] != wanted:
            wrong.append(f"{name} {wanted} ({found[name]})")
    if wrong:
        raise Stop(
            f"{sys.executable} needs {', '.join(wrong)}. "
            f"Install them with `python3 -m pip install -r {requirements}`"
        )
    return found


def _numbers(text: str) -> list[int]:
    return [int(it) for it in re.findall(r"\d+", text)]


def build(root: Path) -> Path:
    """Builds our program from the files in `root` as they are now, and says where it is."""
    command = ["cargo", "build", "-p", "ossie-judge", "--locked", "--message-format=json-render-diagnostics"]
    done = subprocess.run(command, cwd=root, capture_output=True, text=True)
    if done.returncode:
        raise Stop(f"the program that asks our crates cannot be built:\n{done.stderr.strip()}")
    for line in reversed(done.stdout.splitlines()):
        message = json.loads(line)
        if message.get("executable") and message["target"]["name"] == "ossie-judge":
            return Path(message["executable"])
    raise Stop("Cargo does not say where it has put ossie-judge")


def _converse(command: list[str], requests: list[dict], environment: dict[str, str]) -> list[Verdict]:
    """Sends the requests, and starts the program again after one that ended it."""
    verdicts: list[Verdict] = []
    while len(verdicts) < len(requests):
        before = len(verdicts)
        rest = requests[len(verdicts) :]
        given = "".join(json.dumps(it) + "\n" for it in rest).encode()
        try:
            done = subprocess.run(
                command, input=given, env=environment, capture_output=True, timeout=SECONDS
            )
            output, errors, why = done.stdout, done.stderr, f"the program ended with {done.returncode}"
        except subprocess.TimeoutExpired as expired:
            output, errors = expired.stdout or b"", expired.stderr or b""
            done, why = None, f"no answer within {SECONDS} seconds"
        if done and done.returncode == 3 and not output:
            raise Stop(errors.decode(errors="replace").strip())
        # The last one is empty, or was cut off.
        for request, line in zip(rest, output.decode().split("\n")[:-1]):
            answer = json.loads(line)
            if answer["id"] != request["id"]:
                raise Stop(f"{command[0]} answers {answer['id']} and was asked {request['id']}")
            diagnostics = tuple(tuple(it) for it in answer.get("diagnostics", []))
            verdicts.append(Verdict(answer["verdict"], answer["message"], diagnostics))
        # Without time left, the next one gets all of it again.
        is_slow = done is None and len(verdicts) > before
        if len(verdicts) < len(requests) and not is_slow:
            last = errors.decode(errors="replace").strip().splitlines()[-1:]
            verdicts.append(Verdict(NOT_JUDGED, ": ".join([why, *last])))
    return verdicts


def _request(number: int, it: Input, path: Path | None = None) -> dict:
    if path:
        return {"id": str(number), "kind": it.kind, "path": str(path)}
    return {"id": str(number), "kind": it.kind, "text": it.content.decode()}


class _Judge:
    name: str
    minimal: bytes

    def judge(self, inputs: list[Input]) -> dict[Key, Verdict]:
        raise NotImplementedError

    def try_out(self) -> None:
        """Stops if it does not accept what is right and refuse what is wrong."""
        import yaml

        try:
            minimal = yaml.load(self.minimal, Loader=yaml.BaseLoader)
        except yaml.YAMLError:
            minimal = None
        if not isinstance(minimal, dict):
            raise Stop(f"{self.name} cannot be tried: examples/minimal.yaml is no model")
        broken = minimal | {"datasets": "x"}
        trials = [
            ("examples/minimal.yaml", Input("document", "yaml", self.minimal), ACCEPTED),
            (
                "a document with a broken `datasets`",
                Input("document", "json", json.dumps(broken).encode()),
                REFUSED,
            ),
            ("`SUM(amount)`", Input("expression", "sql", b"SUM(amount)"), ACCEPTED),
            ("`SUM(`", Input("expression", "sql", b"SUM("), REFUSED),
        ]
        verdicts = self.judge([it for _, it, _ in trials])
        for what, it, wanted in trials:
            found = verdicts[it.key]
            if found.says != wanted:
                raise Stop(
                    f"{self.name} cannot be used: {what} has to be {wanted}, "
                    f"and is {found.says} ({found.message or 'no message'})"
                )


class Upstream(_Judge):
    """Ossie's validator in a folder with the files of one commit.

    This runs code from there. It gets no variables of ours, and that is all: it is no sandbox.
    """

    def __init__(self, folder: Path, name: str = "Ossie's validator") -> None:
        self.folder, self.name = folder.resolve(), name
        for needed in ["examples/minimal.yaml", "validation/validate.py"]:
            if not (folder / needed).is_file():
                raise Stop(f"{name} cannot be used: its revision has no {needed}")
        self.minimal = (folder / "examples/minimal.yaml").read_bytes()

    def try_out(self) -> None:
        # Its first lines name the lowest versions, as `#     "sqlglot>=30.29.0",`.
        head = (self.folder / "validation/validate.py").read_text().partition("# ///\n")[0]
        for name, lowest in re.findall(r'^#\s+"([\w-]+)>=([0-9.]+)"', head, re.MULTILINE):
            try:
                is_enough = _numbers(version(name)) >= _numbers(lowest)
            except PackageNotFoundError:
                is_enough = False
            if not is_enough:
                raise Stop(f"{self.name} needs {name} {lowest}. Record again with it first, see docs/ossie.md")
        super().try_out()

    def _python(self, script: Path, *arguments: str) -> list[str]:
        # Not `-I`, which also ignores PYTHONHASHSEED. The variables are all ours anyway.
        return [sys.executable, "-s", "-P", "-B", str(script), *arguments]

    def judge(self, inputs: list[Input]) -> dict[Key, Verdict]:
        documents = [it for it in inputs if it.kind == "document"]
        others = [it for it in inputs if it.kind != "document"]
        with tempfile.TemporaryDirectory() as temporary:
            home = Path(temporary).resolve() / "home"
            home.mkdir()
            environment = {
                "PATH": os.environ["PATH"],
                "HOME": str(home),
                # So that the first of several messages is always the same.
                "PYTHONHASHSEED": "0",
                "PYTHONUTF8": "1",
            }

            def clean(text: str) -> str:
                return text.replace(str(home), "…").replace(str(self.folder), "…")

            def one(place: tuple[int, Input]) -> Verdict:
                number, it = place
                folder = home.parent / str(number)
                folder.mkdir()
                (folder / f"document.{it.format}").write_bytes(it.content)
                command = self._python(self.folder / "validation/validate.py", f"document.{it.format}")
                return self._document(command, folder, environment, clean)

            with ThreadPoolExecutor(8) as pool:
                verdicts = dict(
                    zip([it.key for it in documents], pool.map(one, enumerate(documents)), strict=True)
                )
            script = Path(__file__).resolve().with_name("ask_expressions.py")
            answers = _converse(
                self._python(script, str(self.folder)),
                [_request(number, it) for number, it in enumerate(others)],
                environment,
            )
        for it, found in zip(others, answers, strict=True):
            verdicts[it.key] = Verdict(found.says, clean(found.message))
        return verdicts

    def _document(
        self, command: list[str], folder: Path, environment: dict[str, str], clean: Callable[[str], str]
    ) -> Verdict:
        try:
            done = subprocess.run(
                command, cwd=folder, env=environment, capture_output=True, timeout=SECONDS
            )
        except subprocess.TimeoutExpired:
            return Verdict(NOT_JUDGED, f"no answer within {SECONDS} seconds")
        lines = clean(done.stdout.decode(errors="replace")).splitlines()
        if done.returncode == 0 and any(it.startswith("Validation PASSED") for it in lines):
            return Verdict(ACCEPTED)
        if done.returncode == 1:
            name = command[-1]
            for at, line in enumerate(lines):
                if line.startswith("Validation FAILED with"):
                    messages = [it.strip() for it in lines[at + 1 :] if it.strip()]
                    return Verdict(REFUSED, messages[0] if messages else line)
                unreadable = f"Error: {name} is not valid UTF-8 text"
                if line.startswith(("Error: Invalid YAML:", "Error: Invalid JSON:", unreadable)):
                    return Verdict(REFUSED, line)
        errors = clean(done.stderr.decode(errors="replace")).splitlines()
        # What it printed says more than the end of a traceback.
        said = [it.strip() for it in lines + errors[-1:] if it.strip()]
        return Verdict(NOT_JUDGED, said[0] if said else f"it ended with {done.returncode} and said nothing")


def ask_upstream(clone: Clone, commit: str, name: str, inputs: list[Input]) -> dict[Key, Verdict]:
    """What Ossie's validator says at a commit, after it was tried."""
    with tempfile.TemporaryDirectory() as temporary:
        clone.extract(commit, Path(temporary))
        upstream = Upstream(Path(temporary), name)
        upstream.try_out()
        return upstream.judge(inputs)


class Ours(_Judge):
    """Our crates, by the program in `ossie/judge`."""

    name = "our program"

    def __init__(self, program: Path, minimal: bytes) -> None:
        self.program, self.minimal = program, minimal

    def judge(self, inputs: list[Input]) -> dict[Key, Verdict]:
        with tempfile.TemporaryDirectory() as temporary:
            requests = []
            for number, it in enumerate(inputs):
                path = None
                if it.kind == "document":
                    path = Path(temporary) / f"{number}.{it.format}"
                    path.write_bytes(it.content)
                requests.append(_request(number, it, path))
            answers = _converse([str(self.program)], requests, dict(os.environ))
        return {it.key: found for it, found in zip(inputs, answers, strict=True)}

