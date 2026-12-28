//! Whole documents, each with the diagnostics it should give.
//!
//! A document in `tests/names` starts with comments: `#! EXP020 12:16` for each expected
//! diagnostic, ordered by place, or `#! ok`. `#! differs: reason` says that the upstream
//! validator finds nothing where we find something, or the other way around. Its results
//! come from `tests/tools/record_names.py`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use semaform_expr::{Diagnostic, Report, resolve};
use semaform_model::load_path;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn documents() -> Vec<PathBuf> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/names");
    let entries = fs::read_dir(folder).expect("the folder");
    let mut found: Vec<_> = entries
        .map(|entry| entry.expect("an entry").path())
        .collect();
    found.retain(|path| path.extension().is_some_and(|it| it == "yaml"));
    found.sort();
    assert!(found.len() > 10);
    found
}

fn examples() -> PathBuf {
    let models = Path::new(env!("CARGO_MANIFEST_DIR")).join("../semaform-model");
    models.join("tests/fixtures/ossie-f04ba81/examples")
}

/// The `#!` lines, without the mark.
fn header(path: &Path) -> Vec<String> {
    let text = fs::read_to_string(path).expect("a readable document");
    let lines = text.lines().map_while(|line| line.strip_prefix("#! "));
    lines.map(str::to_owned).collect()
}

fn report(path: &Path) -> Report {
    let loaded = load_path(path).unwrap_or_else(|error| panic!("{error}"));
    match resolve(Arc::new(loaded.model)) {
        Ok(resolved) => resolved.report,
        Err(error) => error.report,
    }
}

fn line(diagnostic: &Diagnostic) -> String {
    let start = diagnostic.span.start;
    format!("{} {}:{}", diagnostic.code, start.line, start.column)
}

#[test]
fn documents_give_the_expected_diagnostics() {
    for path in documents() {
        let mut expected = header(&path);
        assert!(!expected.is_empty(), "{} has no header", path.display());
        expected.retain(|line| line != "ok" && !line.starts_with("differs: "));
        let report = report(&path);
        let found: Vec<_> = report.diagnostics.iter().map(line).collect();
        assert_eq!(found, expected, "{}\n{report:#?}", path.display());
    }
}

/// Compares only whether anything is found. For now, upstream warns about some unknown
/// names that are errors here.
#[test]
fn upstream_agrees() {
    let recorded = include_str!("names/upstream.json");
    let recorded: Value = serde_json::from_str(recorded).expect("valid JSON");
    let recorded = recorded["documents"].as_object().expect("the documents");
    assert_eq!(recorded.len(), documents().len());
    for path in documents() {
        let name = path.file_name().and_then(|it| it.to_str()).expect("a name");
        let mut upstream = recorded.get(name).cloned().unwrap_or_default();
        let hash = Sha256::digest(fs::read(&path).expect("a readable document"));
        let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            upstream["sha256"], hash,
            "{name} has changed: record it again"
        );
        let checks = upstream.as_object_mut().expect("the results");
        checks.remove("sha256");
        assert_eq!(checks.len(), 6);
        let finds_something = checks.values().any(|it| it != "valid");
        let is_same = finds_something != report(&path).diagnostics.is_empty();
        let is_marked = header(&path).iter().any(|it| it.starts_with("differs: "));
        assert_ne!(is_same, is_marked, "{name}: {checks:?}");
    }
}

#[test]
fn upstream_examples_resolve() {
    let mut count = 0;
    for entry in fs::read_dir(examples()).expect("the examples") {
        let path = entry.expect("an entry").path();
        if path
            .extension()
            .is_some_and(|it| it == "yaml" || it == "json")
        {
            let found = report(&path);
            assert_eq!(found, Report::default(), "{}", path.display());
            count += 1;
        }
    }
    assert_eq!(count, 8);
}
