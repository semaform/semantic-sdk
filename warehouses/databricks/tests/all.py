"""Finds and runs the tests in this folder. See tests.sh."""

import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
# `python3 -I` leaves these folders out.
sys.path[:0] = [str(HERE), str(HERE.parent)]

suite = unittest.TestLoader().discover(str(HERE))
result = unittest.TextTestRunner(verbosity=2).run(suite)
sys.exit(not result.wasSuccessful() or suite.countTestCases() == 0)
