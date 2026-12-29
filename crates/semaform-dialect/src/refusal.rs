//! Why an expression is not written.

use std::fmt;

use semaform_expr::{ExprId, Owner};
use semaform_model::Span;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "for `render`, which is not here yet")
)]
const MAX_REFUSALS: usize = 20;

macro_rules! codes {
    ($($(#[$doc:meta])* $name:ident = $text:literal,)*) => {
        /// A stable code, the same for every warehouse. It is never reused for another
        /// meaning.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[non_exhaustive]
        pub enum Code {
            $($(#[$doc])* $name,)*
        }

        impl Code {
            /// Every code, in order.
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            /// The code as printed, such as `DIA001`.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$name => $text,)*
                }
            }
        }
    };
}

codes! {
    /// The warehouse has no equivalent, or none is established.
    NoEquivalent = "DIA001",
    /// The types in the warehouse do not allow this.
    WrongType = "DIA002",
    /// The source has no such column or name, or it cannot be used.
    UnknownName = "DIA003",
    /// There is only text for single dialects.
    DialectOnly = "DIA004",
    /// The metric is blocked, so no query can use it.
    BlockedMetric = "DIA005",
    /// The SQL would be too long.
    TooLong = "DIA006",
    /// A literal is not valid or has no exact form.
    BadLiteral = "DIA007",
    /// The field or metric is not from this model.
    UnknownOwner = "DIA008",
    /// The number would be too inexact here.
    TooInexact = "DIA009",
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One reason why an expression is not written.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Refusal {
    pub code: Code,
    /// The field or metric whose expression it is.
    pub owner: Owner,
    /// The part at fault. `None` if it is the whole owner, such as one without portable SQL.
    pub part: Option<ExprId>,
    /// The place in the document.
    pub place: Option<Span>,
    pub message: String,
    pub hint: Option<String>,
}

impl fmt::Display for Refusal {
    /// Writes one line, without the hint.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(place) = self.place {
            write!(f, "{}:{}: ", place.start.line, place.start.column)?;
        }
        write!(f, "{}: {}", self.code, self.message)
    }
}

/// Why an expression is not written, in the order of its text.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Refused {
    /// At least one, and at most 20.
    pub refusals: Vec<Refusal>,
    /// How many more there are.
    pub omitted: usize,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, refusal) in self.refusals.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "{refusal}")?;
            if let Some(hint) = &refusal.hint {
                write!(f, "\n  hint: {hint}")?;
            }
        }
        match self.omitted {
            0 => Ok(()),
            more => write!(f, "\n{more} more"),
        }
    }
}

impl std::error::Error for Refused {}

/// Collects refusals.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "for `render`, which is not here yet")
)]
#[derive(Debug, Default)]
pub(crate) struct Refusals(Vec<Refusal>);

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "for `render`, which is not here yet")
)]
impl Refusals {
    /// Adds one, unless the same part has it already.
    pub(crate) fn push(&mut self, refusal: Refusal) {
        let same = |it: &Refusal| {
            (it.code, it.owner, it.part) == (refusal.code, refusal.owner, refusal.part)
        };
        if !self.0.iter().any(same) {
            self.0.push(refusal);
        }
    }

    /// `None` if nothing was refused.
    pub(crate) fn into_refused(self) -> Option<Refused> {
        let mut refusals = self.0;
        refusals.sort_by_key(|it| it.place.map(|place| place.start.offset));
        let omitted = refusals.len().saturating_sub(MAX_REFUSALS);
        refusals.truncate(MAX_REFUSALS);
        (!refusals.is_empty()).then_some(Refused { refusals, omitted })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use semaform_expr::{CheckedModel, ResolvedExpression, check, resolve};
    use semaform_model::{Format, load_str};

    use super::*;

    /// A field that adds 25 columns.
    fn model() -> CheckedModel {
        let columns: Vec<_> = (10..35).map(|it| format!("c{it}")).collect();
        let text = format!(
            "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: t\n    source: s.t\n    \
             fields:\n      - {{name: f, expression: {{sql: \"{}\"}}}}\n",
            columns.join(" + ")
        );
        let model = load_str("m.yaml", &text, Format::Yaml)
            .expect("loads")
            .model;
        let resolved = resolve(Arc::new(model)).expect("resolves").model;
        check(resolved).expect("checks").model
    }

    fn refusals(model: &CheckedModel) -> Vec<Refusal> {
        let field = model.resolved().fields().next().expect("a field");
        let owner = Owner::Field(field);
        let expression = model.resolved().field_expression(field);
        let Some(ResolvedExpression::Portable(sql)) = expression else {
            panic!("{expression:?}");
        };
        let names = sql.references().iter().map(|it| &it.name);
        names
            .map(|name| {
                let part = model.expr_id(owner, name);
                Refusal {
                    code: Code::WrongType,
                    owner,
                    part,
                    place: part.and_then(|it| model.place(it)),
                    message: format!("at {}", name.range().start),
                    hint: None,
                }
            })
            .collect()
    }

    #[test]
    fn refusals_are_ordered_and_limited() {
        let all = refusals(&model());
        let mut list = Refusals::default();
        all.iter().rev().cloned().for_each(|it| list.push(it));
        // The same again changes nothing, but another code does.
        list.push(all[0].clone());
        let refused = list.into_refused().expect("refusals");
        assert_eq!(refused.refusals, all[..20]);
        assert_eq!(refused.omitted, 5);
        let mut list = Refusals::default();
        list.push(all[0].clone());
        list.push(Refusal {
            code: Code::BadLiteral,
            ..all[0].clone()
        });
        assert_eq!(list.into_refused().map(|it| it.refusals.len()), Some(2));
        assert_eq!(Refusals::default().into_refused(), None);
    }

    #[test]
    fn refusals_are_shown_in_lines() {
        let mut all = refusals(&model());
        all.truncate(2);
        all[1].hint = Some("write less".to_owned());
        let place = all[0].place.expect("a place").start;
        let next = all[1].place.expect("a place").start;
        let refused = Refused {
            refusals: all,
            omitted: 5,
        };
        let expected = format!(
            "{}:{}: DIA002: at 0\n{}:{}: DIA002: at 6\n  hint: write less\n5 more",
            place.line, place.column, next.line, next.column
        );
        assert_eq!(refused.to_string(), expected);
    }

    #[test]
    fn codes_are_numbered() {
        for (index, code) in Code::ALL.iter().enumerate() {
            assert_eq!(code.as_str(), format!("DIA{:03}", index + 1));
        }
        assert_eq!(Code::ALL.len(), 9);
    }
}
