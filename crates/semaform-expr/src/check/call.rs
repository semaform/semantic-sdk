//! Checks calls against the signatures of their functions.

use std::collections::BTreeMap;
use std::ops::Range;

use super::context::{CallKind, InWindow};
use super::function::{
    Aggregate, Function, Gives, Kind, Need, Nulls, Parameter, Signature, TABLE, ValueRule,
    signature, signature_of,
};
use super::model::{ExprFacts, Stage};
use super::parts::Role;
use super::types::{Family, Nullability, Typed, ValueType};
use super::walk::{Fit, Operand, Walk, divided, either, facts, holding, of_part};
use crate::error::Code;
use crate::names::{as_written, excerpt};
use crate::resolve::scope::Scope;
use crate::tree::{
    Arguments, Call, Expr, ExprKind, FrameBound, FrameBoundKind, FrameUnit, Ident, Literal, Window,
};

/// The arguments of a call. One is missing if it is a unit of time, which has no value.
struct Given<'a> {
    /// The part that is the call.
    index: usize,
    signature: &'static Signature,
    /// The function in backticks.
    what: String,
    operands: Vec<Option<Operand>>,
    exprs: Vec<&'a Expr>,
    /// The type of the item in `WITHIN GROUP`.
    sort_item: Option<Typed>,
}

pub(super) fn call(walk: &mut Walk<'_>, index: usize, expr: &Expr, call: &Call) -> ExprFacts {
    let children = walk.children(index);
    let kind = CallKind::of(call);
    let of_scalar = || {
        let stages = children.iter().map(|it| it.1.facts.stage);
        stages.fold(Stage::Constant, Stage::with)
    };
    let stage = match kind {
        CallKind::Aggregate | CallKind::Agg => Stage::Aggregate,
        CallKind::Window | CallKind::WindowWithoutOver => Stage::Windowed,
        CallKind::Unknown | CallKind::Scalar => of_scalar(),
    };
    let Some(signature) = signature_of(&call.name) else {
        unknown_function(walk, &call.name);
        return facts(Typed::UNKNOWN, Nullability::Unknown, stage);
    };
    let what = format!("`{}`", signature.name);
    check_place(walk, index, expr, kind, &what);
    check_clauses(walk, signature, call, expr, &what);
    check_window(walk, signature, call, &what);
    let of_role = |role| -> Vec<Operand> {
        let all = children.iter().filter(|it| it.0 == role);
        all.map(|it| it.1.clone()).collect()
    };
    if call.filter.is_some() && matches!(signature.kind, Kind::Aggregate(_)) {
        walk.all("`FILTER`", Family::Boolean, &of_role(Role::Filter));
        check_filter(walk, index);
    }
    let sort_items = of_role(Role::WithinGroup);
    if let Kind::Aggregate(Aggregate {
        within_group: Some(Need::Number),
        ..
    }) = signature.kind
    {
        walk.all(&what, Family::Number, &sort_items);
    }
    let refuses_frame = matches!(
        signature.kind,
        Kind::Window {
            takes_frame: false,
            ..
        }
    );
    if let (Some(window), false) = (&call.over, refuses_frame) {
        check_frame(
            walk,
            window,
            &of_role(Role::Offset),
            &of_role(Role::OrderBy),
        );
    }
    let items = match &call.arguments {
        Arguments::Star(_) => &[][..],
        Arguments::Ordinary(items) | Arguments::Distinct { items, .. } => items,
    };
    let is_star = matches!(call.arguments, Arguments::Star(_));
    if !is_star && !takes(signature, items.len()) {
        wrong_count(walk, signature, expr, items);
        return ExprFacts {
            function: Some(signature.function),
            ..facts(Typed::UNKNOWN, Nullability::Unknown, stage)
        };
    }
    let given = Given {
        index,
        signature,
        what,
        operands: arguments(items.len(), children),
        exprs: items.iter().collect(),
        sort_item: sort_items.first().map(Operand::typed),
    };
    apply(walk, &given, stage)
}

/// Whether an aggregate or window can be where the call is.
fn check_place(walk: &mut Walk<'_>, index: usize, expr: &Expr, kind: CallKind, what: &str) {
    let context = walk.context(index);
    let is_field = matches!(walk.scope, Scope::Field(_));
    let (code, message) = match kind {
        CallKind::Unknown | CallKind::Scalar => return,
        CallKind::Aggregate | CallKind::Agg => {
            let why = if context.in_aggregate {
                "is inside another aggregate, which takes one value from each row"
            } else if context.in_window == Some(InWindow::Filter) {
                "is in a `FILTER`, which chooses rows before they are aggregated"
            } else if is_field && context.in_window.is_none() {
                "aggregates rows, but a field has one value for each row"
            } else if is_field {
                "aggregates rows, but in a field a window runs over single rows"
            } else {
                return;
            };
            (Code::MisplacedAggregate, format!("{what} {why}"))
        }
        CallKind::Window => {
            let why = if context.in_aggregate {
                "is a window function inside an aggregate"
            } else if context.in_window.is_some() {
                "is a window function inside another"
            } else {
                return;
            };
            (Code::MisplacedWindow, format!("{what} with `OVER` {why}"))
        }
        CallKind::WindowWithoutOver => (Code::MisplacedWindow, format!("{what} needs `OVER`")),
    };
    walk.fault(code, expr.range(), message, None);
}

fn check_clauses(walk: &mut Walk<'_>, signature: &Signature, call: &Call, expr: &Expr, what: &str) {
    let aggregate = match signature.kind {
        Kind::Aggregate(it) => Some(it),
        // Checked while resolving.
        Kind::Agg => return,
        Kind::Scalar | Kind::Window { .. } => None,
    };
    let mut refuse = |clause: &str, range: Range<usize>| {
        let message = format!("{what} does not take `{clause}`");
        walk.fault(Code::WrongCall, range, message, None);
    };
    match &call.arguments {
        Arguments::Star(range) if !aggregate.is_some_and(|it| it.takes_star) => {
            refuse("*", range.clone());
        }
        Arguments::Distinct { keyword, .. } if !aggregate.is_some_and(|it| it.takes_distinct) => {
            refuse("DISTINCT", keyword.clone());
        }
        _ => {}
    }
    if let (Some(filter), None) = (&call.filter, aggregate) {
        refuse("FILTER", filter.range.clone());
    }
    if let (Some(window), Kind::Scalar) = (&call.over, signature.kind) {
        refuse("OVER", window.range.clone());
    }
    let needs_group = aggregate.is_some_and(|it| it.within_group.is_some());
    match &call.within_group {
        Some(group) if !needs_group => refuse("WITHIN GROUP", group.range.clone()),
        Some(group) if group.items.len() != 1 => {
            let message = format!("{what} takes one item in `WITHIN GROUP`");
            walk.fault(Code::WrongCall, group.range.clone(), message, None);
        }
        None if needs_group => {
            let message = format!("{what} needs `WITHIN GROUP (ORDER BY …)`");
            walk.fault(Code::WrongCall, expr.range(), message, None);
        }
        _ => {}
    }
}

/// Checks what a function that is always a window needs in its `OVER`.
fn check_window(walk: &mut Walk<'_>, signature: &Signature, call: &Call, what: &str) {
    let Kind::Window {
        needs_order,
        takes_frame,
    } = signature.kind
    else {
        return;
    };
    let Some(window) = &call.over else {
        return;
    };
    if let (Some(frame), false) = (&window.frame, takes_frame) {
        let message = format!("{what} does not take a frame");
        walk.fault(Code::WrongCall, frame.range.clone(), message, None);
    }
    if needs_order && window.order_by.is_none() {
        let message = format!("{what} needs `ORDER BY` in its `OVER`");
        walk.fault(Code::WrongCall, window.range.clone(), message, None);
    }
}

/// Reports a filter that reads another dataset than what is aggregated.
fn check_filter(walk: &mut Walk<'_>, index: usize) {
    let mut aggregated = BTreeMap::new();
    let mut filtering = BTreeMap::new();
    for (role, parts) in walk.inside(index) {
        match role {
            Role::Argument(_) | Role::WithinGroup => aggregated.extend(walk.datasets(parts)),
            Role::Filter => filtering = walk.datasets(parts),
            _ => {}
        }
    }
    if aggregated.is_empty() {
        return;
    }
    let others = filtering.iter().filter(|it| !aggregated.contains_key(it.0));
    let Some(name) = others.map(|it| it.1.range()).min_by_key(|it| it.start) else {
        return;
    };
    let message = "a `FILTER` can read only the dataset whose values are aggregated";
    walk.fault(Code::FilterOnOtherDataset, name, message, None);
}

/// `offsets` are those of the frame's start and end, if they have one.
fn check_frame(walk: &mut Walk<'_>, window: &Window, offsets: &[Operand], sort_items: &[Operand]) {
    let Some(frame) = &window.frame else {
        return;
    };
    // Bounds of one kind can be in any order.
    let place = |bound: &FrameBound| match bound.kind {
        FrameBoundKind::UnboundedPreceding => 0,
        FrameBoundKind::Preceding(_) => 1,
        FrameBoundKind::CurrentRow => 2,
        FrameBoundKind::Following(_) => 3,
        FrameBoundKind::UnboundedFollowing => 4,
    };
    let start = place(&frame.start);
    let wrong = match &frame.end {
        _ if start == 4 => Some((&frame.start, "a frame cannot start at the last row")),
        Some(end) if place(end) == 0 => Some((end, "a frame cannot end at the first row")),
        Some(end) if place(end) < start => Some((end, "the frame ends before it starts")),
        None if start > 2 => Some((
            &frame.start,
            "without `BETWEEN`, a frame ends at the current row, before this start",
        )),
        _ => None,
    };
    if let Some((bound, message)) = wrong {
        walk.fault(Code::WrongCall, bound.range.clone(), message, None);
        return;
    }
    let (what, rule) = match frame.unit {
        FrameUnit::Rows => ("`ROWS`", ValueRule::WholeFromZero),
        FrameUnit::Range => ("`RANGE`", ValueRule::FromZero),
    };
    let bounds = [Some(&frame.start), frame.end.as_ref()];
    let exprs = bounds
        .into_iter()
        .flatten()
        .filter_map(|it| match &it.kind {
            FrameBoundKind::Preceding(offset) | FrameBoundKind::Following(offset) => Some(offset),
            FrameBoundKind::UnboundedPreceding
            | FrameBoundKind::UnboundedFollowing
            | FrameBoundKind::CurrentRow => None,
        });
    for (offset, expr) in offsets.iter().zip(exprs) {
        walk.constant(what, rule, offset, expr);
    }
    if frame.unit == FrameUnit::Range && !offsets.is_empty() {
        if sort_items.len() == 1 {
            // The language has no intervals, so there is no offset for a date.
            walk.all(what, Family::Number, sort_items);
        } else {
            let message = "`RANGE` with an offset needs exactly one item in `ORDER BY`";
            walk.fault(Code::WrongCall, frame.range.clone(), message, None);
        }
    }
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
        index,
        signature,
        what: "`POSITION`".to_owned(),
        operands: arguments(2, children),
        exprs: vec![&it.needle, &it.haystack],
        sort_item: None,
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
    check_arguments(walk, given);
    ExprFacts {
        function: Some(given.signature.function),
        ..facts(result(given), nullability(given), stage)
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

fn check_arguments(walk: &mut Walk<'_>, given: &Given<'_>) {
    let what = given.what.as_str();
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
            Need::Text => {
                walk.text(operand);
                continue;
            }
            Need::Any | Need::Same | Need::Comparable | Need::Reference => continue,
            Need::Number => Family::Number,
            Need::String => Family::String,
            Need::Boolean => Family::Boolean,
            Need::Date => Family::Date,
            Need::DateOrTime => Family::DateOrTime,
            Need::DateForPart => of_the_part,
            Need::Unit => {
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
        if let (true, Some(rule)) = (parameter.is_constant, parameter.rule) {
            walk.constant(what, rule, operand, expr);
        } else if walk.need(what, family, operand)
            && let Some(rule) = parameter.rule
        {
            walk.keep(what, rule, operand, expr);
        }
    }
    walk.fit(given.index, what, Fit::Same, &given.all(Need::Same));
    walk.fit(
        given.index,
        what,
        Fit::Comparable,
        &given.all(Need::Comparable),
    );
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
        Gives::SortItem => given.sort_item.unwrap_or(Typed::UNKNOWN),
        // `AGG` gives what its argument stands for.
        Gives::Reference => given.typed(0),
    }
}

fn nullability(given: &Given<'_>) -> Nullability {
    let operands: Vec<_> = given.operands.iter().flatten().cloned().collect();
    let of_inputs = either(&operands);
    match given.signature.nulls {
        Nulls::Never => Nullability::NonNull,
        Nulls::Inputs => of_inputs,
        Nulls::Maybe => of_inputs.at_most_unknown(),
        Nulls::Always => Nullability::Nullable,
        // The value and the default. Between them is how many rows to go.
        Nulls::Offset => match given.all(Need::Same).as_slice() {
            both @ [_, _] if either(both) == Nullability::NonNull => Nullability::NonNull,
            _ => Nullability::Nullable,
        },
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
