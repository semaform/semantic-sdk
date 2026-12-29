//! That the evaluator of the tests reads SQL as its documentation says.

mod common;

use std::collections::HashMap;

use common::evaluate::*;

fn flag(it: bool) -> Columns {
    HashMap::from([("FLAG".to_owned(), Cell::Boolean(Some(it)))])
}

#[test]
fn a_count_looks_at_else() {
    let rows = [flag(true), flag(false)];
    for (sql, count) in [
        (r#"COUNT(CASE WHEN "FLAG" THEN 1 END)"#, "1"),
        (r#"COUNT(CASE WHEN "FLAG" THEN 1 ELSE 0 END)"#, "2"),
    ] {
        let found = evaluate_rows(sql, &rows[0], &rows, Products::Rounded);
        let Evaluation::Value(Cell::Number { value, .. }) = found else {
            panic!("{found:?}");
        };
        assert_eq!(value, Some(read(count)), "{sql}");
    }
}

#[test]
fn there_is_no_logarithm_of_base_one() {
    let sql =
        "LOG(CAST(CAST('1' AS NUMBER(1, 0)) AS DOUBLE), CAST(CAST('2' AS NUMBER(1, 0)) AS DOUBLE))";
    let found = evaluate(sql, &flag(true), Products::Rounded);
    assert_eq!(found, Evaluation::Fails(Failure::NoLogarithm));
}

#[test]
fn a_number_without_a_type_is_only_counted() {
    for sql in [
        "1 * 1",
        "SUM(1)",
        "1 = 1",
        "ABS(1)",
        "-1",
        "COALESCE(1, 2) + 1e3",
    ] {
        let found = evaluate_rows(sql, &flag(true), &[flag(true)], Products::Rounded);
        assert!(
            matches!(found, Evaluation::Unsupported(_)),
            "{sql}: {found:?}"
        );
    }
}

#[test]
fn numbers_without_a_type_are_not_compared_or_added() {
    let rows = [flag(true), flag(false)];
    for sql in [
        r#"COUNT(DISTINCT CASE WHEN "FLAG" THEN 1 ELSE 0 END)"#,
        r#"SUM(CASE WHEN "FLAG" THEN CAST('1' AS NUMBER(1, 0)) ELSE 0 END)"#,
        r#"MAX(CASE WHEN "FLAG" THEN CAST('1' AS NUMBER(1, 0)) ELSE 0 END)"#,
        "MAX(LEFT('abc', 1))",
    ] {
        let found = evaluate_rows(sql, &rows[0], &rows, Products::Rounded);
        assert!(
            matches!(found, Evaluation::Unsupported(_)),
            "{sql}: {found:?}"
        );
    }
}
