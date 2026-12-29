//! What a refusal says, and where.

mod common;

use common::cases::{MODEL, Setting};
use common::{ADDED, checked};
use semaform_dialect::Code;
use semaform_dialect::snowflake::render;

fn refused(setting: &Setting) -> semaform_dialect::Refused {
    setting.render().expect_err("it is refused")
}

#[test]
fn every_problem_is_reported_in_order() {
    let setting = Setting::new("field", "raw = 1 AND DATE '2024-02-30' < ordered").expect("valid");
    let refused = refused(&setting);
    assert_eq!(
        setting.refusals(&refused),
        ["DIA002 at raw", "DIA007 at DATE '2024-02-30'"]
    );
    assert_eq!(refused.omitted, 0);
}

/// The model with a field `broken` of `orders`, and a metric of the model.
fn with_broken(field: &str, metric: &str) -> Setting {
    let text = MODEL
        .replace(
            "# case: field",
            &format!("- {{name: broken, expression: {field}}}"),
        )
        .replace(
            "# case: model_metric",
            &format!("- {{name: {ADDED}, expression: {{sql: \"{metric}\"}}}}"),
        );
    Setting::of(text).unwrap_or_else(|it| panic!("{it}"))
}

#[test]
fn a_refused_field_is_named_where_it_is_used() {
    let two_problems = "{sql: \"CASE WHEN raw = 1 THEN CURRENT_DATE END\"}";
    let setting = with_broken(two_problems, "MAX(orders.broken)");
    let refused = refused(&setting);
    assert_eq!(setting.refusals(&refused), ["DIA002 at orders.broken"]);
    let message = &refused.refusals[0].message;
    assert!(message.contains("field `broken` of `orders`"), "{message}");
}

#[test]
fn text_for_one_dialect_is_not_used() {
    let only = "{nonportable_dialects: [{dialect: SNOWFLAKE, expression: \"x::int\"}]}";
    let setting = with_broken(only, "SUM(orders.broken)");
    let found = refused(&setting);
    assert_eq!(setting.refusals(&found), ["DIA004 at orders.broken"]);

    let text = MODEL.replace(
        "# case: field",
        &format!("- {{name: {ADDED}, expression: {only}}}"),
    );
    let setting = Setting::of(text).unwrap_or_else(|it| panic!("{it}"));
    let found = refused(&setting);
    assert_eq!(setting.refusals(&found), [format!("DIA004 at {ADDED}")]);
    assert_eq!(found.refusals[0].part, None);
}

#[test]
fn a_blocked_metric_is_refused() {
    let setting = Setting::new("model_metric", "COUNT(*)").expect("valid");
    let refused = refused(&setting);
    assert_eq!(setting.refusals(&refused), [format!("DIA005 at {ADDED}")]);
    assert_eq!(refused.refusals[0].part, None);
}

#[test]
fn an_owner_of_another_model_is_refused() {
    let setting = Setting::new("field", "amount").expect("valid");
    let other = checked(&setting.document).expect("valid");
    let refused = render(&other, setting.owner, &setting.shop).expect_err("it is refused");
    let [refusal] = &refused.refusals[..] else {
        panic!("{refused}");
    };
    assert_eq!(refusal.code, Code::UnknownOwner);
    assert_eq!((refusal.part, refusal.place), (None, None));
}

#[test]
fn sql_has_a_limit() {
    // Each backslash is written twice. The quotes count too.
    let expression = |count: usize| format!("'{}'", "\\".repeat(count));
    let half = (1 << 19) - 1;
    let setting = Setting::new("field", &expression(half)).expect("valid");
    assert_eq!(setting.render().expect("written").sql.len(), 1 << 20);
    let setting = Setting::new("field", &expression(half + 1)).expect("valid");
    let refused = refused(&setting);
    assert_eq!(refused.refusals[0].code, Code::TooLong);
    assert!(refused.refusals[0].part.is_some());
}

#[test]
fn an_inexact_number_is_not_summed() {
    for argument in ["amount / 3", "COALESCE(amount / 3, 0)"] {
        let setting = Setting::new("dataset_metric", &format!("SUM({argument})")).expect("valid");
        let refused = refused(&setting);
        assert_eq!(refused.refusals[0].code, Code::TooInexact);
    }
    let setting = Setting::new("dataset_metric", "SUM(ROUND(amount / 3, 2))").expect("valid");
    assert!(setting.render().is_ok());
}

#[test]
fn a_filter_is_checked_although_its_argument_is_refused() {
    let setting = Setting::new("dataset_metric", "SUM(NULL) FILTER (WHERE raw)").expect("valid");
    let refused = setting.render().expect_err("no type");
    assert_eq!(
        setting.refusals(&refused),
        ["DIA002 at NULL", "DIA002 at raw"]
    );
}
