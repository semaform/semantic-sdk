"""Compares the pinned commit of Ossie with a later one. See compare.sh."""

import argparse
import re
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
# `python3 -I` leaves this folder out.
sys.path.insert(0, str(HERE))

import record as records  # noqa: E402
from clone import Clone, Repository, Stop  # noqa: E402
from groups import Row  # noqa: E402
from inputs import Input, collect  # noqa: E402
from judges import Ours, Upstream, Verdict, build, check_packages  # noqa: E402
from report import Head, version_of, write  # noqa: E402

ROOT = HERE.parents[1]
LIBRARY = "crates/semaform-model/src/lib.rs"


def pin(sdk: Repository, at: str | None) -> str:
    """The commit that the crates support."""
    text = (sdk.read(at, LIBRARY) or b"").decode()
    found = re.findall(r'^pub const SPEC_COMMIT: &str = "([0-9a-f]{40})";$', text, re.MULTILINE)
    if len(found) != 1:
        raise Stop(f"{LIBRARY} does not say which commit of Ossie is supported")
    return found[0]


def judge(clone: Clone, base: str, commit: str, inputs: list[Input]) -> list[Row]:
    ours = Ours(build(ROOT), clone.read(base, "examples/minimal.yaml") or b"")
    ours.try_out()
    with tempfile.TemporaryDirectory() as temporary:
        found: list[dict[tuple[str, str, str], Verdict]] = []
        for name, at in [("BASE", base), ("COMMIT", commit)]:
            folder = Path(temporary).resolve() / name
            clone.extract(at, folder)
            upstream = Upstream(folder, f"Ossie's validator at {name}")
            upstream.try_out()
            found.append(upstream.judge(inputs))
    found.append(ours.judge(inputs))
    return [Row(it, *(verdicts[it.key] for verdicts in found)) for it in inputs]


def check_target(file: Path, sdk: Repository) -> None:
    """Whether a record can be written. It names our commit, so that has to be what is judged."""
    if file.exists():
        raise Stop(f"{file} is there already, and a record is never overwritten")
    if not file.parent.is_dir():
        raise Stop(f"there is no folder {file.parent}")
    if sdk.has_changes():
        raise Stop(
            f"{sdk.path} has changes, and a record needs a commit. "
            "Write the report and the record outside of it, and move them in afterwards"
        )


def main() -> None:
    parser = argparse.ArgumentParser(prog="compare.sh", allow_abbrev=False)
    parser.add_argument("clone", metavar="CLONE", type=Path)
    parser.add_argument("commit", metavar="COMMIT")
    parser.add_argument("--record", metavar="FILE", type=Path)
    options = parser.parse_args()

    packages = check_packages(ROOT / "ossie/requirements.txt")
    sdk, clone = Repository(ROOT), Clone(options.clone)
    if options.record:
        check_target(options.record, sdk)
    base, commit = pin(sdk, None), clone.resolve(options.commit)
    clone.check(base, commit)
    head = Head(
        base,
        commit,
        version_of(clone, base),
        version_of(clone, commit),
        sdk.resolve("HEAD"),
        sdk.has_changes(),
        packages,
    )
    inputs, left_out = collect(clone, base, commit, sdk, None)
    rows = judge(clone, base, commit, inputs)
    # Only now, so that there is a whole report or none.
    report = write(head, clone, sdk, rows, left_out).encode()
    if options.record:
        check_target(options.record, sdk)
        if sdk.resolve("HEAD") != head.sdk:
            raise Stop("another commit was checked out while this ran")
        lines = [records.line_of(it) for it in rows]
        with options.record.open("xb") as file:
            file.write(records.write(records.Record(base, commit, head.sdk, packages, lines)))
    sys.stdout.buffer.write(report)


if __name__ == "__main__":
    try:
        main()
    except Stop as stop:
        print(f"compare.sh: {stop}", file=sys.stderr)
        sys.exit(2)
