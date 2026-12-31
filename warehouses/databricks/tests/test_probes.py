import re
import unittest

import cases
import probes
from compare import RIGHT, WRONG
from workspace import Answer


class Table(unittest.TestCase):
    def test_a_rule_that_was_run_has_probes(self):
        page = (cases.FOLDER.parents[1] / "docs/databricks.md").read_text(encoding="utf-8")
        rows = re.findall(r"^\| `([a-z-]+)` \| ([^|]+) \| ", page.split("## The run")[0], re.MULTILINE)
        run = {rule for rule, state in rows if state == "refused" or state.endswith("run")}
        self.assertGreater(len(run), 50)
        self.assertEqual(run, probes.rules())

    def test_ids_are_unique(self):
        asked = probes.read()
        self.assertEqual(len({it.id for it in asked}), len(asked))


class Session:
    def __init__(self, *answers):
        self.answers, self.asked = list(answers), []

    def run(self, sql):
        self.asked.append(sql)
        return self.answers.pop(0)


def probe(sql, type, value):
    return probes.Probe(sql, "one", sql, type, value)


class Asked(unittest.TestCase):
    def verdicts(self, probe_list, *answers):
        session = Session(*answers)
        found = {it.id: verdict for it, verdict, _ in probes.ask(session, "p", probe_list)}
        self.assertEqual(session.answers, [])
        return found

    def test_values_and_types(self):
        asked = [probe("a", "INT", "1"), probe("b", "INT", "1"), probe("c", "INT", None), probe("d", "INT", "1")]
        answer = Answer(rows=[["1", "1", "0", None]], types=["INT", "BIGINT", "INT", "INT"])
        self.assertEqual(self.verdicts(asked, answer), {"a": RIGHT, "b": WRONG, "c": WRONG, "d": WRONG})

    def test_one_failure_does_not_hide_the_others(self):
        asked = [probe("a", "INT", "1"), probe("b", "INT", "1")]
        failure = Answer(state="22012", message="[DIVIDE_BY_ZERO] x")
        found = self.verdicts(asked, failure, Answer(rows=[["1"]], types=["INT"]), failure)
        self.assertEqual(found, {"a": RIGHT, "b": WRONG})

    def test_a_field_is_asked_in_a_view(self):
        def field(value):
            return probes.Probe("a", "field", "x", "INT", value)

        refused, made = Answer(state="42822", message="[X] y"), Answer()
        self.assertEqual(self.verdicts([field("!X")], refused), {"a": RIGHT})
        self.assertEqual(self.verdicts([field("1")], refused), {"a": WRONG})
        value = Answer(rows=[["1"]], types=["INT"])
        self.assertEqual(self.verdicts([field("1")], made, value), {"a": RIGHT})
        self.assertEqual(self.verdicts([field("!X")], made), {"a": WRONG})

    def test_a_measure_is_asked_as_one(self):
        session = Session(Answer(), Answer(rows=[["2"]], types=["BIGINT"]))
        asked = probes.Probe("a", "measure", "MEASURE(m) + 1", "BIGINT", "2")
        [(_, verdict, _)] = probes.ask(session, "p", [asked])
        self.assertEqual(verdict, RIGHT)
        self.assertEqual(session.asked[1], "SELECT MEASURE(asked) AS c0 FROM p_view")

    def test_errors(self):
        asked = [probe("a", "INT", "!DIVIDE_BY_ZERO"), probe("b", "INT", "!DIVIDE_BY_ZERO"), probe("c", "INT", "!X")]
        other = Answer(state="42703", message="[UNRESOLVED_COLUMN] x")
        divided = Answer(state="22012", message="[DIVIDE_BY_ZERO] x")
        value = Answer(rows=[["!X"]], types=["INT"])
        self.assertEqual(self.verdicts(asked, divided, other, value), {"a": RIGHT, "b": WRONG, "c": WRONG})
