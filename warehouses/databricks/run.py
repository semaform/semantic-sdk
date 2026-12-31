"""Runs the cases of semaform-dialect in a Databricks workspace. See README.md."""

import argparse
import sys
import time
import uuid
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import cases
import compare
import views
from cases import Outcome
from compare import NOTED, RIGHT, WRONG
from workspace import Session, Trouble, Workspace, name

NO_ANSI = "no-ansi"


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--schema", required=True, help="CATALOG.SCHEMA, where the objects are made")
    parser.add_argument("--profile", default="semaform", help="a profile of ~/.databrickscfg")
    chosen = parser.add_mutually_exclusive_group(required=True)
    chosen.add_argument("--case", action="append", metavar="ID", help="can be repeated")
    chosen.add_argument("--all", action="store_true", help="every case that has SQL")
    parser.add_argument("--session", action="append", metavar="NAME", help="can be repeated")
    parser.add_argument("--guard", action="store_true", help="guard each case against a reader without ANSI mode")
    parser.add_argument("--report", type=Path, metavar="FILE", help="writes every result as TSV")
    return parser.parse_args()


def pick(found, wanted, what):
    unknown = [it for it in wanted or [] if it not in found]
    if unknown:
        raise Trouble(f"no {what}: {', '.join(unknown)}")
    return {key: it for key, it in found.items() if not wanted or key in wanted}


def ask(session, view, case, outcomes):
    """Judges the outcomes of one set. If a row fails, each is asked for on its own."""
    rows = [it.row for it in outcomes]
    answer = session.run(views.query(view, case, outcomes[0].set, rows))
    if answer.failed and len(outcomes) > 1:
        return [it for outcome in outcomes for it in ask(session, view, case, [outcome])]
    if answer.failed:
        return [(outcomes[0], *compare.failed(case, outcomes[0].value, answer))]
    if case.kind != "field":
        found = {None: row[0] for row in answer.rows}
    else:
        found = dict(answer.rows)
    if len(answer.rows) != len(outcomes) or set(found) != set(rows):
        return [(it, WRONG, f"rows {answer.rows}") for it in outcomes]
    type = answer.types[-1]
    return [(it, *compare.value(case, it.value, found[it.row], type)) for it in outcomes]


def ask_without_ansi(session, view, case, outcomes):
    """With the guard, a reader without ANSI mode gets its error, and never a value."""
    answer = session.run(views.query(view, case, outcomes[0].set, [it.row for it in outcomes]))
    is_right = answer.failed and views.GUARD in answer.message
    found = answer.message.split("\n")[0][:300] if answer.failed else f"rows {answer.rows}"
    return [(Outcome(outcomes[0].set, None, "the error of the guard"), RIGHT if is_right else WRONG, found)]


def by_set(outcomes):
    sets = {}
    for it in outcomes:
        if it.set != cases.NOT_LOADED:
            sets.setdefault(it.set, []).append(it)
    return sets.values()


def run(options, workspace, note):
    chosen = pick(cases.written(), options.case, "case with SQL")
    # The dialect needs ANSI mode, whatever the default of the warehouse is.
    settings = {key: [("ANSI_MODE", "TRUE"), *it] for key, it in cases.sessions().items()}
    if options.guard:
        settings[NO_ANSI] = [("ANSI_MODE", "FALSE")]
    settings = pick(settings, options.session, "session")
    expected, columns = cases.outcomes(), cases.columns()
    # Nobody else has these names, so what is dropped at the end was made here.
    prefix = f"{'.'.join(name(it) for it in options.schema.split('.'))}.run_{uuid.uuid4().hex[:12]}"
    table, made, open_sessions = f"{prefix}_orders", [], {}
    try:
        maker = open_sessions[None] = Session(workspace, [("ANSI_MODE", "TRUE")])
        version = maker.do("SELECT current_version().dbsql_version")[0][0]
        print(f"Databricks SQL {version}, {len(chosen)} cases, sessions: {', '.join(settings)}", flush=True)
        made.append(("TABLE", table))
        maker.do(views.create_table(table, columns))
        maker.do(views.insert(table, columns, cases.rows()))
        for key, parameters in settings.items():
            open_sessions[key] = Session(workspace, parameters)
        for index, case in enumerate(chosen.values()):
            view = f"{prefix}_{index}"
            made.append(("VIEW", view))
            answer = maker.run(views.create_view(view, table, columns, case, options.guard))
            if answer.failed:
                made.pop()
                note(case, "-", None, WRONG, f"no view: {answer.message.splitlines()[0][:300]}")
                continue
            for key in settings:
                asks = ask_without_ansi if key == NO_ANSI else ask
                for outcomes in by_set(expected.get(case.id, [])):
                    for judged in asks(open_sessions[key], view, case, outcomes):
                        note(case, key, *judged)
            maker.do(f"DROP VIEW {view}")
            made.pop()
    finally:
        clean(open_sessions, made)


def clean(sessions, made):
    """Goes on after a failure, and says what is left."""
    maker = sessions.get(None)
    for kind, it in reversed(made):
        try:
            maker.do(f"DROP {kind} IF EXISTS {it}")
        except (Trouble, AttributeError) as error:
            print(f"left behind: {kind} {it}: {error}", file=sys.stderr)
    for session in sessions.values():
        try:
            session.close()
        except Trouble as error:
            print(f"a session stays open until it times out: {error}", file=sys.stderr)


def main():
    options = arguments()
    if len(options.schema.split(".")) != 2:
        raise Trouble("--schema has to be CATALOG.SCHEMA")
    lines, counts, ran, start = [], Counter(), set(), time.monotonic()

    def note(case, session, outcome, verdict, found):
        place = (outcome.set, outcome.row or "-") if outcome else ("-", "-")
        # A null and the text for it have to look different in the report.
        value = repr(outcome.value) if outcome else "-"
        counts[verdict] += 1
        ran.add(case.id)
        lines.append((verdict, case.id, session, *place, value, found))
        if verdict != RIGHT:
            print("\t".join(lines[-1]), flush=True)

    try:
        run(options, Workspace(options.profile), note)
    finally:
        if options.report:
            head = "# verdict\tcase\tsession\tset\trow\texpected\tfound\n"
            shown = ("\t".join(it.replace("\t", " ") for it in line) + "\n" for line in lines)
            options.report.write_text(head + "".join(shown))
        seconds = time.monotonic() - start
        print(
            f"{counts[RIGHT]} right, {counts[WRONG]} wrong, {counts[NOTED]} noted and not judged, "
            f"in {len(ran)} cases and {seconds:.0f} seconds"
        )
    if options.case:
        silent = [it for it in options.case if it not in ran]
    else:
        silent = [it for it in cases.written() if it not in ran]
    if silent:
        print(f"no result was compared for: {', '.join(silent)}")
    return 1 if counts[WRONG] or not counts else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Trouble as error:
        print(f"stopped: {error}", file=sys.stderr)
        sys.exit(2)
