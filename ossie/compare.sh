#!/bin/sh
# Compares the commit of Ossie that the crates support with a later one, and writes a report.
#
#   sh ossie/compare.sh CLONE COMMIT [--record FILE]
#
# CLONE is a full clone of https://github.com/apache/ossie that you made and fetched yourself.
# This runs Ossie's validator from it, so use only a clone that you trust. Nothing in it is
# changed. COMMIT is a commit, branch or tag. With --record it also writes every verdict into a
# new FILE, for moved.sh. See docs/ossie.md.
#
# It needs Git, Cargo, and Python 3.11 or later with the packages in requirements.txt. The
# status is 0 if there is a report, whatever it says.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
python3 -I -c 'import sys; sys.exit(sys.version_info < (3, 11))' || {
    echo "compare.sh: python3 has to be Python 3.11 or later" >&2
    exit 2
}
exec python3 -I -B "$here/py/compare.py" "$@"
