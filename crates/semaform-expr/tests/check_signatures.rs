//! Sends every row of `signatures.tsv` through `check`.

mod common;

use common::checking::*;
use common::signatures::{Parameter, Row, rows};

/// A value that the parameter takes, and that is never null.
fn value(parameter: &Parameter) -> &'static str {
    match (parameter.need, parameter.rule) {
        ("number", Some("fraction")) => "0.5",
        ("number" | "any" | "same" | "like", _) => "1",
        ("string" | "text", _) => "'a'",
        ("boolean", _) => "TRUE",
        ("date" | "datetime" | "date/part", _) => "CURRENT_DATE",
        ("unit", _) => "day",
        ("part/EXTRACT" | "part/DATE_TRUNC", _) => "'year'",
        other => panic!("a value for {other:?}"),
    }
}

/// The arguments of a call with this many.
fn arguments(row: &Row, count: usize) -> Vec<&'static str> {
    let listed = row.parameters.iter().map(value);
    let last = row.parameters.last().map_or("1", value);
    listed.chain(std::iter::repeat(last)).take(count).collect()
}

fn call(row: &Row, arguments: &[&str]) -> String {
    format!("{}({})", row.name, arguments.join(", "))
}

fn scalar_rows() -> impl Iterator<Item = Row> {
    rows().into_iter().filter(Row::is_scalar)
}

#[test]
fn each_function_takes_the_right_number_of_arguments() {
    for row in scalar_rows() {
        let (least, most) = (row.least(), row.most());
        for count in least..=most + usize::from(row.repeats()) * 2 {
            let sql = call(&row, &arguments(&row, count));
            assert_eq!(field_faults(&sql), [""; 0], "{sql}");
        }
        // Another row can have the next number, with another level.
        let has_another = rows().iter().filter(|it| it.name == row.name).count() > 1;
        let mut wrong: Vec<_> = least.checked_sub(1).into_iter().collect();
        if !row.repeats() && !has_another {
            wrong.push(most + 1);
        }
        for count in wrong {
            let sql = call(&row, &arguments(&row, count));
            if has_another && count == 1 {
                continue;
            }
            assert_eq!(field_faults(&sql), [format!("EXP041 {sql}")]);
        }
    }
}

#[test]
fn each_parameter_takes_the_right_families() {
    let values = [
        ("number", "1"),
        ("string", "'a'"),
        ("boolean", "TRUE"),
        ("date", "CURRENT_TIMESTAMP"),
        ("time", "CURRENT_TIME"),
    ];
    let mut tried = 0;
    for row in scalar_rows() {
        let given = arguments(&row, row.most());
        for (at, parameter) in row.parameters.iter().enumerate().take(row.most()) {
            let is_first_of_group = !row.parameters[..at]
                .iter()
                .any(|it| it.need == parameter.need);
            for (family, value) in values {
                let accepted = match parameter.need {
                    "any" | "text" => true,
                    // The first value sets what the others have to be.
                    "same" | "like" if is_first_of_group => continue,
                    "same" => family == "number",
                    "like" => matches!(family, "number" | "string"),
                    // 'year' was given.
                    "date" | "date/part" => family == "date",
                    "datetime" => matches!(family, "date" | "time"),
                    "unit" | "part/EXTRACT" | "part/DATE_TRUNC" => false,
                    need => family == need,
                };
                let mut given = given.clone();
                given[at] = value;
                let sql = call(&row, &given);
                let expected = match parameter.need {
                    _ if accepted => String::new(),
                    "unit" | "part/EXTRACT" | "part/DATE_TRUNC" => format!("EXP029 {value}"),
                    _ => format!("EXP046 {value}"),
                };
                assert_eq!(field_faults(&sql).join(", "), expected, "{sql}");
                tried += 1;
            }
        }
    }
    assert!(tried > 500, "{tried}");
}

#[test]
fn each_value_keeps_its_rule() {
    for row in scalar_rows() {
        let given = arguments(&row, row.most());
        for (at, parameter) in row.parameters.iter().enumerate() {
            let cases: &[(&str, bool)] = match parameter.rule {
                None => continue,
                Some("whole") => &[("- 1", true), ("0", true), ("1.0", true), ("1.5", false)],
                Some("whole>=0") => &[("- 1", false), ("0", true), ("0.5", false)],
                Some(other) => panic!("a rule {other}"),
            };
            for (value, holds) in cases {
                let mut given = given.clone();
                given[at] = value;
                let sql = call(&row, &given);
                let expected = if *holds {
                    String::new()
                } else {
                    format!("EXP048 {value}")
                };
                assert_eq!(field_faults(&sql).join(", "), expected, "{sql}");
            }
        }
    }
}

#[test]
fn each_result_has_the_right_type() {
    for row in scalar_rows() {
        let sql = call(&row, &arguments(&row, row.least()));
        let value_type = match row.result {
            // Every such argument here is `1` or a date.
            "#1" | "hold" | "hold+Integer" | "remainder" => "Integer",
            "moved#2" | "moved#3" => "Temporal",
            exact => exact,
        };
        let nullability = match row.nulls {
            "never" | "inputs" | "concat" | "choice" | "first" | "remainder" => "NonNull",
            "maybe" => "Unknown",
            "always" => "Nullable",
            other => panic!("a rule {other}"),
        };
        let expected = format!("{value_type} Proven {nullability}");
        assert_eq!(field_facts(&sql), expected, "{sql}");
    }
}

#[test]
fn each_result_follows_the_nulls_of_its_arguments() {
    for row in scalar_rows().filter(|row| row.least() > 0) {
        for (null, name) in [("NULL", "Nullable"), ("x", "Unknown")] {
            for (at, parameter) in row.parameters.iter().enumerate().take(row.least()) {
                if parameter.need == "unit" || parameter.need.starts_with("part/") {
                    continue;
                }
                let mut given = arguments(&row, row.least());
                given[at] = null;
                let sql = call(&row, &given);
                let expected = match row.nulls {
                    "never" => "NonNull",
                    "always" => "Nullable",
                    "concat" => "Unknown",
                    // The other argument is never null.
                    "first" => "NonNull",
                    // The first argument only chooses.
                    "choice" if at == 0 => "NonNull",
                    "remainder" if at == 1 && null == "x" => "Unknown",
                    _ => name,
                };
                let facts = field_facts(&sql);
                assert!(facts.ends_with(&format!(" {expected}")), "{sql}: {facts}");
            }
        }
    }
}
