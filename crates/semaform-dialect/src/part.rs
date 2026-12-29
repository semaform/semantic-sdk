//! Parts of a checked model, for every dialect.

use semaform_expr::{CheckedModel, Expr, MetricId, Owner, ResolvedExpression, excerpt};

/// The expression of a field or metric. `None` if it is not from this model.
pub(crate) fn expression(model: &CheckedModel, owner: Owner) -> Option<&ResolvedExpression> {
    match owner {
        Owner::Field(id) => model.resolved().field_expression(id),
        Owner::Metric(id) => model.resolved().metric_expression(id),
    }
}

/// The text of a part, as the model has it.
pub(crate) fn text<'a>(model: &'a CheckedModel, owner: Owner, part: &Expr) -> &'a str {
    let expression = match owner {
        Owner::Field(id) => model.resolved().field(id).map(|it| it.expression()),
        Owner::Metric(id) => model.resolved().metric(id).map(|it| it.expression()),
    };
    let text = expression.and_then(|it| it.sql());
    text.and_then(|it| it.as_str().get(part.range()))
        .unwrap_or_default()
}

/// How to call a field or metric in a message, such as ``field `net` of `orders` ``.
pub(crate) fn describe(model: &CheckedModel, owner: Owner) -> String {
    let model = model.resolved();
    let of = |dataset| {
        let name = model.dataset(dataset).map(|it| it.name().value.as_str());
        name.map_or_else(String::new, |it| format!(" of `{}`", excerpt(it)))
    };
    match owner {
        Owner::Field(id) => {
            let name = model.field(id).map_or("", |it| it.name().value.as_str());
            format!("field `{}`{}", excerpt(name), of(id.dataset()))
        }
        Owner::Metric(id) => {
            let name = model.metric(id).map_or("", |it| it.name().value.as_str());
            let of = match id {
                MetricId::Dataset(id) => of(id.dataset()),
                MetricId::Model(_) => String::new(),
            };
            format!("metric `{}`{of}", excerpt(name))
        }
    }
}
