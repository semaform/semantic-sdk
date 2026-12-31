#!/bin/sh
# Tests the scripts in this folder. Nothing here connects to a workspace.
#
#   sh warehouses/databricks/tests.sh
#
# It needs Python 3.11 or later, and no packages.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
exec python3 -I -B "$here/tests/all.py"
