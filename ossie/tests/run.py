"""Finds and runs the tests in this folder. See tests.sh."""

import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
# `python3 -I` leaves this folder out. Nothing else is added.
sys.path[:0] = [str(HERE), str(HERE.parent / "py")]

loader = unittest.TestLoader()
if sys.argv[1:]:
    loader.testNamePatterns = [f"*{name}*" for name in sys.argv[1:]]
suite = loader.discover(str(HERE))
if suite.countTestCases() == 0:
    sys.exit("no test has such a name")
result = unittest.TextTestRunner(verbosity=2).run(suite)
sys.exit(not result.wasSuccessful())
