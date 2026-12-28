//! Whole documents, each with the diagnostics it should give.
//!
//! A document in `tests/names` starts with comments: `#! EXP020 12:16` for each expected
//! diagnostic, ordered by place, or `#! ok`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use semaform_expr::{Diagnostic, Report, resolve};
use semaform_model::load_path;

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
