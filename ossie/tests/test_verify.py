"""Tests of verify.sh."""

import os
import re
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

    def test_recordings(self):
        clone = self.upstream()
        self.pin_to(make.git(clone, "rev-parse", "HEAD"))
        commit = make.pin(self.sdk)
        # The tools get the pin, whatever is checked out.
        make.commit(clone, {"later.txt": "later\n"})
        make.write(clone, {"examples/minimal.yaml": "mine\n"})
        before = make.git(clone, "status", "--porcelain=v2", "--branch")
        # These print what is in a folder instead of recording it.
        new = self.folder / "new"
        python = f"""# {commit}
import subprocess, sys
from pathlib import Path
name, checkout = NAME, CHECKOUT
if checkout:
    head = subprocess.run(["git", "-C", checkout, "rev-parse", "HEAD"], capture_output=True, text=True)
    assert head.stdout.strip() == "{commit}"
    assert (Path(checkout) / "examples/minimal.yaml").read_text() != "mine\\n"
sys.stdout.write((Path({str(new)!r}) / name).read_text())
"""

        def tool(name: str, checkout: str) -> str:
            return python.replace("NAME", name).replace("CHECKOUT", checkout)

        by_word = 'dict(scalars="yaml11_scalars.tsv", verdicts="cases.json")[sys.argv[1]]'
        list_functions = 'sys.argv[1].removesuffix("core-spec/expression_language.md")'
        reference = f"# {commit}\nset -e\ngit -C \"$1\" rev-parse HEAD | grep -qx {commit}\ncat '{new}/reference.tsv'\n"
        make.write(
            self.sdk,
            {
                f"{MODEL}/tools/record_upstream.py": tool(by_word, '(sys.argv + [""])[2]'),
                f"{EXPR}/tools/record_names.py": tool('"names.json"', "sys.argv[1]"),
                f"{EXPR}/tools/list_functions.py": tool('"functions.txt"', list_functions),
                f"{EXPR}/tools/record_reference.sh": reference,
            },
        )
        recorded = {
            "cases.json": f"{MODEL}/cases/upstream.json",
            "yaml11_scalars.tsv": f"{MODEL}/fixtures/yaml11_scalars.tsv",
            "names.json": f"{EXPR}/names/upstream.json",
            "reference.tsv": f"{EXPR}/reference.tsv",
            "functions.txt": f"{EXPR}/fixtures/functions.txt",
        }
        same = {name: (self.sdk / path).read_text() for name, path in recorded.items()}
        cases, names = same["cases.json"], same["names.json"]
        first_line = same["yaml11_scalars.tsv"].split("\n")[0]
        java = next(it for it in same["reference.tsv"].split("\n") if it.startswith("# java: "))

        def version(text: str, name: str, value: str = '"0.1"') -> str:
            return re.sub(rf'"{name}": "[^"]*"', f'"{name}": {value}', text, count=1)

        others = version(version(version(version(cases, "python"), "pyyaml"), "jsonschema"), "unicode")
        other_versions = {
            "cases.json": others,
            "names.json": version(version(version(names, "python"), "pyyaml"), "sqlglot"),
            "yaml11_scalars.tsv": same["yaml11_scalars.tsv"].replace(first_line, "# Python 9, PyYAML 9"),
            "reference.tsv": same["reference.tsv"].replace(java, "# java: 99"),
        }
        self.assertTrue(all(other_versions[name] != same[name] for name in other_versions))
        for what, changes, name in [
            ("the same", {}, None),
            ("other versions", other_versions, None),
            ("another limit", {"cases.json": cases.replace(": 4300", ": 640")}, "cases.json"),
            ("another function", {"cases.json": cases.replace('"validate_schema"', '"other"')}, "cases.json"),
            ("a verdict", {"cases.json": cases.replace('"valid"', '"invalid"', 1)}, "cases.json"),
            ("a verdict", {"names.json": names.replace('"valid"', '"invalid"', 1)}, "names.json"),
            ("a new field", {"names.json": names.replace("{\n", '{\n    "new": "1",\n', 1)}, "names.json"),
            ("a field gone", {"cases.json": cases.replace('    "max_integer_digits": 4300,\n', "")}, "cases.json"),
            ("an empty version", {"names.json": version(names, "pyyaml", '""')}, "names.json"),
            ("no version", {"names.json": version(names, "pyyaml", "")}, "names.json"),
            ("a version gone", {"names.json": re.sub(' *"pyyaml": "[^"]*",\n', "", names)}, "names.json"),
            ("a tag", {"yaml11_scalars.tsv": same["yaml11_scalars.tsv"].replace("int", "str", 1)}, "yaml11_scalars.tsv"),
            ("a tree", {"reference.tsv": same["reference.tsv"].replace("(call", "(cell", 1)}, "reference.tsv"),
            ("antlr", {"reference.tsv": same["reference.tsv"].replace("# antlr: ", "# antlr: 9")}, "reference.tsv"),
            ("a function", {"functions.txt": "NEW\n" + same["functions.txt"]}, "functions.txt"),
            ("no output", {"functions.txt": ""}, "functions.txt"),
            ("a tool that fails", {"functions.txt": None}, "functions.txt"),
        ]:
            with self.subTest(what, name=name):
                make.write(new, same)
                self.assertTrue(name is None or changes[name] != same[name])
                make.write(new, changes)
                done = self.verify("--recordings", clone)
                self.assertEqual(done.returncode, 0 if name is None else 1, done.stderr)
                for other, path in recorded.items():
                    self.assertEqual(path in done.stderr, other == name, done.stderr)
        self.assertEqual(make.git(clone, "status", "--porcelain=v2", "--branch"), before)

        make.write(new, same | {"cases.json": cases.replace(": 4300", ": 640")})
        make.write(self.sdk, {path: None for name, path in recorded.items() if name != "cases.json"})
        done = self.verify("--recordings", clone)
        self.assertEqual(done.returncode, 1)
        for path in recorded.values():
            self.assertIn(path, done.stderr)

    def test_a_clone_is_never_fetched(self):
        clone = self.upstream()
        self.pin_to(make.git(clone, "rev-parse", "HEAD"))
        done = self.verify("--recordings", clone.as_uri())
        self.assertEqual(done.returncode, 1)
        self.assertIn("does not have commit", done.stderr)
        self.assertNotIn("recorded again", done.stderr)

    def test_a_recording_that_cannot_be_read(self):
        clone = self.upstream()
        self.pin_to(make.git(clone, "rev-parse", "HEAD"))
        make.write(self.sdk, {f"{EXPR}/tools/list_functions.py": f"# {make.pin(self.sdk)}\n"})
        path = self.sdk / EXPR / "fixtures/functions.txt"
        path.chmod(0)
        # Root can read everything.
        if not os.access(path, os.R_OK):
            done = self.verify("--recordings", clone)
            self.assertEqual(done.returncode, 1)
            self.assertIn("functions.txt cannot be read", done.stderr)
            self.assertIn("reference.tsv", done.stderr)

    def test_recordings_need_the_packages(self):
        clone = self.upstream()
        self.pin_to(make.git(clone, "rev-parse", "HEAD"))
        make.write(self.sdk, {"ossie/requirements.txt": "no-such-package==1.0\n"})
        done = self.verify("--recordings", clone)
        self.assertEqual(done.returncode, 1)
        self.assertIn("no-such-package 1.0 (missing)", done.stderr)
        self.assertNotIn("recorded again", done.stderr)
        self.assertNotIn("Traceback", done.stderr)

    def test_a_tool_that_says_why_on_standard_output(self):
        clone = self.upstream()
        self.pin_to(make.git(clone, "rev-parse", "HEAD"))
        tool = f"# {make.pin(self.sdk)}\nimport sys\nprint('it says why')\nsys.exit(1)\n"
        make.write(self.sdk, {f"{EXPR}/tools/record_names.py": tool})
        done = self.verify("--recordings", clone)
        self.assertIn("names/upstream.json cannot be recorded again: it says why", done.stderr)

    def test_wrong_options(self):
        for arguments in [["--recordings"], ["--other"], ["a", "b"], [str(self.folder)] * 10]:
            with self.subTest(arguments):
                done = self.verify(*arguments)
                self.assertEqual(done.returncode, 2)
                self.assertIn("usage", done.stderr)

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
