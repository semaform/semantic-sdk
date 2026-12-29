//! A recording of everything that is written and refused, to show that a change of the code
//! changes nothing else. It is compared by hand and is no part of the repository:
//!
//! ```sh
//! SEMAFORM_RECORDING=/tmp/before.txt cargo test --test record -- --ignored write_recording
//! ```

mod common;

use std::fmt::Write;

use common::cases::{Setting, cases};
use common::generate::expressions;

const SEED: u64 = 20_261_229;
const COUNT: usize = 10_000;

/// Everything that `render` returns, in one line.
fn record(kind: &str, expression: &str) -> String {
    let setting = Setting::new(kind, expression).unwrap_or_else(|it| panic!("{expression}\n{it}"));
    match setting.render() {
        Ok(it) => format!("written\t{:?}\t{:?}\t{:?}", it.sql, it.result, it.error),
        Err(refused) => {
            let mut line = format!("refused\tomitted={}", refused.omitted);
            for it in &refused.refusals {
                let (code, owner, part) = (it.code, it.owner, it.part);
                let (place, message, hint) = (it.place, &it.message, &it.hint);
                write!(
                    line,
                    "\t{code}|{owner:?}|{part:?}|{place:?}|{message:?}|{hint:?}"
                )
                .expect("text");
            }
            line
        }
    }
}

#[test]
fn the_generator_gives_the_same_every_time() {
    assert_eq!(expressions(1, 200), expressions(1, 200));
    assert_ne!(expressions(1, 200), expressions(2, 200));
}

#[test]
fn the_generator_reaches_what_is_hard() {
    let made = expressions(SEED, 1_000);
    let lines: Vec<_> = made.iter().map(|it| record(it.0, &it.1)).collect();
    let written = lines.iter().filter(|it| it.starts_with("written"));
    let written = written.count();
    let quarter = lines.len() / 4;
    assert!((quarter..=3 * quarter).contains(&written), "{written}");
    for code in ["DIA001", "DIA002", "DIA006", "DIA007", "DIA009"] {
        assert!(lines.iter().any(|it| it.contains(code)), "{code}");
    }
    let is_cut = |it: &String| it.starts_with("refused") && !it.contains("\tomitted=0");
    assert!(lines.iter().any(is_cut));
}

#[test]
#[ignore = "writes a file, for a comparison by hand"]
fn write_recording() {
    let path = std::env::var("SEMAFORM_RECORDING").expect("a path in SEMAFORM_RECORDING");
    let cases = cases();
    let cases = cases.iter().map(|it| (it.kind, it.expression.to_owned()));
    let mut text = String::new();
    for (kind, expression) in cases.chain(expressions(SEED, COUNT)) {
        let line = record(kind, &expression);
        writeln!(text, "{kind}\t{expression:?}\t{line}").expect("text");
    }
    std::fs::write(path, text).expect("a file");
}
