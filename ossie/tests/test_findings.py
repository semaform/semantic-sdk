"""Tests of the findings of moved.py, by the table in docs/ossie.md."""

import unittest

from judges import Verdict
from moved import Finding, findings
from record import Line

A, R, N = "accepted", "refused", "not judged"
KEY = ("document", "yaml", "a" * 64)
E1, E2 = ("E1", "error", 1), ("E2", "error", 1)
W1, W2 = ("W1", "warning", 1), ("W2", "warning", 1)


def found(before, now, diagnostics=(), new=(), origin="ours"):
    """`before` has the verdicts of BASE, COMMIT and us, and `now` those of COMMIT and us."""
    line = Line(KEY, ((origin, "a.yaml"),), *before, tuple(diagnostics))
    return findings(line, Verdict(now[0]), Verdict(now[1], "", tuple(new)))


class Findings(unittest.TestCase):
    def assert_found(self, expected, *arguments, **options):
        result = found(*arguments, **options)
        self.assertEqual([it.what for it in result], expected)
        self.assertTrue(all(it.key == KEY for it in result))
        return result

    def test_nothing_changed_is_nothing(self):
        self.assert_found([], (A, A, A), (A, A))
        self.assert_found([], (A, A, A), (A, A), [W1], [W1])
        self.assert_found([], (R, R, R), (R, R), [E1], [E1])
        self.assert_found([], (A, R, R), (R, R), [E1], [E1])
        # A known difference.
        self.assert_found([], (A, A, R), (A, R), [E1], [E1])

    def test_ours(self):
        for before, now, old, new, expected in [
            (A, R, [], [E1], "now refused"),
            (A, R, [W1], [E1, W1], "now refused"),
            (R, A, [E1], [], "now accepted"),
            (R, R, [E1], [E2], "other diagnostics"),
            (R, R, [E1], [E1, W1], "other diagnostics"),
            (R, R, [E1], [("E1", "error", 2)], "other diagnostics"),
            (A, A, [], [W1], "warning added"),
            (A, A, [W1], [("W1", "warning", 2)], "warning added"),
            (A, A, [W1], [], "warning gone"),
            (A, A, [W1, W2], [W1], "warning gone"),
            (A, A, [W1], [W2], "warning replaced"),
            (A, A, [("W1", "warning", 2)], [W1, W2], "warning replaced"),
            (A, N, [], [], "coverage lost, ours"),
            (R, N, [E1], [], "coverage lost, ours"),
        ]:
            with self.subTest(expected, old=old, new=new):
                # Ossie says the same as before, and as we did, so that nothing else is found.
                self.assert_found([expected], (before, before, before), (before, now), old, new)

    def test_before_and_after(self):
        result = self.assert_found(["now refused"], (A, A, A), (A, R), [W1], [E1])
        self.assertEqual(
            result, [Finding(KEY, "now refused", 'accepted [["W1","warning",1]]', 'refused [["E1","error",1]]')]
        )

    def test_ossie(self):
        self.assert_found(["Ossie differs"], (A, A, A), (R, A))
        self.assert_found(["Ossie differs"], (R, R, R), (A, R))
        self.assert_found(["coverage lost, Ossie"], (A, A, A), (N, A))
        self.assert_found(["coverage lost, Ossie", "now refused"], (A, A, A), (N, R))

    def test_never_judged(self):
        for before, now, expected in [
            ((A, N, A), (A, A), ("COMMIT", "COMMIT: accepted")),
            ((A, N, A), (N, A), ("COMMIT", "COMMIT: not judged")),
            ((A, A, N), (A, A), ("ours", "ours: accepted")),
            ((A, A, N), (A, R), ("ours", "ours: refused")),
            ((A, N, N), (R, N), ("COMMIT, ours", "COMMIT: refused, ours: not judged")),
            ((N, A, A), (A, A), ("BASE", "BASE: not asked again")),
        ]:
            with self.subTest(before=before, now=now):
                result = self.assert_found(["never judged"], before, now)
                self.assertEqual((result[0].before, result[0].after), expected)

    def test_never_judged_by_one_and_changed_by_the_other(self):
        self.assert_found(["never judged", "now refused"], (A, N, A), (R, R))
        self.assert_found(["Ossie differs", "never judged"], (A, A, N), (R, R))

    def test_not_followed(self):
        self.assert_found(["not followed"], (A, R, A), (R, A))
        self.assert_found(["not followed"], (R, R, A), (R, A), origin="commit")
        self.assert_found(["now refused"], (A, R, A), (R, R))
        self.assert_found(["coverage lost, ours"], (A, R, A), (R, N))
        self.assert_found(["not followed", "warning added"], (A, R, A), (R, A), [], [W1])
