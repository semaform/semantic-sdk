//! Says what the crates make of documents and expressions, for the scripts in `ossie/`.
//!
//! It reads one JSON object per line, and answers each with one line at once, so that whoever
//! asks knows which input ended the program:
//!
//! ```json
//! {"id": "1", "kind": "document", "path": "a.yaml"}
//! {"id": "2", "kind": "expression", "text": "SUM(x)"}
//! ```

use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead, Write};
use std::num::NonZeroUsize;
use std::panic::catch_unwind;
use std::path::Path;
use std::sync::Arc;

use semaform_expr::{CheckLimits, ResolveLimits, check_with, parse_text, resolve_with};
use semaform_model::{Code, LoadLimits, LoadOptions, Severity, load_path_with};
use serde_json::{Value, json};

/// What was found, and why nothing can be said if that is so.
#[derive(Default)]
struct Found {
    /// How many there are of each code and severity.
    diagnostics: BTreeMap<(&'static str, &'static str), usize>,
    first_error: String,
    not_judged: Option<&'static str>,
}

impl Found {
    fn add(&mut self, code: &'static str, severity: Severity, message: &str) {
        let severity = match severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        if severity == "error" && self.first_error.is_empty() {
            self.first_error = format!("{code}: {message}");
        }
        *self.diagnostics.entry((code, severity)).or_default() += 1;
    }

    fn not_judged(why: &'static str) -> Self {
        Self {
            not_judged: Some(why),
            ..Self::default()
        }
    }

    fn answer(&self, id: &Value) -> Value {
        let (verdict, message) = match self.not_judged {
            Some(why) => ("not judged", why),
            None if self.first_error.is_empty() => ("accepted", ""),
            None => ("refused", self.first_error.as_str()),
        };
        let diagnostics: Vec<_> = match self.not_judged {
            Some(_) => Vec::new(),
            None => self
                .diagnostics
                .iter()
                .map(|((code, severity), count)| json!([code, severity, count]))
                .collect(),
        };
        json!({"id": id, "verdict": verdict, "diagnostics": diagnostics, "message": message})
    }
}

/// Adds what a step reported. The crates have a report each, with the same fields.
macro_rules! add {
    ($found:expr, $report:expr) => {{
        let report = $report;
        for it in &report.diagnostics {
            $found.add(it.code.as_str(), it.severity, &it.message);
        }
        if report.omitted_errors > 0 || report.omitted_warnings > 0 {
            $found.not_judged = Some("too many diagnostics");
        }
    }};
}

fn document(path: &Path) -> Found {
    let mut found = Found::default();
    let limits = LoadLimits::default()
        .with_max_errors(NonZeroUsize::MAX)
        .with_max_warnings(usize::MAX);
    let loaded = match load_path_with(path, &LoadOptions::with_limits(limits)) {
        Ok(loaded) => loaded,
        Err(error) => {
            let mut all = error.report.diagnostics.iter();
            if all.any(|it| it.code == Code::ReadFailed) {
                return Found::not_judged("the file cannot be read");
            }
            add!(found, error.report);
            return found;
        }
    };
    add!(found, loaded.report);
    let limits = ResolveLimits::default()
        .with_max_errors(NonZeroUsize::MAX)
        .with_max_warnings(usize::MAX);
    let resolved = match resolve_with(Arc::new(loaded.model), &limits) {
        Ok(resolved) => resolved,
        Err(error) => {
            add!(found, error.report);
            return found;
        }
    };
    add!(found, resolved.report);
    let limits = CheckLimits::default()
        .with_max_errors(NonZeroUsize::MAX)
        .with_max_warnings(usize::MAX);
    match check_with(resolved.model, &limits) {
        Ok(checked) => add!(found, checked.report),
        Err(error) => add!(found, error.report),
    }
    found
}

fn expression(text: &str) -> Found {
    let mut found = Found::default();
    if let Err(error) = parse_text(text) {
        found.add(error.code.as_str(), Severity::Error, &error.message);
    }
    found
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut output = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?)?;
        let field = |name: &str| {
            let value = request[name].as_str().map(str::to_owned);
            value.ok_or_else(|| format!("a request has no text `{name}`"))
        };
        let id = field("id")?;
        let judged = match field("kind")?.as_str() {
            "document" => {
                let path = field("path")?;
                catch_unwind(move || document(Path::new(&path)))
            }
            "expression" => {
                let text = field("text")?;
                catch_unwind(move || expression(&text))
            }
            other => return Err(format!("there is no kind `{other}`").into()),
        };
        let found = judged.unwrap_or_else(|_| Found::not_judged("a panic"));
        writeln!(output, "{}", found.answer(&json!(id)))?;
        output.flush()?;
    }
    Ok(())
}
