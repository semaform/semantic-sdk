"""Tests of moved.sh, each with a branch that moves the pin."""

import re

import make

LIBRARY = "crates/semaform-model/src/lib.rs"
RECORD = "ossie/reports/record.tsv"
REASONS = "ossie/reports/record.reasons.tsv"
EDGE_CASES = f"{make.TOOLS}/edge_cases.txt"


def library(commit: str) -> str:
    return f'pub const SPEC_COMMIT: &str = "{commit}";\n'


class Moved(make.Case):
    def prepare(self, ossie=None, ours=None, refused=(), on_main=None, on_branch=None, start="main") -> None:
        """`main` with a record, and the branch `move` that has another pin."""
        self.clone, hashes = make.ossie(self.folder / "ossie", [make.BASE_FILES, ossie or {"README.md": "2\n"}])
        self.base, self.commit = hashes
        self.sdk = make.sdk(self.folder / "sdk", self.base)
        make.commit(self.sdk, {make.JUDGE: make.judge(refused)} | (ours or {}))
        file = self.folder / "record.tsv"
        done = self.run_script(self.sdk / "ossie/compare.sh", self.clone, self.commit, "--record", file)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.before = make.git(self.sdk, "rev-parse", "HEAD")
        self.record = file.read_text()
        make.commit(self.sdk, {RECORD: self.record})
        if on_main:
            make.commit(self.sdk, on_main)
        make.git(self.sdk, "update-ref", "refs/remotes/origin/main", "HEAD")
        make.git(self.sdk, "switch", "-q", "-c", "move")
        make.commit(self.sdk, {LIBRARY: library(self.commit)} | (on_branch or {}))

    def moved(self, *more):
        return self.run_script(self.sdk / "ossie/moved.sh", self.clone, self.sdk / RECORD, *more)

    def assert_status(self, status: int, *texts: str, more=()):
        done = self.moved(*more)
        self.assertEqual(done.returncode, status, done.stdout + done.stderr)
        for text in texts:
            self.assertIn(text, done.stdout + done.stderr)
        self.assertNotIn("Traceback", done.stderr)
        return done

    def draft(self) -> str:
        self.assert_status(1, more=["--draft"])
        return (self.sdk / REASONS).read_text()

    def give(self, draft: str, *reasons: str) -> None:
        """Gives every finding the reason `why`."""
        lines = [f"{it}why" if it.startswith("finding\t") else it for it in draft.splitlines()]
        make.write(self.sdk, {REASONS: "\n".join([*lines, *reasons]) + "\n"})

    def test_nothing_found(self):
        self.prepare()
        self.assert_status(0, "Nothing changed")
        self.assert_status(0, "Nothing changed", more=["--draft"])
        self.assertFalse((self.sdk / REASONS).exists())

    def test_a_move_with_all_reasons_passes(self):
        self.prepare(on_branch={make.JUDGE: make.judge(("a - b",))})
        self.give(self.draft(), "reason\twhy\tOssie never allowed it.")
        done = self.assert_status(0, "now refused", "`a - b`", "Ossie never allowed it.")
        self.assertEqual(done.stderr, "")
        make.commit(self.sdk, {})
        self.assert_status(0)

    def test_following_ossie_is_still_a_break(self):
        self.prepare(
            ossie={"validation/validate.py": make.validator(("a - b",))},
            on_branch={make.JUDGE: make.judge(("a - b",))},
        )
        self.assert_status(1, "now refused", "`a - b`", "no reason")

    def test_not_followed(self):
        self.prepare(ossie={"validation/validate.py": make.validator(("a - b",))})
        self.assert_status(1, "not followed", "`a - b`")

    def test_the_crates_of_the_branch_are_judged(self):
        self.prepare()
        self.assert_status(0)
        make.write(self.sdk, {make.JUDGE: make.judge(("SUM(a)",))})
        self.assert_status(1, "now refused", "`SUM(a)`")

    def test_a_crash_loses_coverage(self):
        flag = self.folder / "flag"
        crash = f"""
judge = validate_sql_expression


def validate_sql_expression(expr, dialect, context):
    if expr == "KNOWN x" and Path({str(flag)!r}).exists():
        raise KeyError("a crash")
    return "no" if expr == "KNOWN x" else judge(expr, dialect, context)
"""
        self.prepare(
            ossie={"validation/validate.py": make.validator(more=crash)}, ours={EDGE_CASES: "KNOWN x\n"}
        )
        self.assert_status(1, "not followed")
        flag.write_text("")
        self.assert_status(1, "coverage lost, Ossie", "`KNOWN x`")

    def test_deleted_and_edited_cases_are_still_judged(self):
        deleted, edited = f"{make.CASES}/one.yaml", f"{make.NAMES}/two.yaml"
        self.prepare(
            on_branch={deleted: None, edited: "other\n", make.JUDGE: make.judge(("# one", "# two"))}
        )
        done = self.assert_status(1, deleted, edited)
        self.assertEqual(done.stdout.count("- before: `accepted`"), 2)

    def test_a_reason_covers_only_what_is_listed(self):
        first, second = f"{make.CASES}/one.yaml", f"{make.NAMES}/two.yaml"
        self.prepare(on_branch={make.JUDGE: make.judge(("# one",))})
        self.give(self.draft(), "reason\twhy\tIt was wrong.")
        self.assert_status(0)
        make.write(self.sdk, {make.JUDGE: make.judge(("# one", "# two"))})
        done = self.assert_status(1)
        self.assertIn(second, done.stderr)
        self.assertNotIn(first, done.stderr)

    def test_reasons_have_to_fit(self):
        self.prepare(on_branch={make.JUDGE: make.judge(("a - b",))})
        draft = self.draft()
        good = "reason\twhy\tIt was wrong."
        self.give(draft, good)
        self.assert_status(0)
        line = next(it for it in draft.splitlines() if it.startswith("finding\t"))
        other_input = re.sub("[0-9a-f]{64}", "0" * 64, line)
        for name, lines, text in [
            ("empty sentence", ["reason\twhy\t "], "`why` is empty"),
            ("not defined", [], "`why` is not there"),
            ("not used", [good, "reason\tother\tAlso."], "`other` is not used"),
            ("defined twice", [good, "reason\twhy\tAlso."], "`why` is there twice"),
            ("not found any more", [good, other_input], "not found any more"),
            ("listed twice", [good, line], "there twice"),
        ]:
            with self.subTest(name):
                self.give(draft, *lines)
                if name in ("not found any more", "listed twice"):
                    text_of_file = (self.sdk / REASONS).read_text().replace(lines[1], lines[1] + "why")
                    make.write(self.sdk, {REASONS: text_of_file.replace("whywhy", "why")})
                self.assert_status(1, text)
        with self.subTest("other diagnostics"):
            self.give(draft.replace('"E1"', '"E9"'), good)
            self.assert_status(1, "not found any more", "no reason")
        with self.subTest("no reasons"):
            make.write(self.sdk, {REASONS: draft})
            self.assert_status(1, "no reason")
        with self.subTest("not such a file"):
            make.write(self.sdk, {REASONS: "nonsense\n"})
            self.assert_status(2, "line 1")

    def test_draft(self):
        self.prepare(
            ours={EDGE_CASES: "a - b\nSOON-W1\nLATER OTHER-CODE\nLATER x\n"},
            on_branch={make.JUDGE: make.judge(("a - b", "LATER")).replace("WARNS-", "SOON-")},
        )
        draft = self.draft()
        lines = [it.split("\t") for it in draft.splitlines() if it.startswith("finding\t")]
        self.assertEqual(len(lines), 4)
        self.assertTrue(all(len(it) == 8 and it[7] == "" for it in lines))
        self.assertEqual(
            [(it[4], it[6]) for it in lines],
            [("now refused", 'refused [["E1","error",1]]')] * 2
            + [("now refused", 'refused [["E2","error",1]]')]
            + [("warning added", 'accepted [["W1","warning",1]]')],
        )
        self.assert_status(1, "no reason")
        self.assert_status(2, "is there already", more=["--draft"])
        self.assertEqual((self.sdk / REASONS).read_text(), draft)

    def test_records_that_are_refused(self):
        def edited(record: str) -> str:
            changed = record.replace("\taccepted\taccepted\taccepted\t", "\taccepted\taccepted\trefused\t", 1)
            self.assertNotEqual(changed, record)
            return changed

        def without_a_row(record: str) -> str:
            return "\n".join(record.split("\n")[:-2]) + "\n"

        with self.subTest("a row was never there"):
            self.prepare()
            record = without_a_row(self.record)
            make.git(self.sdk, "switch", "-q", "main")
            make.commit(self.sdk, {RECORD: record})
            make.git(self.sdk, "update-ref", "refs/remotes/origin/main", "HEAD")
            make.commit(self.sdk, {LIBRARY: library(self.commit)})
            self.assert_status(2, "inputs")

        for name, change in [("a row removed", without_a_row), ("a verdict edited", edited)]:
            for is_committed in (True, False):
                with self.subTest(name, is_committed=is_committed):
                    self.setUp()
                    self.prepare()
                    make.write(self.sdk, {RECORD: change(self.record)})
                    if is_committed:
                        make.commit(self.sdk, {})
                    self.assert_status(2, "is not as it was")

        with self.subTest("only on the branch"):
            self.setUp()
            self.prepare()
            make.commit(self.sdk, {"ossie/reports/other.tsv": self.record})
            done = self.run_script(self.sdk / "ossie/moved.sh", self.clone, self.sdk / "ossie/reports/other.tsv")
            self.assertEqual((done.returncode, done.stdout), (2, ""))
            self.assertIn("is not there at", done.stderr)

        with self.subTest("outside of the repository"):
            done = self.run_script(self.sdk / "ossie/moved.sh", self.clone, self.folder / "record.tsv")
            self.assertEqual((done.returncode, done.stdout), (2, ""))
            self.assertIn("is not in", done.stderr)

        with self.subTest("another base"):
            self.setUp()
            self.prepare(on_main={LIBRARY: library("9" * 40)})
            self.assert_status(2, "has the pin " + "9" * 40)

        for name in [f"{make.NAMES}/new.yaml", "Cargo.lock", make.JUDGE]:
            with self.subTest(name):
                self.setUp()
                files = make.SDK_FILES | {f"{make.NAMES}/new.yaml": ""}
                self.prepare(on_main={name: files[name] + "\n"})
                self.assert_status(2, f"{name} has changed since")

        with self.subTest("our commit is not in main"):
            self.setUp()
            self.prepare()
            new = make.git(self.sdk, "commit-tree", "move~1^{tree}", "-m", "The same files")
            make.git(self.sdk, "switch", "-q", "--detach", new)
            make.git(self.sdk, "update-ref", "refs/remotes/origin/main", "HEAD")
            make.commit(self.sdk, {LIBRARY: library(self.commit)})
            self.assert_status(2, "is not in the history")

        with self.subTest("the pin did not move there"):
            self.setUp()
            self.prepare(on_branch={LIBRARY: library("8" * 40)})
            self.assert_status(2, "supports " + "8" * 40)

        with self.subTest("the pin did not move"):
            make.commit(self.sdk, {LIBRARY: library(self.base)})
            self.assert_status(2, "supports " + self.base)

    def test_other_changes_on_main_do_not_matter(self):
        self.prepare(on_main={"README.md": "x\n", "crates/semaform-dialect/src/lib.rs": "\n"})
        self.assert_status(0)

    def test_after_the_merge(self):
        self.prepare()
        make.git(self.sdk, "update-ref", "refs/remotes/origin/main", "HEAD")
        make.git(self.sdk, "update-ref", "refs/heads/origin/main", "main")
        self.assert_status(2, "already has")

    def test_main_went_on(self):
        self.prepare()
        for changes, status, text in [
            ({"README.md": "x\n"}, 0, "Nothing changed"),
            ({f"{make.NAMES}/new.yaml": ""}, 2, "has changed since"),
            ({RECORD: self.record.replace("sqlglot", "sqlglat")}, 2, "is not as it was"),
            ({RECORD: None}, 2, "is not there at"),
            # As if the move was merged as one new commit.
            ({RECORD: self.record, LIBRARY: library(self.commit)}, 2, "already has"),
            ({LIBRARY: library("9" * 40)}, 2, "has the pin " + "9" * 40),
        ]:
            with self.subTest(text):
                make.git(self.sdk, "switch", "-q", "main")
                make.commit(self.sdk, changes)
                make.git(self.sdk, "update-ref", "refs/remotes/origin/main", "main")
                make.git(self.sdk, "switch", "-q", "move")
                self.assert_status(status, text)

    def test_reasons_are_those_beside_the_record(self):
        self.prepare(on_branch={make.JUDGE: make.judge(("a - b",))})
        self.give(self.draft(), "reason\twhy\tIt was wrong.")
        other = self.folder / "other"
        other.mkdir()
        (other / "record.tsv").symlink_to(self.sdk / RECORD)
        (self.sdk / REASONS).rename(other / "record.reasons.tsv")
        done = self.run_script(self.sdk / "ossie/moved.sh", self.clone, other / "record.tsv")
        self.assertEqual(done.returncode, 1)
        self.assertIn("no reason", done.stderr)

    def test_reasons_that_cannot_be_read(self):
        self.prepare()
        make.write(self.sdk, {REASONS: b"\xff"})
        self.assert_status(2, "cannot be read")
        (self.sdk / REASONS).unlink()
        (self.sdk / REASONS).mkdir()
        self.assert_status(2, "cannot be read")
