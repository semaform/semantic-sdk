"""Makes the small repositories that the tests use."""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
APACHE = "https://github.com/apache/ossie"
# The same for every repository, so that commits have the same hash each time.
ENVIRONMENT = {
    "PATH": os.environ["PATH"],
    "HOME": os.environ.get("HOME", "/"),
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_AUTHOR_NAME": "A",
    "GIT_AUTHOR_EMAIL": "a@example.com",
    "GIT_AUTHOR_DATE": "2026-01-02T03:04:05Z",
    "GIT_COMMITTER_NAME": "A",
    "GIT_COMMITTER_EMAIL": "a@example.com",
    "GIT_COMMITTER_DATE": "2026-01-02T03:04:05Z",
}


def git(folder: Path, *arguments: str) -> str:
    done = subprocess.run(
        ["git", "-C", str(folder), *arguments], env=ENVIRONMENT, capture_output=True, text=True
    )
    if done.returncode:
        raise AssertionError(f"git {arguments}: {done.stderr}")
    return done.stdout.strip()


def write(folder: Path, files: dict[str, bytes | str | None]) -> None:
    """Writes the files, and removes those that are None."""
    for name, content in files.items():
        path = folder / name
        if content is None:
            path.unlink()
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content.encode() if isinstance(content, str) else content)


def commit(folder: Path, files: dict[str, bytes | str | None], title: str = "A change") -> str:
    write(folder, files)
    git(folder, "add", "-A", "-f")
    git(folder, "commit", "-q", "--allow-empty", "-m", title)
    return git(folder, "rev-parse", "HEAD")


def ossie(
    folder: Path, commits: list[dict[str, bytes | str | None]], titles: list[str] | None = None
) -> tuple[Path, list[str]]:
    """A repository with these commits, which says that it was cloned from Apache."""
    folder.mkdir(parents=True)
    git(folder, "init", "-q", "-b", "main")
    titles = titles or [f"Change {number}" for number in range(len(commits))]
    hashes = [commit(folder, files, title) for files, title in zip(commits, titles, strict=True)]
    git(folder, "remote", "add", "origin", APACHE)
    git(folder, "update-ref", "refs/remotes/origin/main", hashes[-1])
    return folder, hashes


def copy(folder: Path) -> Path:
    """A repository with the files of this one, as they are now."""
    names = git(ROOT, "ls-files", "-co", "--exclude-standard").splitlines()
    for name in names:
        if (ROOT / name).is_file():
            (folder / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, folder / name)
    git(folder, "init", "-q", "-b", "main")
    commit(folder, {})
    return folder


class Case(unittest.TestCase):
    """A test with a folder of its own."""

    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name).resolve()

    def run_script(self, script: Path, *arguments: object, **options) -> subprocess.CompletedProcess:
        return subprocess.run(
            ["sh", str(script), *map(str, arguments)], capture_output=True, text=True, **options
        )
