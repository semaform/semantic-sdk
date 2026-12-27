//! Loads every document in `tests/cases` and compares the result with what was
//! written down by hand, and with the verdicts recorded from upstream.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use semaform_model::{Code, Diagnostic, Report, SPEC_COMMIT, load_path};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Codes a document alone cannot cause, or only a huge one can. Unit tests cover
/// these.
const NOT_FROM_DOCUMENTS: [Code; 6] = [
    Code::ReadFailed,
    Code::InvalidUtf8,
    Code::InputTooLarge,
    Code::TooDeep,
    Code::TooManyNodes,
    Code::TooManyBytes,
];

struct Case {
    name: String,
    path: PathBuf,
    expected: Value,
    upstream: BTreeMap<String, String>,
}

fn read_json(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn cases() -> Vec<Case> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases");
    let recorded = read_json(&folder.join("upstream.json"));
    assert_eq!(recorded["recorded_with"]["commit"], SPEC_COMMIT);
    let mut cases = Vec::new();
    for entry in fs::read_dir(&folder).expect("the cases") {
        let path = entry.expect("an entry").path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let is_model = name.ends_with(".yaml") || name.ends_with(".json");
        if !is_model || name == "upstream.json" || name.ends_with(".expect.json") {
            continue;
        }
        let mut upstream: BTreeMap<String, String> =
            serde_json::from_value(recorded["cases"][&name].clone())
                .unwrap_or_else(|_| panic!("{name} is not in upstream.json; record it again"));
        let digest = Sha256::digest(fs::read(&path).expect("the case"));
        let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            upstream.remove("sha256").as_ref(),
            Some(&digest),
            "{name} has changed; record upstream.json again"
        );
        cases.push(Case {
            expected: read_json(&path.with_extension("expect.json")),
            name,
            path,
            upstream,
        });
    }
    let recorded = recorded["cases"].as_object().unwrap().len();
    assert_eq!(
        cases.len(),
        recorded,
        "upstream.json has cases that are gone"
    );
    cases
}

fn describe(diagnostic: &Diagnostic) -> Value {
    let start = diagnostic.span.expect("a span").start;
    let mut described = json!({
        "code": diagnostic.code.as_str(),
        "severity": diagnostic.severity.to_string(),
        "line": start.line,
        "column": start.column,
        "path": diagnostic.path.as_ref().map(ToString::to_string).filter(|p| !p.is_empty()),
    });
    if !diagnostic.related.is_empty() {
        let place = |r: &semaform_model::Related| json!({ "line": r.span.start.line, "column": r.span.start.column });
        described["related"] = diagnostic.related.iter().map(place).collect();
    }
    described
}

fn load(case: &Case) -> (bool, Report) {
    match load_path(&case.path) {
        Ok(loaded) => (true, loaded.report),
        Err(error) => (false, error.report),
    }
}

#[test]
fn cases_give_the_expected_diagnostics() {
    for case in cases() {
        let (loads, report) = load(&case);
        let found: Vec<_> = report.diagnostics.iter().map(describe).collect();
        assert_eq!(json!(found), case.expected["diagnostics"], "{}", case.name);
        assert_eq!((report.omitted_errors, report.omitted_warnings), (0, 0));
        let verdict = if loads { "valid" } else { "invalid" };
        assert_eq!(verdict, case.expected["loader"], "{}", case.name);
    }
}

#[test]
fn differences_from_upstream_are_explained() {
    for case in cases() {
        let accepted = case.expected["loader"] == "valid";
        let explained = case.expected["reason"].is_string();
        let rejected_by: Vec<_> = case
            .upstream
            .iter()
            .filter(|(_, verdict)| *verdict == "invalid")
            .map(|(stage, _)| stage.as_str())
            .collect();
        let name = &case.name;
        if accepted && !rejected_by.is_empty() {
            let is_yaml = case.path.extension().is_some_and(|e| e == "yaml");
            assert!(
                is_yaml && explained && rejected_by == ["syntax"],
                "{name} loads, but upstream rejects it: {rejected_by:?}"
            );
        } else if !accepted && rejected_by.is_empty() {
            assert!(
                explained,
                "{name} needs a reason, because upstream accepts it"
            );
        } else {
            assert!(!explained, "{name} has a reason but no difference");
        }
    }
}

#[test]
fn every_code_a_document_can_cause_has_a_case() {
    let covered: BTreeSet<Code> = cases()
        .iter()
        .flat_map(|case| load(case).1.diagnostics)
        .map(|diagnostic| diagnostic.code)
        .chain(NOT_FROM_DOCUMENTS)
        .collect();
    let missing: Vec<_> = Code::ALL.iter().filter(|c| !covered.contains(c)).collect();
    assert_eq!(missing, Vec::<&Code>::new());
}
