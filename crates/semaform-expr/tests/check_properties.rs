//! Properties of checked expressions that hold for any model.

mod common;

use common::checking::*;
use common::valid::Writer;
use proptest::prelude::*;
use semaform_expr::*;

/// Every part of a tree.
fn parts(expr: &Expr) -> Vec<&Expr> {
    let (mut found, mut open) = (Vec::new(), vec![expr]);
    while let Some(part) = open.pop() {
        found.push(part);
        open.extend(common::children(part));
    }
    found
}

fn is_unit(part: &Expr) -> bool {
    let name = |part: &Expr| match part.kind() {
        ExprKind::Name(name) => name.parts[0].value.to_lowercase(),
        _ => String::new(),
    };
    ["day", "month", "hour"].contains(&name(part).as_str())
}

/// Whether every part of `owner` has facts of its own, which no other owner can get.
fn have_facts(model: &CheckedModel, owner: Owner, other: Owner) -> Result<(), TestCaseError> {
    let mut ids = std::collections::HashSet::new();
    for part in parts(root(model, owner)) {
        prop_assert!(model.expr_id(other, part).is_none());
        let Some(id) = model.expr_id(owner, part) else {
            prop_assert!(is_unit(part), "{:?}", part);
            continue;
        };
        prop_assert!(!is_unit(part) && ids.insert(id));
        let found = model.expr(id).expect("the part");
        prop_assert_eq!(found.range(), part.range());
        let facts = model.facts(id).expect("facts");
        let is_unknown = facts.value_type == ValueType::Unknown;
        prop_assert_eq!(is_unknown, facts.basis == Basis::Unestablished);
    }
    Ok(())
}

const COLUMNS: [(&str, &str); 4] = [
    ("number", "n"),
    ("string", "s"),
    ("boolean", "b"),
    ("date", "d"),
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn every_part_of_a_field_has_facts(choices in prop::collection::vec(any::<u16>(), 0..400)) {
        let mut writer = Writer::new(choices, COLUMNS.to_vec());
        let (first, second) = (writer.any(4), writer.any(2));
        let model = checked(&with_fields(&[("f", &first, ""), ("g", &second, "")]));
        let owners: Vec<_> = model.resolved().fields().map(Owner::Field).collect();
        have_facts(&model, owners[0], owners[1])?;
    }

    #[test]
    fn every_part_of_a_metric_has_facts(choices in prop::collection::vec(any::<u16>(), 0..400)) {
        let names = vec![
            ("number", "amount"),
            ("number", "source.n"),
            ("string", "status"),
            ("boolean", "active"),
            ("date", "source.d"),
        ];
        let mut writer = Writer::new(choices, names);
        let (first, second) = (writer.metric(2), writer.metric(1));
        let model = checked(&shop(&[("a", &first, ""), ("b", &second, "")], &[]));
        let owners: Vec<_> = model.resolved().metrics().map(Owner::Metric).collect();
        have_facts(&model, owners[0], owners[1])?;
    }
}
