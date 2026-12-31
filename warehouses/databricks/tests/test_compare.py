import unittest

from cases import Case
from compare import NOTED, RIGHT, WRONG, failed, value
from views import GUARD
from workspace import Answer


def case(type="decimal(5,2)", error="none"):
    return Case("a-case", "field", "X", type, error, ())


class Values(unittest.TestCase):
    def check(self, verdict, case, expected, found, type):
        self.assertEqual(value(case, expected, found, type)[0], verdict, (expected, found))

    def test_decimals(self):
        self.check(RIGHT, case(), "1.5", "1.50", "DECIMAL(5,2)")
        self.check(WRONG, case(), "1.5", "1.51", "DECIMAL(5,2)")
        within = case("decimal(5,2)", "0.01")
        self.check(RIGHT, within, "10/3", "3.33", "DECIMAL(5,2)")
        self.check(WRONG, within, "10/3", "3.35", "DECIMAL(5,2)")

    def test_a_decimal_is_not_compared_as_floating(self):
        wide = case("decimal(38,0)")
        last = "99999999999999999999999999999999999999"
        self.check(RIGHT, wide, last, last, "DECIMAL(38,0)")
        self.check(WRONG, wide, last, last[:-1] + "8", "DECIMAL(38,0)")

    def test_null_is_only_null(self):
        self.check(RIGHT, case(), None, None, "DECIMAL(5,2)")
        self.check(WRONG, case(), None, "0", "DECIMAL(5,2)")
        self.check(WRONG, case(), "0", None, "DECIMAL(5,2)")
        self.check(WRONG, case("text"), None, "null", "STRING")

    def test_a_value_where_an_error_has_to_be(self):
        self.check(WRONG, case(), "error", "1.00", "DECIMAL(5,2)")
        self.check(WRONG, case(), "error", None, "DECIMAL(5,2)")

    def test_types(self):
        self.check(RIGHT, case(), "7", "7", "INT")
        self.check(WRONG, case("decimal(1,0)"), "10", "10", "INT")
        self.check(WRONG, case(), "7", "7", "DOUBLE")
        self.check(WRONG, case("text"), "7", "7", "INT")
        self.check(WRONG, case("timestamp"), None, None, "TIMESTAMP")

    def test_floating(self):
        near = case("double", "floating")
        self.check(RIGHT, near, "1", "1.0000000001", "DOUBLE")
        self.check(WRONG, near, "1", "1.00001", "DOUBLE")
        self.check(WRONG, near, "1", "NaN", "DOUBLE")

    def test_timestamps(self):
        self.check(RIGHT, case("timestamp"), "2024-01-15 10:30:00", "2024-01-15T10:30:00.000", "TIMESTAMP_NTZ")
        self.check(WRONG, case("timestamp"), "2024-01-15 10:30:00", "2024-01-15T09:30:00.000", "TIMESTAMP_NTZ")

    def test_json_is_compared_without_its_spaces(self):
        other = case("other")
        self.check(RIGHT, other, '{"a": 1}', '{"a":1}', "VARIANT")
        for different in ('{"a":2}', '{"a":1.0}', '{"a":"1"}', '{"a":true}', '{"a":["int","1"]}'):
            self.check(WRONG, other, '{"a": 1}', different, "VARIANT")
        self.check(WRONG, case("text"), '{"a": 1}', '{"a":1}', "STRING")

    def test_estimates_and_open_results_are_not_passes(self):
        self.check(NOTED, case(), "open", "1.00", "DECIMAL(5,2)")
        self.check(NOTED, case("decimal(15,0)", "estimate"), "2", "3", "BIGINT")
        self.check(WRONG, case("decimal(15,0)", "estimate"), None, "3", "BIGINT")


class Failures(unittest.TestCase):
    def test_only_errors_of_data_are_expected(self):
        overflow = Answer(state="22003", message="[ARITHMETIC_OVERFLOW]")
        self.assertEqual(failed(case(), "error", overflow)[0], RIGHT)
        self.assertEqual(failed(case(), "1", overflow)[0], WRONG)
        self.assertEqual(failed(case(), None, overflow)[0], WRONG)
        self.assertEqual(failed(case(), "open", overflow)[0], NOTED)
        guard = Answer(state="P0001", message=f"[USER_RAISED_EXCEPTION] {GUARD}")
        self.assertEqual(failed(case(), "error", guard)[0], WRONG)
        self.assertEqual(failed(case(), "open", guard)[0], WRONG)
        for state in ("42703", "none"):
            unknown = Answer(state=state, message="[UNRESOLVED_COLUMN]")
            self.assertEqual(failed(case(), "error", unknown)[0], WRONG)
            self.assertEqual(failed(case(), "open", unknown)[0], WRONG)
