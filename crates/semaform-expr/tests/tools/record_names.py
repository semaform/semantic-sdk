#!/usr/bin/env python3
"""Records what the upstream validator says about the documents in tests/names.

    record_names.py OSSIE_CHECKOUT > tests/names/upstream.json

Needs what the upstream validator needs, and a checkout of the pinned commit. CI does
not run this; it uses the recorded file.
"""

import hashlib
import json
import platform
import subprocess
import sys
from importlib.metadata import version
from pathlib import Path

import yaml

COMMIT = "f04ba81e3ba6ada74d7f19208af8709bedb10252"
NAMES = Path(__file__).resolve().parent.parent / "names"
FUNCTIONS = [
    "validate_metric_references",
    "validate_metric_scoping",
    "validate_field_scoping",
    "validate_agg_placement",
    "validate_field_shadowing",
    "validate_sql",
]


def main(checkout: Path) -> None:
    git = ["git", "-C", str(checkout)]
    head = subprocess.run([*git, "rev-parse", "HEAD"], check=True, capture_output=True, text=True)
    changes = subprocess.run([*git, "status", "--porcelain", "-uno"], check=True, capture_output=True, text=True)
    if head.stdout.strip() != COMMIT or changes.stdout:
        sys.exit(f"{checkout} is not a clean checkout of {COMMIT}")
    sys.path[:0] = [str(checkout / "validation"), str(checkout / "python" / "src")]
    import validate

    if not validate.SQLGLOT_AVAILABLE:
        sys.exit("the validator needs sqlglot 30.19.0 or newer")

    def judge(name: str, data: dict) -> str:
        problems = getattr(validate, name)(data)
        if any(not isinstance(it, validate.ValidationWarning) for it in problems):
            return "invalid"
        return "warning" if problems else "valid"

    documents = {}
    for path in sorted(NAMES.glob("*.yaml")):
        content = path.read_bytes()
        data = yaml.safe_load(content.decode("utf-8"))
        found = {"sha256": hashlib.sha256(content).hexdigest()}
        documents[path.name] = found | {name: judge(name, data) for name in FUNCTIONS}
    recorded = {
        "recorded_with": {
            "commit": COMMIT,
            "python": platform.python_version(),
            "pyyaml": yaml.__version__,
            "sqlglot": version("sqlglot"),
        },
        "documents": documents,
    }
    json.dump(recorded, sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(Path(sys.argv[1]))
