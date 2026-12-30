"""Stops if Python does not have the listed packages. verify.sh starts it."""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
# `python3 -I` leaves this folder out.
sys.path.insert(0, str(HERE))

from clone import Stop  # noqa: E402
from judges import check_packages  # noqa: E402

try:
    check_packages(HERE.parent / "requirements.txt")
except Stop as stop:
    sys.exit(str(stop))
