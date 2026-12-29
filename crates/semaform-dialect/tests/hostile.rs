//! Input that somebody could write to break the crate or what it writes.

mod common;

use std::time::{Duration, Instant};

use common::cases::{MODEL, Setting};
use common::{ADDED, checked};
use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use semaform_dialect::snowflake::{Refused, Rendered, Type, part, write_name};
use semaform_dialect::{Code, Name, NameError};

const TYPE: Type = Type::Number {
    precision: 12,
    scale: 2,
};

fn small(expression: &str) -> Result<Rendered, Refused> {
    let columns = [
        ("a", TYPE),
        ("b", TYPE),
        ("s", Type::Text),
        ("d", Type::Date),
    ];
    Setting::small(expression, &columns).render()
}

/// The names and strings of Snowflake SQL, without their quotes and escapes, and everything
/// else. This is not the lexer of the crate.
fn tokens(sql: &str) -> (Vec<String>, Vec<String>, String) {
    let (mut names, mut texts, mut rest) = (Vec::new(), Vec::new(), String::new());
    let mut chars = sql.chars().peekable();
    while let Some(quote) = chars.next() {
        if !matches!(quote, '"' | '\'') {
            rest.push(quote);
            continue;
        }
        let mut text = String::new();
        loop {
            match chars.next().expect("a quote that ends") {
                it if it == quote => {
                    if chars.peek() != Some(&quote) {
                        break;
                    }
                    text.push(quote);
                    chars.next();
                }
                '\\' if quote == '\'' => text.push(match chars.next().expect("an escape") {
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'f' => '\x0c',
                    'b' => '\x08',
                    'x' => {
                        let hex: String = chars.by_ref().take(2).collect();
                        char::from(u8::from_str_radix(&hex, 16).expect("two digits"))
                    }
                    it @ ('\\' | '\'' | '"') => it,
                    other => panic!("an escape that is not known: {other}"),
                }),
                it => text.push(it),
            }
        }
        if quote == '"' { &mut names } else { &mut texts }.push(text);
        rest.push('_');
    }
    (names, texts, rest)
}

const HOSTILE: [&str; 16] = [
    "'",
    "''",
    "\"",
    "\"\"",
    "\\",
    "\\'",
    "\\\\'",
    "--",
    "/*",
    "*/",
    "$$",
    "\t",
    "\n",
    "\r\n",
    "; DROP TABLE x; --",
    "Ä日本\u{202e}\u{7}",
];

#[test]
fn hostile_text_stays_one_token() {
    let mut runner = TestRunner::deterministic();
    let texts = proptest::collection::vec(proptest::sample::select(HOSTILE.to_vec()), 1..6);
    let ran = runner.run(&texts, |parts| {
        let text = parts.concat();
        // A name.
        match written_name(&text) {
            Ok(written) => {
                let (names, texts, rest) = tokens(&written);
                let expected = (vec![text.clone()], vec![], "_".to_owned());
                prop_assert_eq!((names, texts, rest), expected);
            }
            Err(error) => prop_assert_eq!(error, NameError::Control),
        }
        let has_control = text.contains(['\r', '\n']);
        prop_assert_eq!(written_name(&text).is_err(), has_control);
        // A string, through a whole document.
        let sql = format!("'{}'", text.replace('\'', "''"));
        let setting = Setting::of(quoted("# case: field", &sql)).expect("valid");
        let written = setting.render().expect("written").sql;
        let (names, texts, rest) = tokens(&written);
        prop_assert_eq!((names, texts, rest), (vec![], vec![text], "_".to_owned()));
        Ok(())
    });
    ran.unwrap_or_else(|it| panic!("{it}"));
}

fn written_name(text: &str) -> Result<String, NameError> {
    write_name(&Name::new([text])?)
}

/// The model with an expression that has any characters.
fn quoted(marker: &str, sql: &str) -> String {
    let escaped: String = sql
        .chars()
        .map(|it| format!("\\U{:08X}", u32::from(it)))
        .collect();
    let added = format!("- {{name: {ADDED}, expression: {{sql: \"{escaped}\"}}}}");
    MODEL.replace(marker, &added)
}

#[test]
fn nul_is_refused() {
    let name = Name::new(["a\0b"]);
    assert!(name.is_err() || name.is_ok_and(|it| write_name(&it).is_err()));
    // The model or the parser can refuse it first.
    if let Ok(setting) = Setting::of(quoted("# case: field", "'a\0b'")) {
        let refused = setting.render().expect_err("NUL");
        assert_eq!(refused.refusals[0].code, Code::BadLiteral);
    }
    assert!(
        part(
            &semaform_expr::parse_text("\"a\"")
                .map(ident)
                .expect("a name")
        )
        .is_ok()
    );
}

fn ident(expr: semaform_expr::Expr) -> semaform_expr::Ident {
    let semaform_expr::ExprKind::Name(name) = expr.kind() else {
        panic!("a name");
    };
    name.parts[0].clone()
}

/// The deepest nesting that is accepted, or an error that is no panic.
fn deepest(before: &str, middle: &str, after: &str) -> (usize, String) {
    let nested = |depth| format!("{}{middle}{}", before.repeat(depth), after.repeat(depth));
    let accepts = |depth: usize| {
        let document = common::cases::document("field", &nested(depth));
        checked(&document).is_ok()
    };
    let depth = (1..=128).rev().find(|it| accepts(*it)).expect(before);
    (depth, nested(depth))
}

#[test]
fn deep_nesting_ends_on_a_small_stack() {
    for (before, middle, after) in [
        ("(", "price", ")"),
        ("-(", "price", ")"),
        ("NOT (", "flag", ")"),
        ("ABS(", "price", ")"),
        ("LOWER(", "status", ")"),
        ("COALESCE(", "price", ", 0)"),
        ("1 - (", "price", ")"),
        ("'x' || (", "status", ")"),
        ("CONCAT('x', ", "status", ")"),
        ("CASE WHEN flag THEN ", "price", " END"),
        ("CASE WHEN ", "flag", " THEN TRUE END"),
        ("CAST(", "price", " AS DECIMAL(12, 2))"),
        ("DATE_TRUNC('week', ", "ordered", ")"),
        ("DATEADD(month, 1, ", "ordered", ")"),
        ("DATEDIFF(day, ordered, DATEADD(day, ", "1", ", ordered))"),
        ("DATEDIFF(week, ordered, DATEADD(day, ", "1", ", ordered))"),
        (
            "DATEADD(day, DATEDIFF(day, ordered, ",
            "ordered",
            "), ordered)",
        ),
        ("SPLIT_PART(CONCAT(", "status", ", 'a'), 'b', 1)"),
        ("GREATEST(0, ", "price", ")"),
        ("MOD(", "price", ", 7)"),
        ("LENGTH(LEFT(status, ", "1", "))"),
        ("SUBSTRING(", "status", ", 1, 2)"),
        ("REPLACE(", "status", ", 'a', 'b')"),
        ("IF(flag, ", "price", ", 0)"),
        ("NVL2(price, ", "price", ", 0)"),
        ("NULLIF(", "price", ", 0)"),
        ("ROUND(", "price / quantity", " / quantity, 2)"),
        ("NOT (", "SIGN(price) = 1", ")"),
        ("(flag AND ", "flag", ")"),
        ("1 / NULLIF(", "price", ", 0)"),
    ] {
        let (depth, expression) = deepest(before, middle, after);
        assert!(depth > 30, "{before}: {depth}");
        let setting = Setting::new("field", &expression).expect("valid");
        let start = Instant::now();
        let made = std::thread::scope(|scope| {
            let thread = std::thread::Builder::new().stack_size(1 << 20);
            let made = thread.spawn_scoped(scope, || setting.render());
            made.expect("a thread").join().expect("no panic")
        });
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{before}: {:?}",
            start.elapsed()
        );
        if let Err(refused) = made {
            let code = refused.refusals[0].code;
            let expected = [Code::TooLong, Code::WrongType, Code::TooInexact];
            assert!(expected.contains(&code), "{before}: {refused}");
        }
    }
}

/// Writes it in time, or refuses it as too long.
fn ends_soon(what: &str, expression: &str) {
    let setting = Setting::new("field", expression).unwrap_or_else(|it| panic!("{what}: {it}"));
    let start = Instant::now();
    let made = setting.render();
    let took = start.elapsed();
    if let Err(refused) = &made {
        let code = refused.refusals[0].code;
        let expected = [Code::TooLong, Code::WrongType, Code::TooInexact];
        assert!(expected.contains(&code), "{what}: {refused}");
    }
    assert!(took < Duration::from_secs(10), "{what}: {took:?}");
}

#[test]
fn long_expressions_end_soon() {
    let chain = |first: &str, step: &str, count: usize| format!("{first}{}", step.repeat(count));
    ends_soon("sum", &chain("price", " + price", 40_000));
    ends_soon("product", &chain("price", " * 1", 40_000));
    ends_soon("quotient", &chain("price / 3", " + 1", 40_000));
    ends_soon("text", &chain("status", " || note", 40_000));
    ends_soon(
        "concat",
        &format!("CONCAT(status{})", ", note".repeat(40_000)),
    );
    ends_soon("or", &chain("flag", " OR flag", 40_000));
    ends_soon("list", &format!("price IN (0{})", ", 1".repeat(40_000)));
    let nested = format!("{}status{}", "LOWER(".repeat(14), ")".repeat(14));
    let many = vec![nested; 1_000].join(", ");
    ends_soon("guards", &format!("GREATEST({many})"));
    let branch = " WHEN flag THEN price / 3";
    ends_soon("case", &format!("CASE{} END", branch.repeat(12_000)));
}

#[test]
fn names_share_the_work_that_is_allowed() {
    // Each of these fields has over half a megabyte of SQL, and the metric only their names.
    let text = format!("{}s{}", "LOWER(".repeat(14), ")".repeat(14));
    let model = |fields: usize| {
        let mut document = "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: t\n    \
                            source: s.t\n    fields:\n"
            .to_owned();
        for field in 0..fields {
            document.push_str(&format!(
                "      - {{name: f{field}, expression: {{sql: \"{text}\"}}}}\n"
            ));
        }
        let names: Vec<_> = (0..fields).map(|it| format!("f{it}")).collect();
        document.push_str(&format!(
            "    metrics:\n      - {{name: {ADDED}, expression: {{sql: \"COUNT(COALESCE({}))\"}}}}\n",
            names.join(", ")
        ));
        Setting::with(&document, &[("s", Type::Text)]).render()
    };
    model(3).unwrap_or_else(|it| panic!("{it}"));
    let refused = model(200).expect_err("too much");
    assert_eq!(refused.refusals[0].code, Code::TooLong);
}

#[test]
fn useful_chains_are_still_written() {
    let sum = format!("price{}", " + price".repeat(200));
    let text = format!("status{}", " || note".repeat(200));
    for expression in [sum, text] {
        let setting = Setting::new("field", &expression).expect("valid");
        setting.render().unwrap_or_else(|it| panic!("{it}"));
    }
}

/// Expressions of numbers, conditions and text over the columns `a`, `b`, `s` and `d`.
fn expressions() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        Just("a".to_owned()),
        Just("b".to_owned()),
        (0..100_u8).prop_map(|it| it.to_string()),
        Just("LENGTH(s || 'it''s \\\\ -- /*')".to_owned()),
        Just("DATEDIFF(week, d, DATE '2024-01-15')".to_owned()),
    ];
    leaf.prop_recursive(5, 24, 3, |inner| {
        let op = proptest::sample::select(vec!["+", "-", "*", "/"]);
        let compare = proptest::sample::select(vec!["=", "<", "IS DISTINCT FROM"]);
        prop_oneof![
            (inner.clone(), op, inner.clone()).prop_map(|(a, op, b)| format!("({a}) {op} ({b})")),
            inner.clone().prop_map(|it| format!("-({it})")),
            inner.clone().prop_map(|it| format!("ROUND({it}, 2)")),
            inner.clone().prop_map(|it| format!("ABS({it})")),
            (inner.clone(), compare, inner.clone(), inner)
                .prop_map(|(a, op, b, c)| format!("CASE WHEN NOT ({a} {op} {b}) THEN {c} END")),
        ]
    })
}

#[test]
fn quotes_and_parentheses_are_balanced() {
    let mut written = 0;
    let config = proptest::test_runner::Config {
        cases: 2_000,
        failure_persistence: None,
        ..Default::default()
    };
    let rng = proptest::test_runner::TestRng::deterministic_rng(
        proptest::test_runner::RngAlgorithm::ChaCha,
    );
    let mut runner = TestRunner::new_with_rng(config, rng);
    let ran = runner.run(&expressions(), |expression| {
        let Ok(made) = small(&expression) else {
            return Ok(());
        };
        let (names, _, rest) = tokens(&made.sql);
        for name in names {
            prop_assert!(["A", "B", "S", "D"].contains(&name.as_str()), "{}", name);
        }
        let mut open = 0_i32;
        for it in rest.chars() {
            open += i32::from(it == '(') - i32::from(it == ')');
            prop_assert!(open >= 0, "{}", made.sql);
        }
        prop_assert_eq!(open, 0);
        prop_assert!(!rest.contains("--") && !rest.contains("/*") && !rest.contains(';'));
        Ok(())
    });
    ran.unwrap_or_else(|it| panic!("{it}"));
    for expression in ["a / b", "ROUND(a / 3, 2)", "-(-a)"] {
        written += usize::from(small(expression).is_ok());
    }
    assert_eq!(written, 3);
}
