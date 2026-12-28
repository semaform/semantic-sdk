//! Collects diagnostics within the limits.

use semaform_model::Severity;

use crate::error::{Diagnostic, Report};

#[derive(Debug)]
pub(crate) struct Sink {
    max_errors: usize,
    max_warnings: usize,
    errors: usize,
    warnings: usize,
    kept: Vec<Diagnostic>,
}

impl Sink {
    pub(crate) fn new(max_errors: usize, max_warnings: usize) -> Self {
        Self {
            max_errors,
            max_warnings,
            errors: 0,
            warnings: 0,
            kept: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, diagnostic: Diagnostic) {
        let (count, max) = match diagnostic.severity {
            Severity::Error => (&mut self.errors, self.max_errors),
            Severity::Warning => (&mut self.warnings, self.max_warnings),
        };
        *count += 1;
        if *count <= max {
            self.kept.push(diagnostic);
        }
    }

    pub(crate) fn extend(&mut self, diagnostics: impl IntoIterator<Item = Diagnostic>) {
        diagnostics.into_iter().for_each(|it| self.push(it));
    }

    /// Whether any error was found, including omitted ones.
    pub(crate) fn failed(&self) -> bool {
        self.errors > 0
    }

    /// Everything kept, by place in the document and then code.
    pub(crate) fn finish(mut self) -> Report {
        self.kept.sort_by_key(|it| (it.span.start.offset, it.code));
        Report {
            diagnostics: self.kept,
            omitted_errors: self.errors.saturating_sub(self.max_errors),
            omitted_warnings: self.warnings.saturating_sub(self.max_warnings),
        }
    }
}
