"""Reads Git repositories without changing them."""

import os
import re
import subprocess
import tempfile
from pathlib import Path

ADDRESS = re.compile(r"(https://github\.com/|git@github\.com:)apache/ossie(\.git)?/?")
HASH = re.compile("[0-9a-f]{40}")
ENVIRONMENT = {
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_ATTR_NOSYSTEM": "1",
    # A clone that was made without the files would fetch and store them.
    "GIT_NO_LAZY_FETCH": "1",
    "GIT_OPTIONAL_LOCKS": "0",
    "GIT_TERMINAL_PROMPT": "0",
    "LC_ALL": "C",
}
# Some defaults of these differ between versions of Git.
DIFF = [
    "-c",
    "core.attributesFile=/dev/null",
    "-c",
    "core.quotePath=true",
    "-c",
    "diff.suppressBlankEmpty=false",
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--no-renames",
    "--full-index",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--diff-algorithm=myers",
    "--indent-heuristic",
    "--inter-hunk-context=0",
]


class Stop(Exception):
    """Nothing more can be done. The message says to the user why."""


class Repository:
    """A repository. Where a commit is asked for, `None` is the working tree."""

    def __init__(self, path: Path) -> None:
        self.path = Path(path).resolve()
        self._trees: dict[str, dict[str, str]] = {}
        self._others: dict[str, dict[str, str]] = {}
        self._bare: tempfile.TemporaryDirectory | None = None
        if not self.path.is_dir() or self._run("rev-parse", "--git-dir").returncode:
            raise Stop(f"{path} is not a Git repository")

    def _run(self, *arguments: str, given: bytes | None = None) -> subprocess.CompletedProcess:
        command = ["git", "-C", str(self.path), "--literal-pathspecs", *arguments]
        environment = {name: value for name, value in os.environ.items() if not name.startswith("GIT_")}
        return subprocess.run(command, input=given, env=environment | ENVIRONMENT, capture_output=True)

    def _git(self, *arguments: str, given: bytes | None = None) -> bytes:
        done = self._run(*arguments, given=given)
        if done.returncode:
            problem = done.stderr.decode(errors="replace").strip()
            raise Stop(f"git {arguments[0]} failed in {self.path}: {problem}")
        return done.stdout

    def _diff(self, option: str, before: str, after: str, path: str) -> bytes:
        """Runs `git diff` where no settings and attributes of this repository can change it."""
        before, after = self.resolve(before), self.resolve(after)
        if self._bare is None:
            objects = self._git("rev-parse", "--path-format=absolute", "--git-path", "objects")
            self._bare = tempfile.TemporaryDirectory()
            self._git("init", "-q", "--bare", "--template=", self._bare.name)
            Path(self._bare.name, "objects/info").mkdir(exist_ok=True)
            Path(self._bare.name, "objects/info/alternates").write_bytes(objects)
        return self._git(f"--git-dir={self._bare.name}", *DIFF, option, before, after, "--", path)

    def _tree(self, commit: str) -> dict[str, str]:
        """The hash of each regular file. Links and submodules are in `_others`."""
        if not HASH.fullmatch(commit):
            commit = self.resolve(commit)
        if commit not in self._trees:
            tree, others = {}, {}
            for entry in self._git("ls-tree", "-r", "-z", commit).split(b"\0"):
                if entry:
                    about, path = entry.split(b"\t", 1)
                    mode, _, found = about.decode().split(" ")
                    (tree if mode.startswith("100") else others)[os.fsdecode(path)] = found
            self._trees[commit], self._others[commit] = tree, others
        return self._trees[commit]

    def resolve(self, name: str) -> str:
        """The full hash of what the user named."""
        done = self._run("rev-parse", "--verify", "--quiet", "--end-of-options", f"{name}^{{commit}}")
        if done.returncode:
            raise Stop(f"there is no commit `{name}` in {self.path}")
        return done.stdout.decode().strip()

    def files(self, commit: str | None) -> list[str]:
        if commit is not None:
            return sorted(self._tree(commit))
        names = self._git("ls-files", "-z", "-co", "--exclude-standard").split(b"\0")
        there = {os.fsdecode(name) for name in names if name}
        return sorted(name for name in there if (self.path / name).is_file())

    def others(self, commit: str) -> list[str]:
        """The links and submodules, which are not read."""
        commit = self.resolve(commit)
        self._tree(commit)
        return sorted(self._others[commit])

    def read(self, commit: str | None, path: str) -> bytes | None:
        if commit is None:
            file = self.path / path
            return file.read_bytes() if file.is_file() else None
        found = self._tree(commit).get(path)
        return None if found is None else self._git("cat-file", "blob", found)

    def top(self, commit: str) -> list[str]:
        """The names at the root."""
        names = self._git("ls-tree", "-z", "--name-only", commit).split(b"\0")
        return sorted(os.fsdecode(name) for name in names if name)

    def extract(self, commit: str, folder: Path) -> None:
        """Writes the files of a commit into a new folder."""
        tree = self._tree(commit)
        output = self._git("cat-file", "--batch", given="".join(f"{it}\n" for it in tree.values()).encode())
        at = 0
        for path in tree:
            end = output.index(b"\n", at)
            size = int(output[at:end].split()[2])
            file = folder / path
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(output[end + 1 : end + 1 + size])
            at = end + 1 + size + 1

    def diff(self, before: str, after: str, path: str) -> str:
        return self._diff("--unified=3", before, after, path).decode(errors="replace")

    def counts(self, before: str, after: str, path: str) -> tuple[int, int]:
        """The number of lines added and removed. A file that is not text counts as none."""
        lines = self._diff("--numstat", before, after, path).decode().splitlines()
        numbers = [[0 if it == "-" else int(it) for it in line.split("\t")[:2]] for line in lines]
        return sum(it[0] for it in numbers), sum(it[1] for it in numbers)

    def date(self, commit: str) -> str:
        return self._git("log", "-1", "--no-show-signature", "--no-color", "--format=%cs", commit).decode().strip()

    def commits(self, before: str, after: str, *paths: str) -> list[tuple[str, str, str]]:
        """The hash, date and title of each commit after `before`, oldest first."""
        what = [f"{before}..{after}"] + (["--", *paths] if paths else [])
        output = self._git(
            "log", "--reverse", "--topo-order", "--no-show-signature", "--no-color", "-z",
            "--format=%H%x09%cs%x09%s", *what,
        )  # fmt: skip
        entries = output.decode(errors="replace").split("\0")
        return [tuple(entry.split("\t", 2)) for entry in entries if entry]

    def is_ancestor(self, before: str, after: str) -> bool:
        return self._run("merge-base", "--is-ancestor", before, after).returncode == 0

    def changed(self, before: str, after: str, *places: str) -> list[str]:
        """The files that differ. A place is a file, or a folder with a slash at its end."""
        before, after = self.resolve(before), self.resolve(after)
        # A link can have the same hash as a file, so they are compared apart.
        trees = self._tree(before).items() ^ self._tree(after).items()
        others = self._others[before].items() ^ self._others[after].items()
        differ = {path for path, _ in trees | others}
        return sorted(
            path for path in differ if any(path == it or it[-1] == "/" and path.startswith(it) for it in places)
        )

    def fork_point(self, one: str, other: str) -> str:
        """The last commit that both have."""
        done = self._run("merge-base", self.resolve(one), self.resolve(other))
        if done.returncode:
            raise Stop(f"{one} and {other} have no commit in common")
        return done.stdout.decode().split()[0]

    def has_changes(self) -> bool:
        return bool(self._git("status", "--porcelain", "--untracked-files=all"))


class Clone(Repository):
    """The user's clone of Ossie."""

    def check(self, base: str, commit: str) -> None:
        """Finds mistakes. It cannot prove who merged a commit, since a clone can be changed."""
        remotes = []
        for name in self._git("remote").decode().split():
            address = self._run("config", "--get", f"remote.{name}.url").stdout.decode().strip()
            if ADDRESS.fullmatch(address):
                remotes.append(name)
        if not remotes:
            raise Stop(f"{self.path} has no remote https://github.com/apache/ossie")
        branches = [f"refs/remotes/{name}/main" for name in remotes]
        branches = [it for it in branches if not self._run("rev-parse", "--verify", "--quiet", it).returncode]
        if not branches:
            raise Stop(f"{self.path} has no branch `main` of Apache. Fetch it first")
        is_shallow = self._git("rev-parse", "--is-shallow-repository").strip() == b"true"
        missing = []
        if not is_shallow:
            base, commit = self.resolve(base), self.resolve(commit)
            objects = self._git("rev-list", "--objects", "--no-walk", "--missing=print", base, commit)
            missing = [line for line in objects.splitlines() if line.startswith(b"?")]
        if is_shallow or missing:
            raise Stop(f"{self.path} lacks files or commits, and nothing is fetched here. Make a full clone")
        if not any(self.is_ancestor(commit, it) for it in branches):
            raise Stop(f"{commit} is not in the branch `main` of Apache, as it was last fetched")
        if base == commit:
            raise Stop(f"{commit} does not come after the supported commit, since it is the same one")
        if not self.is_ancestor(base, commit):
            raise Stop(f"{commit} does not come after {base}")
