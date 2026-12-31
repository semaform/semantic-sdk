//! What parts of a metric give for a group without rows.

use super::context::CallKind;
use super::function::{
    Function, Kind, OverNoRows, Signature, is_zero_number, signature, signature_of,
};
use super::metric::EmptyInput;
use super::model::Stage;
use super::parts::Role;
use super::types::{Family, Nullability};
use super::walk::Walk;
use crate::resolve::ids::MetricId;
use crate::resolve::resolved::Target;
use crate::tree::{ArithmeticOp, Call, Expr, ExprKind, Literal, LiteralType, TypedLiteral};

/// Whether computing a part over no rows could fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Failure {
    Never,
    /// Whoever evaluates it finds out.
    Possible,
    /// It depends on a definition that was not read.
    Unknown,
}

/// What is known about a part over no rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Empty {
    /// The value if nothing fails.
    value: EmptyInput,
    /// Of the part itself or of anything in it.
    failure: Failure,
    /// Of the constants in it. A warehouse can compute those before it reads any row, even
    /// inside an aggregate.
    of_constants: Failure,
    /// Whether no row is read, also not by a field in it that has no window.
    is_constant: bool,
    is_literal: bool,
}

impl Empty {
    /// Of a metric that was not read.
    pub(super) const UNREAD: Self = Self {
        value: EmptyInput::Unknown,
        failure: Failure::Unknown,
        of_constants: Failure::Never,
        is_constant: false,
        is_literal: false,
    };

    fn certain(value: EmptyInput) -> Self {
        Self {
            value,
            failure: Failure::Never,
            of_constants: Failure::Never,
            is_constant: false,
            is_literal: false,
        }
    }

    /// Whether a constant in it can fail.
    pub(super) fn of_constants(self) -> Failure {
        self.of_constants
    }

    /// What a consumer may rely on. If anything can fail, no value is certain.
    pub(super) fn public(self) -> EmptyInput {
        match (self.failure, self.value) {
            (Failure::Unknown, _) => EmptyInput::Unknown,
            (Failure::Possible, EmptyInput::Null | EmptyInput::Zero) => EmptyInput::Evaluate,
            (_, value) => value,
        }
    }

    fn is_null(self) -> bool {
        self.value == EmptyInput::Null
    }

    fn is_zero(self) -> bool {
        self.value == EmptyInput::Zero
    }

    fn can_divide(self) -> bool {
        self.is_null() || (self.is_literal && !self.is_zero())
    }
}

/// A value that any of these could decide.
fn any_of(items: &[Empty]) -> EmptyInput {
    if items.iter().any(|it| it.value == EmptyInput::Unknown) {
        EmptyInput::Unknown
    } else {
        EmptyInput::Evaluate
    }
}

/// The value of something that gives null for null.
fn null_for_null(items: &[Empty]) -> EmptyInput {
    if items.iter().any(|it| it.is_null()) {
        EmptyInput::Null
    } else {
        any_of(items)
    }
}

/// For each part of a metric.
pub(super) fn all(walk: &Walk<'_>) -> Vec<Empty> {
    let mut found = vec![Empty::UNREAD; walk.parts.len()];
    // What a part contains comes after it.
    for index in (0..walk.parts.len()).rev() {
        let empty = one(walk, index, &found);
        if let Some(place) = found.get_mut(index) {
            *place = empty;
        }
    }
    found
}

fn one(walk: &Walk<'_>, index: usize, found: &[Empty]) -> Empty {
    let Some(part) = walk.parts.get(index) else {
        return Empty::UNREAD;
    };
    let inside: Vec<(Role, usize, Empty)> = walk
        .inside(index)
        .into_iter()
        .filter_map(|(role, parts)| Some((role, parts.start, *found.get(parts.start)?)))
        .collect();
    let items: Vec<Empty> = inside.iter().map(|it| it.2).collect();
    let worst = |of: fn(&Empty) -> Failure| items.iter().map(of).max().unwrap_or(Failure::Never);
    let mut of_constants = worst(|it| it.of_constants);

    // The value, and whether the part itself can fail.
    let (value, own) = match part.expr.kind() {
        ExprKind::Call(call) => match CallKind::of(call) {
            CallKind::Aggregate => {
                // Nothing in it is computed for a row, so only its constants can fail.
                return Empty {
                    failure: of_constants,
                    of_constants,
                    ..Empty::certain(of_aggregate(call))
                };
            }
            CallKind::Agg => {
                let name = inside.first().and_then(|it| walk.parts.get(it.1));
                return of_agg(walk, name.map(|it| it.expr));
            }
            CallKind::Window | CallKind::WindowWithoutOver | CallKind::Unknown => {
                return Empty {
                    of_constants,
                    ..Empty::UNREAD
                };
            }
            CallKind::Scalar => match signature_of(&call.name) {
                Some(signature) => of_scalar(walk, signature, &inside),
                None => return Empty::UNREAD,
            },
        },
        ExprKind::Position(_) => match signature("POSITION") {
            Some(signature) => of_scalar(walk, signature, &inside),
            None => return Empty::UNREAD,
        },
        // It belongs to a row, and there is none. But a field can have a constant.
        ExprKind::Name(_) => {
            let field = match walk.target(part.expr) {
                Some(Target::Field(id)) => walk.known.field(*id),
                _ => None,
            };
            return Empty {
                failure: Failure::Never,
                of_constants: field.map_or(Failure::Never, |it| it.of_constants),
                is_constant: field.is_some_and(|it| it.stage() == Some(Stage::Constant)),
                ..Empty::UNREAD
            };
        }
        ExprKind::Literal(literal) => {
            return Empty {
                is_literal: true,
                is_constant: true,
                ..Empty::certain(match literal {
                    Literal::Null => EmptyInput::Null,
                    Literal::Number(number) if is_zero_number(number.as_ref()) => EmptyInput::Zero,
                    _ => EmptyInput::Evaluate,
                })
            };
        }
        ExprKind::Sign(_) => {
            // A literal stays one.
            if let Some(it) = items.first().filter(|it| it.is_literal) {
                return *it;
            }
            (null_for_null(&items), Failure::Never)
        }
        ExprKind::Chain(chain) => {
            let ops = || chain.rest.iter().map(|it| it.op);
            // `1 / 0` in `1 / 0 * amount` is a constant too.
            let constants = items.iter().take_while(|it| it.is_constant).count();
            if let Some(start @ [_, _, ..]) = items.get(..constants) {
                of_constants = of_constants.max(of_chain(ops(), start).1);
            }
            of_chain(ops(), &items)
        }
        ExprKind::TypedLiteral(literal) => {
            let own = if is_valid(literal) {
                Failure::Never
            } else {
                Failure::Possible
            };
            (EmptyInput::Evaluate, own)
        }
        ExprKind::Not(_) | ExprKind::Comparison(_) | ExprKind::Like(_) => {
            (null_for_null(&items), Failure::Never)
        }
        // Null only for the value that is looked at. `1 BETWEEN NULL AND 0` is false.
        ExprKind::Between(_) | ExprKind::InList(_) => {
            let is_null = items.first().is_some_and(|it| it.is_null());
            let value = if is_null {
                EmptyInput::Null
            } else {
                any_of(&items)
            };
            (value, Failure::Never)
        }
        ExprKind::Cast(cast) => {
            let is_null = items.iter().any(|it| it.is_null());
            let own = if is_null || cast.null_on_failure {
                Failure::Never
            } else {
                Failure::Possible
            };
            (null_for_null(&items), own)
        }
        ExprKind::Extract(_) => {
            let is_null = items.iter().any(|it| it.is_null());
            let own = if is_null {
                Failure::Never
            } else {
                Failure::Possible
            };
            (null_for_null(&items), own)
        }
        _ => (any_of(&items), Failure::Never),
    };
    let (conversion, of_constant) = conversion(walk, &compared(part.expr, &inside));
    let own = own.max(conversion);
    of_constants = of_constants.max(of_constant);
    let failure = own.max(worst(|it| it.failure));
    let is_constant = items.iter().all(|it| it.is_constant);
    Empty {
        value,
        failure,
        of_constants: if is_constant {
            of_constants.max(failure)
        } else {
            of_constants
        },
        is_constant,
        is_literal: false,
    }
}

/// The values directly inside a part that it compares with each other.
fn compared(expr: &Expr, inside: &[(Role, usize, Empty)]) -> Vec<(usize, Empty)> {
    let values = inside.iter().map(|it| (it.1, it.2));
    match expr.kind() {
        ExprKind::Comparison(_)
        | ExprKind::IsDistinctFrom(_)
        | ExprKind::Between(_)
        | ExprKind::InList(_) => values.collect(),
        ExprKind::Call(call)
            if signature_of(&call.name).is_some_and(|it| it.function == Function::Nullif) =>
        {
            values.collect()
        }
        // The operand, then a condition and a result for each branch, and the other result.
        ExprKind::Case(case) if case.operand.is_some() => values
            .take(1 + 2 * case.branches.len())
            .enumerate()
            .filter(|(at, _)| *at == 0 || at % 2 == 1)
            .map(|(_, it)| it)
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether converting a compared string to the family of another value can fail, first for the
/// part itself and then for its constants.
///
/// A value whose family is not known can be a string, or need one to be converted. For
/// constants that is left to `RequirementKind::Comparable` and `OneFamily`, or `status = 'a'`
/// would be uncertain in every filter where `status` has no declared type.
fn conversion(walk: &Walk<'_>, compared: &[(usize, Empty)]) -> (Failure, Failure) {
    // The family that strings are converted to. There is only one, or the types are refused.
    let mut target = None;
    let mut unknown = 0;
    for (index, _) in compared {
        match walk.family(*index) {
            Some(Family::String) => {}
            Some(family) => target = target.or(Some(family)),
            None if walk.is_only_null(*index) => {}
            None => unknown += 1,
        }
    }
    let mut found = (Failure::Never, Failure::Never);
    for (index, it) in compared {
        let family = walk.family(*index);
        // Null is converted to null, and zero is a number.
        let is_null = it.is_null() || walk.is_only_null(*index);
        if is_null || it.is_zero() || family.is_some_and(|it| it != Family::String) {
            continue;
        }
        let text = match walk.parts.get(*index).map(|it| it.expr.kind()) {
            Some(ExprKind::Literal(Literal::String(text))) => text.as_str(),
            _ => "",
        };
        let fails_for_target = match target {
            None => false,
            Some(Family::Date) => !is_date(text),
            Some(Family::Time) => !is_time(text),
            Some(_) => true,
        };
        let others_unknown = unknown - usize::from(family.is_none());
        if fails_for_target || others_unknown > 0 {
            found.0 = Failure::Possible;
        }
        if fails_for_target && it.is_constant && family.is_some() {
            found.1 = Failure::Possible;
        }
    }
    found
}

fn of_aggregate(call: &Call) -> EmptyInput {
    let Some(Kind::Aggregate(aggregate)) = signature_of(&call.name).map(|it| it.kind) else {
        return EmptyInput::Unknown;
    };
    match aggregate.over_no_rows {
        OverNoRows::Null => EmptyInput::Null,
        OverNoRows::Zero => EmptyInput::Zero,
        OverNoRows::Unknown => EmptyInput::Unknown,
    }
}

/// Whether the text is surely a date, time or timestamp. Other forms may be too, but that
/// is up to the warehouse.
fn is_valid(literal: &TypedLiteral) -> bool {
    let text = literal.value.as_str();
    match literal.literal_type {
        LiteralType::Date => is_date(text),
        LiteralType::Time => is_time(text),
        LiteralType::Timestamp | LiteralType::TimestampNtz => match text.split_once([' ', 'T']) {
            Some((date, time)) => is_date(date) && is_time(time),
            None => is_date(text),
        },
    }
}

/// `2024-02-29`
fn is_date(text: &str) -> bool {
    let Some([year, month, day]) = numbers(text, '-', [4, 2, 2]) else {
        return false;
    };
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if is_leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return false,
    };
    year > 0 && (1..=days).contains(&day)
}

/// `23:59:59`, and up to six digits after a point.
fn is_time(text: &str) -> bool {
    let (time, fraction) = text.split_once('.').unwrap_or((text, "0"));
    let has_fraction = (1..=6).contains(&fraction.len());
    let is_fraction = has_fraction && fraction.bytes().all(|it| it.is_ascii_digit());
    let parts = numbers(time, ':', [2, 2, 2]);
    is_fraction
        && parts.is_some_and(|[hour, minute, second]| hour < 24 && minute < 60 && second < 60)
}

/// Three numbers with exactly these many digits.
fn numbers(text: &str, separator: char, digits: [usize; 3]) -> Option<[u32; 3]> {
    let mut parts = text.split(separator);
    let mut found = [0; 3];
    for (place, digits) in found.iter_mut().zip(digits) {
        let part = parts.next()?;
        let is_number = part.len() == digits && part.bytes().all(|it| it.is_ascii_digit());
        *place = part.parse().ok().filter(|_| is_number)?;
    }
    parts.next().is_none().then_some(found)
}

/// A metric keeps what it gives and whether it can fail. A measure of the source was not
/// read.
fn of_agg(walk: &Walk<'_>, name: Option<&Expr>) -> Empty {
    match name.and_then(|it| walk.target(it)) {
        Some(Target::DatasetMetric(id)) => walk
            .known
            .metric(MetricId::Dataset(*id))
            .map_or(Empty::UNREAD, |it| it.outcome.empty()),
        _ => Empty::UNREAD,
    }
}

fn of_chain(ops: impl Iterator<Item = ArithmeticOp>, items: &[Empty]) -> (EmptyInput, Failure) {
    let [first, rest @ ..] = items else {
        return (EmptyInput::Unknown, Failure::Unknown);
    };
    let (mut left, mut own) = (*first, Failure::Never);
    for (op, right) in ops.zip(rest) {
        let both = [left, *right];
        let value = match op {
            ArithmeticOp::Add | ArithmeticOp::Subtract | ArithmeticOp::Multiply
                if both.iter().all(|it| it.is_zero()) =>
            {
                EmptyInput::Zero
            }
            _ => null_for_null(&both),
        };
        if matches!(op, ArithmeticOp::Divide | ArithmeticOp::Remainder) && !right.can_divide() {
            own = Failure::Possible;
        }
        left = Empty::certain(value);
    }
    (left.value, own)
}

/// `inside` has each argument, but not a unit such as `day`.
fn of_scalar(
    walk: &Walk<'_>,
    signature: &Signature,
    inside: &[(Role, usize, Empty)],
) -> (EmptyInput, Failure) {
    let items: Vec<Empty> = inside.iter().map(|it| it.2).collect();
    let value = match (signature.function, items.as_slice()) {
        (Function::Coalesce, _) => first_of(walk, inside),
        (Function::ZeroIfNull, [it]) if it.is_null() || it.is_zero() => EmptyInput::Zero,
        (Function::NullIfZero, [it]) if it.is_null() || it.is_zero() => EmptyInput::Null,
        (Function::Nullif, [a, b]) if a.is_null() || (a.is_zero() && b.is_zero()) => {
            EmptyInput::Null
        }
        _ if signature.null_for_null => null_for_null(&items),
        _ => any_of(&items),
    };
    let own = match signature.function {
        Function::Coalesce
        | Function::Nvl2
        | Function::If
        | Function::Nullif
        | Function::ZeroIfNull
        | Function::NullIfZero
        | Function::Greatest
        | Function::Least => Failure::Never,
        // A null dividend is not enough: `NULL % 0` can fail.
        Function::Mod => match items.get(1) {
            Some(divisor) if divisor.can_divide() => Failure::Never,
            _ => Failure::Possible,
        },
        _ if signature.null_for_null && value == EmptyInput::Null => Failure::Never,
        _ => Failure::Possible,
    };
    (value, own)
}

/// The first value that is not null.
fn first_of(walk: &Walk<'_>, inside: &[(Role, usize, Empty)]) -> EmptyInput {
    let mut rest = inside.iter().skip_while(|it| it.2.is_null()).peekable();
    match rest.peek() {
        None => return EmptyInput::Null,
        Some(it) if it.2.is_zero() => return EmptyInput::Zero,
        Some(_) => {}
    }
    // The value is one of these, up to the first that is there for certain.
    let mut possible = Vec::new();
    for (_, index, empty) in rest {
        possible.push(*empty);
        if empty.is_zero() || walk.nullability(*index) == Nullability::NonNull {
            break;
        }
    }
    any_of(&possible)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_times() {
        for (is, text, expected) in [
            (is_date as fn(&str) -> bool, "2024-02-29", true),
            (is_date, "2000-02-29", true),
            (is_date, "1900-02-29", false),
            (is_date, "2023-02-29", false),
            (is_date, "2024-04-31", false),
            (is_date, "2024-12-31", true),
            (is_date, "2024-13-01", false),
            (is_date, "2024-00-10", false),
            (is_date, "2024-01-00", false),
            (is_date, "0000-01-01", false),
            (is_date, "2024-1-1", false),
            (is_date, "2024-01-01-01", false),
            (is_date, "+024-01-01", false),
            (is_date, "", false),
            (is_time, "00:00:00", true),
            (is_time, "23:59:59.123456", true),
            (is_time, "24:00:00", false),
            (is_time, "10:60:00", false),
            (is_time, "10:00:60", false),
            (is_time, "10:00", false),
            (is_time, "10:00:00.", false),
            (is_time, "10:00:00.1234567", false),
        ] {
            assert_eq!(is(text), expected, "{text}");
        }
    }

    /// No public answer shows this, since the metric and the sum are apart.
    #[test]
    fn a_metric_that_can_fail_keeps_a_sum_uncertain() {
        let risky = Empty {
            failure: Failure::Possible,
            ..Empty::certain(EmptyInput::Null)
        };
        assert_eq!(risky.public(), EmptyInput::Evaluate);
        let null = Empty::certain(EmptyInput::Null);
        let (value, own) = of_chain([ArithmeticOp::Add].into_iter(), &[null, risky]);
        assert_eq!((value, own), (EmptyInput::Null, Failure::Never));
        let sum = Empty {
            failure: own.max(risky.failure).max(null.failure),
            ..Empty::certain(value)
        };
        assert_eq!(sum.public(), EmptyInput::Evaluate);
    }

    #[test]
    fn unknown_failures_win() {
        for value in [EmptyInput::Null, EmptyInput::Zero, EmptyInput::Evaluate] {
            let empty = Empty {
                failure: Failure::Unknown,
                ..Empty::certain(value)
            };
            assert_eq!(empty.public(), EmptyInput::Unknown);
        }
    }
}
