"""Asks one revision of Ossie's validator about expressions. `judges.py` starts it.

    ask_expressions.py REVISION

It reads and writes the lines that `ossie/judge/src/main.rs` describes. It ends with 3, and
says why, if this revision cannot be asked.
"""

import inspect
import json
import sys


def cannot(why: str) -> None:
    print(why, file=sys.stderr)
    sys.exit(3)


revision = sys.argv[1]
answers = sys.stdout
# So that nothing else that is printed gets between the answers.
sys.stdout = sys.stderr
sys.path[:0] = [f"{revision}/validation", f"{revision}/python/src"]
try:
    import validate
except Exception as error:
    cannot(f"Ossie's validator cannot be loaded: {type(error).__name__}: {error}")

if getattr(validate, "SQLGLOT_TOO_OLD", False) or not getattr(validate, "SQLGLOT_AVAILABLE", True):
    cannot("Ossie's validator needs a newer sqlglot. Record again with it first, see docs/ossie.md")
NAME = "validate_sql_expression"
function = getattr(validate, NAME, None)
if function is None:
    cannot(f"Ossie's validator has no {NAME} any more")
try:
    inspect.signature(function).bind("x", "OSSIE_SQL_2026", "expression")
except TypeError as error:
    cannot(f"Ossie's {NAME} is called in another way now: {error}")
Warned = getattr(validate, "ValidationWarning", ())

for line in sys.stdin:
    request = json.loads(line)
    try:
        found = function(request["text"], "OSSIE_SQL_2026", "expression")
    except Exception as error:
        verdict, message = "not judged", f"{type(error).__name__}: {error}"
    else:
        is_refused = found is not None and not isinstance(found, Warned)
        verdict, message = ("refused", str(found)) if is_refused else ("accepted", "")
    print(json.dumps({"id": request["id"], "verdict": verdict, "message": message}), file=answers, flush=True)
