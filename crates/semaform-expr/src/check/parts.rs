//! The parts of an expression in the order written.

use crate::check::function::{Need, signature_of};
use crate::tree::{Arguments, Call, Expr, ExprKind, FrameBoundKind, OrderBy};

/// What a part is to the one around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// The whole expression, or an operand of anything but a call.
    Operand,
    /// An argument of a call, counted from 0.
    Argument(usize),
    WithinGroup,
    Filter,
    PartitionBy,
    OrderBy,
    /// The offset of a frame.
    Offset,
}

#[derive(Debug)]
pub(crate) struct Part<'a> {
    pub(crate) expr: &'a Expr,
    pub(crate) role: Role,
    /// `None` for the whole expression.
    pub(crate) parent: Option<usize>,
    /// The position after the last part inside this one.
    pub(crate) end: usize,
}

/// Every part that has a value, each before what it contains. The unit in
/// `DATEADD(day, …)` has none. Uses no stack for nested expressions.
pub(crate) fn parts(expr: &Expr) -> Vec<Part<'_>> {
    let mut parts: Vec<Part<'_>> = Vec::new();
    let mut open = vec![(expr, Role::Operand, None)];
    while let Some((expr, role, parent)) = open.pop() {
        let index = parts.len();
        parts.push(Part {
            expr,
            role,
            parent,
            end: index + 1,
        });
        let first = open.len();
        push_children(expr, &mut |role, child| {
            open.push((child, role, Some(index)));
        });
        // The first child has to come off first.
        open.get_mut(first..).unwrap_or_default().reverse();
    }
    for index in (0..parts.len()).rev() {
        let Some(&Part { parent, end, .. }) = parts.get(index) else {
            continue;
        };
        if let Some(parent) = parent.and_then(|it| parts.get_mut(it)) {
            parent.end = parent.end.max(end);
        }
    }
    parts
}

fn push_children<'a>(expr: &'a Expr, push: &mut impl FnMut(Role, &'a Expr)) {
    let mut operand = |expr| push(Role::Operand, expr);
    match expr.kind() {
        ExprKind::Name(_)
        | ExprKind::Literal(_)
        | ExprKind::TypedLiteral(_)
        | ExprKind::CurrentDatetime(_) => {}
        ExprKind::Sign(it) => operand(&it.operand),
        ExprKind::Chain(it) => {
            operand(&it.first);
            it.rest.iter().for_each(|step| operand(&step.operand));
        }
        ExprKind::Not(it) => operand(&it.operand),
        ExprKind::Logic(it) => it.operands.iter().for_each(operand),
        ExprKind::Comparison(it) => [&it.left, &it.right].into_iter().for_each(operand),
        ExprKind::Between(it) => {
            [&it.operand, &it.low, &it.high]
                .into_iter()
                .for_each(operand);
        }
        ExprKind::InList(it) => {
            operand(&it.operand);
            it.items.iter().for_each(operand);
        }
        ExprKind::Like(it) => [&it.operand, &it.pattern].into_iter().for_each(operand),
        ExprKind::IsNull(it) => operand(&it.operand),
        ExprKind::IsDistinctFrom(it) => [&it.left, &it.right].into_iter().for_each(operand),
        ExprKind::Case(it) => {
            it.operand.iter().for_each(&mut operand);
            for branch in &it.branches {
                operand(&branch.condition);
                operand(&branch.result);
            }
            it.otherwise.iter().for_each(operand);
        }
        ExprKind::Cast(it) => operand(&it.operand),
        ExprKind::Extract(it) => operand(&it.operand),
        ExprKind::Position(it) => {
            push(Role::Argument(0), &it.needle);
            push(Role::Argument(1), &it.haystack);
        }
        ExprKind::Call(call) => push_call(call, push),
    }
}

fn push_call<'a>(call: &'a Call, push: &mut impl FnMut(Role, &'a Expr)) {
    let items = match &call.arguments {
        Arguments::Star(_) => &[][..],
        Arguments::Ordinary(items) | Arguments::Distinct { items, .. } => items,
    };
    let takes_unit = has_unit(call);
    for (index, item) in items.iter().enumerate() {
        let is_unit = index == 0 && takes_unit && matches!(item.kind(), ExprKind::Name(_));
        if !is_unit {
            push(Role::Argument(index), item);
        }
    }
    push_order(call.within_group.as_ref(), Role::WithinGroup, push);
    if let Some(filter) = &call.filter {
        push(Role::Filter, &filter.predicate);
    }
    let Some(window) = &call.over else {
        return;
    };
    if let Some(partition) = &window.partition_by {
        for item in &partition.items {
            push(Role::PartitionBy, item);
        }
    }
    push_order(window.order_by.as_ref(), Role::OrderBy, push);
    let bounds = window.frame.iter();
    for bound in bounds.flat_map(|it| [Some(&it.start), it.end.as_ref()].into_iter().flatten()) {
        match &bound.kind {
            FrameBoundKind::Preceding(offset) | FrameBoundKind::Following(offset) => {
                push(Role::Offset, offset);
            }
            FrameBoundKind::UnboundedPreceding
            | FrameBoundKind::UnboundedFollowing
            | FrameBoundKind::CurrentRow => {}
        }
    }
}

/// Whether the first argument is a unit of time, and so not a value.
pub(crate) fn has_unit(call: &Call) -> bool {
    signature_of(&call.name)
        .and_then(|it| it.parameters.first())
        .is_some_and(|it| it.need == Need::Unit)
}

fn push_order<'a>(order: Option<&'a OrderBy>, role: Role, push: &mut impl FnMut(Role, &'a Expr)) {
    for item in order.iter().flat_map(|it| &it.items) {
        push(role, &item.expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_text;

    #[test]
    fn parts_come_in_the_order_written() {
        let sql = "CASE a WHEN b THEN c ELSE d END || SUM(DATEADD(day, e + 1, f)) \
                   FILTER (WHERE g AND h) OVER (PARTITION BY i, j ORDER BY k, l ROWS \
                   BETWEEN 1 PRECEDING AND 2 FOLLOWING) IS NULL";
        let expr = parse_text(sql).expect(sql);
        let parts = parts(&expr);
        let order: Vec<_> = parts
            .iter()
            .map(|it| (it.expr.range().start, usize::MAX - it.expr.range().end))
            .collect();
        assert!(order.is_sorted() && order.windows(2).all(|it| it[0] != it[1]));
        let names = parts.iter().filter_map(|it| match it.expr.kind() {
            ExprKind::Name(name) => Some(name.parts[0].value.as_str()),
            _ => None,
        });
        assert_eq!(names.collect::<String>(), "abcdefghijkl");
        for (index, part) in parts.iter().enumerate() {
            let is_inside = |it: &Part<'_>| {
                let (outer, inner) = (part.expr.range(), it.expr.range());
                outer.start <= inner.start && inner.end <= outer.end
            };
            assert!(parts[index..part.end].iter().all(is_inside));
            assert!(!parts[part.end..].iter().any(is_inside));
        }
    }
}
