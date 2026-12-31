//! That each rule for a warehouse has its evidence, and what is open writes nothing.

mod common;

use std::collections::{BTreeSet, HashMap, HashSet};

use common::cases::{Warehouse, expected_of};

/// The state of each rule in the evidence. It is open or refused if one of its rows is.
fn rules(warehouse: Warehouse) -> HashMap<&'static str, &'static str> {
    let mut rules = HashMap::new();
    let home = match warehouse {
        Warehouse::Snowflake => "<https://docs.snowflake.com/",
        Warehouse::Databricks => "<https://docs.databricks.com/",
    };
    let (table, _) = warehouse
        .evidence()
        .split_once("## What is open")
        .expect("a section");
    for row in table.lines().filter_map(|it| it.strip_prefix("| `")) {
        let cells: Vec<_> = row.split(" | ").collect();
        let [name, state, url, quote, date] = cells[..] else {
            panic!("a rule: {row}");
        };
        let name = name.trim_end_matches('`');
        // A run can stand next to what was read.
        let read = state.strip_suffix(", run").unwrap_or(state);
        let of_spark = read == "documented for Spark";
        assert!(
            ["documented", "shown"].contains(&read)
                || of_spark
                || ["run", "refused", "open"].contains(&state),
            "{row}"
        );
        assert!(quote.len() > 5, "{row}");
        // A quote names its page, also if the rule is open.
        assert!(
            !quote.contains('"') || url.starts_with("<https://"),
            "{row}"
        );
        if state != "open" || url != "-" {
            let date = date.trim_end_matches(" |");
            let is_digit = |it: &str| it.bytes().all(|it| it.is_ascii_digit());
            assert!(date.len() == 10 && date.split('-').all(is_digit), "{row}");
        }
        // Without an example, nothing is shown.
        assert!(read != "shown" || quote.contains('`'), "{row}");
        if ["documented", "shown"].contains(&read) {
            assert!(url.starts_with(home), "{row}");
        }
        if of_spark {
            // Only these, and for the lowest and the current version.
            assert_eq!(warehouse, Warehouse::Databricks, "{row}");
            assert!(["digits", "percentile-row"].contains(&name), "{row}");
            assert!(url.contains("/apache/spark/"), "{row}");
            assert!(quote.contains("3.5.2") && quote.contains("4.1.1"), "{row}");
        }
        let known = rules.entry(name).or_insert(state);
        if ["open", "refused"].contains(&state) {
            *known = state;
        }
    }
    rules
}

#[test]
fn rules_are_known_and_open_ones_write_nothing() {
    for warehouse in Warehouse::ALL {
        let rules = rules(warehouse);
        let mut used = HashSet::new();
        for (id, expected) in expected_of(warehouse) {
            for rule in &expected.rules {
                let state = rules
                    .get(rule)
                    .unwrap_or_else(|| panic!("{id}: no rule {rule}"));
                let is_settled = !["open", "refused"].contains(state);
                assert!(!expected.is_written() || is_settled, "{id}: {rule}");
                used.insert(*rule);
            }
        }
        let unused: Vec<_> = rules.keys().filter(|it| !used.contains(*it)).collect();
        assert!(unused.is_empty(), "rules without a case: {unused:?}");
    }
}

#[test]
fn what_is_open_is_listed() {
    for warehouse in Warehouse::ALL {
        let (_, section) = warehouse
            .evidence()
            .split_once("## What is open")
            .expect("a section");
        let (section, _) = section.split_once("## Sessions").expect("a section");
        let rows = section.lines().filter_map(|it| it.strip_prefix("| `"));
        let listed = rows.flat_map(|it| it.split(" | ").next().expect("a cell").split(", "));
        let mut listed: Vec<_> = listed.map(|it| it.trim_matches('`')).collect();
        let open = rules(warehouse).into_iter().filter(|it| it.1 == "open");
        let mut open: Vec<_> = open.map(|it| it.0).collect();
        listed.sort_unstable();
        open.sort_unstable();
        assert_eq!(listed, open);
    }
}

#[test]
fn sessions_set_the_parameters_of_the_evidence() {
    for warehouse in Warehouse::ALL {
        let sessions = warehouse.sessions();
        let (_, section) = warehouse
            .evidence()
            .split_once("## Sessions")
            .expect("a section");
        let listed: BTreeSet<_> = section
            .lines()
            .filter_map(|it| it.strip_prefix("| `"))
            .flat_map(|it| it.split(" | ").next().expect("a cell").split(", "))
            .map(|it| it.trim_matches('`'))
            .collect();
        let set: BTreeSet<_> = sessions.iter().map(|it| it[1]).collect();
        assert_eq!(set, listed);
        let unique: HashSet<_> = sessions.iter().map(|it| (it[0], it[1])).collect();
        assert_eq!(unique.len(), sessions.len());
    }
}
