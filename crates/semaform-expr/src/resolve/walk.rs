//! Finds the names in a tree, and the calls that change what names mean.

use std::ops::Range;

use crate::tree::{
    Arguments, Call, Expr, ExprKind, Frame, FrameBoundKind, Ident, OrderBy, QualifiedName,
};

/// Something in an expression that resolving has to look at.
#[derive(Debug)]
pub(crate) enum Found<'a> {
    Name {
        node: &'a Expr,
        name: &'a QualifiedName,
        /// Whether it is the argument of `AGG`.
        inside_agg: bool,
    },
    /// The first argument of `DATEADD` or `DATEDIFF`, if it is a name.
    DateUnit {
        node: &'a Expr,
        name: &'a QualifiedName,
    },
    /// A call of a function that changes what names mean, with quotes around its name.
    /// Nothing inside it is looked at.
    Quoted {
        written: &'a Ident,
        /// The name without quotes, in upper case.
        name: &'static str,
        /// Whether the call without its name is an expression in parentheses.
        can_drop_name: bool,
    },
    /// A call of `AGG`. If its form is wrong, nothing inside it is looked at.
    Agg {
        range: Range<usize>,
        problem: Option<AggProblem>,
    },
    /// A call of `METRIC`, by its name.
    Metric {
        range: Range<usize>,
        /// Whether the call without its name is an expression in parentheses.
        can_drop_name: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AggProblem {
    /// Not exactly one name.
    Argument,
    Distinct,
    /// `WITHIN GROUP`, `FILTER` or `OVER`.
    Clause(&'static str),
}

impl Found<'_> {
    fn start(&self) -> usize {
        match self {
            Self::Name { node, .. } | Self::DateUnit { node, .. } => node.range().start,
            Self::Quoted { written, .. } => written.range.start,
            Self::Agg { range, .. } | Self::Metric { range, .. } => range.start,
        }
    }
}

/// Everything found, in the order written. Uses no stack for nested expressions.
pub(crate) fn walk(expr: &Expr) -> Vec<Found<'_>> {
    let mut found = Vec::new();
    let mut open = vec![expr];
    while let Some(node) = open.pop() {
        match node.kind() {
            ExprKind::Name(name) => found.push(Found::Name {
                node,
                name,
                inside_agg: false,
            }),
            ExprKind::Call(call) => visit_call(node, call, &mut found, &mut open),
            kind => push_children(kind, &mut open),
        }
    }
    found.sort_by_key(Found::start);
    found
}

fn visit_call<'a>(
    node: &'a Expr,
    call: &'a Call,
    found: &mut Vec<Found<'a>>,
    open: &mut Vec<&'a Expr>,
) {
    let is = |name: &str| call.name.value.eq_ignore_ascii_case(name);
    let can_drop_name = matches!(&call.arguments, Arguments::Ordinary(items) if items.len() == 1)
        && call.within_group.is_none()
        && call.filter.is_none()
        && call.over.is_none();
    let special = ["AGG", "METRIC", "DATEADD", "DATEDIFF"];
    if call.name.quoted
        && let Some(name) = special.into_iter().find(|name| is(name))
    {
        found.push(Found::Quoted {
            written: &call.name,
            name,
            can_drop_name,
        });
        return;
    }
    if is("AGG") {
        let argument = agg_argument(call);
        found.push(Found::Agg {
            range: node.range(),
            problem: argument.as_ref().err().copied(),
        });
        if let Ok((node, name)) = argument {
            found.push(Found::Name {
                node,
                name,
                inside_agg: true,
            });
        }
        return;
    }
    if is("METRIC") {
        found.push(Found::Metric {
            range: call.name.range.clone(),
            can_drop_name,
        });
    }
    let items = match &call.arguments {
        Arguments::Star(_) => &[][..],
        Arguments::Ordinary(items) | Arguments::Distinct { items, .. } => items,
    };
    let unit = items.first().filter(|_| is("DATEADD") || is("DATEDIFF"));
    match unit.map(|node| (node, node.kind())) {
        Some((node, ExprKind::Name(name))) => {
            found.push(Found::DateUnit { node, name });
            open.extend(items.iter().skip(1));
        }
        _ => open.extend(items),
    }
    push_order(call.within_group.as_ref(), open);
    open.extend(call.filter.iter().map(|filter| &filter.predicate));
    if let Some(window) = &call.over {
        open.extend(window.partition_by.iter().flat_map(|it| &it.items));
        push_order(window.order_by.as_ref(), open);
        push_frame(window.frame.as_ref(), open);
    }
}

/// The one name that `AGG` takes, if the call has the right form.
fn agg_argument(call: &Call) -> Result<(&Expr, &QualifiedName), AggProblem> {
    let clauses = [
        ("WITHIN GROUP", call.within_group.is_some()),
        ("FILTER", call.filter.is_some()),
        ("OVER", call.over.is_some()),
    ];
    let node = match &call.arguments {
        Arguments::Distinct { .. } => return Err(AggProblem::Distinct),
        Arguments::Star(_) => return Err(AggProblem::Argument),
        Arguments::Ordinary(items) => match items.as_slice() {
            [node] => node,
            _ => return Err(AggProblem::Argument),
        },
    };
    let ExprKind::Name(name) = node.kind() else {
        return Err(AggProblem::Argument);
    };
    match clauses.into_iter().find(|(_, is_present)| *is_present) {
        Some((clause, _)) => Err(AggProblem::Clause(clause)),
        None => Ok((node, name)),
    }
}

fn push_order<'a>(order: Option<&'a OrderBy>, open: &mut Vec<&'a Expr>) {
    open.extend(order.iter().flat_map(|it| &it.items).map(|it| &it.expr));
}

fn push_frame<'a>(frame: Option<&'a Frame>, open: &mut Vec<&'a Expr>) {
    let Some(frame) = frame else {
        return;
    };
    for bound in [Some(&frame.start), frame.end.as_ref()]
        .into_iter()
        .flatten()
    {
        match &bound.kind {
            FrameBoundKind::Preceding(offset) | FrameBoundKind::Following(offset) => {
                open.push(offset);
            }
            FrameBoundKind::UnboundedPreceding
            | FrameBoundKind::UnboundedFollowing
            | FrameBoundKind::CurrentRow => {}
        }
    }
}

fn push_children<'a>(kind: &'a ExprKind, open: &mut Vec<&'a Expr>) {
    match kind {
        // `walk` handles names and calls.
        ExprKind::Name(_)
        | ExprKind::Call(_)
        | ExprKind::Literal(_)
        | ExprKind::TypedLiteral(_)
        | ExprKind::CurrentDatetime(_) => {}
        ExprKind::Sign(it) => open.push(&it.operand),
        ExprKind::Chain(it) => {
            open.push(&it.first);
            open.extend(it.rest.iter().map(|step| &step.operand));
        }
        ExprKind::Not(it) => open.push(&it.operand),
        ExprKind::Logic(it) => open.extend(&it.operands),
        ExprKind::Comparison(it) => open.extend([&it.left, &it.right]),
        ExprKind::Between(it) => open.extend([&it.operand, &it.low, &it.high]),
        ExprKind::InList(it) => {
            open.push(&it.operand);
            open.extend(&it.items);
        }
        ExprKind::Like(it) => open.extend([&it.operand, &it.pattern]),
        ExprKind::IsNull(it) => open.push(&it.operand),
        ExprKind::IsDistinctFrom(it) => open.extend([&it.left, &it.right]),
        ExprKind::Case(it) => {
            open.extend(&it.operand);
            for branch in &it.branches {
                open.extend([&branch.condition, &branch.result]);
            }
            open.extend(&it.otherwise);
        }
        ExprKind::Cast(it) => open.push(&it.operand),
        ExprKind::Extract(it) => open.push(&it.operand),
        ExprKind::Position(it) => open.extend([&it.needle, &it.haystack]),
    }
}
