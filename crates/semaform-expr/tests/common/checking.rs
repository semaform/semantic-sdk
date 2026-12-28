//! Helpers for tests of `check`.

use semaform_expr::*;
use semaform_model::Span;

use super::documents::load;

/// A dataset `t` with these fields, each a name, its SQL and more YAML such as a datatype.
pub fn with_fields(fields: &[(&str, &str, &str)]) -> String {
    let fields: String = fields
        .iter()
        .map(|(name, sql, more)| {
            format!("      - {{name: {name}, expression: {{sql: {sql:?}}}{more}}}\n")
        })
        .collect();
    format!(
        "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: t\n    source: s.t\n    \
         fields:\n{fields}"
    )
}

pub fn checked(text: &str) -> CheckedModel {
    let resolved = resolve(load(text)).unwrap_or_else(|error| panic!("{error}\n{text}"));
    let checked = check(resolved.model).unwrap_or_else(|error| panic!("{error}\n{text}"));
    checked.model
}

/// Every diagnostic of a document that resolves.
pub fn report(text: &str) -> Report {
    let resolved = resolve(load(text)).unwrap_or_else(|error| panic!("{error}\n{text}"));
    match check(resolved.model) {
        Ok(checked) => checked.report,
        Err(error) => {
            assert!(!error.report.diagnostics.is_empty());
            error.report
        }
    }
}

pub fn slice(text: &str, span: Span) -> &str {
    &text[span.start.offset..span.end.offset]
}

/// Each diagnostic as its code and the text at fault, and its hint after `->`.
pub fn problems(text: &str) -> Vec<String> {
    let show = |it: &Diagnostic| {
        let at = slice(text, it.span);
        match &it.hint {
            Some(hint) => format!("{} {at} -> {hint}", it.code),
            None => format!("{} {at}", it.code),
        }
    };
    report(text).diagnostics.iter().map(show).collect()
}

/// The same without hints.
pub fn faults(text: &str) -> Vec<String> {
    let problems = problems(text).into_iter();
    let strip = |it: String| it.split(" -> ").next().expect("a start").to_owned();
    problems.map(strip).collect()
}

pub fn portable(expression: Option<&ResolvedExpression>) -> &Expr {
    match expression {
        Some(ResolvedExpression::Portable(sql)) => sql.expr(),
        other => panic!("not portable: {other:?}"),
    }
}

/// The whole expression of a field or metric.
pub fn root(model: &CheckedModel, owner: Owner) -> &Expr {
    let resolved = model.resolved();
    portable(match owner {
        Owner::Field(id) => resolved.field_expression(id),
        Owner::Metric(id) => resolved.metric_expression(id),
    })
}

pub fn facts_of(model: &CheckedModel, owner: Owner) -> &ExprFacts {
    let id = model.expr_id(owner, root(model, owner)).expect("an id");
    model.facts(id).expect("facts")
}

/// Type, basis and nullability of the only field, whose SQL this is.
pub fn field_facts(sql: &str) -> String {
    let model = checked(&with_fields(&[("f", sql, "")]));
    let field = model.resolved().fields().next().expect("a field");
    show_facts(facts_of(&model, Owner::Field(field)))
}

pub fn show_facts(facts: &ExprFacts) -> String {
    format!(
        "{:?} {:?} {:?}",
        facts.value_type, facts.basis, facts.nullability
    )
}

/// What is wrong with a field that has this SQL.
pub fn field_problems(sql: &str) -> Vec<String> {
    problems(&with_fields(&[("f", sql, "")]))
}

pub fn field_faults(sql: &str) -> Vec<String> {
    faults(&with_fields(&[("f", sql, "")]))
}

/// Two datasets with fields of each kind, and metrics of the dataset `orders` and of the
/// model, each a name, its SQL and more YAML.
pub fn shop(of_orders: &[(&str, &str, &str)], of_model: &[(&str, &str, &str)]) -> String {
    let metrics = |indent: &str, metrics: &[(&str, &str, &str)]| -> String {
        if metrics.is_empty() {
            return String::new();
        }
        let list = metrics.iter().map(|(name, sql, more)| {
            format!("{indent}  - {{name: {name}, expression: {{sql: {sql:?}}}{more}}}\n")
        });
        format!("{indent}metrics:\n{}", list.collect::<String>())
    };
    format!(
        "version: \"0.3.0.dev0\"
name: shop
datasets:
  - name: orders
    source: s.orders
    fields:
      - {{name: id, expression: {{sql: o_id}}, datatype: Integer}}
      - {{name: amount, expression: {{sql: o_amount}}, datatype: Decimal}}
      - {{name: cost, expression: {{sql: o_cost}}, datatype: Decimal}}
      - {{name: rate, expression: {{sql: o_rate}}, datatype: Float}}
      - {{name: active, expression: {{sql: o_active}}, datatype: Boolean}}
      - {{name: day, expression: {{sql: o_day}}, datatype: Date}}
      - {{name: status, expression: {{sql: o_status}}, datatype: String}}
      - {{name: anything, expression: {{sql: o_anything}}}}
      - {{name: share, expression: {{sql: o_amount / SUM(o_amount) OVER ()}}}}
      - {{name: foreign, expression: {{nonportable_dialects: [{{dialect: SNOWFLAKE, expression: v}}]}}}}
{}  - name: customers
    source: s.customers
    fields:
      - {{name: id, expression: {{sql: c_id}}, datatype: Integer}}
      - {{name: active, expression: {{sql: c_active}}, datatype: Boolean}}
      - {{name: balance, expression: {{sql: c_balance}}, datatype: Decimal}}
    metrics:
      - {{name: headcount, expression: {{sql: COUNT(*)}}}}
{}",
        metrics("    ", of_orders),
        metrics("", of_model)
    )
}

/// The shop with this as a metric of `orders`.
pub fn of_orders(sql: &str) -> String {
    shop(&[("m", sql, "")], &[])
}

/// The shop with this as a metric of the model, which can use the metric `total`.
pub fn of_model(sql: &str) -> String {
    shop(&[("total", "SUM(amount)", "")], &[("m", sql, "")])
}

/// The metric `m`.
pub fn metric_m(model: &CheckedModel) -> MetricId {
    let resolved = model.resolved();
    let is_m = |id: &MetricId| resolved.metric(*id).expect("a metric").name().value == "m";
    resolved.metrics().find(is_m).expect("the metric m")
}

pub fn metric_facts(text: &str) -> String {
    let model = checked(text);
    let id = metric_m(&model);
    show_facts(facts_of(&model, Owner::Metric(id)))
}
