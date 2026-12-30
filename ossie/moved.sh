#!/bin/sh
# Compares what the crates say after a move of the pin with a record from before it.
#
#   sh ossie/moved.sh CLONE RECORD [--draft]
#
# Run it on the branch of the move. RECORD was written by `compare.sh --record`, and has to be
# in origin/main already. Every finding needs a reason in the file beside it, with the ending
# .reasons.tsv for .tsv. --draft writes that file without the reasons. See docs/ossie.md.
#
# This runs Ossie's validator from CLONE, so use only a clone that you trust. It needs the same
# as compare.sh. The status is 0 if every finding has its reason, 1 if not, and 2 if the check
# could not be made.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
python3 -I -c 'import sys; sys.exit(sys.version_info < (3, 11))' || {
    echo "moved.sh: python3 has to be Python 3.11 or later" >&2
    exit 2
}
exec python3 -I -B "$here/py/moved.py" "$@"
