//! Checks calls against the signatures of their functions.

use super::function::{
    Function, Gives, Kind, Need, Nulls, Parameter, Signature, TABLE, signature, signature_of,
};
use super::model::{ExprFacts, Stage};
use super::parts::Role;
use super::types::{Family, Nullability, Typed, ValueType};
use super::walk::{Fit, Operand, Walk, divided, either, facts, holding, of_part};
use crate::error::Code;
use crate::names::{as_written, excerpt};
use crate::tree::{Arguments, Call, Expr, ExprKind, Ident, Literal};

/// The arguments of a call. One is missing if it is a unit of time, which has no value.
struct Given<'a> {
    signature: &'static Signature,
    /// The function in backticks.
    what: String,
    operands: Vec<Option<Operand>>,
    exprs: Vec<&'a Expr>,
}

pub(super) fn call(walk: &mut Walk<'_>, index: usize, expr: &Expr, call: &Call) -> ExprFacts {
    let children = walk.children(index);
    let stage = children
        .iter()
        .fold(Stage::Constant, |stage, it| stage.with(it.1.facts.stage));
    let unknown = facts(Typed::UNKNOWN, Nullability::Unknown, stage);
    let Some(signature) = signature_of(&call.name) else {
        unknown_function(walk, &call.name);
        return unknown;
    };
    let unknown = ExprFacts {
        function: Some(signature.function),
        ..unknown
    };
    let Arguments::Ordinary(items) = &call.arguments else {
        return unknown;
    };
    if !matches!(signature.kind, Kind::Scalar) {
        return unknown;
    }
    if !takes(signature, items.len()) {
        wrong_count(walk, signature, expr, items);
        return unknown;
    }
    let given = Given {
        signature,
        what: format!("`{}`", signature.name),
        operands: arguments(items.len(), children),
        exprs: items.iter().collect(),
    };
    apply(walk, &given, stage)
}

/// `POSITION(a IN b)`, which has the same rules as `POSITION(a, b)`.
pub(super) fn position(walk: &mut Walk<'_>, index: usize) -> ExprFacts {
    let children = walk.children(index);
    let stage = children
        .iter()
        .fold(Stage::Constant, |stage, it| stage.with(it.1.facts.stage));
    let unknown = facts(Typed::UNKNOWN, Nullability::Unknown, stage);
    let position = walk.parts.get(index).map(|it| it.expr.kind());
    let (Some(ExprKind::Position(it)), Some(signature)) = (position, signature("POSITION")) else {
        return unknown;
    };
    let given = Given {
        signature,
        what: "`POSITION`".to_owned(),
        operands: arguments(2, children),
        exprs: vec![&it.needle, &it.haystack],
    };
    apply(walk, &given, stage)
}

fn arguments(count: usize, children: Vec<(Role, Operand)>) -> Vec<Option<Operand>> {
    let mut found = vec![None; count];
    for (role, operand) in children {
        if let Role::Argument(at) = role
            && let Some(place) = found.get_mut(at)
        {
            *place = Some(operand);
        }
    }
    found
}

fn takes(signature: &Signature, count: usize) -> bool {
    count >= signature.least && (signature.repeats_last || count <= signature.parameters.len())
}

/// Checks each argument and gives the facts of the result.
fn apply(walk: &mut Walk<'_>, given: &Given<'_>, stage: Stage) -> ExprFacts {
    let does_fit = check_arguments(walk, given);
    let typed = if does_fit {
        result(given)
    } else {
        Typed::UNKNOWN
    };
    ExprFacts {
        function: Some(given.signature.function),
        ..facts(typed, nullability(given), stage)
    }
}

impl Given<'_> {
    /// The parameter that each argument is for.
    fn parameter(&self, at: usize) -> Option<&'static Parameter> {
        let parameters = self.signature.parameters;
        parameters.get(at).or(parameters.last())
    }

    /// The arguments that are for a certain kind of parameter.
    fn all(&self, need: Need) -> Vec<Operand> {
        let all = self.operands.iter().enumerate();
        all.filter(|(at, _)| self.parameter(*at).is_some_and(|it| it.need == need))
            .filter_map(|(_, it)| it.clone())
            .collect()
    }

    fn typed(&self, at: usize) -> Typed {
        let operand = self.operands.get(at).and_then(Option::as_ref);
        operand.map_or(Typed::UNKNOWN, Operand::typed)
    }
}

fn check_arguments(walk: &mut Walk<'_>, given: &Given<'_>) -> bool {
    let what = given.what.as_str();
    let mut do_fit = true;
    // What has the date part that an earlier argument names.
    let mut of_the_part = Family::DateOrTime;
    for (at, expr) in given.exprs.iter().enumerate() {
        let Some(parameter) = given.parameter(at) else {
            continue;
        };
        let Some(Some(operand)) = given.operands.get(at) else {
            continue;
        };
        let family = match parameter.need {
            // The last two are checked together below, and `AGG` while resolving.
            Need::Any | Need::Text | Need::Same | Need::Comparable | Need::Reference => continue,
            Need::Number => Family::Number,
            Need::String => Family::String,
            Need::Boolean => Family::Boolean,
            Need::Date => Family::Date,
            Need::DateOrTime => Family::DateOrTime,
            Need::DateForPart => of_the_part,
            Need::Unit => {
                do_fit = false;
                let message = format!("{what} needs a unit of time first, without quotes");
                let units = "year, quarter, month, week, day, hour, minute, second";
                let hint = format!("write one of {units}");
                walk.fault(
                    Code::UnknownDatePart,
                    operand.range.clone(),
                    message,
                    Some(hint),
                );
                continue;
            }
            Need::Part(parts) => {
                let part = match expr.kind() {
                    ExprKind::Literal(Literal::String(text)) => of_part(text, parts),
                    _ => None,
                };
                match part {
                    Some(family) => of_the_part = family,
                    None => walk.unknown_part(what, parts, operand.range.clone()),
                }
                continue;
            }
        };
        if !walk.need(what, family, operand) {
            do_fit = false;
        } else if let Some(rule) = parameter.rule {
            walk.keep(what, rule, operand, expr);
        }
    }
    do_fit &= walk.fit(what, Fit::Same, &given.all(Need::Same));
    do_fit && walk.fit(what, Fit::Comparable, &given.all(Need::Comparable))
}

fn result(given: &Given<'_>) -> Typed {
    let is_number = |at| {
        given
            .parameter(at)
            .is_some_and(|it| it.need == Need::Number)
    };
    match given.signature.result {
        Gives::Type(it) => Typed::proven(it),
        Gives::Parameter(at) if is_number(at) => given.typed(at).as_number(),
        Gives::Parameter(at) => given.typed(at),
        Gives::MovedDate(at) => given.typed(at).moved(),
        Gives::Same => holding(&given.all(Need::Same)),
        Gives::ParameterAndInteger => {
            let integer = Typed::proven(ValueType::Integer);
            given.typed(0).as_number().holding(integer)
        }
        Gives::Remainder => given.typed(0).arithmetic(given.typed(1)),
        Gives::SortItem | Gives::Reference => Typed::UNKNOWN,
    }
}

fn nullability(given: &Given<'_>) -> Nullability {
    let operands: Vec<_> = given.operands.iter().flatten().cloned().collect();
    let of_inputs = either(&operands);
    match given.signature.nulls {
        Nulls::Never => Nullability::NonNull,
        Nulls::Inputs => of_inputs,
        Nulls::Maybe => of_inputs.at_most_unknown(),
        Nulls::Always | Nulls::Offset => Nullability::Nullable,
        Nulls::Concat if of_inputs == Nullability::NonNull => Nullability::NonNull,
        Nulls::Concat => Nullability::Unknown,
        Nulls::Choice => either(&given.all(Need::Same)),
        Nulls::First => {
            let is = |wanted| move |it: &Operand| it.facts.nullability == wanted;
            if operands.iter().any(is(Nullability::NonNull)) {
                Nullability::NonNull
            } else if operands.iter().all(is(Nullability::Nullable)) {
                Nullability::Nullable
            } else {
                Nullability::Unknown
            }
        }
        Nulls::Remainder => match given.exprs.get(1) {
            Some(divisor) => divided(of_inputs, divisor),
            None => of_inputs.at_most_unknown(),
        },
    }
}

fn unknown_function(walk: &mut Walk<'_>, name: &Ident) {
    let written = excerpt(&as_written(name));
    let known = signature(&name.value).map(|it| it.name);
    let hint = match (known, near(&name.value)) {
        (Some(known), _) => format!("leave out the quotes: write `{known}`"),
        (None, Some(near)) => format!("did you mean `{near}`?"),
        (None, None) => {
            "write the expression for each dialect under `nonportable_dialects`".to_owned()
        }
    };
    let message = format!("`{written}` is not a function of the portable language");
    walk.fault(
        Code::UnknownFunction,
        name.range.clone(),
        message,
        Some(hint),
    );
}

/// The one function whose name is this but for one letter that is missing, too many or
/// different, or two that are swapped.
fn near(name: &str) -> Option<&'static str> {
    let name = name.to_ascii_uppercase();
    let is_near = |known: &str| {
        let same = |(a, b): &(u8, u8)| a == b;
        let start = name.bytes().zip(known.bytes()).take_while(same).count();
        let (left, right) = (name.as_bytes(), known.as_bytes());
        let (left, right) = (left.get(start..), right.get(start..));
        let (left, right) = (left.unwrap_or_default(), right.unwrap_or_default());
        let ends = left.iter().rev().zip(right.iter().rev());
        let end = ends.take_while(|(a, b)| a == b).count();
        let left = left.get(..left.len() - end).unwrap_or_default();
        let right = right.get(..right.len() - end).unwrap_or_default();
        match (left, right) {
            ([a, b], [c, d]) => a == d && b == c,
            _ => left.len() <= 1 && right.len() <= 1,
        }
    };
    let mut found = TABLE.iter().map(|it| it.name).filter(|it| is_near(it));
    let first = found.next().filter(|_| name.len() > 2)?;
    found.next().is_none().then_some(first)
}

fn wrong_count(walk: &mut Walk<'_>, signature: &Signature, expr: &Expr, items: &[Expr]) {
    let (least, most) = (signature.least, signature.parameters.len());
    let plural = |count| if count == 1 { "" } else { "s" };
    let takes = if signature.repeats_last {
        format!("at least {least} arguments")
    } else if least < most {
        format!("{least} to {most} arguments")
    } else if most == 0 {
        "no arguments".to_owned()
    } else {
        format!("{most} argument{}", plural(most))
    };
    let count = items.len();
    let message = format!("`{}` takes {takes}, not {count}", signature.name);
    let mut hint = None;
    if let ([only], Function::Round | Function::Trunc) = (items, signature.function) {
        // The language lists only the form with the number of decimals.
        let argument = walk.text.get(only.range()).unwrap_or_default();
        let name = &walk.text.get(expr.range()).unwrap_or_default();
        let name = name.get(..signature.name.len()).unwrap_or(signature.name);
        let instead = format!("{name}({argument}, 0)");
        hint = Some(instead)
            .filter(|it| excerpt(it) == *it)
            .map(|it| format!("write `{it}`"));
    }
    walk.fault(Code::WrongCall, expr.range(), message, hint);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_names_are_found() {
        for (name, expected) in [
            ("SUMM", Some("SUM")),
            ("lenght", Some("LENGTH")),
            ("ROUD", Some("ROUND")),
            ("COALESE", Some("COALESCE")),
            ("MEDIAM", Some("MEDIAN")),
            // Near to several, or to none.
            ("ATAN3", None),
            ("X", None),
            ("", None),
            ("LISTAGG", None),
            ("éé", None),
        ] {
            assert_eq!(near(name), expected, "{name}");
        }
    }
}
