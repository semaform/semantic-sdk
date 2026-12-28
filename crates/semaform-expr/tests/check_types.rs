//! The types of scalar expressions, and what does not fit.

mod common;

use common::checking::*;
use semaform_expr::*;

#[track_caller]
fn all(cases: &[(&str, &str)]) {
    for (sql, expected) in cases {
        assert_eq!(field_facts(sql), *expected, "{sql}");
    }
}

#[test]
fn literals_have_types() {
    all(&[
        ("5", "Integer Proven NonNull"),
        ("5.0", "Decimal Proven NonNull"),
        ("5.", "Decimal Proven NonNull"),
        ("5e0", "Float Proven NonNull"),
        ("5.0E0", "Float Proven NonNull"),
        ("'a'", "String Proven NonNull"),
        ("TRUE", "Boolean Proven NonNull"),
        ("NULL", "Null Proven Nullable"),
        ("DATE '2026-01-01'", "Date Proven NonNull"),
        ("TIME '10:00:00'", "Time Proven NonNull"),
        (
            "TIMESTAMP '2026-01-01 00:00:00'",
            "Timestamp Proven NonNull",
        ),
        (
            "TIMESTAMP_NTZ '2026-01-01 00:00:00'",
            "DateTime Proven NonNull",
        ),
        ("CURRENT_DATE", "Date Proven NonNull"),
        ("CURRENT_TIME()", "Time Proven NonNull"),
        ("CURRENT_TIMESTAMP", "Timestamp Proven NonNull"),
        ("x", "Unknown Unestablished Unknown"),
    ]);
}

#[test]
fn operators_give_types() {
    for op in ["+", "-", "*", "%"] {
        for (left, right, expected) in [
            ("1", "2", "Integer Proven"),
            ("1.0", "2.0", "Decimal Proven"),
            ("1.0", "2", "Decimal Proven"),
            ("1", "2.0", "Decimal Proven"),
            ("1e0", "2e0", "Float Proven"),
            ("1e0", "2", "Numeric Proven"),
            ("1.0", "2e0", "Numeric Proven"),
            ("x", "2", "Numeric Proven"),
            ("x", "y", "Numeric Proven"),
            ("(x + 1)", "1", "Numeric Proven"),
        ] {
            let sql = format!("{left} {op} {right}");
            assert!(field_facts(&sql).starts_with(expected), "{sql}");
        }
    }
    all(&[
        ("1 / 2", "Numeric Proven NonNull"),
        ("1.0 / 2", "Numeric Proven NonNull"),
        ("1e0 / 2e0", "Float Proven NonNull"),
        ("1 / 0", "Numeric Proven Unknown"),
        ("1 / - 2", "Numeric Proven NonNull"),
        ("1 % - 0.0", "Decimal Proven Unknown"),
        ("1 / (1 + 1)", "Numeric Proven Unknown"),
        ("x / 2", "Numeric Proven Unknown"),
        ("NULL / 2", "Numeric Proven Nullable"),
        ("1 % 2", "Integer Proven NonNull"),
        ("1 % 2 / 0", "Numeric Proven Unknown"),
        ("- 1", "Integer Proven NonNull"),
        ("- 1.5", "Decimal Proven NonNull"),
        ("+ x", "Numeric Proven Unknown"),
        ("'a' || 'b'", "String Proven NonNull"),
        ("x || 1", "String Proven Unknown"),
        ("NOT TRUE", "Boolean Proven NonNull"),
        ("x AND TRUE", "Boolean Proven Unknown"),
        ("TRUE OR NULL", "Boolean Proven Nullable"),
        ("1 < 2", "Boolean Proven NonNull"),
        ("x = 2", "Boolean Proven Unknown"),
        ("x BETWEEN 1 AND 2", "Boolean Proven Unknown"),
        ("1 IN (1, 2)", "Boolean Proven NonNull"),
        ("1 IN (1, NULL)", "Boolean Proven Nullable"),
        ("'a' LIKE x", "Boolean Proven Unknown"),
        ("x IS NULL", "Boolean Proven NonNull"),
        ("x IS DISTINCT FROM NULL", "Boolean Proven NonNull"),
        ("CASE WHEN x THEN 1 ELSE 2 END", "Integer Proven NonNull"),
        ("CASE WHEN x THEN 1 END", "Integer Proven Nullable"),
        ("CASE WHEN x THEN 1 ELSE 2.0 END", "Numeric Proven NonNull"),
        (
            "CASE WHEN x THEN y ELSE 2 END",
            "Unknown Unestablished Unknown",
        ),
        (
            "CASE x WHEN 1 THEN DATE '2026-01-01' ELSE CURRENT_TIMESTAMP END",
            "Temporal Proven NonNull",
        ),
        (
            "CASE WHEN x THEN TIMESTAMP_NTZ '2026-01-01' ELSE CURRENT_TIMESTAMP END",
            "Timestamp Proven NonNull",
        ),
        ("CAST(x AS DATE)", "Date Proven Unknown"),
        // Some warehouses give null for what cannot be converted.
        ("CAST('1' AS INTEGER)", "Integer Proven Unknown"),
        ("CAST(1.5 AS DECIMAL(2, 1))", "Decimal Proven Unknown"),
        ("CAST(1 AS INTEGER)", "Integer Proven NonNull"),
        ("CAST(1 AS DOUBLE)", "Float Proven NonNull"),
        ("CAST(1 AS VARCHAR)", "String Proven NonNull"),
        ("TO_DATE('a')", "Date Proven Unknown"),
        ("TO_TIMESTAMP('a')", "Timestamp Proven Unknown"),
        ("1 = 'a'", "Boolean Proven Unknown"),
        ("1 IN (2, 'a')", "Boolean Proven Unknown"),
        ("'a' BETWEEN 1 AND 2", "Boolean Proven Unknown"),
        ("1 IS DISTINCT FROM 'a'", "Boolean Proven NonNull"),
        ("'a' = 'b'", "Boolean Proven NonNull"),
        ("TRY_CAST('1' AS INTEGER)", "Integer Proven Nullable"),
        ("EXTRACT(YEAR FROM x)", "Integer Proven Unknown"),
        ("POSITION('a' IN 'b')", "Integer Proven NonNull"),
    ]);
}

#[test]
fn null_literals() {
    all(&[
        ("COALESCE(NULL, 1)", "Integer Proven NonNull"),
        ("COALESCE(NULL, NULL)", "Null Proven Nullable"),
        ("CAST(NULL AS INTEGER)", "Integer Proven Nullable"),
        ("1 + NULL", "Numeric Proven Nullable"),
        ("- NULL", "Numeric Proven Nullable"),
        (
            "CASE WHEN x THEN NULL ELSE 1 END",
            "Integer Proven Nullable",
        ),
        ("NULL = NULL", "Boolean Proven Nullable"),
        ("NULL = 'a'", "Boolean Proven Nullable"),
        ("LOWER(NULL)", "String Proven Nullable"),
        ("NULLIF(NULL, 1)", "Null Proven Nullable"),
        ("NULL AND TRUE", "Boolean Proven Nullable"),
        ("NULL || 'a'", "String Proven Nullable"),
        ("YEAR(NULL)", "Integer Proven Nullable"),
        ("ROUND(1.5, NULL)", "Numeric Proven Nullable"),
    ]);
}

/// One value of each family, and an unknown one.
const VALUES: [(&str, &str); 6] = [
    ("number", "1"),
    ("string", "'a'"),
    ("boolean", "TRUE"),
    ("date", "CURRENT_DATE"),
    ("time", "CURRENT_TIME"),
    ("unknown", "x"),
];

/// Puts each value in the place of `{}` and gives the families that are no error, checking
/// that the others are EXP046 at the value.
#[track_caller]
fn accepted(sql: &str) -> String {
    let mut accepted = Vec::new();
    for (family, value) in VALUES {
        let sql = sql.replace("{}", value);
        match field_faults(&sql).as_slice() {
            [] => accepted.push(family),
            [fault] => assert_eq!(*fault, format!("EXP046 {value}"), "{sql}"),
            more => panic!("{sql}: {more:?}"),
        }
    }
    accepted.join(" ")
}

#[test]
fn families_must_fit() {
    for (sql, expected) in [
        ("{} + 2", "number unknown"),
        ("2 - {}", "number unknown"),
        ("2 * 3 / {}", "number unknown"),
        ("{} % 2", "number unknown"),
        ("- {}", "number unknown"),
        ("NOT {}", "boolean unknown"),
        ("{} AND y", "boolean unknown"),
        ("y OR z OR {}", "boolean unknown"),
        ("2 = {}", "number string unknown"),
        ("{} <> 'b'", "number string boolean date time unknown"),
        ("CURRENT_TIMESTAMP < {}", "string date unknown"),
        ("CURRENT_TIME >= {}", "string time unknown"),
        ("FALSE = {}", "string boolean unknown"),
        ("2 IS DISTINCT FROM {}", "number string unknown"),
        ("{} IS NOT NULL", "number string boolean date time unknown"),
        ("y BETWEEN 2 AND {}", "number string unknown"),
        ("y NOT IN ('b', 2, {})", "number string unknown"),
        ("{} LIKE 'a%'", "string unknown"),
        ("'a' ILIKE {}", "string unknown"),
        ("{} || 'b'", "number string boolean date time unknown"),
        ("CASE WHEN {} THEN 1 END", "boolean unknown"),
        ("CASE WHEN y THEN 1 WHEN z THEN {} END", "number unknown"),
        ("CASE WHEN y THEN 1 ELSE {} END", "number unknown"),
        ("EXTRACT(YEAR FROM {})", "date unknown"),
        ("EXTRACT(HOUR FROM {})", "date time unknown"),
        ("POSITION({} IN 'b')", "string unknown"),
        ("POSITION('b' IN {})", "string unknown"),
        (
            "CAST({} AS VARCHAR)",
            "number string boolean date time unknown",
        ),
        ("COALESCE(y, 1, {})", "number unknown"),
        ("IF({}, 1, 2)", "boolean unknown"),
        ("NVL2({}, 1, 2)", "number string boolean date time unknown"),
        ("NVL2(y, 1, {})", "number unknown"),
        ("NULLIF(1, {})", "number string unknown"),
        ("GREATEST('b', {}, y)", "string unknown"),
        (
            "CONCAT('b', {}, y)",
            "number string boolean date time unknown",
        ),
        ("DATEADD(day, 1, {})", "date unknown"),
        ("DATEADD(day, {}, y)", "number unknown"),
        ("DATEDIFF(hour, {}, y)", "date unknown"),
        ("DATE_PART('minute', {})", "date time unknown"),
        ("DATE_PART('week', {})", "date unknown"),
        ("DATE_TRUNC('hour', {})", "date unknown"),
        ("HOUR({})", "date time unknown"),
        ("TO_CHAR({}, 'HH24')", "date time unknown"),
        ("TO_DATE({})", "string unknown"),
        ("SUBSTRING({}, 1, 2)", "string unknown"),
        ("SUBSTRING('b', {}, 2)", "number unknown"),
        ("ROUND({}, 0)", "number unknown"),
    ] {
        assert_eq!(accepted(sql), expected, "{sql}");
    }
    // The value that does not fit is the later one.
    for (sql, expected) in [
        ("CASE 1 WHEN TRUE THEN 1 END", "EXP046 TRUE"),
        (
            "1 IN (2, TRUE, 3, CURRENT_DATE)",
            "EXP046 TRUE, EXP046 CURRENT_DATE",
        ),
        (
            "1 BETWEEN TRUE AND CURRENT_DATE",
            "EXP046 TRUE, EXP046 CURRENT_DATE",
        ),
        ("COALESCE(x, 1, 'a', 2, TRUE)", "EXP046 'a', EXP046 TRUE"),
        ("TRUE = 1", "EXP046 1"),
        ("'a' + 'b'", "EXP046 'a', EXP046 'b'"),
        ("1 + 2 || 'a' + 3", "EXP046 1 + 2 || 'a'"),
        ("(1 + 2) || 'a' + 3", "EXP046 (1 + 2) || 'a'"),
        (
            "1 || ((x) /* ) */ ) -- )\n + 3",
            "EXP046 1 || ((x) /* ) */ )",
        ),
    ] {
        assert_eq!(field_faults(sql).join(", "), expected, "{sql}");
    }
}

#[test]
fn hints_name_the_portable_way() {
    let hint = |sql: &str| {
        let problems = field_problems(sql);
        let [problem] = problems.as_slice() else {
            panic!("{sql}: {problems:?}");
        };
        problem.split_once(" -> ").map(|it| it.1.to_owned())
    };
    let has = |sql: &str, text: &str| {
        let hint = hint(sql).expect(sql);
        assert!(hint.contains(text), "{sql}: {hint}");
    };
    has("1 + 'a'", "CAST");
    has("ROUND('1', 0)", "CAST");
    has("CURRENT_DATE - 1", "DATEADD");
    has("CURRENT_DATE - 1", "DATEDIFF");
    has("YEAR('2026-01-01')", "DATE '");
    has("YEAR('2026-01-01')", "CAST");
    has("YEAR(x || 'a')", "CAST");
    assert_eq!(hint("NOT 1"), None);
    has("ROUND(a + b)", "`ROUND(a + b, 0)`");
    has("trunc((x))", "`trunc(x, 0)`");
    has("SUMM(x)", "`SUM`");
    has("lenght(x)", "`LENGTH`");
    has("FOO(x)", "nonportable_dialects");
    has("\"LOWER\"(x)", "quotes");
    has("\"FOO\"(x)", "nonportable_dialects");
}

#[test]
fn functions_give_types() {
    all(&[
        ("ABS(1)", "Integer Proven NonNull"),
        ("ABS(x)", "Numeric Proven Unknown"),
        ("FLOOR(1.5)", "Numeric Proven NonNull"),
        ("MOD(5, 2)", "Integer Proven NonNull"),
        ("MOD(5, 0)", "Integer Proven Unknown"),
        ("SQRT(4)", "Numeric Proven Unknown"),
        ("LN(NULL)", "Numeric Proven Nullable"),
        ("PI()", "Numeric Proven NonNull"),
        ("CONCAT('a', 'b')", "String Proven NonNull"),
        ("CONCAT('a', NULL)", "String Proven Unknown"),
        ("CONCAT('a', x, 'b')", "String Proven Unknown"),
        ("GREATEST(1, 2.0)", "Numeric Proven NonNull"),
        ("LEAST(1, NULL)", "Integer Proven Nullable"),
        ("IF(NULL, 1, 2)", "Integer Proven NonNull"),
        ("IFF(x, 1, NULL)", "Integer Proven Nullable"),
        ("IF(x, 1, y)", "Unknown Unestablished Unknown"),
        ("NVL2(x, 1, 2)", "Integer Proven NonNull"),
        ("COALESCE(x, 1)", "Unknown Unestablished NonNull"),
        ("IFNULL(NULL, NULL)", "Null Proven Nullable"),
        ("NVL(NULL, x)", "Unknown Unestablished Unknown"),
        ("NULLIF(1, 2)", "Integer Proven Nullable"),
        ("ZEROIFNULL(NULL)", "Numeric Proven NonNull"),
        ("ZEROIFNULL(1)", "Integer Proven NonNull"),
        ("ZEROIFNULL(1.5)", "Numeric Proven NonNull"),
        ("NULLIFZERO(1.5)", "Decimal Proven Nullable"),
        (
            "DATE_TRUNC('month', CURRENT_DATE)",
            "Temporal Proven NonNull",
        ),
        ("DATE_TRUNC('month', x)", "Temporal Proven Unknown"),
        (
            "DATE_TRUNC('month', CURRENT_TIMESTAMP)",
            "Timestamp Proven NonNull",
        ),
        ("DATEADD(day, 1, CURRENT_DATE)", "Temporal Proven NonNull"),
        (
            "DATEADD(day, 1, TIMESTAMP_NTZ '2026-01-01')",
            "DateTime Proven NonNull",
        ),
        (
            "DATEDIFF(day, CURRENT_DATE, CURRENT_DATE)",
            "Integer Proven NonNull",
        ),
        ("REGEXP_EXTRACT('a', 'b')", "String Proven Nullable"),
        ("STARTSWITH('a', 'b')", "Boolean Proven NonNull"),
    ]);
    assert_eq!(
        field_facts("POSITION('a', x)"),
        field_facts("POSITION('a' IN x)")
    );

    for (sql, expected) in [
        ("LOWER()", "EXP041 LOWER()"),
        ("LOWER(x, y)", "EXP041 LOWER(x, y)"),
        ("ROUND(x)", "EXP041 ROUND(x)"),
        ("ROUND(x, 1, 2)", "EXP041 ROUND(x, 1, 2)"),
        ("COALESCE(x)", "EXP041 COALESCE(x)"),
        ("IFNULL(x, y, z)", "EXP041 IFNULL(x, y, z)"),
        ("CONCAT(x)", "EXP041 CONCAT(x)"),
        ("TO_DATE(x, 'a', 'b')", "EXP041 TO_DATE(x, 'a', 'b')"),
        ("PI(1)", "EXP041 PI(1)"),
        ("SUBSTRING(x, 1)", "EXP041 SUBSTRING(x, 1)"),
        ("FOO(1 + 'a')", "EXP040 FOO, EXP046 'a'"),
        ("\"LOWER\"(x)", "EXP040 \"LOWER\""),
    ] {
        let found: Vec<_> = field_faults(sql)
            .iter()
            .map(|it| it.replace("\\\"", "\""))
            .collect();
        assert_eq!(found.join(", "), expected, "{sql}");
    }
}

#[test]
fn calls_name_their_function() {
    let function = |sql: &str| {
        let model = checked(&with_fields(&[("f", sql, "")]));
        let field = model.resolved().fields().next().expect("a field");
        facts_of(&model, Owner::Field(field)).function
    };
    assert_eq!(function("CEILING(x)"), Some(Function::Ceil));
    assert_eq!(function("POSITION('a' IN x)"), Some(Function::Position));
    assert_eq!(function("EXTRACT(DAY FROM x)"), Some(Function::DatePart));
    assert_eq!(function("x + 1"), None);
}

#[test]
fn declared_types() {
    let evidence = |sql: &str, datatype: &str| {
        let more = format!(", datatype: {datatype}");
        let model = checked(&with_fields(&[("f", sql, &more)]));
        let id = model.resolved().fields().next().expect("a field");
        let types = *model.field(id).expect("the field").types();
        let declared = types.declared.expect("a datatype");
        format!("{declared:?} {:?}", types.inferred)
    };
    // The same, more exact, and neither.
    assert_eq!(evidence("1", "Integer"), "Integer Integer");
    assert_eq!(evidence("x / 2", "Decimal"), "Decimal Numeric");
    assert_eq!(evidence("x", "Date"), "Date Unknown");
    assert_eq!(evidence("NULL", "Decimal"), "Decimal Null");
    assert_eq!(evidence("1.5", "Integer"), "Integer Decimal");
    assert_eq!(evidence("CURRENT_DATE", "DateTime"), "DateTime Date");
    assert_eq!(evidence("CURRENT_TIMESTAMP", "Date"), "Date Timestamp");
    assert_eq!(evidence("1", "Opaque"), "Opaque Integer");

    for (sql, datatype) in [
        ("x * 2", "Date"),
        ("x * 2", "String"),
        ("LOWER(x)", "Integer"),
        ("CURRENT_DATE", "Boolean"),
        ("CURRENT_DATE", "Time"),
        ("CURRENT_TIME", "DateTime"),
        ("x = 1", "Decimal"),
    ] {
        let more = format!(", datatype: {datatype}");
        let text = with_fields(&[("f", sql, &more)]);
        assert_eq!(faults(&text), [format!("EXP047 {sql}")], "{datatype}");
    }
    // One mistake gives one error.
    let text = with_fields(&[("f", "1 + 'a'", ", datatype: Date")]);
    assert_eq!(faults(&text), ["EXP046 'a'"]);
}

#[test]
fn date_parts() {
    let units = "year quarter month week day hour minute second";
    let extracted = format!("{units} dayofweek dayofyear millisecond");
    for part in extracted.split(' ') {
        let upper = part.to_uppercase();
        assert!(field_faults(&format!("EXTRACT({part} FROM x)")).is_empty());
        assert!(field_faults(&format!("EXTRACT({upper} FROM x)")).is_empty());
        assert!(field_faults(&format!("DATE_PART('{upper}', x)")).is_empty());
        let truncated = field_faults(&format!("DATE_TRUNC('{part}', x)"));
        let is_unit = units.split(' ').any(|it| it == part);
        assert_eq!(truncated.is_empty(), is_unit, "{part}");
        if is_unit {
            assert!(field_faults(&format!("DATEADD({part}, 1, x)")).is_empty());
            assert!(field_faults(&format!("DATEDIFF({part}, x, x)")).is_empty());
        }
    }
    for (sql, expected) in [
        ("EXTRACT(epoch FROM x)", "EXP029 epoch"),
        ("DATE_PART('epoch', x)", "EXP029 'epoch'"),
        ("DATE_PART(x, x)", "EXP029 x"),
        ("DATE_PART(NULL, x)", "EXP029 NULL"),
        ("DATE_PART('ye' || 'ar', x)", "EXP029 'ye' || 'ar'"),
        ("DATE_TRUNC('millisecond', x)", "EXP029 'millisecond'"),
        ("DATEADD('day', 1, x)", "EXP029 'day'"),
        ("DATEADD(1 + 1, 1, x)", "EXP029 1 + 1"),
        ("DATEDIFF(NULL, x, x)", "EXP029 NULL"),
    ] {
        assert_eq!(field_faults(sql), [expected], "{sql}");
    }
}

#[test]
fn cast_targets() {
    for (name, expected) in [
        ("VARCHAR", "String"),
        ("STRING", "String"),
        ("INTEGER", "Integer"),
        ("INT", "Integer"),
        ("BIGINT", "Integer"),
        ("DECIMAL", "Decimal"),
        ("NUMERIC", "Decimal"),
        ("decimal(10, 2)", "Decimal"),
        ("NUMERIC(10)", "Decimal"),
        ("FLOAT", "Float"),
        ("DOUBLE", "Float"),
        ("BOOLEAN", "Boolean"),
        ("DATE", "Date"),
        ("TIMESTAMP", "Timestamp"),
        ("TIMESTAMP_NTZ", "DateTime"),
        ("TIME", "Time"),
    ] {
        let expected = format!("{expected} Proven Unknown");
        assert_eq!(
            field_facts(&format!("CAST(x AS {name})")),
            expected,
            "{name}"
        );
    }
    for name in [
        "TEXT",
        "VARCHAR(10)",
        "FLOAT(3)",
        "TIMESTAMP_TZ",
        "NUMBER(10, 2)",
    ] {
        let sql = format!("TRY_CAST(x AS {name})");
        assert_eq!(field_faults(&sql), [format!("EXP049 {name}")]);
    }
    let quoted = field_faults("CAST(x AS \"DATE\")");
    assert_eq!(quoted, ["EXP049 \\\"DATE\\\""]);
}

#[test]
fn values_keep_their_rules() {
    for sql in [
        "ROUND(x, -2)",
        "ROUND(x, 2.0)",
        "ROUND(x, 1e0)",
        "ROUND(x, - - 1)",
        "LEFT(x, 0)",
        "LEFT(x, y)",
        "LEFT(x, 1 - 2)",
        "SUBSTRING(x, -1, 2)",
        "DATEADD(day, y / 2, x)",
        "LEFT(x, NULL)",
    ] {
        assert_eq!(field_faults(sql), [""; 0], "{sql}");
    }
    for (sql, expected) in [
        ("ROUND(x, 2.5)", "EXP048 2.5"),
        ("LEFT(x, -1)", "EXP048 -1"),
        ("LEFT(x, - (1))", "EXP048 - (1)"),
        ("SUBSTRING(x, 1, -1)", "EXP048 -1"),
        ("DATEADD(day, 1.5, x)", "EXP048 1.5"),
        ("SPLIT_PART(x, ',', 5e-1)", "EXP048 5e-1"),
    ] {
        assert_eq!(field_faults(sql), [expected], "{sql}");
    }
}

#[test]
fn chains_have_facts_at_each_step() {
    let steps = |sql: &str| {
        let model = checked(&with_fields(&[("f", sql, "")]));
        let owner = Owner::Field(model.resolved().fields().next().expect("a field"));
        let expr = root(&model, owner);
        let chain = model.expr_id(owner, expr).expect("the chain");
        let mut shown = Vec::new();
        for step in 0.. {
            let Some(id) = model.chain_step(chain, step) else {
                break;
            };
            let facts = model.facts(id).expect("facts of a step");
            shown.push(show_facts(facts));
            // Only the last step is a part of the tree.
            match model.expr(id) {
                Some(part) => assert_eq!((id, part.range()), (chain, expr.range())),
                None => assert_ne!(id, chain),
            }
            assert_eq!(model.chain_step(id, 0).is_some(), id == chain);
        }
        shown
    };
    assert_eq!(
        steps("1 * 2 / 3 * x"),
        [
            "Integer Proven NonNull",
            "Numeric Proven NonNull",
            "Numeric Proven Unknown",
        ]
    );
    assert_eq!(
        steps("1 + x || 'x'"),
        ["Numeric Proven Unknown", "String Proven Unknown"]
    );
    assert_eq!(steps("1 + 2"), ["Integer Proven NonNull"]);
    assert_eq!(steps("LOWER(x)"), [""; 0]);

    let model = checked(&with_fields(&[("f", "1 / 2 / 3", "")]));
    let owner = Owner::Field(model.resolved().fields().next().expect("a field"));
    let chain = model.expr_id(owner, root(&model, owner)).expect("an id");
    assert!(
        [2, usize::MAX]
            .iter()
            .all(|it| model.chain_step(chain, *it).is_none())
    );
}

#[test]
fn stages_follow_what_is_read() {
    let stage = |sql: &str| {
        let model = checked(&with_fields(&[("f", sql, "")]));
        let id = model.resolved().fields().next().expect("a field");
        model
            .field(id)
            .expect("the field")
            .stage()
            .expect("a stage")
    };
    assert_eq!(stage("1 + 2"), Stage::Constant);
    assert_eq!(stage("CURRENT_DATE"), Stage::Constant);
    assert_eq!(stage("x"), Stage::Row);
    assert_eq!(stage("LOWER(CASE WHEN x THEN 'a' END) || 'b'"), Stage::Row);
    assert_eq!(stage("DATEADD(day, 1, CURRENT_DATE)"), Stage::Constant);
}

#[test]
fn one_mistake_gives_one_error() {
    for (sql, expected) in [
        ("LOWER(1 + 'a') = 5", "EXP046 'a'"),
        ("NOT (1 + 'a')", "EXP046 'a'"),
        ("ROUND(FOO(x), 0) + 1", "EXP040 FOO"),
        ("COALESCE(TRUE + 1, 'a', 'b')", "EXP046 TRUE"),
        ("CASE WHEN x THEN 1 ELSE 'a' END || 2", "EXP046 'a'"),
        ("CAST(x AS nope) + 1", "EXP049 nope"),
        ("LEFT(x, 1, 2) + 1", "EXP041 LEFT(x, 1, 2)"),
        ("COALESCE(ROUND(1, 0.5), TRUE, FALSE)", "EXP048 0.5"),
        // The last step is a string whatever the first gives.
        (
            "ABS(TRUE + 1 || 'x')",
            "EXP046 TRUE, EXP046 TRUE + 1 || 'x'",
        ),
        (
            "ABS((TRUE + 1) || 'x')",
            "EXP046 (TRUE + 1) || 'x', EXP046 TRUE",
        ),
        ("LOWER(TRUE + 1)", "EXP046 TRUE"),
        ("LOWER(TRUE + 1 + 2)", "EXP046 TRUE, EXP046 TRUE + 1 + 2"),
        (
            "LOWER((TRUE + 1) + 2)",
            "EXP046 (TRUE + 1) + 2, EXP046 TRUE",
        ),
        ("LOWER(DATE_PART('epoch', x))", "EXP029 'epoch'"),
        ("LOWER(EXTRACT(epoch FROM x))", "EXP029 epoch"),
        ("CASE WHEN 1 THEN 2 END || 'a' LIKE 'b'", "EXP046 1"),
        ("LOWER(CASE WHEN 1 THEN 2 END)", "EXP046 1"),
    ] {
        assert_eq!(field_faults(sql).join(", "), expected, "{sql}");
    }
}

#[test]
fn ids_belong_to_one_expression() {
    let text = with_fields(&[("f", "x + 1", ""), ("g", "x + 1", "")]);
    let (model, other) = (checked(&text), checked(&text));
    let owners = |model: &CheckedModel| -> Vec<Owner> {
        model.resolved().fields().map(Owner::Field).collect()
    };
    let (own, foreign) = (owners(&model), owners(&other));
    let part = root(&model, own[0]);
    let id = model.expr_id(own[0], part).expect("an id");
    assert_eq!(id.owner(), own[0]);
    assert!(model.clone().facts(id).is_some());
    assert!(model.expr_id(own[1], part).is_none());
    assert!(model.expr_id(foreign[0], part).is_none());
    assert!(model.expr_id(own[0], root(&other, foreign[0])).is_none());
    assert!(other.facts(id).is_none() && other.expr(id).is_none());
    assert!(other.chain_step(id, 0).is_none());
    let Owner::Field(field) = own[0] else {
        panic!("a field");
    };
    assert!(other.field(field).is_none());
}

#[test]
fn units_have_no_facts() {
    let model = checked(&with_fields(&[("f", "DATEADD(day, 1, x)", "")]));
    let owner = Owner::Field(model.resolved().fields().next().expect("a field"));
    let parts = common::children(root(&model, owner));
    let has_id: Vec<_> = parts
        .iter()
        .map(|part| model.expr_id(owner, part).is_some())
        .collect();
    assert_eq!(has_id, [false, true, true]);
}

#[test]
fn dialect_only_fields_are_not_checked() {
    let text = "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: t\n    source: s.t\n    \
                fields:\n      - {name: f, datatype: Date, expression: {nonportable_dialects: \
                [{dialect: SNOWFLAKE, expression: 'FOO(1 + '}]}}\n";
    let model = checked(text);
    let id = model.resolved().fields().next().expect("a field");
    let field = model.field(id).expect("the field");
    assert_eq!(field.types().inferred, ValueType::Unknown);
    assert_eq!(field.stage(), None);
}
