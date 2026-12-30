"""Tests of compare.sh, from its start to the report."""

import getpass
import os
import re

import make
from report import code

VALID, INVALID = make.LISTS
HEADINGS = [
    "Summary",
    "Changes in the format",
    "Verdicts",
    "New differences",
    "Ossie changed its verdict",
    "Lists that contradict a judge",
    "Other changes to read",
    "Not compared",
    "Not judged",
    "Known differences",
]


class Compare(make.Case):
    def prepare(self, change=None, first=None, ours=None, refused=(), titles=None) -> None:
        self.clone, hashes = make.ossie(
            self.folder / "ossie", [make.BASE_FILES | (first or {}), change or {"README.md": "2\n"}], titles
        )
        self.base, self.commit = hashes
        self.sdk = make.sdk(self.folder / "sdk", self.base)
        make.commit(self.sdk, {make.JUDGE: make.judge(refused)} | (ours or {}))

    def compare(self, *arguments, **options):
        script = self.sdk / "ossie/compare.sh"
        return self.run_script(script, self.clone, *arguments or [self.commit], **options)

    def report(self) -> str:
        done = self.compare()
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return done.stdout

    def section(self, report: str, title: str) -> str:
        """The part under a heading."""
        parts = re.split(r"^#+ (.*)$", report, flags=re.MULTILINE)
        titles = parts[1::2]
        self.assertEqual(titles.count(title), 1, f"{title} in {titles}")
        return parts[2::2][titles.index(title)]

    def assert_stops(self, text: str, *arguments, **options) -> None:
        done = self.compare(*arguments, **options)
        self.assertEqual((done.returncode, done.stdout), (2, ""))
        self.assertIn(text, done.stderr)
        self.assertNotIn("Traceback", done.stderr)

    def test_nothing_changed(self):
        self.prepare()
        report = self.report()
        for title in [
            "New differences",
            "Ossie changed its verdict",
            "Lists that contradict a judge",
            "Not judged",
            "Known differences",
        ]:
            self.assertEqual(self.section(report, title).strip(), "Nothing.")
        self.assertIn("Unchanged.", self.section(report, "Changes in the format"))
        self.assertEqual(self.report(), report)
        for text in [str(self.folder), "/tmp", os.environ["HOME"], getpass.getuser() + "/"]:
            self.assertNotIn(text, report)
        for text in [self.base, self.commit, "0.3.0.dev0", "sqlglot 30.41.0", make.git(self.sdk, "rev-parse", "HEAD")]:
            self.assertIn(text, report)
        self.assertNotIn("had changes", report)

    def test_the_clone_can_be_a_relative_path(self):
        self.prepare()
        done = self.run_script(self.sdk / "ossie/compare.sh", "ossie", "origin/main", cwd=self.folder)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn(self.commit, done.stdout)

    def test_each_kind_is_shown_once(self):
        self.prepare(
            change={
                VALID: "SUM(a)\nFRESH\nBOTH-REFUSE\n",
                INVALID: "SUM(\nNEW x\nREFUSED y\n",
                "validation/validate.py": make.validator(("KNOWN", "NEW", "REFUSED", "BOTH-REFUSE")),
            },
            first={"validation/validate.py": make.validator(("KNOWN", "NEW"))},
            ours={f"{make.TOOLS}/edge_cases.txt": "a - b\nKNOWN x\nREFUSED y\nREFUSED z\nCRASHES q\n"},
            refused=("REFUSED y", "BOTH-REFUSE"),
        )
        report = self.report()
        found = {
            title: sorted(set(re.findall(r"^- `([^`]*)`", self.section(report, title), re.MULTILINE)))
            for title in [
                "New differences",
                "Known differences",
                "Not judged",
                "Ossie changed its verdict",
                "Lists that contradict a judge",
            ]
        }
        self.assertEqual(
            found,
            {
                "New differences": ["NEW x", "REFUSED z"],
                "Known differences": ["KNOWN x"],
                "Not judged": ["CRASHES q"],
                "Ossie changed its verdict": ["BOTH-REFUSE", "REFUSED y", "REFUSED z"],
                "Lists that contradict a judge": ["BOTH-REFUSE", "NEW x"],
            },
        )
        summary = self.section(report, "Summary")
        self.assertIn("**1 could not be judged**", summary)
        self.assertIn("2 new differences", summary)
        self.assertIn("1 known difference", summary)
        self.assertIn("3 changed verdicts", summary)
        self.assertIn("KeyError: 'CRASHES'", self.section(report, "Not judged"))

    def test_new_examples_that_we_do_not_read(self):
        self.prepare(
            change={"examples/new.yaml": make.MODEL + "new_field: OURS-REFUSES\n"}, refused=("OURS-REFUSES",)
        )
        report = self.report()
        found = self.section(report, "New differences")
        self.assertIn("`examples/new.yaml`", found)
        self.assertIn("E1", found)
        self.assertIn("ours says so", found)
        self.assertEqual(self.section(report, "Not judged").strip(), "Nothing.")

    def test_schema_and_version(self):
        schema = '{"properties": {"version": {"const": "0.4.0"}}}\n'
        self.prepare(
            change={
                "core-spec/ossie-schema.json": schema,
                "core-spec/grammar/OssieExpression.g4": "grammar Other;\n",
                "examples/minimal.yaml": make.MODEL.replace("0.3.0.dev0", "0.4.0"),
                "compliance/query/shop.ossie.yaml": make.MODEL.replace("0.3.0.dev0", "0.4.0"),
            }
        )
        report = self.report()
        version = report.index("version of the format changed from `0.3.0.dev0` to `0.4.0`")
        self.assertLess(version, report.index("## Summary"))
        changes = self.section(report, "Changes in the format")
        self.assertIn('+{"properties": {"version": {"const": "0.4.0"}}}', changes)
        self.assertIn("-grammar OssieExpression;\n+grammar Other;", changes)

    def test_a_schema_without_a_version(self):
        self.prepare(change={"core-spec/ossie-schema.json": '{"properties": {"version": {"enum": ["1"]}}}\n'})
        self.assert_stops("does not say the version")

    def test_documents_about_meaning(self):
        self.prepare(change={"core-spec/spec.md": "Models\nMore\n", "core-spec/new one.md": "New\n"})
        changes = self.section(self.report(), "Changes in the format")
        for name in ["expression_language", "relational_semantics", "wide_table_semantics"]:
            self.assertRegex(changes, rf"`core-spec/{name}\.md`: unchanged")
        self.assertRegex(changes, r"`core-spec/spec\.md`: 1 added, 0 removed")
        self.assertRegex(changes, r"`core-spec/new one\.md`: 1 added, 0 removed")
        self.assertIn(f"git diff {self.base[:7]} {self.commit[:7]} -- core-spec/spec.md", changes)
        self.assertIn("-- 'core-spec/new one.md'`", changes)
        self.assertIn(f"`{self.commit[:7]}` `Change 1`", changes)
        self.assertNotIn("+More", changes)

    def test_a_missing_document_about_meaning(self):
        self.prepare(change={"core-spec/spec.md": None, "core-spec/other.md": "Models\n"})
        self.assert_stops("core-spec/spec.md")

    def test_other_changes(self):
        self.prepare(change={"compliance/query/a.ost": "x\n"}, titles=["First", "Ask more"])
        found = self.section(self.report(), "Other changes to read")
        self.assertIn(f"`{self.commit[:7]}` `Ask more`", found)

    def test_what_was_not_compared(self):
        self.prepare(change={"brand-new/a.md": "x\n", "extensions/b.md": "x\n", "examples/c.yaml": "concepts: []\n"})
        found = self.section(self.report(), "Not compared")
        folders = re.findall(r"^- `([^`]*)`: (\d+)", found, re.MULTILINE)
        self.assertEqual(folders, [("extensions", "1"), ("README.md", "0"), ("brand-new", "1")])
        self.assertIn("meaning of expressions", found)
        self.assertIn("`examples/c.yaml`: has no `datasets` (COMMIT)", found)

    def test_files_of_another_kind_are_named(self):
        same = {f"compliance/ost/{name}.ost": "x\n" for name in "abc"}
        self.prepare(
            first=same | {"compliance/changed.ost": "1\n", "examples/gone.txt": "x\n", "examples/LICENSE": "x\n"}
            | {"examples/two.yaml": "a: 1\n"},
            change={
                "compliance/expressions/valid_windows.txt": "SUM(\n",
                "examples/model.ossie": make.MODEL,
                "compliance/changed.ost": "2\n",
                "examples/gone.txt": None,
                # Two reasons, and one file.
                "examples/two.yaml": "a: [\n",
                "new/a.md": "x\n",
            },
        )
        report = self.report()
        found = self.section(report, "Not compared")
        for text in [
            "- `compliance/expressions/valid_windows.txt`: is neither YAML nor JSON (COMMIT)",
            "- `examples/model.ossie`: is neither YAML nor JSON (COMMIT)",
            "- `compliance/changed.ost`: is neither YAML nor JSON (BASE and COMMIT), and changed",
            "- `examples/gone.txt`: is neither YAML nor JSON (BASE)",
            "- 3 unchanged files `.ost` in `compliance`",
            "- 1 unchanged file without an ending in `examples`",
        ]:
            self.assertIn(text + "\n", found)
        self.assertNotIn("a.ost", found)
        self.assertNotIn("invalid.txt", found)
        self.assertIn(
            "- Not compared: 1 other place with commits, 9 files in `compliance` and `examples`\n",
            self.section(report, "Summary"),
        )

    def test_names_that_are_not_utf_8(self):
        self.assertEqual(code(os.fsdecode(b"a\xff.txt")), "`a\\udcff.txt`")

    def test_links_are_named(self):
        self.prepare()
        make.git(self.clone, "switch", "-q", "main")
        (self.clone / "examples/link.yaml").symlink_to("minimal.yaml")
        (self.clone / "core-spec/link.md").symlink_to("spec.md")
        self.commit = make.commit(self.clone, {})
        make.git(self.clone, "update-ref", "refs/remotes/origin/main", self.commit)
        report = self.report()
        self.assertIn("- `examples/link.yaml`: is a link or a submodule (COMMIT)\n", report)
        self.assertIn("- `core-spec/link.md`: 1 added, 0 removed\n", report)

    def test_a_folder_that_is_gone_is_named_too(self):
        self.prepare(first={"old/a.md": "x\n"}, change={"old/a.md": None})
        self.assertIn("- `old`: 1", self.section(self.report(), "Not compared"))

    def test_known_differences_have_reasons(self):
        name = make.NAMES
        self.prepare(
            first={"validation/validate.py": make.validator(("KNOWN", "DOCUMENT"))},
            ours={
                f"{make.TOOLS}/edge_cases.txt": "KNOWN x\nKNOWN y\nKNOWN '\\'\n",
                f"{make.CASES}/why.yaml": make.MODEL + "# DOCUMENT 1\n",
                f"{make.CASES}/why.expect.json": '{"reason": "Ossie has a bug"}\n',
                f"{make.CASES}/none.yaml": make.MODEL + "# DOCUMENT 2\n",
                f"{make.CASES}/none.expect.json": '{"reason": null}\n',
                f"{name}/name.yaml": "#! ok\n#! differs: names have quotes\n" + make.MODEL + "# DOCUMENT 3\n",
            },
        )
        found = self.section(self.report(), "Known differences")
        lines = {line.split("`")[1].rsplit("/", 1)[-1]: line for line in found.splitlines() if line.startswith("- ")}
        expressions = [it for it in lines if it.startswith("KNOWN")]
        self.assertEqual(expressions, ["KNOWN '\\'", "KNOWN x", "KNOWN y"])
        blocks = dict(zip(lines, re.split(r"^- ", found, flags=re.MULTILINE)[1:]))
        self.assertIn("Ossie's grammar at BASE refuses it", blocks["KNOWN x"])
        self.assertIn("no reason is written", blocks["KNOWN y"])
        self.assertIn("Ossie's grammar at BASE refuses it", blocks["KNOWN '\\'"])
        self.assertIn("Ossie has a bug", blocks["why.yaml"])
        self.assertIn("no reason is written", blocks["none.yaml"])
        self.assertIn("names have quotes", blocks["name.yaml"])

    def test_a_grammar_of_another_commit_is_named(self):
        reference = "crates/semaform-expr/tests/reference.tsv"
        self.prepare(
            first={"validation/validate.py": make.validator(("KNOWN",))},
            ours={f"{make.TOOLS}/edge_cases.txt": "KNOWN x\n", reference: f"# ossie: {'9' * 40}\nBAD\tKNOWN x\t\n"},
        )
        self.assertIn("Ossie's grammar at `9999999` refuses it", self.section(self.report(), "Known differences"))

    def test_text_of_ossie_is_only_text(self):
        title = "## Not a heading `x` ``y | z"
        self.prepare(
            change={
                "validation/new.py": "x\n",
                "core-spec/ossie-schema.json": '{"a": "```", "properties": {"version": {"const": "0.3.0.dev0"}}}\n',
                INVALID: "SUM(\nNEW `a` | # b\nNEW \u2028# c\n",
                "validation/validate.py": make.validator(("NEW",)),
            },
            titles=["First", title],
        )
        report = self.report()
        headings = [line for line in report.splitlines() if line.startswith("#")]
        self.assertEqual([it.lstrip("# ") for it in headings[1:]], HEADINGS)
        self.assertIn("``` ## Not a heading `x` ``y | z ```", report)
        self.assertIn("`` NEW `a` | # b ``", report)
        self.assertIn("`NEW \\u2028# c`", report)
        self.assertIn("\n````diff\n", report)

    def test_nothing_is_written_if_it_fails(self):
        self.prepare(change={"validation/validate.py": make.validator(more="\ndel validate_sql_expression\n")})
        self.assert_stops("validate_sql_expression")

    def test_mistakes_of_the_user(self):
        self.prepare()
        self.assert_stops("no commit `nothing`", "nothing")
        self.assert_stops("does not come after", self.base)
        done = self.run_script(self.sdk / "ossie/compare.sh")
        self.assertEqual((done.returncode, done.stdout), (2, ""))

    def test_a_changed_tree_is_said(self):
        self.prepare()
        make.write(self.sdk, {f"{make.TOOLS}/edge_cases.txt": "KNOWN x\n"})
        report = self.report()
        self.assertIn("had changes", report[: report.index("## Summary")])

    def test_started_from_another_folder(self):
        self.prepare()
        other = self.folder / "other"
        make.write(other, {name: "raise SystemExit('the wrong file')\n" for name in ["json.py", "inputs.py", "yaml.py"]})
        environment = os.environ | {"PYTHONPATH": str(other)}
        done = self.compare(cwd=other, env=environment)
        self.assertEqual((done.returncode, done.stderr), (0, ""))

    def test_the_checkout_stays_clean(self):
        self.prepare()
        environment = os.environ | {"CARGO_TARGET_DIR": str(self.sdk / "target")}
        self.assertEqual(self.compare(env=environment).returncode, 0)
        self.assertEqual(make.git(self.sdk, "status", "--porcelain", "--ignored"), "!! target/")
