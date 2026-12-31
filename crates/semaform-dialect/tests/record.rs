//! A recording of everything that is written and refused, to show that a change of the code
//! changes nothing else. It is compared by hand and is no part of the repository:
//!
//! ```sh
//! SEMAFORM_RECORDING=/tmp/before.txt cargo test --test record -- --ignored write_recording
//! ```
//!
//! It is of Snowflake, or of the dialect in `SEMAFORM_DIALECT`.

mod common;

use std::fmt::Write;

use common::cases::{Setting, Warehouse, cases};
use common::generate::{Patience, each};
use semaform_expr::Owner;

/// Kinds, expressions and what was made of them.
fn recorded(seed: u64, count: usize, warehouse: Warehouse) -> Vec<[String; 3]> {
    let mut lines = Vec::new();
    each(seed, count, |kind, expression, setting| {
        let line = record(&setting, warehouse);
        lines.push([kind.to_owned(), expression.to_owned(), line]);
    });
    lines
}

const SEED: u64 = 20_261_229;
const COUNT: usize = 10_000;

/// Everything that `render` returns, in one line. Ids are different in each process, so a
/// part is shown by its place.
fn record(setting: &Setting, warehouse: Warehouse) -> String {
    let resolved = setting.shop.model.resolved();
    let name = |owner| match owner {
        Owner::Field(id) => &resolved.field(id).expect("a field").name().value,
        Owner::Metric(id) => &resolved.metric(id).expect("a metric").name().value,
    };
    let made = match warehouse {
        Warehouse::Snowflake => {
            let made = setting.render();
            made.map(|it| (it.sql, format!("{:?}\t{:?}", it.result, it.error)))
        }
        Warehouse::Databricks => {
            let made = setting.render_databricks_whole();
            made.map(|it| (it.sql, format!("{:?}\t{:?}", it.result, it.error)))
        }
    };
    match made {
        Ok((sql, rest)) => format!("written\t{sql:?}\t{rest}"),
        Err(refused) => {
            let mut line = format!("refused\tomitted={}", refused.omitted);
            for it in &refused.refusals {
                let (code, owner, part) = (it.code, name(it.owner), it.part.is_some());
                let (place, message, hint) = (it.place, &it.message, &it.hint);
                write!(
                    line,
                    "\t{code}|{owner}|{part}|{place:?}|{message:?}|{hint:?}"
                )
                .expect("text");
            }
            line
        }
    }
}

#[test]
fn the_same_seed_gives_the_same() {
    for warehouse in Warehouse::ALL {
        let of = |seed| recorded(seed, 200, warehouse);
        assert_eq!(of(1), of(1));
        assert_ne!(of(1), of(2));
    }
}

#[test]
fn each_dialect_has_its_own_recording() {
    let setting = Setting::new("field", "amount").expect("valid");
    let [snow, brick] = Warehouse::ALL.map(|it| record(&setting, it));
    assert!(
        snow.contains(r#"\"AMOUNT\""#) && snow.contains("Number"),
        "{snow}"
    );
    assert!(
        brick.contains("`AMOUNT`") && brick.contains("Decimal"),
        "{brick}"
    );
}

#[test]
fn the_generator_reaches_what_is_hard() {
    let lines = recorded(SEED, 1_000, Warehouse::Snowflake);
    let lines: Vec<_> = lines.iter().map(|[_, _, it]| it).collect();
    let written = lines.iter().filter(|it| it.starts_with("written"));
    let written = written.count();
    let quarter = lines.len() / 4;
    assert!((quarter..=3 * quarter).contains(&written), "{written}");
    for code in ["DIA001", "DIA002", "DIA006", "DIA007", "DIA009"] {
        assert!(lines.iter().any(|it| it.contains(code)), "{code}");
    }
    let is_cut = |it: &&String| it.starts_with("refused") && !it.contains("\tomitted=0");
    assert!(lines.iter().any(is_cut));
}

#[test]
#[ignore = "writes a file, for a comparison by hand"]
fn write_recording() {
    let path = std::env::var("SEMAFORM_RECORDING").expect("a path in SEMAFORM_RECORDING");
    let warehouse = match std::env::var("SEMAFORM_DIALECT").as_deref() {
        Err(_) | Ok("snowflake") => Warehouse::Snowflake,
        Ok("databricks") => Warehouse::Databricks,
        Ok(other) => panic!("the dialect {other}"),
    };
    let cases = cases().into_iter().map(|it| {
        let setting = Setting::new(it.kind, it.expression)
            .unwrap_or_else(|error| panic!("{}: {}\n{error}", it.id, it.expression));
        [
            it.kind.to_owned(),
            it.expression.to_owned(),
            record(&setting, warehouse),
        ]
    });
    let mut text = String::new();
    for [kind, expression, line] in cases.chain(recorded(SEED, COUNT, warehouse)) {
        writeln!(text, "{kind}\t{expression:?}\t{line}").expect("text");
    }
    std::fs::write(path, text).expect("a file");
}

#[test]
fn the_generator_gives_up_after_enough_in_a_row() {
    let mut patience = Patience::new(3);
    assert!(patience.refused() && patience.refused());
    patience.accepted();
    assert!(patience.refused() && patience.refused());
    assert!(!patience.refused());
}
