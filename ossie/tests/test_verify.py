"""Tests of verify.sh."""

import shutil
import subprocess
from pathlib import Path

import make

PIN = make.pin(make.ROOT)
# One digit is different.
WRONG = ("0" if PIN[0] != "0" else "1") + PIN[1:]
MODEL, EXPR = "crates/semaform-model/tests", "crates/semaform-expr/tests"
FIXTURES = [f"{MODEL}/fixtures/ossie-{PIN[:7]}", f"{EXPR}/fixtures/ossie-{PIN[:7]}"]
MENTIONS = [
    f"{MODEL}/tools/record_upstream.py",
    f"{EXPR}/tools/record_names.py",
    f"{EXPR}/tools/record_reference.sh",
    f"{MODEL}/cases/upstream.json",
    f"{EXPR}/names/upstream.json",
    f"{EXPR}/reference.tsv",
    *(f"{folder}/PROVENANCE.md" for folder in FIXTURES),
    "docs/compatibility.md",
    "docs/provenance.md",
]


class Verify(make.Case):
    def setUp(self) -> None:
        super().setUp()
        self.sdk = make.copy(self.folder / "sdk")

    def verify(self, *arguments: object) -> subprocess.CompletedProcess:
        return self.run_script(self.sdk / "ossie/verify.sh", *arguments)

    def upstream(self, **changes: bytes | None) -> Path:
        """A repository that has our copies at the paths that they are from."""
        files = {}
        for folder in FIXTURES:
            for line in (self.sdk / folder / "PROVENANCE.md").read_text().splitlines():
                parts = line.split("`")
                if line.startswith("| `") and len(parts) == 5:
                    files[parts[3]] = (self.sdk / folder / parts[1]).read_bytes()
        clone, _ = make.ossie(self.folder / "ossie", [files])
        return clone

    def pin_to(self, commit: str) -> None:
        """Names another commit everywhere, as after a move."""
        for name in make.git(self.sdk, "ls-files").splitlines():
            path = self.sdk / name
            content = path.read_bytes()
            changed = content.replace(PIN.encode(), commit.encode())
            changed = changed.replace(PIN[:7].encode(), commit[:7].encode())
            if changed != content:
                path.write_bytes(changed)
        for folder in FIXTURES:
            (self.sdk / folder).rename(self.sdk / folder.replace(PIN[:7], commit[:7]))
        make.commit(self.sdk, {})

    def test_present_repository_is_right(self):
        done = self.run_script(make.ROOT / "ossie/verify.sh")
        self.assertEqual((done.returncode, done.stderr), (0, ""))

    def test_each_mention_is_checked(self):
        for name in MENTIONS:
            with self.subTest(name):
                path = self.sdk / name
                before = path.read_bytes()
                self.assertIn(PIN.encode(), before)
                path.write_bytes(before.replace(PIN.encode(), WRONG.encode(), 1))
                done = self.verify()
                path.write_bytes(before)
                self.assertEqual(done.returncode, 1)
                self.assertIn(name, done.stderr)

    def test_a_mention_that_is_gone(self):
        path = self.sdk / "docs/compatibility.md"
        path.write_text(path.read_text().replace(PIN, "a commit"))
        done = self.verify()
        self.assertEqual(done.returncode, 1)
        self.assertIn("docs/compatibility.md", done.stderr)

    def test_the_short_form_in_the_list_of_files(self):
        path = self.sdk / "docs/provenance.md"
        path.write_text(path.read_text().replace(f"`{PIN[:7]}`", f"`{WRONG[:7]}`", 1))
        done = self.verify()
        self.assertEqual(done.returncode, 1)
        self.assertIn("docs/provenance.md", done.stderr)

    def test_a_folder_with_another_name(self):
        for folder in FIXTURES:
            with self.subTest(folder):
                other = self.sdk / folder.replace(PIN[:7], WRONG[:7])
                (self.sdk / folder).rename(other)
                done = self.verify()
                other.rename(self.sdk / folder)
                self.assertEqual(done.returncode, 1)
                self.assertIn(folder.rsplit("/", 1)[0], done.stderr)

    def test_a_path_to_an_old_folder_is_found(self):
        # Put together here, since verify.sh would find it in this file.
        text = f"see tests/fixtures/ossie-{WRONG[:7]}/examples\n"
        for name, status in [
            ("docs/new.md", 1),
            ("ossie/reports/x.md", 0),
            ("CHANGELOG.md", 0),
            ("docs/releases/x.md", 0),
        ]:
            with self.subTest(name):
                make.commit(self.sdk, {name: text})
                done = self.verify()
                make.git(self.sdk, "reset", "-q", "--hard", "HEAD~1")
                self.assertEqual(done.returncode, status, done.stderr)
                self.assertEqual(name in done.stderr, status == 1)

    def test_copies_are_compared_with_a_clone(self):
        clone = self.upstream()
        self.pin_to(make.git(clone, "rev-parse", "HEAD"))
        self.assertEqual(self.verify(clone).stderr, "")
        self.assertEqual(self.verify(clone).returncode, 0)

        folder = sorted((self.sdk / MODEL / "fixtures").glob("ossie-*"))[0]
        path = folder / "examples/minimal.yaml"
        before = path.read_bytes()
        for changed in [before + b" ", before.replace(b"\n", b"\r\n")]:
            path.write_bytes(changed)
            done = self.verify(clone)
            self.assertEqual(done.returncode, 1)
            self.assertIn("examples/minimal.yaml", done.stderr)
        path.unlink()
        done = self.verify(clone)
        self.assertEqual(done.returncode, 1)
        self.assertIn("examples/minimal.yaml", done.stderr)
        path.write_bytes(before)

        table = folder / "PROVENANCE.md"
        table.write_text(table.read_text().replace("`examples/minimal.json` |\n", "`examples/none.json` |\n"))
        done = self.verify(clone)
        self.assertEqual(done.returncode, 1)
        self.assertIn("examples/none.json", done.stderr)

    def test_a_row_that_is_written_differently_is_still_compared(self):
        clone = self.upstream()
        self.pin_to(make.git(clone, "rev-parse", "HEAD"))
        folder = sorted((self.sdk / MODEL / "fixtures").glob("ossie-*"))[0]
        table = folder / "PROVENANCE.md"
        before = table.read_text()
        row = "| `examples/minimal.yaml` | `examples/minimal.yaml` |"
        self.assertIn(row, before)
        with (folder / "examples/minimal.yaml").open("a") as file:
            file.write(" ")
        for changed in [row + "  ", row.replace("| `", "|  `"), row.replace("`examples", "examples"), ""]:
            with self.subTest(changed):
                table.write_text(before.replace(row, changed))
                done = self.verify(clone)
                self.assertEqual(done.returncode, 1)
                self.assertIn("examples/minimal.yaml", done.stderr)

    def test_a_table_without_files(self):
        clone = self.upstream()
        self.pin_to(make.git(clone, "rev-parse", "HEAD"))
        for table in self.sdk.glob("crates/*/tests/fixtures/ossie-*/PROVENANCE.md"):
            table.write_text(table.read_text().replace("| `", "| "))
        done = self.verify(clone)
        self.assertEqual(done.returncode, 1)
        self.assertIn("does not say where", done.stderr)

    def test_a_clone_without_the_pin(self):
        done = self.verify(self.upstream())
        self.assertEqual(done.returncode, 1)
        self.assertIn("does not have commit", done.stderr)

    def test_a_clone_without_file_contents(self):
        """CI fetches only the names and hashes of the files."""
        full = self.upstream()
        make.git(full, "config", "uploadpack.allowFilter", "true")
        self.pin_to(make.git(full, "rev-parse", "HEAD"))
        clone = self.folder / "partial"
        make.git(self.folder, "clone", "-q", "--bare", "--filter=blob:none", full.as_uri(), str(clone))
        packs = sorted(clone.glob("objects/pack/*"))
        self.assertEqual(self.verify(clone).returncode, 0)
        self.assertEqual(sorted(clone.glob("objects/pack/*")), packs)


class Runner(make.Case):
    def test_tests_leave_no_files(self):
        shutil.copytree(make.ROOT / "ossie/py", self.folder / "ossie/py")
        make.write(
            self.folder,
            {
                name: (make.ROOT / name).read_bytes()
                for name in ["ossie/tests.sh", "ossie/tests/run.py", "ossie/tests/make.py"]
            }
            | {
                "ossie/tests/test_one.py": "import make\nimport unittest\n\n"
                "class One(unittest.TestCase):\n    def test_one(self):\n        make.ROOT.exists()\n"
            },
        )
        make.git(self.folder, "init", "-q")
        make.commit(self.folder, {})
        done = self.run_script(self.folder / "ossie/tests.sh")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("Ran 1 test", done.stderr)
        self.assertEqual(make.git(self.folder, "status", "--porcelain", "--ignored"), "")
