//! What aggregates and metrics give for a group without rows.

mod common;

use common::checking::*;
use common::signatures::{Row, rows};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use semaform_expr::*;

/// The value of a metric of `orders`, which is one component.
fn of_metric(sql: &str) -> EmptyInput {
    let model = checked(&of_orders(sql));
    let metric = model.metric(metric_m(&model)).expect("the metric");
    match metric.queryable() {
        Queryable::Yes([component]) => component.empty_input,
        other => panic!("{sql}: {other:?}"),
    }
}

fn check_each(cases: &[(&str, EmptyInput)]) {
    for (sql, expected) in cases {
        assert_eq!(of_metric(sql), *expected, "{sql}");
    }
}

fn call(row: &Row) -> String {
    let arguments = row.parameters.iter().take(row.least().max(1));
    let arguments: Vec<_> = arguments
        .map(|it| if it.rule.is_some() { "0.5" } else { "id" })
        .collect();
    let within = if row.sort_item.is_some() {
        " WITHIN GROUP (ORDER BY id)"
    } else {
        ""
    };
    format!("{}({}){within}", row.name, arguments.join(", "))
}

#[test]
fn aggregates_over_no_rows() {
    let mut tried = 0;
    for row in rows().iter().filter(|it| it.is_aggregate()) {
        let expected = match row.empty {
            "null" => EmptyInput::Null,
            "zero" => EmptyInput::Zero,
            "unknown" => EmptyInput::Unknown,
            other => panic!("a value {other}"),
        };
        let sql = call(row);
        assert_eq!(of_metric(&sql), expected, "{sql}");
        let model = checked(&of_orders(&format!("{sql} + 1")));
        let owner = Owner::Metric(metric_m(&model));
        let whole = root(&model, owner);
        let ExprKind::Chain(chain) = whole.kind() else {
            panic!("{whole:?}");
        };
        let on_empty = |part: &Expr| model.on_empty(model.expr_id(owner, part).expect("an id"));
        assert_eq!(on_empty(&chain.first), Some(expected), "{sql}");
        assert_eq!(on_empty(whole), None);
        assert_eq!(on_empty(&chain.rest[0].operand), None);
        tried += 1;
    }
    assert_eq!(tried, 16);
    check_each(&[
        ("COUNT(*)", EmptyInput::Zero),
        ("COUNT(DISTINCT id) FILTER (WHERE active)", EmptyInput::Zero),
        ("AGG(source.revenue)", EmptyInput::Unknown),
    ]);

    let model = checked(&of_orders("SUM(amount)"));
    let owner = Owner::Metric(metric_m(&model));
    let id = model.expr_id(owner, root(&model, owner)).expect("an id");
    assert_eq!(checked(&of_orders("SUM(amount)")).on_empty(id), None);
}

#[test]
fn expressions_over_no_rows() {
    use EmptyInput::{Evaluate, Null, Unknown, Zero};
    check_each(&[
        ("COALESCE(SUM(amount), 0)", Zero),
        ("COALESCE(SUM(amount), - 0.0)", Zero),
        ("SUM(amount) / NULLIF(COUNT(*), 0)", Null),
        ("COALESCE(SUM(amount), 1)", Evaluate),
        ("SUM(amount) / COUNT(*)", Evaluate),
        ("ZEROIFNULL(SUM(amount))", Zero),
        ("ZEROIFNULL(COUNT(*))", Zero),
        ("NULLIFZERO(COUNT(*))", Null),
        ("NULLIFZERO(SUM(amount))", Null),
        ("NULLIFZERO(APPROX_COUNT_DISTINCT(id))", Unknown),
        ("COALESCE(SUM(amount), SUM(cost))", Null),
        ("COALESCE(SUM(amount), NULL, COUNT(*), 1)", Zero),
        ("COALESCE(NULLIF(1, 1), APPROX_COUNT_DISTINCT(id))", Unknown),
        (
            "COALESCE(NULLIF(1, 1), 2, APPROX_COUNT_DISTINCT(id))",
            Evaluate,
        ),
        ("COALESCE(COUNT(*), APPROX_COUNT_DISTINCT(id))", Zero),
        ("COALESCE(APPROX_COUNT_DISTINCT(id), 0)", Unknown),
        ("SUM(amount) / 2", Null),
        ("SUM(amount) / - 2", Null),
        ("2 / SUM(amount)", Null),
        ("SUM(amount) % 2", Null),
        ("MOD(SUM(amount), 2)", Null),
        ("MOD(SUM(amount), COUNT(*))", Evaluate),
        ("NULLIF(SUM(amount), 0)", Null),
        ("NULLIF(SUM(amount), 1 / COUNT(*))", Evaluate),
        ("NULLIF(COUNT(*), NULL)", Evaluate),
        ("SUM(amount) / 0", Evaluate),
        ("SUM(amount) / 0e5", Evaluate),
        ("SUM(amount) + 1 / COUNT(*)", Evaluate),
        ("1 / COUNT(*) + SUM(amount)", Evaluate),
        ("COUNT(*) + COUNT(id) - 0", Zero),
        ("COUNT(*) * 0", Zero),
        ("COUNT(*) + 1", Evaluate),
        ("COUNT(*) + SUM(amount)", Null),
        ("APPROX_COUNT_DISTINCT(id) + 1", Unknown),
        ("APPROX_COUNT_DISTINCT(id) + SUM(amount)", Null),
        ("- SUM(amount)", Null),
        ("- COUNT(*)", Evaluate),
        ("CONCAT(MIN(status), 'x')", Evaluate),
        ("MIN(status) || 'x'", Null),
        ("SUM(amount) > 1", Null),
        ("SUM(amount) IS NULL", Evaluate),
        ("SUM(amount) IS DISTINCT FROM 1", Evaluate),
        ("SUM(amount) BETWEEN 1 AND 2", Null),
        ("1 BETWEEN SUM(amount) AND 0", Evaluate),
        ("SUM(amount) IN (1, 2)", Null),
        ("1 IN (SUM(amount), 1)", Evaluate),
        ("NOT MAX(active)", Null),
        ("MAX(active) AND FALSE", Evaluate),
        ("MAX(active) OR TRUE", Evaluate),
        ("MIN(status) LIKE 'a%'", Null),
        ("CASE WHEN COUNT(*) > 0 THEN SUM(amount) END", Evaluate),
        (
            "CASE WHEN COUNT(*) > 0 THEN APPROX_COUNT_DISTINCT(id) END",
            Unknown,
        ),
        ("IF(COUNT(*) > 0, 1, 2)", Evaluate),
        ("GREATEST(SUM(amount), 1)", Null),
        ("EXTRACT(YEAR FROM MAX(day))", Null),
        ("DATEDIFF(day, MIN(day), MAX(day))", Null),
        ("CAST(SUM(amount) AS DOUBLE)", Null),
        ("CAST(COUNT(*) AS DOUBLE)", Evaluate),
        ("TRY_CAST(MIN(status) AS DOUBLE)", Null),
        ("LN(SUM(amount))", Null),
    ]);
}

#[test]
fn what_can_fail_is_never_certain() {
    use EmptyInput::{Evaluate, Null, Unknown};
    let on_empty = |sql: &str| {
        let text = of_orders(sql).replace(
            "      - {name: foreign,",
            "      - {name: broken, expression: {sql: 1 / 0}}
      - {name: nothing, expression: {sql: '0'}}
      - {name: partly_broken, expression: {sql: o_amount + LN(0)}}
      - {name: broken_window, expression: {sql: SUM(o_amount + 1 / 0) OVER ()}}
      - {name: foreign,",
        );
        let model = checked(&text);
        let owner = Owner::Metric(metric_m(&model));
        let id = model.expr_id(owner, root(&model, owner)).expect("an id");
        let component = match model.metric(metric_m(&model)).expect("it").queryable() {
            Queryable::Yes([component]) => Some(component.empty_input),
            _ => None,
        };
        // The aggregate as a part, or the whole metric.
        model.on_empty(id).or(component).expect("a value")
    };
    for (sql, expected) in [
        ("SUM(amount) + AGG(source.revenue)", Unknown),
        ("COALESCE(COUNT(*), AGG(source.revenue))", Unknown),
        ("SUM(amount) + CAST('a' AS INTEGER)", Evaluate),
        ("SUM(amount) + TRY_CAST('a' AS INTEGER)", Null),
        ("SUM(amount) + LN(0)", Evaluate),
        ("COALESCE(COUNT(*), 1 / 0)", Evaluate),
        ("SUM(1 / 0)", Evaluate),
        // A warehouse can compute the constant before it reads a row.
        ("SUM(amount + 1 / 0)", Evaluate),
        ("SUM(amount) FILTER (WHERE LN(0) > 1)", Evaluate),
        ("SUM(1 / 0 * amount)", Evaluate),
        ("SUM((1 / 0) * amount)", Evaluate),
        ("SUM(1 / 2 / 0 * amount)", Evaluate),
        ("SUM(1 / 2 * amount / 0)", Null),
        // So can it if a field has the constant.
        ("SUM(broken)", Evaluate),
        ("SUM(broken + 1)", Evaluate),
        ("SUM(broken + 1 + amount)", Evaluate),
        ("SUM(1 / nothing)", Evaluate),
        ("SUM(1 / nothing * amount)", Evaluate),
        ("SUM(amount / nothing)", Null),
        ("SUM(partly_broken)", Evaluate),
        ("SUM(broken_window)", Evaluate),
        ("SUM(foreign)", Unknown),
        // A literal that is no date fails, but others do not.
        (
            "SUM(amount) FILTER (WHERE day > DATE '2026-02-30')",
            Evaluate,
        ),
        ("SUM(amount) FILTER (WHERE day > DATE '2026-02-28')", Null),
        // These are computed for each row, of which there is none.
        ("SUM(amount / 0)", Null),
        ("SUM(CAST(status AS INTEGER))", Null),
    ] {
        assert_eq!(on_empty(sql), expected, "{sql}");
    }
}

/// A warehouse converts the string, which can fail. Before it reads a row too, if the string is
/// a constant.
#[test]
fn a_compared_string_that_is_converted_can_fail() {
    use EmptyInput::{Evaluate, Null, Zero};
    check_each(&[
        ("COALESCE(COUNT(*), CASE WHEN 1 = 'a' THEN 1 END)", Evaluate),
        ("SUM(amount) + NULLIF(1, 'a')", Evaluate),
        ("SUM(amount) > 'a'", Evaluate),
        ("SUM(amount) BETWEEN 'a' AND 2", Evaluate),
        ("SUM(amount) IN (1, 'a')", Evaluate),
        (
            "COALESCE(COUNT(*), CASE WHEN 1 IS DISTINCT FROM 'a' THEN 1 END)",
            Evaluate,
        ),
        ("COALESCE(COUNT(*), CASE 1 WHEN 'a' THEN 1 END)", Evaluate),
        ("SUM(amount) FILTER (WHERE amount > 'a')", Evaluate),
        ("SUM(CASE id WHEN 'a' THEN 1 END)", Evaluate),
        ("MAX(day) > '2026-02-30'", Evaluate),
        // Null is converted to null, and strings are compared as they are.
        ("MIN(status) = 1", Null),
        ("SUM(amount) = NULL", Null),
        ("MIN(status) = 'a'", Null),
        ("SUM(amount) FILTER (WHERE status = 'a')", Null),
        // The results of `CASE` are not compared.
        ("COUNT(CASE id WHEN 1 THEN 'a' END)", Zero),
        // This is computed for each row, of which there is none.
        ("SUM(amount) FILTER (WHERE status > 1)", Null),
        // Surely a date, as with `DATE '…'`.
        ("MAX(day) > '2026-02-28'", Null),
        ("SUM(amount) FILTER (WHERE day >= '2026-02-28')", Null),
        ("COUNT(*) FILTER (WHERE day >= '2026-02-30')", Evaluate),
    ]);
}

/// `anything` has no declared type.
#[test]
fn a_compared_value_without_a_type_can_be_a_string() {
    use EmptyInput::{Evaluate, Null};
    check_each(&[
        (
            "SUM(amount) + NULLIF(1, COALESCE(MAX(anything), 'a'))",
            Evaluate,
        ),
        (
            "COALESCE(COUNT(*), CASE WHEN 'a' = COALESCE(MAX(anything), 1) THEN 1 END)",
            Evaluate,
        ),
        ("MAX(anything) = 'a'", Evaluate),
        // Null is converted to null, and zero is a number.
        ("MAX(anything) = 1", Null),
        ("MAX(anything) = MIN(anything)", Null),
        ("NULLIF(COALESCE(MAX(anything), 0), 0)", Null),
        // It can only be null.
        (
            "SUM(amount) + NULLIF(1, CASE WHEN COUNT(*) > 0 THEN NULL END)",
            Null,
        ),
        // For each row. The requirements have the comparison.
        ("SUM(amount) FILTER (WHERE anything = 'a')", Null),
        ("SUM(amount) FILTER (WHERE anything > 1)", Null),
    ]);
}

/// Comparing each value with each other one would take minutes.
#[test]
fn a_long_list_is_checked_quickly() {
    let list = vec!["'a'"; 40_000].join(", ");
    let sql = format!("SUM(amount) FILTER (WHERE status IN ({list}))");
    let start = std::time::Instant::now();
    assert_eq!(of_metric(&sql), EmptyInput::Null);
    let took = start.elapsed();
    assert!(took.as_secs() < 10, "{took:?}");
}

#[test]
fn components_of_a_model_metric() {
    let text = shop(
        &[
            ("orders_made", "COUNT(*)", ""),
            ("mean", "SUM(amount) / COUNT(*)", ""),
            ("measured", "AGG(source.x)", ""),
        ],
        &[(
            "m",
            "COALESCE(SUM(orders.amount), 0) + AGG(orders.orders_made) + AGG(orders.mean) \
             + AGG(orders.measured) + COUNT(orders.id)",
            "",
        )],
    );
    let model = checked(&text);
    let metric = model.metric(metric_m(&model)).expect("the metric");
    let Queryable::Yes(components) = metric.queryable() else {
        panic!("{:?}", metric.queryable());
    };
    let found: Vec<_> = components.iter().map(|it| it.empty_input).collect();
    let expected = [
        EmptyInput::Null,
        EmptyInput::Zero,
        EmptyInput::Evaluate,
        EmptyInput::Unknown,
        EmptyInput::Zero,
    ];
    assert_eq!(found, expected);
    for component in components {
        let (ComponentSource::Aggregate(call) | ComponentSource::Evaluated { call, .. }) =
            component.source
        else {
            panic!("{component:?}");
        };
        assert_eq!(model.on_empty(call), Some(component.empty_input));
    }
}

/// A number computed from aggregates.
#[derive(Clone, Debug)]
enum Number {
    /// The SQL, and each value that it can have over no rows.
    Leaf(&'static str, &'static [Value]),
    Operation(&'static str, Box<[Number; 2]>),
    Call(&'static str, Vec<Number>),
    Cast(&'static str, Box<Number>),
    /// `CASE WHEN a > b THEN a ELSE c END`
    Case(Box<[Number; 3]>),
}

/// A number, null, or an error.
type Value = Result<Option<f64>, ()>;

const NULL: Value = Ok(None);
const ZERO: Value = Ok(Some(0.0));
const ONE: Value = Ok(Some(1.0));

const LEAVES: [(&str, &[Value]); 11] = [
    ("SUM(amount)", &[NULL]),
    ("COUNT(*)", &[ZERO]),
    ("MIN(rate)", &[NULL]),
    ("COUNT(id)", &[ZERO]),
    ("APPROX_COUNT_DISTINCT(id)", &[NULL, ZERO]),
    ("AGG(source.x)", &[NULL, ZERO, ONE, Err(())]),
    ("SUM(1 / 0)", &[NULL, Err(())]),
    ("NULL", &[NULL]),
    ("0", &[ZERO]),
    ("1", &[ONE]),
    ("- 2.5", &[Ok(Some(-2.5))]),
];

impl Number {
    fn sql(&self) -> String {
        match self {
            Self::Leaf(sql, _) => (*sql).to_owned(),
            Self::Operation(name, operands) => {
                format!("({} {name} {})", operands[0].sql(), operands[1].sql())
            }
            Self::Call(name, arguments) => {
                let arguments: Vec<_> = arguments.iter().map(Self::sql).collect();
                format!("{name}({})", arguments.join(", "))
            }
            Self::Cast(name, operand) => format!("{name}({} AS DOUBLE)", operand.sql()),
            Self::Case(it) => {
                let [a, b, c] = it.each_ref().map(Self::sql);
                format!("CASE WHEN {a} > {b} THEN {a} ELSE {c} END")
            }
        }
    }

    /// The value in one of many worlds. Whatever the specification leaves open is chosen
    /// by `choose`, which gets the number of options. An error anywhere is one of the whole,
    /// since a warehouse can compute parts that turn out not to be needed.
    fn value(&self, choose: &mut impl FnMut(usize) -> usize) -> Value {
        match self {
            Self::Leaf(_, values) => values[choose(values.len())],
            Self::Operation(name, operands) => {
                let (a, b) = (operands[0].value(choose)?, operands[1].value(choose)?);
                operation(name, a, b, choose)
            }
            Self::Cast(name, operand) => match (operand.value(choose)?, *name) {
                (None, _) => NULL,
                (value, "TRY_CAST") => [Ok(value), NULL][choose(2)],
                (value, _) => [Ok(value), Err(())][choose(2)],
            },
            Self::Case(it) => {
                let [a, b, c] = [&it[0], &it[1], &it[2]].map(|it| it.value(choose));
                let (a, b, c) = (a?, b?, c?);
                let is_greater = a.zip(b).is_some_and(|(a, b)| a > b);
                Ok(if is_greater { a } else { c })
            }
            Self::Call(name, arguments) => {
                let values = arguments.iter().map(|it| it.value(choose));
                let values = values.collect::<Result<Vec<_>, ()>>()?;
                let first = values[0];
                match *name {
                    "COALESCE" => Ok(values.into_iter().flatten().next()),
                    "NULLIF" => Ok(first.filter(|_| first != values[1])),
                    "ZEROIFNULL" => Ok(first.or(Some(0.0))),
                    "NULLIFZERO" => Ok(first.filter(|it| *it != 0.0)),
                    "GREATEST" => Ok(first.zip(values[1]).map(|(a, b)| a.max(b))),
                    "MOD" => operation("%", first, values[1], choose),
                    "LN" | "ABS" if first.is_none() => NULL,
                    "LN" => doubtful_of(first.map(f64::ln).filter(|it| it.is_finite()), choose),
                    "ABS" => doubtful_of(first.map(f64::abs), choose),
                    other => panic!("{other}"),
                }
            }
        }
    }

    fn has_aggregate(&self) -> bool {
        self.sql().contains("(id)") || self.sql().contains("(*)") || {
            let sql = self.sql();
            ["SUM(", "MIN(", "AGG("].iter().any(|it| sql.contains(it))
        }
    }
}

fn doubtful_of(value: Option<f64>, choose: &mut impl FnMut(usize) -> usize) -> Value {
    [Ok(value), NULL, Err(())][choose(3)]
}

fn operation(
    name: &str,
    a: Option<f64>,
    b: Option<f64>,
    choose: &mut impl FnMut(usize) -> usize,
) -> Value {
    if matches!(name, "/" | "%") && b == Some(0.0) {
        // Also if the other is null.
        return [NULL, Err(())][choose(2)];
    }
    Ok(a.zip(b).map(|(a, b)| match name {
        "+" => a + b,
        "-" => a - b,
        "*" => a * b,
        "/" => a / b,
        "%" => a % b,
        other => panic!("{other}"),
    }))
}

fn numbers() -> impl Strategy<Value = Number> {
    let leaf = prop::sample::select(&LEAVES[..]);
    let leaf = leaf.prop_map(|(sql, values)| Number::Leaf(sql, values));
    leaf.prop_recursive(3, 20, 3, |inner| {
        let two = || (inner.clone(), inner.clone());
        let operators = prop::sample::select(&["+", "-", "*", "/", "%"][..]);
        let of_one = prop::sample::select(&["ZEROIFNULL", "NULLIFZERO", "LN", "ABS"][..]);
        let of_two = prop::sample::select(&["NULLIF", "GREATEST", "MOD", "COALESCE"][..]);
        let casts = prop::sample::select(&["CAST", "TRY_CAST"][..]);
        prop_oneof![
            3 => (operators, two()).prop_map(|(it, (a, b))| Number::Operation(it, [a, b].into())),
            2 => (of_two, two()).prop_map(|(it, (a, b))| Number::Call(it, vec![a, b])),
            2 => prop::collection::vec(inner.clone(), 2..4)
                .prop_map(|it| Number::Call("COALESCE", it)),
            2 => (of_one, inner.clone()).prop_map(|(it, a)| Number::Call(it, vec![a])),
            1 => (casts, inner.clone()).prop_map(|(it, a)| Number::Cast(it, a.into())),
            1 => (two(), inner.clone()).prop_map(|((a, b), c)| Number::Case([a, b, c].into())),
        ]
    })
}

#[test]
fn certain_values_are_right() {
    let rng = TestRng::deterministic_rng(RngAlgorithm::ChaCha);
    let mut runner = TestRunner::new_with_rng(Config::default(), rng);
    let (mut nulls, mut zeros) = (0, 0);
    for _ in 0..2500 {
        let number = numbers().new_tree(&mut runner).expect("a number").current();
        if !number.has_aggregate() {
            continue;
        }
        let sql = number.sql();
        let expected = match of_metric(&sql) {
            EmptyInput::Null => {
                nulls += 1;
                NULL
            }
            EmptyInput::Zero => {
                zeros += 1;
                ZERO
            }
            _ => continue,
        };
        for _ in 0..20 {
            let mut choose = |count: usize| (0..count).new_tree(&mut runner).expect("it").current();
            assert_eq!(number.value(&mut choose), expected, "{sql}");
        }
    }
    assert!(nulls > 200 && zeros > 50, "{nulls} {zeros}");
}
