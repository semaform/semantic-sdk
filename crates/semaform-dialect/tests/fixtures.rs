//! That the files with cases are complete, and fit together.

mod common;

use std::collections::{BTreeSet, HashMap, HashSet};

use common::cases::{
    EVIDENCE, Outcome, Warehouse, Word, cases, expected_of, results, rows, sessions,
};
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
    let missing: Vec<_> = expected_of(Warehouse::Snowflake)
        .into_iter()
        .filter(|(id, it)| it.is_written() && !found.contains_key(id))
        .map(|(id, _)| id)
        .collect();
    assert!(missing.is_empty(), "{}: {missing:?}", missing.len());
}

#[test]
fn metrics_have_results_for_the_rows_that_matter() {
    let found = by_case();
    let written: HashSet<_> = expected_of(Warehouse::Snowflake)
        .into_iter()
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
fn misfit(outcome: &Outcome, value_type: Type, error: &str) -> Option<&'static str> {
    let comparison = match (value_type, error) {
        (_, "floating") => "floating",
        (_, "estimate") => "estimate",
        (_, "none") => "exact",
        _ => "within",
    };
    if outcome.comparison != comparison {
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
    let expected: HashMap<_, _> = expected_of(Warehouse::Snowflake).into_iter().collect();
    let mut wrong = Vec::new();
    for outcome in results() {
        let case = &expected[outcome.id];
        if !case.is_written() {
            continue;
        }
        if let Some(why) = misfit(&outcome, Word::read(case.result).snowflake(), case.error) {
            wrong.push(format!("{} {}: {why}", outcome.id, outcome.set));
        }
    }
    assert!(wrong.is_empty(), "{}: {wrong:?}", wrong.len());
}

#[test]
fn sessions_set_the_parameters_of_the_evidence() {
    let (_, section) = EVIDENCE.split_once("## Sessions").expect("a section");
    let listed: BTreeSet<_> = section
        .lines()
        .filter_map(|it| it.strip_prefix("| `"))
        .flat_map(|it| it.split(" | ").next().expect("a cell").split(", "))
        .map(|it| it.trim_matches('`'))
        .collect();
    let set: BTreeSet<_> = sessions().iter().map(|it| it[1]).collect();
    assert_eq!(set, listed);
    let unique: HashSet<_> = sessions().iter().map(|it| (it[0], it[1])).collect();
    assert_eq!(unique.len(), sessions().len());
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
