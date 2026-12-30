"""Tests of groups.py, by the rules of docs/ossie.md."""

import unittest
from itertools import product

from groups import Row, contradictions, group, ossie_changed
from inputs import Input
from judges import Verdict

A, R, N = "accepted", "refused", "not judged"


def row(base: str, commit: str, ours: str, *origins: str, path="examples/a.yaml") -> Row:
    it = Input("expression", "sql", b"x", [(origin, path) for origin in origins or ("commit",)])
    return Row(it, Verdict(base), Verdict(commit), Verdict(ours))


class Groups(unittest.TestCase):
    def test_new_and_refused_by_both_and_accepted_by_us(self):
        self.assertEqual(group(row(R, R, A, "commit")), "new difference")

    def test_old_and_refused_by_both_and_accepted_by_us(self):
        for origins in [("base",), ("base", "commit"), ("ours",), ("commit", "ours")]:
            self.assertEqual(group(row(R, R, A, *origins)), "known difference")

    def test_ossie_changed_and_we_agree(self):
        it = row(A, R, R, "ours")
        self.assertEqual(group(it), "agreed")
        self.assertTrue(ossie_changed(it))

    def test_ossie_changed_and_we_do_not_agree(self):
        it = row(A, R, A, "ours")
        self.assertEqual(group(it), "new difference")
        self.assertTrue(ossie_changed(it))

    def test_all(self):
        """Every combination, with the group written out here in another way than in the code."""
        seen = 0
        for base, commit, ours, origin in product([A, R, N], [A, R, N], [A, R, N], ["commit", "ours"]):
            with self.subTest(base=base, commit=commit, ours=ours, origin=origin):
                it = row(base, commit, ours, origin)
                if N in {base, commit, ours}:
                    expected = "not judged"
                elif (commit, ours) in {(A, A), (R, R)}:
                    expected = "agreed"
                elif origin == "ours" and (base, commit) in {(A, A), (R, R)}:
                    expected = "known difference"
                else:
                    expected = "new difference"
                self.assertEqual(group(it), expected)
                self.assertEqual(ossie_changed(it), (base, commit) in {(A, R), (R, A)})
                seen += 1
        self.assertEqual(seen, 54)

    def test_contradictions(self):
        valid, invalid = "compliance/expressions/valid.txt", "compliance/expressions/invalid.txt"
        for path, origin, commit, ours, expected in [
            (valid, "commit", A, A, []),
            (valid, "commit", R, A, ["Ossie refuses it"]),
            (valid, "commit", R, R, ["Ossie refuses it", "we refuse it"]),
            (invalid, "commit", A, R, ["Ossie accepts it"]),
            (invalid, "commit", R, A, ["we accept it"]),
            (invalid, "commit", N, N, []),
            (valid, "base", R, R, []),
            ("other.txt", "commit", R, A, []),
        ]:
            with self.subTest(path=path, commit=commit, ours=ours):
                self.assertEqual(contradictions(row(A, commit, ours, origin, path=path)), expected)
