//! What the warehouse must confirm, and what an expression depends on.

mod common;

use std::collections::HashSet;

use common::checking::*;
use common::signatures::rows;
use common::valid::Writer;
use proptest::prelude::*;
use semaform_expr::*;
use semaform_model::DataType;

/// Each requirement as its kind and the text at its place.
fn show(text: &str) -> Vec<String> {
    let model = checked(text);
    let at = |id: ExprId| slice(text, model.place(id).expect("a place"));
    let show = |it: &Requirement| {
        let kind = match &it.kind {
            RequirementKind::Family(family) => format!("{family:?}"),
            RequirementKind::Value(rule) => format!("{rule:?}"),
            RequirementKind::SameFamily(other) => format!("like {}", at(*other)),
            RequirementKind::OneFamily => "one family".to_owned(),
            RequirementKind::Comparable(other) => format!("beside {}", at(*other)),
            RequirementKind::DeclaredType(datatype) => format!("declared {datatype}"),
            RequirementKind::JoinComparable { pair } => format!("pair {pair}"),
            RequirementKind::MatchesOne {
                step_from,
                unique_by,
            } => {
                let from = model.resolved().dataset(*step_from).expect("a dataset");
                format!("one from {} by {unique_by:?}", from.name().value)
            }
            other => format!("{other:?}"),
        };
        let place = it.place(&model).expect("a place");
        format!("{kind}: {}", slice(text, place))
    };
    model.requirements().iter().map(show).collect()
}

#[track_caller]
fn of_fields(fields: &[(&str, &str, &str)], expected: &[&str]) {
    assert_eq!(show(&with_fields(fields)), expected, "{fields:?}");
}

/// A dataset with nothing but these metrics.
fn with_metrics(metrics: &str) -> String {
    format!(
        "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: t\n    source: s.t\n    \
         metrics:\n{metrics}"
    )
}

#[test]
fn untyped_columns() {
    of_fields(
        &[("f", "a + 1", ""), ("g", "LOWER(b)", ""), ("h", "c", "")],
        &[
            "SourceColumn: a",
            "Number: a",
            "SourceColumn: b",
            "String: b",
            "SourceColumn: c",
        ],
    );
}

#[test]
fn declared_and_proven_types() {
    of_fields(
        &[
            ("one", "1", ", datatype: Integer"),
            ("two", "1", ", datatype: Decimal"),
            ("three", "x", ", datatype: Integer"),
            ("four", "x", ", datatype: Opaque"),
            ("five", "1 + 1", ""),
        ],
        &[
            "declared Decimal: two",
            "declared Integer: three",
            "SourceColumn: x",
            "declared Opaque: four",
        ],
    );
    // A use relies on the declared type, which was required once.
    let text = shop(&[("m", "SUM(amount) + SUM(anything)", "")], &[]);
    let found = show(&text);
    let of_uses: Vec<_> = found.iter().filter(|it| it.starts_with("Number")).collect();
    // The field `share` computes with a column.
    assert_eq!(
        of_uses,
        ["Number: o_amount", "Number: o_amount", "Number: anything"]
    );
}

#[test]
fn values_beside_others() {
    of_fields(
        &[("f", "CURRENT_DATE >= '2024-01-01'", "")],
        &["beside CURRENT_DATE: '2024-01-01'"],
    );
    of_fields(
        &[("f", "a = b", "")],
        &["SourceColumn: a", "SourceColumn: b", "beside a: b"],
    );
    of_fields(
        &[("f", "a IN (NULL, 'x', 5)", "")],
        &["SourceColumn: a", "beside a: 'x'", "beside a: 5"],
    );
    // A string may be converted to either, but then the others still have to fit.
    of_fields(
        &[("f", "'1' IN (1, flag)", "")],
        &[
            "one family: '1' IN (1, flag)",
            "beside '1': 1",
            "SourceColumn: flag",
            "beside '1': flag",
        ],
    );
    of_fields(&[("f", "'a' = 'b'", "")], &[]);
    of_fields(
        &[("f", "a = 'b'", "")],
        &["SourceColumn: a", "beside a: 'b'"],
    );
    // That one string can be converted says nothing about another.
    of_fields(
        &[("f", "x IN ('1', 'bad')", "")],
        &["SourceColumn: x", "beside x: '1'", "beside x: 'bad'"],
    );
    of_fields(
        &[("f", "'5' BETWEEN x AND 'b'", "")],
        &["SourceColumn: x", "beside '5': x"],
    );
    of_fields(
        &[("f", "'1' IN (code, amount, flag)", "")],
        &[
            "one family: '1' IN (code, amount, flag)",
            "SourceColumn: code",
            "beside '1': code",
            "SourceColumn: amount",
            "beside '1': amount",
            "SourceColumn: flag",
            "beside '1': flag",
        ],
    );
    of_fields(
        &[("f", "x IN (1, 2)", "")],
        &["SourceColumn: x", "beside x: 1", "beside x: 2"],
    );
    of_fields(
        &[("f", "CASE x WHEN '1' THEN 1 WHEN 'bad' THEN 2 END", "")],
        &["SourceColumn: x", "beside x: '1'", "beside x: 'bad'"],
    );
    of_fields(
        &[("f", "COALESCE(a, b, NULL)", "")],
        &["SourceColumn: a", "SourceColumn: b", "like a: b"],
    );
    of_fields(
        &[("f", "COALESCE(a, b, 1)", "")],
        &[
            "SourceColumn: a",
            "Number: a",
            "SourceColumn: b",
            "Number: b",
        ],
    );
}

#[test]
fn beginnings_of_chains() {
    of_fields(
        &[("f", "a + b || 'x'", "")],
        &[
            "Text: a + b",
            "SourceColumn: a",
            "Number: a",
            "SourceColumn: b",
            "Number: b",
        ],
    );
    of_fields(
        &[("f", "CONCAT(1, NULL, 'a', c)", "")],
        &["Text: 1", "SourceColumn: c", "Text: c"],
    );
}

#[test]
fn rules_for_values() {
    of_fields(
        &[("f", "DATEADD(day, delay, d)", "")],
        &[
            "SourceColumn: delay",
            "Number: delay",
            "Whole: delay",
            "SourceColumn: d",
            "Date: d",
        ],
    );
    of_fields(
        &[("f", "NTILE(2 + 2) OVER ()", "")],
        &["WholeOverZero: 2 + 2"],
    );
    of_fields(&[("f", "NTILE(4) OVER ()", "")], &[]);
    // An integer is whole, but can be negative.
    of_fields(
        &[
            ("f", "DATEADD(day, LENGTH('a'), CURRENT_DATE)", ""),
            ("g", "LEFT('a', LENGTH('b'))", ""),
            ("h", "ROUND(1.5, NULL)", ""),
        ],
        &["WholeFromZero: LENGTH('b')"],
    );
}

#[test]
fn measures_of_the_source() {
    let text = with_metrics("      - {name: m, expression: {sql: AGG(source.revenue) / 2}}\n");
    assert_eq!(
        show(&text),
        [
            "Number: AGG(source.revenue)",
            "SourceMeasure: source.revenue"
        ]
    );
}

#[test]
fn aliased_metrics_have_their_own() {
    let text = with_metrics(
        "      - {name: a, expression: &e {sql: SUM(source.x)}}\n      \
         - {name: b, expression: *e}\n",
    );
    assert_eq!(
        show(&text),
        [
            "SourceColumn: source.x",
            "Number: source.x",
            "Number: source.x"
        ]
    );
    let model = checked(&text);
    let owners: Vec<_> = model.requirements()[1..]
        .iter()
        .map(|it| match it.subject {
            RequirementSubject::Expr(id) => id.owner(),
            ref other => panic!("{other:?}"),
        })
        .collect();
    let metrics: Vec<_> = model.resolved().metrics().map(Owner::Metric).collect();
    assert_eq!(owners, metrics);
}

#[test]
fn nulls_need_nothing() {
    for sql in [
        "NULL",
        "COALESCE(NULL, 1)",
        "COALESCE(NULL, NULL)",
        "CAST(NULL AS INTEGER)",
        "1 + NULL",
        "CASE WHEN TRUE THEN NULL ELSE 1 END",
        "NULL = NULL",
        "NULL = 1",
        "LOWER(NULL)",
        "NULLIF(NULL, 1)",
        "NULL AND NULL",
        "NULL || 'a'",
        "LEFT(NULL, NULL)",
        "EXTRACT(YEAR FROM NULL)",
    ] {
        of_fields(&[("f", sql, "")], &[]);
    }
    let text = with_metrics("      - {name: m, expression: {sql: MIN(NULL) + SUM(NULL)}}\n");
    assert_eq!(show(&text), [""; 0]);
}

#[test]
fn a_source_column_is_required_once() {
    of_fields(
        &[
            ("f", "a", ""),
            ("g", "A", ""),
            ("h", "\"A\"", ""),
            ("i", "\"a\"", ""),
        ],
        &["SourceColumn: a", "SourceColumn: \\\"a\\\""],
    );
}

/// Two datasets joined by these relationships. `customers` has a primary key of `id` and
/// a unique key of `code` and `day`.
fn joined(relationships: &str) -> String {
    format!(
        "version: \"0.3.0.dev0\"
name: m
datasets:
  - name: orders
    source: s.orders
    fields:
      - {{name: customer, expression: {{sql: '1'}}, datatype: Integer}}
      - {{name: code, expression: {{sql: \"'a'\"}}}}
      - {{name: day, expression: {{sql: CURRENT_DATE}}}}
      - {{name: untyped, expression: {{sql: o}}}}
  - name: customers
    source: s.customers
    primary_key: [id]
    unique_keys: [[code, day], [flag]]
    fields:
      - {{name: id, expression: {{sql: '1'}}, datatype: Integer}}
      - {{name: code, expression: {{sql: \"'a'\"}}}}
      - {{name: day, expression: {{sql: CURRENT_DATE}}}}
      - {{name: flag, expression: {{sql: 'TRUE'}}}}
{relationships}"
    )
}

#[test]
fn keys_and_joins() {
    let keys = [
        "UniqueValues: id",
        "RowIdentity: id",
        "UniqueValues: code",
        "UniqueValues: flag",
    ];
    let of_joins = |relationships: &str| {
        let found = show(&joined(&format!("relationships:\n{relationships}")));
        let (column, found) = found.split_first().expect("a requirement");
        assert_eq!(column, "SourceColumn: o");
        let (own, rest) = found.split_at(keys.len());
        assert_eq!(own, keys);
        rest.to_vec()
    };
    // Keys need no relationship.
    let found = show(&joined(""));
    assert_eq!(found[1..], keys);
    // Both sides are proven.
    let by_id = "  - {name: r, from: orders, to: customers, from_columns: [customer], \
                 to_columns: [id]}\n";
    assert_eq!(of_joins(by_id), ["one from orders by DeclaredKey: r"]);
    let text_to_number = by_id.replace("[customer]", "[code]");
    assert_eq!(
        of_joins(&text_to_number),
        ["pair 0: r", "one from orders by DeclaredKey: r"]
    );
    // One side only claims to be a number.
    let claimed = by_id.replace("[customer]", "[untyped]");
    let text = joined(&format!("relationships:\n{claimed}"))
        .replace("{sql: o}}", "{sql: o}, datatype: Integer}");
    let found = show(&text);
    assert!(found.contains(&"declared Integer: untyped".to_owned()));
    assert!(found.contains(&"pair 0: r".to_owned()));
    let composite = "  - {name: r, from: orders, to: customers, \
                     from_columns: [code, untyped], to_columns: [code, day]}\n";
    assert_eq!(
        of_joins(composite),
        ["pair 1: r", "one from orders by DeclaredKey: r"]
    );
    let both_ways = by_id.replace("]}", "], cardinality: OneToOne}");
    assert_eq!(
        of_joins(&both_ways),
        [
            "one from orders by DeclaredKey: r",
            "one from customers by DeclaredCardinality: r"
        ]
    );
}

#[test]
fn joins_that_cannot_match() {
    let text = joined(
        "relationships:\n  - {name: r, from: orders, to: customers, \
         from_columns: [day], to_columns: [flag]}\n",
    );
    assert_eq!(faults(&text), ["EXP046 r"]);
    let found = report(&text);
    let found = &found.diagnostics[0];
    assert_eq!(found.subject, Subject::Relationship("r".to_owned()));
    let related: Vec<_> = found
        .related
        .iter()
        .map(|it| slice(&text, it.span))
        .collect();
    assert_eq!(related, ["day", "flag"]);
}

#[test]
fn only_a_primary_key_tells_rows_apart() {
    let model = checked(&joined(""));
    let resolved = model.resolved();
    let datasets: Vec<_> = resolved.datasets().collect();
    assert_eq!(model.row_identity(datasets[0]), None);
    let identity = model.row_identity(datasets[1]).expect("a key");
    assert_eq!(resolved.key_kind(identity), Some(KeyKind::Primary));
    // Unique keys are never offered.
    let text = joined("").replace("    primary_key: [id]\n", "");
    let model = checked(&text);
    let customers = model.resolved().datasets().nth(1).expect("a dataset");
    assert_eq!(model.resolved().keys(customers).count(), 2);
    assert_eq!(model.row_identity(customers), None);
    assert_eq!(model.row_identity(datasets[1]), None);
}

/// The only fault, and the places it relates to.
#[track_caller]
fn fault(text: &str) -> String {
    let report = report(text);
    let [found] = &report.diagnostics[..] else {
        panic!("{:?}\n{text}", faults(text));
    };
    let related = found.related.iter().map(|it| slice(text, it.span));
    let related: Vec<_> = related.collect();
    let line = found.span.start.line;
    format!(
        "{} {}@{line} -> {}",
        found.code,
        slice(text, found.span),
        related.join(", ")
    )
}

#[test]
fn contradicting_uses() {
    let of_fields = |sql: &[&str]| {
        let names = ["f0", "f1", "f2", "f3", "f4"];
        let fields: Vec<_> = names
            .iter()
            .zip(sql)
            .map(|(name, sql)| (*name, *sql, ""))
            .collect();
        with_fields(&fields)
    };
    // The fields start on line 7.
    for (sql, expected) in [
        (&["code + 1", "LOWER(code)"][..], "EXP050 code@8 -> code"),
        (&["LOWER(code)", "code + 1"], "EXP050 code@8 -> code"),
        (&["LOWER(code) || (code + 1)"], "EXP050 code@7 -> code"),
        (
            &["code + 1", "LOWER(CODE)", "NOT code", "LOWER(code)"],
            "EXP050 CODE@8 -> code",
        ),
        (
            &["COALESCE(code, 1)", "LOWER(code)"],
            "EXP050 code@8 -> code",
        ),
    ] {
        assert_eq!(fault(&of_fields(sql)), expected, "{sql:?}");
    }

    // The place is that of the use that excluded what this one needs.
    let place = |sql: &[&str]| {
        let text = of_fields(sql);
        let report = report(&text);
        assert_eq!(report.diagnostics.len(), 1, "{sql:?}");
        report.diagnostics[0].related[0].span.start.line
    };
    assert_eq!(place(&["HOUR(v)", "YEAR(v)", "LOWER(v)"]), 7);
    assert_eq!(place(&["YEAR(v)", "COALESCE(v, CURRENT_TIME)"]), 7);
    assert_eq!(
        place(&["HOUR(v)", "YEAR(v)", "COALESCE(v, CURRENT_TIME)"]),
        8
    );

    for sql in [
        &["HOUR(v)", "YEAR(v)"][..],
        &["code + 1", "ABS(code)", "code * 2"],
        &["code + 1", "\"code\" || 'a'", "LOWER(\"code\")"],
        // Another expression is between.
        &["code + 1", "LOWER(CAST(code AS VARCHAR))"],
        &["code + 1", "LOWER(NULLIF(code, code))"],
        // A warehouse can convert one.
        &["code + 1", "code = 'a'"],
        &["code + 1", "code || 'a'"],
    ] {
        assert_eq!(faults(&of_fields(sql)), [""; 0], "{sql:?}");
    }

    // Through a field that is only the column.
    let through = |sql: &str, anything: &str| {
        let text = of_orders(sql);
        text.replace("sql: o_anything}", &format!("sql: o_anything}}{anything}"))
    };
    let sql = "SUM(anything) + COUNT(LOWER(source.o_anything))";
    assert!(fault(&through(sql, "")).starts_with("EXP050 source.o_anything@"));
    assert_eq!(faults(&through(sql, ", datatype: Integer")), [""; 0]);
}

#[test]
fn an_aliased_name_does_not_change_the_order() {
    let text = "version: \"0.3.0.dev0\"
name: m
datasets:
  - name: t
    source: s.t
    primary_key: [&key second]
    fields:
      - {name: first, expression: {sql: x + 1}}
      - {name: *key , expression: {sql: LOWER(x)}}
";
    let report = report(text);
    let [found] = &report.diagnostics[..] else {
        panic!("{report:?}");
    };
    assert_eq!(
        (found.code, found.span.start.line),
        (Code::ContradictingUses, 9)
    );
    assert_eq!(found.related[0].span.start.line, 8);
}

#[test]
fn an_aliased_field_does_not_change_the_order() {
    let text = "version: \"0.3.0.dev0\"
name: m
datasets:
  - name: s
    source: s.s
    fields:
      - &shared {name: lower, expression: {sql: LOWER(x)}}
  - name: t
    source: s.t
    fields:
      - {name: first, expression: {sql: x + 1}}
      - *shared
";
    let report = report(text);
    let [found] = &report.diagnostics[..] else {
        panic!("{report:?}");
    };
    assert_eq!(
        (found.code, found.span.start.line),
        (Code::ContradictingUses, 7)
    );
    assert_eq!(found.related[0].span.start.line, 11);
}

#[test]
fn an_aliased_key_does_not_change_the_order() {
    let text = "version: \"0.3.0.dev0\"
name: m
datasets:
  - name: s
    source: s.s
    unique_keys: [&id_key [id]]
    fields:
      - {name: id, expression: {sql: '1'}}
  - name: t
    source: s.t
    unique_keys: [[code], *id_key]
    fields:
      - {name: id, expression: {sql: '1'}}
      - {name: code, expression: {sql: '2'}}
";
    let model = common::checking::checked(text);
    let keys: Vec<_> = model
        .requirements()
        .iter()
        .filter_map(|it| match it.subject {
            RequirementSubject::Key(id) => Some(id),
            _ => None,
        })
        .collect();
    let expected: Vec<_> = model
        .resolved()
        .datasets()
        .flat_map(|id| model.resolved().keys(id))
        .collect();
    assert_eq!(keys, expected);
}

#[test]
fn an_aliased_primary_key_stays_in_its_dataset() {
    let text = "version: \"0.3.0.dev0\"
name: m
datasets:
  - name: s
    source: s.s
    primary_key: &pk [id]
    fields:
      - {name: id, expression: {sql: a}}
  - name: t
    source: s.t
    primary_key: *pk
    fields:
      - {name: id, expression: {sql: b}}
";
    assert_eq!(
        show(text),
        [
            "UniqueValues: id",
            "RowIdentity: id",
            "SourceColumn: a",
            "UniqueValues: id",
            "RowIdentity: id",
            "SourceColumn: b",
        ]
    );
}

#[test]
fn columns_and_measures() {
    let of_metrics = |sql: &[&str]| {
        let metrics = sql.iter().enumerate();
        let metrics = metrics
            .map(|(at, sql)| format!("      - {{name: m{at}, expression: {{sql: '{sql}'}}}}\n"));
        with_metrics(&metrics.collect::<String>())
    };
    for (sql, expected) in [
        (
            &["SUM(source.x)", "AGG(source.x)"][..],
            "EXP051 source.x@8 -> source.x",
        ),
        (
            &["AGG(source.x)", "SUM(source.x)"],
            "EXP051 source.x@8 -> source.x",
        ),
        (
            &["SUM(source.x) / AGG(source.X)"],
            "EXP051 source.X@7 -> source.x",
        ),
        (
            &["SUM(source.x)", "AGG(source.\"X\")", "AGG(source.x)"],
            "EXP051 source.\"X\"@8 -> source.x",
        ),
    ] {
        assert_eq!(fault(&of_metrics(sql)), expected, "{sql:?}");
    }
    let different = of_metrics(&["SUM(source.x)", "AGG(source.\"x\")"]);
    assert_eq!(faults(&different), [""; 0]);

    // A field and a metric.
    let text = shop(&[("m", "AGG(source.o_amount)", "")], &[]);
    assert!(fault(&text).starts_with("EXP051 source.o_amount@"));
    // In another dataset the name is another column.
    let text = shop(&[("m", "AGG(source.c_balance)", "")], &[]);
    assert_eq!(faults(&text), [""; 0]);
}

#[test]
fn dialect_only_models() {
    let text = shop(&[("m", "SUM(foreign)", "")], &[("n", "AGG(orders.m)", "")]);
    let only = "nonportable_dialects: [{dialect: SNOWFLAKE, expression: v}]";
    let start = text.find("      - {name: id").expect("a field");
    let end = text.find("      - {name: foreign").expect("a field");
    let fields = "      - {name: a, expression: {ONLY}}\n      \
                  - {name: b, expression: {ONLY}, datatype: Date}\n";
    let text = format!(
        "{}{}{}",
        &text[..start],
        fields.replace("ONLY", only),
        &text[end..]
    );
    let found = show(&text);
    assert_eq!(
        found[..5],
        [
            "DialectOnly: a",
            "declared Date: b",
            "DialectOnly: b",
            "DialectOnly: foreign",
            "Number: foreign",
        ]
    );
    let model = checked(&text);
    let resolved = model.resolved();
    let is_complete = |owner| model.dependencies(owner).expect("a list").is_complete;
    assert!(
        resolved
            .fields()
            .take(3)
            .all(|it| !is_complete(Owner::Field(it)))
    );
    for id in resolved.metrics() {
        let name = &resolved.metric(id).expect("a metric").name().value;
        assert_eq!(
            is_complete(Owner::Metric(id)),
            name == "headcount",
            "{name}"
        );
    }
}

#[test]
fn dependencies_are_transitive() {
    let text = shop(
        &[
            ("total", "SUM(amount * rate) - SUM(source.fee)", ""),
            ("measured", "AGG(source.x) + SUM(amount)", ""),
        ],
        &[(
            "m",
            "AGG(orders.measured) / AGG(orders.total) + AGG(orders.total) \
             + SUM(customers.balance) + SUM(orders.cost)",
            "",
        )],
    );
    let model = checked(&text);
    let resolved = model.resolved();
    let found = model
        .dependencies(Owner::Metric(metric_m(&model)))
        .expect("a list");
    let fields = found.fields.iter();
    let fields = fields.map(|it| resolved.field(*it).expect("a field").name().value.as_str());
    assert_eq!(
        fields.collect::<Vec<_>>(),
        ["amount", "rate", "balance", "cost"]
    );
    let metrics = found
        .dataset_metrics
        .iter()
        .map(|it| MetricId::Dataset(*it));
    let metrics = metrics.map(|it| resolved.metric(it).expect("a metric").name().value.as_str());
    assert_eq!(metrics.collect::<Vec<_>>(), ["measured", "total"]);
    let names = |names: &[(DatasetId, Ident)]| {
        let names = names.iter().map(|(dataset, name)| {
            let dataset = resolved.dataset(*dataset).expect("a dataset");
            format!("{}.{}", dataset.name().value, name.value)
        });
        names.collect::<Vec<_>>()
    };
    assert_eq!(names(&found.source_measures), ["orders.x"]);
    assert_eq!(
        names(&found.source_columns),
        [
            "orders.o_amount",
            "orders.o_rate",
            "orders.fee",
            "customers.c_balance",
            "orders.o_cost"
        ]
    );
    assert!(found.is_complete);

    let amount = found.fields[0];
    let of_field = model.dependencies(Owner::Field(amount)).expect("a list");
    assert_eq!(
        (of_field.fields.len(), of_field.source_columns.len()),
        (0, 1)
    );
    let other = checked(&text);
    assert!(other.dependencies(Owner::Field(amount)).is_none());
}

#[test]
fn places_belong_to_one_model() {
    let text = with_fields(&[("f", "a", ", datatype: Date")]);
    let (model, other) = (checked(&text), checked(&text));
    assert_eq!(model.requirements().len(), 2);
    for it in model.requirements() {
        assert!(it.place(&model).is_some() && it.place(&other).is_none());
    }
    let RequirementKind::DeclaredType(datatype) = model.requirements()[0].kind else {
        panic!("{:?}", model.requirements()[0]);
    };
    assert_eq!(datatype, DataType::Date);
}

/// The operands that need a certain family, by the specification and `signatures.tsv`.
fn needs(part: &Expr) -> Vec<&Expr> {
    match part.kind() {
        ExprKind::Not(it) => vec![&it.operand],
        ExprKind::Logic(it) => it.operands.iter().collect(),
        ExprKind::Like(_) | ExprKind::Sign(_) => common::children(part),
        ExprKind::Chain(it) => {
            let steps = it.rest.iter();
            let steps = steps.filter(|step| step.op != ArithmeticOp::Concat);
            steps.map(|step| &step.operand).collect()
        }
        ExprKind::Call(call) => {
            let Arguments::Ordinary(items) = &call.arguments else {
                return Vec::new();
            };
            let rows = rows();
            let row = rows
                .iter()
                .find(|it| it.name.eq_ignore_ascii_case(&call.name.value));
            let parameters = &row.expect("a row").parameters;
            let has_family = |need: &str| {
                matches!(
                    need,
                    "number" | "string" | "boolean" | "date" | "datetime" | "date/part"
                )
            };
            let items = items.iter().zip(parameters);
            items
                .filter(|it| has_family(it.1.need))
                .map(|it| it.0)
                .collect()
        }
        _ => Vec::new(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn unknown_families_are_required(choices in prop::collection::vec(any::<u16>(), 0..400)) {
        let columns = vec![("number", "n"), ("string", "s"), ("boolean", "b"), ("date", "d")];
        let mut writer = Writer::new(choices, columns);
        let sql = writer.any(4);
        let model = checked(&with_fields(&[("f", &sql, "")]));
        let owner = Owner::Field(model.resolved().fields().next().expect("a field"));
        let required: HashSet<ExprId> = model
            .requirements()
            .iter()
            .filter(|it| matches!(it.kind, RequirementKind::Family(_)))
            .filter_map(|it| match it.subject {
                RequirementSubject::Expr(id) => Some(id),
                _ => None,
            })
            .collect();
        let mut open = vec![root(&model, owner)];
        while let Some(part) = open.pop() {
            for operand in needs(part) {
                let id = model.expr_id(owner, operand).expect("an id");
                let facts = model.facts(id).expect("facts");
                let is_known = facts.value_type != ValueType::Unknown;
                prop_assert!(is_known != required.contains(&id), "{operand:?} in {sql}");
            }
            open.extend(common::children(part));
        }
    }
}
