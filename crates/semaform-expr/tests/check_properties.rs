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

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn every_part_has_facts(choices in prop::collection::vec(any::<u16>(), 0..400)) {
        let columns = vec![("number", "n"), ("string", "s"), ("boolean", "b"), ("date", "d")];
        let mut writer = Writer::new(choices, columns);
        let (first, second) = (writer.any(4), writer.any(2));
        let model = checked(&with_fields(&[("f", &first, ""), ("g", &second, "")]));
        let owners: Vec<_> = model.resolved().fields().map(Owner::Field).collect();
        let mut ids = std::collections::HashSet::new();
        for part in parts(root(&model, owners[0])) {
            prop_assert!(model.expr_id(owners[1], part).is_none());
            let Some(id) = model.expr_id(owners[0], part) else {
                prop_assert!(is_unit(part), "{part:?} in {first}");
                continue;
            };
            prop_assert!(!is_unit(part) && ids.insert(id));
            let found = model.expr(id).expect("the part");
            prop_assert_eq!(found.range(), part.range());
            let facts = model.facts(id).expect("facts");
            let is_unknown = facts.value_type == ValueType::Unknown;
            prop_assert_eq!(is_unknown, facts.basis == Basis::Unestablished);
        }
    }
}
