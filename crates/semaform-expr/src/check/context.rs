//! What surrounds each part of an expression, and so what may stand there.

use super::function::{Kind, signature_of};
use super::parts::{Part, Role};
use crate::tree::{Call, ExprKind};

/// What a call is, by its function and whether it has `OVER`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CallKind {
    /// No function of the language.
    Unknown,
    Scalar,
    /// An aggregate without `OVER`.
    Aggregate,
    Agg,
    Window,
    /// A function that needs `OVER` and does not have it.
    WindowWithoutOver,
}

impl CallKind {
    pub(super) fn of(call: &Call) -> Self {
        let Some(signature) = signature_of(&call.name) else {
            return Self::Unknown;
        };
        match (signature.kind, call.over.is_some()) {
            (Kind::Scalar, _) => Self::Scalar,
            (Kind::Agg, _) => Self::Agg,
            (Kind::Aggregate(_), false) => Self::Aggregate,
            (Kind::Aggregate(_) | Kind::Window { .. }, true) => Self::Window,
            (Kind::Window { .. }, false) => Self::WindowWithoutOver,
        }
    }
}

/// Where in a window call a part is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InWindow {
    /// In an argument, so the window computes on it.
    Argument,
    /// In `FILTER`, which chooses rows before anything is aggregated.
    Filter,
    /// In `PARTITION BY` or `ORDER BY`, which only say where the window runs.
    Placement,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Context {
    /// Inside a call of an aggregate without `OVER`, in any of its clauses.
    pub(super) in_aggregate: bool,
    /// The innermost window call around it.
    pub(super) in_window: Option<InWindow>,
    /// Another fault already says what is wrong with a field here: the function does not
    /// exist, lacks its `OVER` or does not take the clause, or a constant is needed.
    pub(super) is_excused: bool,
}

impl Context {
    /// Of a part inside another.
    fn inside(self, outer: &Part<'_>, role: Role) -> Self {
        let ExprKind::Call(call) = outer.expr.kind() else {
            return self;
        };
        let needs_constant = match role {
            Role::Argument(at) => signature_of(&call.name)
                .and_then(|it| it.parameters.get(at))
                .is_some_and(|it| it.is_constant),
            Role::Offset => true,
            _ => false,
        };
        // Only aggregates take a filter.
        let is_refused = role == Role::Filter
            && !signature_of(&call.name).is_some_and(|it| matches!(it.kind, Kind::Aggregate(_)));
        let is_excused = self.is_excused || needs_constant || is_refused;
        match CallKind::of(call) {
            CallKind::Agg => self,
            // A scalar function takes no clause.
            CallKind::Scalar => Self {
                is_excused: self.is_excused || !matches!(role, Role::Argument(_)),
                ..self
            },
            CallKind::Unknown | CallKind::WindowWithoutOver => Self {
                is_excused: true,
                ..self
            },
            CallKind::Aggregate => Self {
                in_aggregate: true,
                is_excused,
                ..self
            },
            CallKind::Window => Self {
                in_window: Some(match role {
                    Role::PartitionBy | Role::OrderBy => InWindow::Placement,
                    Role::Filter => InWindow::Filter,
                    _ => InWindow::Argument,
                }),
                is_excused,
                ..self
            },
        }
    }
}

/// The context of each part.
pub(super) fn contexts(parts: &[Part<'_>]) -> Vec<Context> {
    let mut contexts: Vec<Context> = Vec::with_capacity(parts.len());
    for part in parts {
        // What is around a part comes before it.
        let outer = part
            .parent
            .and_then(|it| parts.get(it).zip(contexts.get(it)));
        let context = outer.map_or(Context::default(), |(outer, context)| {
            context.inside(outer, part.role)
        });
        contexts.push(context);
    }
    contexts
}
