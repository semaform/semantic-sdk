//! That the files with cases are complete, and fit together.

mod common;

use std::collections::{BTreeSet, HashMap, HashSet};

use common::cases::{Outcome, Warehouse, Word, cases, expected_of, results, rows};
use common::evaluate::{power, read, round};
use num_traits::Signed;
use semaform_dialect::snowflake::Type;

fn by_case() -> HashMap<&'static str, Vec<Outcome>> {
    let mut found: HashMap<_, Vec<_>> = HashMap::new();
    for outcome in results() {
        found.entry(outcome.id).or_default().push(outcome);
    }
    found
}

#[test]
fn each_written_case_has_results() {
    let found = by_case();
    let missing: Vec<_> = Warehouse::ALL
        .into_iter()
        .flat_map(expected_of)
        .filter(|(id, it)| it.is_written() && !found.contains_key(id))
        .map(|(id, _)| id)
        .collect();
    assert!(missing.is_empty(), "{}: {missing:?}", missing.len());
}

#[test]
fn each_result_is_for_a_written_case() {
    let written: HashSet<_> = Warehouse::ALL
        .into_iter()
        .flat_map(expected_of)
        .filter(|(_, it)| it.is_written())
        .map(|(id, _)| id)
        .collect();
    let unused: BTreeSet<_> = results()
        .iter()
        .map(|it| it.id)
        .filter(|it| !written.contains(it))
        .collect();
    assert!(unused.is_empty(), "{unused:?}");
}

#[test]
fn metrics_have_results_for_the_rows_that_matter() {
    let found = by_case();
    let written: HashSet<_> = Warehouse::ALL
        .into_iter()
        .flat_map(expected_of)
        .filter(|(_, it)| it.is_written())
        .map(|(id, _)| id)
        .collect();
    let mut missing = Vec::new();
    for case in cases() {
        if case.kind == "field" || !written.contains(case.id) {
            continue;
        }
        let sets: HashSet<_> = found
            .get(case.id)
            .map_or_else(HashSet::new, |it| it.iter().map(|it| it.set).collect());
        for set in ["none", "nulls", "duplicates"] {
            if !sets.contains(set) {
                missing.push(format!("{} {set}", case.id));
            }
        }
        // Without its strings, which could have the word too.
        let code: String = case.expression.split('\'').step_by(2).collect();
        if code.to_uppercase().contains("FILTER") && !sets.contains("excluded") {
            missing.push(format!("{} excluded", case.id));
        }
    }
    assert!(missing.is_empty(), "{}: {missing:?}", missing.len());
}

/// Why a value does not fit, if it does not.
fn misfit(
    warehouse: Warehouse,
    outcome: &Outcome,
    value_type: Type,
    error: &str,
) -> Option<&'static str> {
    let comparison = match (value_type, error) {
        (_, "floating") => "floating",
        (_, "estimate") => "estimate",
        (_, "none") => "exact",
        _ => "within",
    };
    // The file has the comparison for Snowflake. Databricks can be exact where that rounds, and
    // the other way around.
    let is_alike =
        |it: &str| warehouse == Warehouse::Databricks && ["exact", "within"].contains(&it);
    let differs = outcome.comparison != comparison;
    if differs && !(is_alike(outcome.comparison) && is_alike(comparison)) {
        return Some("another comparison");
    }
    let value = outcome.value.as_deref()?;
    if matches!(value, "error" | "open") {
        return None;
    }
    let is_digits = |it: &str| it.bytes().all(|it| it.is_ascii_digit());
    let fits = match value_type {
        Type::Number { precision, scale } => {
            let value = read(value);
            let is_on_grid = comparison == "within" || round(&value, scale.into()) == value;
            is_on_grid && value.abs() < power(i32::from(precision) - i32::from(scale))
        }
        Type::Boolean => matches!(value, "true" | "false"),
        Type::Date => {
            let parts: Vec<_> = value.split('-').collect();
            value.len() == 10 && parts.len() == 3 && parts.iter().all(|it| is_digits(it))
        }
        Type::Time => value.len() >= 8 && value.split(':').count() == 3,
        Type::Timestamp => value.len() >= 19 && value.as_bytes()[10] == b' ',
        Type::Null => false,
        _ => true,
    };
    (!fits).then_some("another type")
}

#[test]
fn values_and_comparisons_fit_the_type_and_error() {
    let mut wrong = Vec::new();
    for warehouse in Warehouse::ALL {
        let expected: HashMap<_, _> = expected_of(warehouse).into_iter().collect();
        for outcome in results() {
            let case = &expected[outcome.id];
            // A set with more digits of a second than Databricks has.
            let is_loaded = warehouse == Warehouse::Snowflake || outcome.set != "nanoseconds";
            if !case.is_written() || !is_loaded {
                continue;
            }
            let value_type = Word::read(case.result).snowflake();
            if let Some(why) = misfit(warehouse, &outcome, value_type, case.error) {
                wrong.push(format!(
                    "{warehouse:?} {} {}: {why}",
                    outcome.id, outcome.set
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}: {wrong:?}", wrong.len());
}

#[test]
fn sets_cover_what_is_hard() {
    let rows = rows();
    for set in [
        "none",
        "one",
        "nulls",
        "duplicates",
        "excluded",
        "edges",
        "calendar",
        "text",
        "nanoseconds",
        "halves",
        "hundred",
    ] {
        assert!(rows.contains_key(set), "{set}");
    }
    assert!(rows["none"].is_empty());
}
