//! Writes each case and compares it with the files. Nothing here runs SQL.

mod common;

use std::collections::{HashMap, HashSet};

use common::cases::*;
use semaform_dialect::Code;

#[test]
fn every_case_loads_resolves_and_checks() {
    let wrong: Vec<_> = cases()
        .iter()
        .filter_map(|it| {
            let error = Setting::new(it.kind, it.expression).err()?;
            Some(format!("{}: {}\n{error}", it.id, it.expression))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The row of `snowflake.tsv` that says what is written.
fn written(case: &Case) -> (String, String) {
    let setting = Setting::new(case.kind, case.expression).unwrap_or_else(|it| panic!("{it}"));
    match setting.render() {
        Ok(it) => (
            format!("{}\t{:?}\t{}", it.sql, it.result, show_error(it.error)),
            String::new(),
        ),
        Err(it) => (setting.refusals(&it).join(" and "), it.to_string()),
    }
}

#[test]
fn each_case_is_written_as_expected() {
    let expected: HashMap<_, _> = expected().into_iter().collect();
    let mut wrong = Vec::new();
    for case in cases() {
        let Some(expected) = expected.get(case.id) else {
            continue;
        };
        let (found, message) = written(&case);
        let is_right = if expected.is_written() {
            let result = read_type(expected.result);
            found == format!("{}\t{result:?}\t{}", expected.sql, expected.error)
        } else {
            let hint = message.split_once("\n  hint: ").map(|it| it.1);
            found == expected.sql
                && match expected.error {
                    "-" => true,
                    shown => hint.is_some_and(|it| it.contains(&format!("`{shown}`"))),
                }
        };
        if !is_right {
            wrong.push(format!(
                "{}: {}\n  expected {}  {}  {}\n  found    {found}\n  {message}",
                case.id, case.expression, expected.sql, expected.result, expected.error
            ));
        }
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn ids_match_in_all_files() {
    let ids: Vec<_> = cases().iter().map(|it| it.id).collect();
    let unique: HashSet<_> = ids.iter().copied().collect();
    assert_eq!(ids.len(), unique.len(), "an id is there twice");
    let snowflake: Vec<_> = expected().iter().map(|it| it.0).collect();
    assert_eq!(ids, snowflake, "both files have the same order");
    let sets = rows();
    let mut seen = HashSet::new();
    for it in results() {
        assert!(unique.contains(it.id), "a result for {}", it.id);
        assert!(seen.insert((it.id, it.set, it.row)), "{} twice", it.id);
        let rows = sets.get(it.set).expect(it.set);
        let case = cases().into_iter().find(|case| case.id == it.id);
        assert_eq!(it.row.is_some(), case.expect(it.id).kind == "field");
        if let Some(row) = it.row {
            assert!(rows.iter().any(|(number, _)| *number == row), "{}", it.id);
        }
    }
}

/// The state of each rule in the evidence. It is open if one of its rows is.
fn rules() -> HashMap<&'static str, &'static str> {
    let mut rules = HashMap::new();
    for row in EVIDENCE.lines().filter_map(|it| it.strip_prefix("| `")) {
        let cells: Vec<_> = row.split(" | ").collect();
        let [name, state, url, quote, date] = cells[..] else {
            panic!("a rule: {row}");
        };
        let name = name.trim_end_matches('`');
        assert!(["documented", "run", "open"].contains(&state), "{row}");
        if state != "open" {
            assert!(url.starts_with("<https://docs.snowflake.com/"), "{row}");
            assert!(quote.len() > 5 && date.starts_with("2026-12-"), "{row}");
        }
        let known = rules.entry(name).or_insert(state);
        if state == "open" {
            *known = state;
        }
    }
    rules
}

#[test]
fn rules_are_known_and_open_ones_write_nothing() {
    let rules = rules();
    let mut used = HashSet::new();
    for (id, expected) in expected() {
        for rule in &expected.rules {
            let state = rules
                .get(rule)
                .unwrap_or_else(|| panic!("{id}: no rule {rule}"));
            assert!(!expected.is_written() || *state != "open", "{id}: {rule}");
            used.insert(*rule);
        }
    }
    let unused: Vec<_> = rules.keys().filter(|it| !used.contains(*it)).collect();
    assert!(unused.is_empty(), "rules without a case: {unused:?}");
}

#[test]
fn each_code_has_a_case_at_an_exact_place() {
    let cases: Vec<_> = expected();
    let has = |code: &Code| cases.iter().any(|it| it.1.sql.starts_with(code.as_str()));
    let missing: Vec<_> = Code::ALL.iter().filter(|it| !has(it)).collect();
    // `tests/refusals.rs` and `tests/sources.rs` have the others, which need another model or
    // another source.
    assert_eq!(
        missing,
        [
            &Code::UnknownName,
            &Code::DialectOnly,
            &Code::BlockedMetric,
            &Code::TooLong,
            &Code::UnknownOwner,
            &Code::TooInexact,
        ]
    );
}
