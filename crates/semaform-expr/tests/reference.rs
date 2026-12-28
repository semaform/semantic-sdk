//! Compares verdicts and trees with what the reference parser gave.
//!
//! `tools/record_reference.sh` wrote `reference.tsv`. A difference is a bug in our
//! parser, unless it is listed here with its reason.

mod common;

use common::show;
use semaform_expr::parse_text;
use semaform_model::SPEC_COMMIT;

const RECORDED: &str = include_str!("reference.tsv");

/// What makes us accept a text that the reference parser does not, and why.
const DEVIATIONS: &[(&str, &str)] = &[(
    "\u{88f}",
    "a letter from a newer Unicode version than the reference parser's",
)];

/// Undoes the escapes of `Reference.java`.
fn unescape(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        plain.push(match c {
            '\\' => match chars.next() {
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                Some('\\') => '\\',
                other => panic!("unknown escape {other:?} in {text}"),
            },
            c => c,
        });
    }
    plain
}

#[test]
fn the_recording_is_for_the_pinned_specification() {
    assert!(RECORDED.contains(&format!("# ossie: {SPEC_COMMIT}\n")));
}

#[test]
fn verdicts_and_trees_match_the_reference_parser() {
    let mut differences = Vec::new();
    let mut unused: Vec<_> = DEVIATIONS.iter().map(|(part, _)| *part).collect();
    let (mut accepted, mut rejected) = (0, 0);
    for line in RECORDED.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<_> = line.split('\t').map(unescape).collect();
        let [verdict, text, tree] = fields.as_slice() else {
            panic!("not three fields: {line}");
        };
        let expected = match verdict.as_str() {
            "OK" => Some(tree.clone()),
            "BAD" => None,
            other => panic!("unknown verdict {other}"),
        };
        *(if expected.is_some() {
            &mut accepted
        } else {
            &mut rejected
        }) += 1;
        let ours = parse_text(text).ok().map(|expr| show(&expr));
        if ours == expected {
            continue;
        }
        let known = DEVIATIONS.iter().find(|(part, _)| text.contains(part));
        if let (Some((part, _)), None) = (known, &expected) {
            unused.retain(|other| other != part);
        } else {
            differences.push(format!(
                "{text}\n  ours      {ours:?}\n  reference {expected:?}"
            ));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    assert!(unused.is_empty(), "no longer needed: {unused:?}");
    assert!(
        accepted > 1500 && rejected > 12_000,
        "{accepted} and {rejected}"
    );
}
