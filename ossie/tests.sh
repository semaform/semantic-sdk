#!/bin/sh
# Tests the scripts in this folder, with small repositories that they make themselves.
#
#   sh ossie/tests.sh [NAME...]
#
# A NAME is part of the name of a test. Without names, it runs all tests. It needs Git, Cargo,
# and Python 3.11 or later with the packages in requirements.txt.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
exec python3 -I -B "$here/tests/run.py" "$@"
