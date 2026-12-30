"""Tests of judges.py."""

import os
from pathlib import Path
from unittest import mock

import make
from clone import Stop
from inputs import Input
from judges import Ours, Upstream, build, check_packages


class Judges(make.Case):
    def upstream(self, **files) -> Upstream:
        folder = self.folder / f"revision{len(list(self.folder.iterdir()))}"
        make.write(folder, make.BASE_FILES | files)
        return Upstream(folder)

    def ours(self, refused=()) -> Ours:
        root = self.folder / "sdk"
        make.write(root, make.SDK_FILES | {make.JUDGE: make.judge(refused)})
        return Ours(build(root), make.MODEL.encode())

    def document(self, judge, text: str, format="yaml"):
        it = Input("document", format, (make.MODEL + text).encode())
        return judge.judge([it])[it.key]

    def expression(self, judge, *texts: str):
        inputs = [Input("expression", "sql", text.encode()) for text in texts]
        found = judge.judge(inputs)
        return [found[it.key] for it in inputs]

    def assert_stops(self, text, function, *arguments):
        with self.assertRaises(Stop) as caught:
            function(*arguments)
        self.assertIn(text, str(caught.exception))

    def test_what_the_output_means(self):
        judge = self.upstream(**{"validation/validate.py": make.validator(("REFUSED",))})
        for text, says, message in [
            ("", "accepted", ""),
            ("# REFUSED", "refused", "has REFUSED"),
            ("# UNREADABLE", "refused", "Error: Invalid YAML: while parsing document.yaml"),
            ("# WARNS", "accepted", ""),
            ("# WARNS REFUSED", "refused", "has REFUSED"),
            ("# MISSING", "not judged", "Missing dependencies. Install with:"),
            ("# CRASHES", "not judged", "Error: KeyError while validating document.yaml: 'CRASHES'"),
            ("# SILENT", "not judged", "it ended with 0 and said nothing"),
            ("# ENDS", "not judged", "it ended with 9 and said nothing"),
        ]:
            with self.subTest(text):
                found = self.document(judge, text)
                self.assertEqual((found.says, found.message, found.diagnostics), (says, message, ()))

    def test_real_messages_of_ossie(self):
        for line, says in [
            ("Error: Invalid JSON: a.json: Expecting value", "refused"),
            ("Error: document.yaml is not valid UTF-8 text: a byte", "refused"),
            ("Error: schema document.yaml is not valid UTF-8 text: a byte", "not judged"),
            ("Error: File not found: a.yaml", "not judged"),
            ("Error: Schema not found: a.json", "not judged"),
        ]:
            with self.subTest(line):
                more = f"\ndef main():\n    print({line!r})\n    sys.exit(1)\n"
                judge = self.upstream(**{"validation/validate.py": make.validator(more=more)})
                self.assertEqual(self.document(judge, "").says, says)

    def test_the_format_is_in_the_name(self):
        judge = self.upstream()
        self.assertIn("document.json", self.document(judge, "# UNREADABLE", "json").message)

    def test_environment(self):
        with mock.patch.dict(os.environ, {"SECRET_TOKEN": "x", "OSSIE_SCHEMA": "/other"}):
            judge = self.upstream()
            for found in [self.document(judge, "# ENVIRONMENT"), self.expression(judge, "ENVIRONMENT")[0]]:
                self.assertEqual(found.says, "refused")
                self.assertIn("PATH", found.message)
                self.assertNotIn("SECRET_TOKEN", found.message)
                self.assertNotIn("OSSIE_SCHEMA", found.message)
                self.assertNotIn(f"home {os.environ['HOME']} ", found.message)
                # The temporary folder is another one each time.
                self.assertIn("home … and", found.message)

    def test_expressions(self):
        judge = self.upstream()
        found = self.expression(judge, "SUM(a)", "SUM(", "WARNS", "a\u2028b")
        self.assertEqual([it.says for it in found], ["accepted", "refused", "accepted", "accepted"])
        self.assertEqual(found[1].message, "[SQL] expression: unbalanced")

    def test_an_expression_that_crashes_is_not_judged(self):
        judge = self.upstream()
        found = self.expression(judge, "CRASHES", "a", "ENDS", "SUM(")
        self.assertEqual([it.says for it in found], ["not judged", "accepted", "not judged", "refused"])
        self.assertEqual(found[0].message, "KeyError: 'CRASHES'")

    def test_the_time_is_for_each_expression(self):
        slow = """
def validate_sql_expression(expr, dialect, context):
    import time
    time.sleep(60 if expr == "HANGS" else 0.5)
"""
        judge = self.upstream(**{"validation/validate.py": make.validator(more=slow)})
        with mock.patch("judges.SECONDS", 2):
            found = self.expression(judge, "a", "b", "c", "d", "e", "HANGS", "f")
        self.assertEqual([it.says for it in found], ["accepted"] * 5 + ["not judged", "accepted"])
        self.assertIn("2 seconds", found[5].message)

    def test_a_relative_folder(self):
        folder = self.upstream().folder
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(folder.parent)
        Upstream(Path(folder.name)).try_out()

    def test_a_revision_without_what_is_needed(self):
        for name in ["examples/minimal.yaml", "validation/validate.py"]:
            with self.subTest(name):
                folder = self.upstream().folder
                (folder / name).unlink()
                self.assert_stops(f"has no {name}", Upstream, folder)
        for content in ["a: [\n", "[]\n"]:
            with self.subTest(content):
                judge = self.upstream(**{"examples/minimal.yaml": content})
                self.assert_stops("examples/minimal.yaml", judge.try_out)

    def test_our_program(self):
        judge = self.ours(("NOT-FOR-US",))
        self.assertEqual(self.document(judge, "").says, "accepted")
        found = self.document(judge, "# NOT-FOR-US WARNS-W1")
        self.assertEqual((found.says, found.message), ("refused", "ours says so"))
        self.assertEqual(found.diagnostics, (("E1", "error", 1), ("W1", "warning", 1)))

    def test_our_program_ends_early(self):
        judge = self.ours()
        found = self.expression(judge, "a", "OURS-ENDS", "b", "SUM(")
        self.assertEqual([it.says for it in found], ["accepted", "not judged", "accepted", "refused"])
        self.assertIn("ended with 3", found[1].message)

    def test_trials_pass(self):
        self.upstream().try_out()
        self.ours().try_out()

    def test_trials_find_a_judge_that_says_always_the_same(self):
        everything = "\ndef main():\n    print('Validation PASSED: a')\n"
        nothing = "\ndef main():\n    print('Validation FAILED with 1 error(s):')\n    sys.exit(1)\n"
        any_expression = "\ndef validate_sql_expression(expr, dialect, context):\n    return None\n"
        no_expression = "\ndef validate_sql_expression(expr, dialect, context):\n    return 'no'\n"
        for more, text in [
            (everything, "a document with a broken `datasets`"),
            (nothing, "examples/minimal.yaml"),
            (any_expression, "`SUM(`"),
            (no_expression, "`SUM(amount)`"),
        ]:
            with self.subTest(text):
                judge = self.upstream(**{"validation/validate.py": make.validator(more=more)})
                self.assert_stops(text, judge.try_out)
        self.assert_stops("`SUM(amount)`", self.ours(("amount",)).try_out)

    def test_a_new_version_of_the_format_is_no_problem(self):
        new = {
            "core-spec/ossie-schema.json": '{"properties": {"version": {"const": "0.4.0"}}}\n',
            "examples/minimal.yaml": make.MODEL.replace("0.3.0.dev0", "0.4.0"),
        }
        judge = self.upstream(**new)
        judge.try_out()
        self.assertEqual(self.document(judge, "").says, "refused")

    def test_a_missing_function(self):
        for more in [
            "\ndel validate_sql_expression\n",
            "\ndef validate_sql_expression(expr):\n    return None\n",
            "\ndef validate_sql_expression(expr, dialect, context, other):\n    return None\n",
        ]:
            with self.subTest(more):
                judge = self.upstream(**{"validation/validate.py": make.validator(more=more)})
                self.assert_stops("validate_sql_expression", judge.try_out)

    def test_a_validator_that_cannot_be_imported(self):
        judge = self.upstream(**{"validation/validate.py": make.validator(more="\nimport no_such_module\n")})
        self.assert_stops("no_such_module", judge.try_out)

    def test_a_newer_package_is_needed(self):
        for content in [
            make.validator(more="\nSQLGLOT_TOO_OLD = True\n"),
            make.validator(more="\nSQLGLOT_AVAILABLE = False\n"),
            make.validator(needs='\n#     "sqlglot>=99.1",'),
            make.validator(needs='\n#     "no-such-package>=1.0",'),
        ]:
            judge = self.upstream(**{"validation/validate.py": content})
            self.assert_stops("Record again", judge.try_out)

    def test_packages(self):
        requirements = make.ROOT / "ossie/requirements.txt"
        found = check_packages(requirements)
        self.assertEqual(list(found), ["python", "jsonschema", "pyyaml", "sqlglot"])
        other = self.folder / "requirements.txt"
        other.write_text("# A comment\npyyaml==0.1\nno-such-package==1.0\n")
        with self.assertRaises(Stop) as caught:
            check_packages(other)
        for text in ["pyyaml 0.1", "no-such-package 1.0", "requirements.txt"]:
            self.assertIn(text, str(caught.exception))

    def test_the_program_is_that_of_the_checkout(self):
        for name in ("target", "elsewhere"):
            with self.subTest(name):
                more = {"CARGO_TARGET_DIR": str(self.folder / name)} if name == "elsewhere" else {}
                with mock.patch.dict(os.environ, more):
                    self.assertEqual(self.expression(self.ours(("ab",)), "ab", "cd")[0].says, "refused")
                    found = self.expression(self.ours(("cd",)), "ab", "cd")
                    self.assertEqual([it.says for it in found], ["accepted", "refused"])

    def test_a_program_that_does_not_build(self):
        root = self.folder / "sdk"
        make.write(root, make.SDK_FILES | {make.JUDGE: "fn main() { nonsense }"})
        self.assert_stops("nonsense", build, root)
