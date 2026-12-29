//! Input that somebody could write to break the crate or the SQL for Databricks.

mod common;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use common::ADDED;
use common::cases::{Setting, columns_of};
use common::generate::each;
use common::hostile::{HOSTILE, NESTED, deepest, quoted};
use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use semaform_dialect::databricks::{Type, write_name};
use semaform_dialect::{Code, Name, NameError};

/// The names and texts of the SQL, without their quotes and escapes, and everything else, with
/// `n` for a name and `t` for a text. This is not the reader of the evaluator.
fn tokens(sql: &str) -> (Vec<String>, Vec<String>, String) {
    let (mut names, mut texts, mut rest) = (Vec::new(), Vec::new(), String::new());
    let mut chars = sql.chars().peekable();
    while let Some(quote) = chars.next() {
        assert_ne!(quote, '"', "Databricks reads this as a text: {sql}");
        if !matches!(quote, '`' | '\'') {
            rest.push(quote);
            continue;
        }
        let mut text = String::new();
        loop {
            match chars.next().expect("a quote that ends") {
                '`' if quote == '`' && chars.peek() == Some(&'`') => {
                    text.push('`');
                    chars.next();
                }
                it if it == quote => break,
                '\\' if quote == '\'' => text.push(match chars.next().expect("an escape") {
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    it @ ('\\' | '\'') => it,
                    other => panic!("an escape that is not known: {other}"),
                }),
                it => text.push(it),
            }
        }
        // Two texts next to each other are one.
        assert!(quote == '`' || chars.peek() != Some(&'\''), "{sql}");
        rest.push(if quote == '`' { 'n' } else { 't' });
        if quote == '`' { &mut names } else { &mut texts }.push(text);
    }
    (names, texts, rest)
}

const TEMPLATES: [&str; 8] = ["`", "``", "\\`", "${x}", "${", "{{y}}", "{%", ":p"];

#[test]
fn hostile_text_stays_one_token() {
    let mut runner = TestRunner::deterministic();
    let parts = [&HOSTILE[..], &TEMPLATES[..]].concat();
    let texts = proptest::collection::vec(proptest::sample::select(parts), 1..6);
    let ran = runner.run(&texts, |parts| {
        let text = parts.concat();
        let has_control = text.contains(|it: char| it.is_ascii_control());
        match Name::new([text.as_str()]).and_then(|it| write_name(&it)) {
            Ok(written) => {
                let expected = (vec![text.clone()], vec![], "n".to_owned());
                prop_assert_eq!(tokens(&written), expected);
                prop_assert!(!text.contains(['\r', '\n']));
            }
            Err(error) => prop_assert!(error == NameError::Control && has_control),
        }
        let sql = format!("'{}'", text.replace('\'', "''"));
        let setting = Setting::of(quoted("# case: field", &sql)).expect("valid");
        let written = setting.render_databricks().expect("written").sql;
        prop_assert_eq!(tokens(&written), (vec![], vec![text], "t".to_owned()));
        Ok(())
    });
    ran.unwrap_or_else(|it| panic!("{it}"));
}

#[test]
fn nul_is_refused() {
    let name = Name::new(["a\0b"]);
    assert!(name.is_err() || name.is_ok_and(|it| write_name(&it).is_err()));
    // The model or the parser can refuse it first.
    if let Ok(setting) = Setting::of(quoted("# case: field", "'a\0b'")) {
        let refused = setting.render_databricks().expect_err("NUL");
        assert_eq!(refused.refusals[0].code, Code::BadLiteral);
    }
}

/// The arguments of each call of a function, in SQL without names and texts.
fn calls<'a>(rest: &'a str, function: &str) -> Vec<Vec<&'a str>> {
    let call = format!("{function}(");
    let starts = rest.match_indices(&call).map(|it| it.0);
    let starts = starts.filter(|it| {
        let before = rest[..*it].chars().next_back();
        !before.is_some_and(|it| it.is_alphanumeric() || it == '_')
    });
    let arguments = starts.map(|start| {
        let inner = &rest[start + call.len()..];
        let (mut depth, mut from, mut found) = (0_usize, 0, Vec::new());
        for (index, letter) in inner.char_indices() {
            match letter {
                '(' => depth += 1,
                ')' if depth == 0 => {
                    found.push(inner[from..index].trim());
                    break;
                }
                ')' => depth -= 1,
                ',' if depth == 0 => {
                    found.push(inner[from..index].trim());
                    from = index + 1;
                }
                _ => {}
            }
        }
        found
    });
    arguments.collect()
}

/// What is wrong with this SQL, by its text alone.
fn fault(sql: &str, known: &HashSet<String>) -> Option<String> {
    let (names, _, rest) = tokens(sql);
    if let Some(name) = names.iter().find(|it| !known.contains(*it)) {
        return Some(format!("the name {name}"));
    }
    let mut open = 0_i32;
    for it in rest.chars() {
        open += i32::from(it == '(') - i32::from(it == ')');
        if open < 0 {
            return Some("a parenthesis".to_owned());
        }
    }
    if open != 0 {
        return Some("a parenthesis".to_owned());
    }
    for it in ["--", "/*", ";", "$", "{", "\\"] {
        if rest.contains(it) {
            return Some(it.to_owned());
        }
    }
    let is_word = |it: char| it.is_alphanumeric() || it == '_';
    let words: HashSet<_> = rest.split(|it| !is_word(it)).collect();
    for it in [
        "DATE_TRUNC",
        "FILTER",
        "TIME",
        "NUMBER",
        "VARCHAR",
        "TIMESTAMP",
    ] {
        if words.contains(it) {
            return Some(it.to_owned());
        }
    }
    let has_wrong = |function, is_right: fn(&[&str]) -> bool| {
        let calls = calls(&rest, function);
        calls
            .iter()
            .any(|it| !is_right(it))
            .then(|| function.to_owned())
    };
    has_wrong("DATEDIFF", |it| it.len() == 2)
        .or_else(|| has_wrong("TRUNC", |it| it.len() == 2 && it[1] == "t"))
        .or_else(|| has_wrong("FLOOR", |it| it.len() == 1))
}

#[test]
fn it_sees_what_is_wrong() {
    let known = HashSet::from(["a".to_owned()]);
    let fault = |sql| fault(sql, &known);
    for sql in [
        "TRUNC(`a`, 'MONTH')",
        "DATEDIFF(f(1, 2), `a`)",
        "FLOOR(`a`)",
        "'--;'",
    ] {
        assert_eq!(fault(sql), None);
    }
    for sql in [
        "`b`",
        "(`a`",
        ")(",
        "1 -- 2",
        "TRUNC(`a`, 2)",
        "1 + TRUNC(`a`)",
        "DATEDIFF(DAY, `a`, `a`)",
        "DATE_TRUNC('MONTH', `a`)",
        "FLOOR((`a`), 2)",
        "COUNT(*) FILTER (WHERE `a`)",
    ] {
        assert!(fault(sql).is_some(), "{sql}");
    }
}

#[test]
fn generated_expressions_give_sound_sql() {
    let columns = columns_of("orders").map(|it| it.0);
    let columns = columns.flat_map(|it| [format!("f_{}", it.to_lowercase()), it]);
    let measures = ["m_revenue", "m_order_count"].map(str::to_owned);
    let known: HashSet<_> = columns.chain(measures).collect();
    let (mut written, mut refused) = (0, 0);
    each(
        20_261_230,
        10_000,
        |kind, expression, setting| match setting.render_databricks() {
            Ok(it) => {
                written += 1;
                if let Some(what) = fault(&it.sql, &known) {
                    panic!("{kind}: {expression}\n{}\n{what}", it.sql);
                }
            }
            Err(it) => {
                refused += 1;
                assert!(!it.refusals.is_empty(), "{expression}");
            }
        },
    );
    assert!(written > 2_000 && refused > 2_000, "{written} {refused}");
}

const EXPECTED: [Code; 3] = [Code::TooLong, Code::WrongType, Code::TooInexact];

#[test]
fn deep_nesting_ends_on_a_small_stack() {
    for (before, middle, after) in NESTED.iter().copied() {
        let (depth, expression) = deepest(before, middle, after);
        assert!(depth > 30, "{before}: {depth}");
        let setting = Setting::new("field", &expression).expect("valid");
        let start = Instant::now();
        let made = std::thread::scope(|scope| {
            let thread = std::thread::Builder::new().stack_size(1 << 20);
            let made = thread.spawn_scoped(scope, || setting.render_databricks());
            made.expect("a thread").join().expect("no panic")
        });
        let took = start.elapsed();
        assert!(took < Duration::from_secs(5), "{before}: {took:?}");
        if let Err(refused) = made {
            let code = refused.refusals[0].code;
            assert!(EXPECTED.contains(&code), "{before}: {refused}");
        }
    }
}

#[test]
fn long_expressions_end_soon() {
    let chain = |first: &str, step: &str, count: usize| format!("{first}{}", step.repeat(count));
    let nested = format!("{}status{}", "LOWER(".repeat(14), ")".repeat(14));
    let rounded = |depth: usize| {
        let (open, close) = ("ROUND(".repeat(depth), " / quantity, 2)".repeat(depth));
        format!("{open}price{close}")
    };
    for (what, expression) in [
        ("sum", chain("price", " + price", 40_000)),
        ("product", chain("price", " * 1", 40_000)),
        ("quotient", chain("price / 3", " + 1", 40_000)),
        ("text", chain("status", " || note", 40_000)),
        (
            "concat",
            format!("CONCAT(status{})", ", note".repeat(40_000)),
        ),
        ("or", chain("flag", " OR flag", 40_000)),
        ("list", format!("price IN (0{})", ", 1".repeat(40_000))),
        (
            "guards",
            format!("GREATEST({})", vec![nested; 1_000].join(", ")),
        ),
        (
            "case",
            format!("CASE{} END", " WHEN flag THEN price / 3".repeat(12_000)),
        ),
        ("rounded twice", rounded(2)),
        ("rounded often", rounded(12)),
    ] {
        let setting =
            Setting::new("field", &expression).unwrap_or_else(|it| panic!("{what}: {it}"));
        let start = Instant::now();
        let made = setting.render_databricks();
        let took = start.elapsed();
        assert!(took < Duration::from_secs(10), "{what}: {took:?}");
        if let Err(refused) = &made {
            let code = refused.refusals[0].code;
            assert!(EXPECTED.contains(&code), "{what}: {refused}");
        }
        assert!(what != "rounded twice" || made.is_ok(), "{what}");
    }
}

#[test]
fn names_share_the_work_that_is_allowed() {
    let text = format!("{}s{}", "LOWER(".repeat(14), ")".repeat(14));
    let model = |fields: usize| {
        let names: Vec<_> = (0..fields).map(|it| format!("f{it}")).collect();
        let declared = names
            .iter()
            .map(|it| format!("      - {{name: {it}, expression: {{sql: \"{text}\"}}}}\n"));
        let document = format!(
            "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: t\n    source: s.t\n    \
             fields:\n{}    metrics:\n      - {{name: {ADDED}, expression: {{sql: \
             \"COUNT(COALESCE({}))\"}}}}\n",
            declared.collect::<String>(),
            names.join(", ")
        );
        Setting::with(&document, &[]).render_databricks_of(&[("s", Type::Text)])
    };
    model(3).unwrap_or_else(|it| panic!("{it}"));
    let refused = model(400).expect_err("too much");
    assert_eq!(refused.refusals[0].code, Code::TooLong);
}
