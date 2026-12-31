import argparse
import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path

import cases
import run
import views
from workspace import Answer, Trouble, Workspace, read


class Files(unittest.TestCase):
    def test_every_outcome_has_a_case_that_can_run(self):
        written, outcomes = cases.written(), cases.outcomes()
        self.assertGreater(len(written), 250)
        self.assertEqual([it for it in written if it not in outcomes], [])
        numbers = {(set, row) for set, row, _ in cases.rows()}
        for id in written:
            for it in outcomes[id]:
                if it.row and it.set != cases.NOT_LOADED:
                    self.assertIn((it.set, it.row), numbers, id)

    def test_escapes(self):
        self.assertIsNone(cases.unescape(r"\N"))
        self.assertEqual(cases.unescape(r"a\\N\v"), "a\\N\v")

    def test_lines_of_windows(self):
        cells = cases.split("none\t-\r\none\t1\ta\vb\r\\n\t\\N\r\n")
        self.assertEqual(cells, [["none", "-"], ["one", "1", "a\vb\r\\n", r"\N"]])
        self.assertEqual(cases.rows(cells)[0][2][-1], None)
        self.assertEqual(len(cases.rows(cells)), 1)

    def test_every_view_can_be_read_back(self):
        for case in cases.written().values():
            made = views.create_view("v", "t", cases.columns(), case)
            body = json.loads(made.split("$$")[1])
            added = [it["expr"] for it in body["dimensions"] + body["measures"] if it["name"] == "added"]
            before, after = cases.guard()
            self.assertIn(views.GUARD, after)
            self.assertEqual(added, [before + case.sql + after])

    def test_every_row_can_be_written(self):
        sql = views.insert("t", cases.columns(), cases.rows())
        self.assertIn(r"'it\'s a \\ test'", sql)


class FakeSession:
    """Answers with what a test gives, and keeps what it was asked."""

    asked, answer, closed = [], None, 0

    def __init__(self, workspace, parameters=()):
        self.parameters = dict(parameters)

    def run(self, sql):
        FakeSession.asked.append(sql)
        found = FakeSession.answer(self, sql)
        if isinstance(found, Exception):
            raise found
        return found

    def do(self, sql):
        return self.run(sql).rows

    def close(self):
        FakeSession.closed += 1


class Runs(unittest.TestCase):
    def setUp(self):
        self.real, run.Session = run.Session, FakeSession
        FakeSession.asked, FakeSession.closed = [], 0

    def tearDown(self):
        run.Session = self.real

    def verdicts(self, answer, case="name-column", session="west"):
        FakeSession.answer = staticmethod(answer)
        noted = []
        options = argparse.Namespace(case=[case], session=[session], schema="a.b")
        with contextlib.redirect_stdout(io.StringIO()):
            run.run(options, None, lambda case, *it: noted.append(it))
        return [it[2] for it in noted]

    def assert_clean(self):
        made = {it.split()[2] for it in FakeSession.asked if it.startswith("CREATE")}
        dropped = {it.split()[-1] for it in FakeSession.asked if it.startswith("DROP")}
        self.assertTrue(made)
        self.assertLessEqual(made, dropped)
        self.assertEqual(FakeSession.closed, 2)

    def test_a_wrong_row_is_wrong_and_all_is_dropped(self):
        def answer(_, sql):
            if "current_version" in sql:
                return Answer(rows=[["2026.49"]])
            if "f_case_set = 'one'" in sql:
                return Answer(rows=[["1", "10.01"]], types=["STRING", "DECIMAL(12,2)"])
            return Answer()

        found = self.verdicts(answer)
        self.assertEqual(set(found), {run.WRONG})
        self.assert_clean()

    def test_every_reader_but_one_has_ansi_mode(self):
        modes = []

        def answer(session, sql):
            if sql.startswith("SELECT f_"):
                modes.append(session.parameters["ANSI_MODE"])
            return Answer(rows=[["2026.49"]]) if "current_version" in sql else Answer()

        for name, mode in ((it, "TRUE") for it in cases.sessions()):
            modes.clear()
            self.verdicts(answer, session=name)
            self.assertEqual(set(modes), {mode}, name)

    def test_probes_need_ansi_mode(self):
        options = argparse.Namespace(session=[run.NO_ANSI], schema="a.b")
        with self.assertRaises(Trouble):
            run.run_probes(options, None, None)
        self.assertEqual(FakeSession.asked, [])

    def test_a_canceled_statement_is_not_asked_again(self):
        def answer(_, sql):
            if "current_version" in sql:
                return Answer(rows=[["2026.49"]])
            return read({"status": {"state": "CANCELED"}}) if sql.startswith("SELECT") else Answer()

        with self.assertRaises(Trouble):
            self.verdicts(answer, case="trunc-week")
        self.assertEqual(len([it for it in FakeSession.asked if it.startswith("SELECT f_")]), 1)
        self.assert_clean()

    def test_it_cleans_up_after_trouble(self):
        def answer(_, sql):
            if "current_version" in sql:
                return Answer(rows=[["2026.49"]])
            return Trouble("no network") if sql.startswith("SELECT") else Answer()

        with self.assertRaises(Trouble):
            self.verdicts(answer)
        self.assert_clean()

    def test_a_value_without_ansi_mode_is_wrong(self):
        def without(message):
            def answer(session, sql):
                if "current_version" in sql:
                    return Answer(rows=[["2026.49"]])
                if session.parameters.get("ANSI_MODE") == "FALSE":
                    return Answer(state="P0001", message=message) if message else Answer(rows=[["1", None]])
                return Answer()

            return answer

        for message, verdict in ((views.GUARD, run.RIGHT), ("another error", run.WRONG), (None, run.WRONG)):
            found = self.verdicts(without(message), session=run.NO_ANSI)
            self.assertEqual(set(found), {verdict}, message)


class Profiles(unittest.TestCase):
    def workspace(self, text):
        with tempfile.TemporaryDirectory() as folder:
            file = Path(folder) / "config"
            file.write_text(text)
            return Workspace("p", file)

    def test_what_is_missing_is_named_without_the_token(self):
        for text, shown in (
            ("[q]\n", "no profile"),
            ("[p]\nhost = \ntoken = secret\nwarehouse_id = 1\n", "has no host"),
            ("[DEFAULT]\ntoken = secret\n[p]\nhost = https://x\nwarehouse_id = 1\n", "has no token"),
            ("token = secret\n[p]\n", "cannot be read"),
            ("[p]\nhost = http://x\ntoken = secret\nwarehouse_id = 1\n", "https://"),
        ):
            with self.assertRaises(Trouble) as caught:
                self.workspace(text)
            self.assertIn(shown, str(caught.exception))
            self.assertNotIn("secret", str(caught.exception))

    def test_a_cut_answer_is_not_compared(self):
        with self.assertRaises(Trouble):
            read({"status": {"state": "SUCCEEDED"}, "manifest": {"truncated": True}})
