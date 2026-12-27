#!/usr/bin/env python3
"""Records reference behavior that the Rust tests compare against.

    record_upstream.py scalars > tests/fixtures/yaml11_scalars.tsv
    record_upstream.py verdicts OSSIE_CHECKOUT > tests/cases/upstream.json

The first needs PyYAML. The second also needs what the upstream validator needs, and
a checkout of the pinned commit. CI does not run this; it uses the recorded files.
"""

import hashlib
import json
import platform
import subprocess
import sys
import unicodedata
from importlib.metadata import version
from pathlib import Path

import yaml

SCALARS = """
010 0o17 0b11 1_000 1:30 1e3 0x1F -0 -0.0 1e400 .inf .nan
y n yes NO on Off TRUE false null ~ Null = << 1.5e3 1.0e+3 1.0e+400 .5 +.5 5.
-0x1F 0b_ 0x_ 0888 007 08 12e03 1:30.5 -.INF .NaN +.nan +1 10 1.5 5e 1__0 1:60
2024-01-01 2024-1-1 2024-02-30 2024-01-01T00:00:00Z 24:00:00 orders x-y 0.1.1
0.3.0.dev0 -1_0:2 0x1f_ +0b01 1.e+3 nUll yEs - -- .
""".split() + ["2024-1-1 1:02:03 +01:00", ""]


def scalars() -> None:
    print(f"# Python {platform.python_version()}, PyYAML {yaml.__version__}")
    loader = yaml.SafeLoader("")
    for text in SCALARS:
        tag = loader.resolve(yaml.ScalarNode, text, (True, False))
        print(f"{text}\t{tag.rsplit(':', 1)[1]}")


COMMIT = "f04ba81e3ba6ada74d7f19208af8709bedb10252"
CASES = Path(__file__).resolve().parent.parent / "cases"
STAGES = {
    "syntax": ["_load_document"],
    "schema": ["validate_schema"],
    "values": ["validate_extension_data", "validate_ai_context_data"],
    "structure": [
        "validate_unique_names",
        "validate_key_declarations",
        "validate_references",
        "validate_relationship_column_arity",
    ],
}


def is_case(path: Path) -> bool:
    if path.name == "upstream.json" or path.name.endswith(".expect.json"):
        return False
    return path.suffix in (".yaml", ".json")


def verdicts(checkout: Path) -> None:
    git = ["git", "-C", str(checkout)]
    head = subprocess.run([*git, "rev-parse", "HEAD"], check=True, capture_output=True, text=True)
    changes = subprocess.run([*git, "status", "--porcelain", "-uno"], check=True, capture_output=True, text=True)
    if head.stdout.strip() != COMMIT or changes.stdout:
        sys.exit(f"{checkout} is not a clean checkout of {COMMIT}")
    sys.path[:0] = [str(checkout / "validation"), str(checkout / "python" / "src")]
    import validate

    schema = json.loads((checkout / "core-spec" / "ossie-schema.json").read_text(encoding="utf-8"))

    def judge(path: Path) -> dict[str, str]:
        found = {"sha256": hashlib.sha256(path.read_bytes()).hexdigest(), **dict.fromkeys(STAGES, "not_run")}
        data = None
        for stage, names in STAGES.items():
            functions = [getattr(validate, name) for name in names]
            if stage == "syntax":
                try:
                    data = functions[0](path.read_bytes().decode("utf-8"), path)
                    problems = []
                except (yaml.YAMLError, ValueError) as error:
                    problems = [error]
            elif stage == "schema":
                problems = functions[0](data, schema)
            else:
                problems = [problem for function in functions for problem in function(data)]
            problems = [p for p in problems if not isinstance(p, validate.ValidationWarning)]
            found[stage] = "invalid" if problems else "valid"
            if problems:
                break
        return found

    cases = sorted(p for p in CASES.iterdir() if is_case(p))
    recorded = {
        "recorded_with": {
            "commit": COMMIT,
            "python": platform.python_version(),
            "pyyaml": yaml.__version__,
            "jsonschema": version("jsonschema"),
            "unicode": unicodedata.unidata_version,
            "max_integer_digits": sys.get_int_max_str_digits(),
            "functions": STAGES,
        },
        "cases": {path.name: judge(path) for path in cases},
    }
    json.dump(recorded, sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["scalars"]:
            scalars()
        case ["verdicts", checkout]:
            verdicts(Path(checkout))
        case _:
            sys.exit(__doc__)
