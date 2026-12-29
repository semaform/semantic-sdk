//! Reports numbers that cannot be calculated or used.

use semaform_expr::{Arguments, ExprKind, Function};

use super::dialect::Dialect;
use super::error::Error;
use super::exact::{MAX_DIGITS, TooWide};
use super::value::Value;
use super::walk::{At, Made, Stop, Walk};
use crate::refusal::Code;

/// How many digits a floating-point number keeps.
pub(crate) const DOUBLE_DIGITS: u8 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
}

/// Why something cannot be calculated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    /// This operand is no number, or has the wrong kind.
    WrongType(Side),
    /// This operand has more digits than floating point keeps.
    TooPrecise(Side),
    /// This operand has to be exact.
    Inexact(Side),
    /// The result would be too far from the exact one.
    TooInexact,
    /// There is no type with enough digits.
    TooWide,
    /// It is not known how to write this.
    Unknown,
}

impl From<TooWide> for Problem {
    fn from(_: TooWide) -> Self {
        Self::TooWide
    }
}

impl<D: Dialect> Walk<'_, D> {
    /// Reports why something cannot be calculated.
    pub(crate) fn not_calculated(
        &mut self,
        problem: Problem,
        at: At<'_>,
        left: At<'_>,
        right: At<'_>,
        hint: Option<String>,
    ) -> Stop {
        let operand = |side| match side {
            Side::Left => left,
            Side::Right => right,
        };
        let text = self.short(at);
        match problem {
            Problem::WrongType(side) => {
                let text = self.short(operand(side));
                let message = format!("`{text}` is no number that can be used here");
                self.refuse(operand(side), Code::WrongType, message, hint)
            }
            Problem::TooPrecise(side) => self.too_precise(operand(side)),
            Problem::Inexact(side) => {
                let text = self.short(operand(side));
                let message = format!("`{text}` is not exact, and has to be here");
                self.refuse(operand(side), Code::TooInexact, message, hint)
            }
            Problem::TooInexact => {
                let message = format!("`{text}` could be off by more than 0.000001");
                self.refuse(at, Code::TooInexact, message, hint)
            }
            Problem::TooWide => self.too_wide(at, hint),
            Problem::Unknown => {
                self.no_equivalent(at, format!("`{text}` cannot be written for {}", D::NAME))
            }
        }
    }

    /// Refuses a number that is not exact, where a small error could change everything.
    pub(crate) fn exact(&mut self, value: &Value<D>, at: At<'_>) -> Made<()> {
        let is_accepted = match value.error {
            Error::None => true,
            Error::Floating => !value.is_float_by_function,
            Error::AtMost(_) | Error::Estimate => false,
        };
        if is_accepted {
            return Ok(());
        }
        let text = self.short(at);
        let mut hint = None;
        let message = match value.error {
            Error::None | Error::Floating => {
                let full = self.text(at);
                hint = Some(format!("accept that with `CAST({full} AS DOUBLE)`"));
                format!("`{text}` is calculated in floating point, and an exact number is needed")
            }
            Error::AtMost(bound) => {
                format!("`{text}` can be off by {bound}, and an exact number is needed here")
            }
            Error::Estimate => {
                hint = Some(self.exact_instead(at));
                format!("`{text}` is an estimate, and an exact number is needed here")
            }
        };
        Err(self.refuse(at, Code::TooInexact, message, hint))
    }

    /// There is no type with enough digits for an operation.
    pub(crate) fn too_wide(&mut self, at: At<'_>, hint: Option<String>) -> Stop {
        let text = self.short(at);
        let message = format!(
            "`{text}` can have too many digits for this, because {} has at most {MAX_DIGITS} \
             for a number",
            D::NAME
        );
        self.refuse(at, Code::WrongType, message, hint)
    }

    /// A rounded number that would become a floating-point number.
    pub(crate) fn inexact_double(&mut self, at: At<'_>) -> Stop {
        let text = self.short(at);
        let message =
            format!("`{text}` was rounded, and a small number can lose all of its digits by that");
        let hint = "calculate it in floating point from the start: cast what is divided or \
                    multiplied to `DOUBLE`";
        self.refuse(at, Code::TooInexact, message, Some(hint.to_owned()))
    }

    pub(crate) fn too_precise(&mut self, at: At<'_>) -> Stop {
        let text = self.short(at);
        let message = format!(
            "`{text}` can have more digits than the {DOUBLE_DIGITS} that floating point keeps"
        );
        let hint = format!("accept that with `CAST({} AS DOUBLE)`", self.text(at));
        self.refuse(at, Code::WrongType, message, Some(hint))
    }

    /// What gives the exact number instead of an estimate.
    fn exact_instead(&self, at: At<'_>) -> String {
        if let At::Part(part) = at
            && let ExprKind::Call(call) = part.kind()
            && Function::named(&call.name.value) == Some(Function::ApproxCountDistinct)
            && let Arguments::Ordinary(items) = &call.arguments
            && let [item] = items.as_slice()
            && call.filter.is_none()
        {
            let text = self.text(item.into());
            return format!("count exactly, with `COUNT(DISTINCT {text})`");
        }
        "use `COUNT(DISTINCT …)`, or a percentile that is not an estimate".to_owned()
    }
}
