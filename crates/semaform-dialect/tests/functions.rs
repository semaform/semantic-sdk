//! That no function is forgotten, and that weeks start on Monday.

mod common;

use std::collections::BTreeSet;

use common::cases::cases;
use semaform_expr::Function;

#[test]
fn each_function_has_a_case() {
    let called = |name: &str| {
        cases().iter().any(|it| {
            it.expression.match_indices(name).any(|(start, _)| {
                let before = it.expression[..start].chars().next_back();
                let is_start = before.is_none_or(|it| !it.is_alphanumeric() && it != '_');
                is_start && it.expression[start + name.len()..].starts_with('(')
            })
        })
    };
    let missing: BTreeSet<_> = Function::names().filter(|it| !called(it)).collect();
    // Aggregates are not written yet.
    let aggregates = [
        "COUNT",
        "AVG",
        "MIN",
        "MAX",
        "STDDEV",
        "STDDEV_SAMP",
        "STDDEV_POP",
        "VARIANCE",
        "VAR_SAMP",
        "VAR_POP",
        "MEDIAN",
        "PERCENTILE_CONT",
        "PERCENTILE_DISC",
        "APPROX_COUNT_DISTINCT",
        "APPROX_PERCENTILE",
    ];
    assert_eq!(missing, BTreeSet::from(aggregates));
}

/// The length of a month.
fn days_in(year: i32, month: i32) -> i32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 31,
    }
}

#[test]
fn weeks_start_on_monday() {
    // Days are counted from Friday, 1999-01-01.
    let mut day = 0;
    let mut weeks = Vec::new();
    for year in 1999..=2025 {
        for month in 1..=12 {
            for of_month in 1..=days_in(year, month) {
                // From 1 for Monday to 7 for Sunday, as documented for `DAYOFWEEKISO`.
                let day_of_week = (day + 4) % 7 + 1;
                // What is written: `DATEADD(day, 1 - DAYOFWEEKISO(d), d)`
                let monday = day + 1 - day_of_week;
                assert_eq!((monday + 4) % 7 + 1, 1);
                assert!((0..7).contains(&(day - monday)));
                weeks.push((year, month, of_month, monday));
                day += 1;
            }
        }
    }
    // Known dates of the ISO calendar: week 1 of a year has its first Thursday.
    let monday = |date: (i32, i32, i32)| {
        let found = weeks.iter().find(|it| (it.0, it.1, it.2) == date);
        found.expect("a day of these years").3
    };
    for (first, last) in [
        ((1999, 1, 4), (1999, 1, 10)),
        ((2000, 2, 28), (2000, 3, 5)),
        ((2024, 2, 26), (2024, 3, 3)),
        ((2024, 12, 30), (2025, 1, 5)),
    ] {
        assert_eq!(monday(first), monday(last));
        // `DATEDIFF(day, …) / 7` divides evenly.
        assert_eq!((monday(last) - monday((1999, 1, 4))) % 7, 0);
    }
    assert_eq!(monday((2025, 1, 5)) + 7, monday((2025, 1, 6)));
}
