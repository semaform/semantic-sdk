"""Asks for each claim of the rule table in docs/databricks.md directly."""

import json
import math
from dataclasses import dataclass
from pathlib import Path

import cases
from compare import FLOATING, RIGHT, WRONG

FILE = Path(__file__).resolve().parent / "probes.tsv"
# The values are read from a table, since Databricks can calculate with literals in another way.
COLUMNS = {
    "`we``ird`": "7",
    "i": "2",
    "null_int": "CAST(NULL AS INT)",
    "zero": "0",
    "highest_int": "2147483647",
    "lowest_int": "CAST('-2147483648' AS INT)",
    "d": "CAST('-2.55' AS DECIMAL(12, 2))",
    "null_decimal": "CAST(NULL AS DECIMAL(12, 2))",
    "zero_decimal": "CAST(0 AS DECIMAL(12, 2))",
    "most": f"CAST('{'9' * 38}' AS DECIMAL(38, 0))",
    "digits": "CAST('123456789012.345' AS DECIMAL(15, 3))",
    "f": "CAST(0.5 AS DOUBLE)",
    "null_double": "CAST(NULL AS DOUBLE)",
    "big": "CAST('1e300' AS DOUBLE)",
    "text": "'a-b'",
    "back": r"'a\\b'",
    "empty": "''",
    "null_text": "CAST(NULL AS STRING)",
    "day": "DATE'2018-11-04'",
    "null_date": "CAST(NULL AS DATE)",
    # São Paulo, one of the sessions, had no midnight on this day.
    "ntz": "TIMESTAMP_NTZ'2018-11-04 00:30:15.123456'",
    "ntz_before": "TIMESTAMP_NTZ'2018-11-03 23:30:00'",
    "null_ntz": "CAST(NULL AS TIMESTAMP_NTZ)",
}


@dataclass(frozen=True)
class Probe:
    id: str
    source: str
    sql: str
    type: str
    value: str | None

    @property
    def fails(self):
        return self.value is not None and self.value.startswith("!")


def read():
    found = []
    for rule, source, sql, type, value in cases.split(FILE.read_bytes().decode()):
        found.append(Probe(f"{rule}: {sql} from {source}", source, sql, type, cases.unescape(value)))
    return found


def rules():
    return {it.id.partition(":")[0] for it in read()}


def tables(prefix):
    """The statements that make each table, by its name."""
    one, numbers, texts = f"{prefix}_one", f"{prefix}_numbers", f"{prefix}_texts"
    columns = ", ".join(f"{value} AS {name}" for name, value in COLUMNS.items())
    counted = f"CAST(id AS DECIMAL(12, 2)) AS n, {COLUMNS['most']} AS most"
    return {
        one: [f"CREATE TABLE {one} AS SELECT {columns}"],
        numbers: [f"CREATE TABLE {numbers} AS SELECT {counted} FROM range(1, 101)"],
        # Both values end with a space. A table that is made from a query has only `STRING`.
        texts: [
            f"CREATE TABLE {texts} (code CHAR(5), name VARCHAR(5))",
            f"INSERT INTO {texts} VALUES ('ab ', 'ab ')",
        ],
    }


def ask(session, prefix, probes):
    """Asks for many at once, and for each on its own if one of them fails."""
    sources = {
        "one": f"{prefix}_one",
        "none": f"{prefix}_one WHERE i > 2",
        "numbers": f"{prefix}_numbers",
        "texts": f"{prefix}_texts",
    }
    together = {}
    for it in probes:
        # An aggregate and a column cannot stand in one query.
        if it.source in IN_VIEWS:
            yield ask_in_view(session, prefix, it)
            continue
        key = it.id if it.fails else (it.source, is_aggregate(it))
        together.setdefault(key, []).append(it)
    for group in together.values():
        yield from ask_group(session, sources, group)


# The table that the view of a probe is of.
IN_VIEWS = {"field": "one", "field-of-texts": "texts", "measure": "one"}


def view_of(prefix):
    return f"{prefix}_view"


def ask_in_view(session, prefix, probe):
    """Puts one after another in the same view, which the runner drops in the end."""
    view = view_of(prefix)
    asked = {"name": "asked", "expr": probe.sql.join(cases.guard())}
    dimensions, measures = [{"name": "probe_dimension", "expr": "1"}], [{"name": "m", "expr": "COUNT(*)"}]
    (measures if probe.source == "measure" else dimensions).append(asked)
    source = f"{prefix}_{IN_VIEWS[probe.source]}"
    body = {"version": "1.1", "source": source, "dimensions": dimensions, "measures": measures}
    made = session.run(f"CREATE OR REPLACE VIEW {view} WITH METRICS LANGUAGE YAML AS $$\n{json.dumps(body)}\n$$")
    if made.failed:
        return judge_failure(probe, made)
    if probe.fails:
        # That the view cannot be read would be another claim.
        return probe, WRONG, "the view was made"
    column = "MEASURE(asked)" if probe.source == "measure" else "asked"
    [judged] = ask_group(session, {"view": view}, [Probe(probe.id, "view", column, probe.type, probe.value)])
    return probe, *judged[1:]


def judge_failure(probe, answer):
    first = answer.message.split("\n")[0][:300]
    is_right = probe.fails and first.startswith(f"[{probe.value[1:]}")
    return probe, RIGHT if is_right else WRONG, first


def is_aggregate(probe):
    names = ("SUM(", "COUNT(", "MIN(", "MAX(", "AVG(", "MEDIAN(", "STDDEV_", "VAR_", "PERCENTILE_")
    return probe.sql.startswith(names)


def ask_group(session, sources, group):
    columns = ", ".join(f"{it.sql} AS c{index}" for index, it in enumerate(group))
    answer = session.run(f"SELECT {columns} FROM {sources[group[0].source]}")
    if answer.failed and len(group) > 1:
        for it in group:
            yield from ask_group(session, sources, [it])
    elif answer.failed:
        yield judge_failure(group[0], answer)
    elif len(answer.rows) != 1:
        yield from ((it, WRONG, f"{len(answer.rows)} rows") for it in group)
    else:
        for it, found, type in zip(group, answer.rows[0], answer.types, strict=True):
            is_right = not it.fails and type == it.type and agrees(it, found)
            yield it, RIGHT if is_right else WRONG, f"{found!r} {type}"


def agrees(probe, found):
    if probe.type != "DOUBLE" or None in (probe.value, found):
        return found == probe.value
    wanted, found = float(probe.value), float(found)
    if math.isnan(wanted) or math.isnan(found):
        return math.isnan(wanted) and math.isnan(found)
    return found == wanted or abs(found - wanted) <= FLOATING * abs(wanted)
