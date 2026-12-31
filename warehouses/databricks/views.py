"""The table with the rows, and a Metric View for each case."""

import json

from workspace import name, text

TYPES = {
    "float": "DOUBLE",
    "float4": "FLOAT",
    "text": "STRING",
    # The type is in Beta, and every case with it is refused.
    "time": "STRING",
    "timestamp": "TIMESTAMP_NTZ",
    "timestamp offset": "TIMESTAMP",
    "timestamp local": "TIMESTAMP",
    "other": "VARIANT",
}
ADDED = "added"
# With ANSI mode, text next to a number is read as a number. Without it, both become DOUBLE. No
# mode fails here. Only `source` and `filter` keep the mode in which a view was made, so the
# question has to stand in each expression.
IS_ANSI = "TYPEOF(1 + '1') = 'bigint'"
GUARD = "this view can only be read with ANSI_MODE = true"


def guarded(sql):
    return f"CASE WHEN {IS_ANSI} THEN {sql} ELSE RAISE_ERROR({text(GUARD)}) END"


def type_of(word):
    return TYPES.get(word, word.upper())


def value(cell, word):
    if cell is None:
        return "NULL"
    if word == "other":
        return f"PARSE_JSON({text(cell)})"
    return f"CAST({text(cell)} AS {type_of(word)})"


def create_table(table, columns):
    described = [f"{name(column)} {type_of(word)}" for column, word in columns]
    return f"CREATE TABLE {table} (case_set STRING, case_row STRING, {', '.join(described)})"


def insert(table, columns, rows):
    lines = []
    for set, row, cells in rows:
        values = [value(cell, word) for cell, (_, word) in zip(cells, columns, strict=True)]
        lines.append(f"SELECT {text(set)}, {text(row)}, {', '.join(values)}")
    return f"INSERT INTO {table} {' UNION ALL '.join(lines)}"


def create_view(view, table, columns, case, guard=False):
    """A field stands beside the columns of the source, and a metric beside other metrics."""
    sql = guarded(case.sql) if guard else case.sql
    dimensions = [{"name": "f_case_set", "expr": "case_set"}, {"name": "f_case_row", "expr": "case_row"}]
    # A view needs a measure, whatever the case is.
    measures = [{"name": "m_order_count", "expr": "COUNT(*)"}]
    if case.kind == "field":
        dimensions.append({"name": ADDED, "expr": sql})
    else:
        # Only what is used: one column that no dimension can have would refuse every view.
        fields = [(f"f_{it.lower()}", name(it)) for it, _ in columns]
        dimensions += [
            {"name": field, "expr": column}
            for field, column in fields
            if field == "f_amount" or name(field) in sql
        ]
        measures.append({"name": "m_revenue", "expr": "SUM(`f_amount`)"})
        measures.append({"name": ADDED, "expr": sql})
    body = {"version": "1.1", "source": table, "dimensions": dimensions, "measures": measures}
    # JSON is YAML too, and needs no rules of its own for quotes. `$$` would end the view.
    body = json.dumps(body, ensure_ascii=False).replace("$$", r"\u0024\u0024")
    return f"CREATE VIEW {view} WITH METRICS LANGUAGE YAML AS $$\n{body}\n$$"


def query(view, case, set, rows):
    of_set = f"FROM {view} WHERE f_case_set = {text(set)}"
    if case.kind != "field":
        return f"SELECT MEASURE({ADDED}) {of_set}"
    rows = ", ".join(text(it) for it in rows)
    return f"SELECT f_case_row, {ADDED} {of_set} AND f_case_row IN ({rows})"
