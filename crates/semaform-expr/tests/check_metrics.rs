//! Where aggregates and windows may be, and the types of metrics.

mod common;

use common::checking::*;
use common::signatures::{Row, rows};
use semaform_expr::*;

/// Checks the faults of a field over columns, a metric of a dataset and one of the model.
#[track_caller]
fn each(sql: &str, [field, dataset, model]: [&str; 3]) {
    // Names of columns and of a dataset's own fields look the same.
    assert_eq!(field_faults(sql).join(", "), field, "{sql} as a field");
    let found = faults(&of_orders(sql)).join(", ");
    assert_eq!(found, dataset, "{sql} in a dataset's metric");
    let qualified = [
        "amount", "cost", "active", "day", "id", "status", "anything",
    ]
    .iter()
    .fold(sql.to_owned(), |sql, name| {
        sql.replace(name, &format!("orders.{name}"))
    });
    let found = faults(&of_model(&qualified)).join(", ");
    assert_eq!(
        found.replace("orders.", ""),
        model,
        "{sql} in a model's metric"
    );
}

#[test]
fn contexts() {
    // Outside every call.
    each("amount", ["", "EXP044 amount", ""]);
    each(
        "amount + SUM(cost)",
        ["EXP042 SUM(cost)", "EXP044 amount", ""],
    );
    each("SUM(cost)", ["EXP042 SUM(cost)", "", ""]);
    each("SUM(cost) OVER ()", ["", "EXP044 cost", ""]);
    each(
        "RANK() OVER (ORDER BY day)",
        ["", "EXP044 RANK() OVER (ORDER BY day)", ""],
    );
    each("1", ["", "EXP044 1", ""]);
    each("LOWER('a')", ["", "EXP044 LOWER('a')", ""]);

    // Inside an aggregate.
    let sum = "EXP042 SUM(SUM(cost)), ";
    let nested = "EXP042 SUM(cost)";
    each(
        "SUM(SUM(cost))",
        [&format!("{sum}{nested}"), nested, nested],
    );
    let within = "PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY SUM(cost))";
    each(
        within,
        [&format!("EXP042 {within}, {nested}"), nested, nested],
    );
    let filter = "COUNT(id) FILTER (WHERE SUM(cost) > 1)";
    each(
        filter,
        [&format!("EXP042 {filter}, {nested}"), nested, nested],
    );
    let window = "SUM(cost) OVER ()";
    let outer = format!("MAX({window})");
    let fault = format!("EXP043 {window}");
    each(
        &outer,
        [&format!("EXP042 {outer}, {fault}"), &fault, &fault],
    );
    let ranked = "MAX(RANK() OVER (ORDER BY day))";
    let fault = "EXP043 RANK() OVER (ORDER BY day)";
    each(ranked, [&format!("EXP042 {ranked}, {fault}"), fault, fault]);

    // Inside a window call.
    for sql in [
        "SUM(SUM(cost)) OVER ()",
        "COUNT(*) OVER (PARTITION BY SUM(cost))",
        "RANK() OVER (ORDER BY SUM(cost) DESC)",
        "LAG(SUM(cost)) OVER (ORDER BY MIN(day))",
    ] {
        let of_field = if sql.starts_with("LAG") {
            "EXP042 SUM(cost), EXP042 MIN(day)"
        } else {
            "EXP042 SUM(cost)"
        };
        each(sql, [of_field, "", ""]);
    }
    // Rows are filtered before they are aggregated.
    let sql = "SUM(SUM(cost)) FILTER (WHERE SUM(amount) > 1) OVER ()";
    let filter = "EXP042 SUM(amount)";
    each(
        sql,
        [&format!("EXP042 SUM(cost), {filter}"), filter, filter],
    );
    let nested = "EXP043 RANK() OVER (ORDER BY day)";
    each(
        "LAG(RANK() OVER (ORDER BY day)) OVER (ORDER BY day)",
        [nested; 3],
    );
    each(
        "COUNT(*) OVER (ORDER BY RANK() OVER (ORDER BY day))",
        [nested; 3],
    );
}

#[test]
fn agg_is_an_aggregate() {
    for (sql, expected) in [
        ("AGG(orders.total) * 2", ""),
        ("SUM(AGG(orders.total))", "EXP042 AGG(orders.total)"),
        ("SUM(AGG(orders.total)) OVER ()", ""),
        (
            "SUM(orders.cost) FILTER (WHERE AGG(orders.total) > 1)",
            "EXP042 AGG(orders.total)",
        ),
    ] {
        assert_eq!(faults(&of_model(sql)).join(", "), expected, "{sql}");
    }
    assert_eq!(faults(&of_orders("AGG(source.revenue) / 2")), [""; 0]);
    assert_eq!(
        faults(&of_orders("SUM(AGG(source.revenue))")),
        ["EXP042 AGG(source.revenue)"]
    );
}

#[test]
fn windows_over_aggregates() {
    // The three metrics of the TPC-DS example have these forms.
    for sql in [
        "SUM(SUM(orders.amount)) OVER (ORDER BY orders.day)",
        "AVG(SUM(orders.amount)) OVER (ORDER BY orders.day ROWS BETWEEN 2 PRECEDING AND CURRENT ROW)",
        "RANK() OVER (ORDER BY SUM(orders.amount) DESC)",
    ] {
        assert_eq!(faults(&of_model(sql)), [""; 0], "{sql}");
    }
}

#[test]
fn clauses_belong_to_certain_functions() {
    for (sql, expected) in [
        ("AVG(DISTINCT amount)", "EXP041 DISTINCT"),
        ("LOWER(DISTINCT status)", "EXP041 DISTINCT, EXP044 status"),
        ("MEDIAN(*)", "EXP041 *"),
        ("LOWER(*) || MIN(status)", "EXP041 *"),
        (
            "SUM(amount) WITHIN GROUP (ORDER BY day)",
            "EXP041 WITHIN GROUP (ORDER BY day)",
        ),
        ("PERCENTILE_CONT(0.5)", "EXP041 PERCENTILE_CONT(0.5)"),
        (
            "PERCENTILE_DISC(0.5) WITHIN GROUP (ORDER BY amount, cost)",
            "EXP041 WITHIN GROUP (ORDER BY amount, cost)",
        ),
        ("LOWER(MIN(status)) OVER ()", "EXP041 OVER ()"),
        (
            "LOWER(MIN(status)) FILTER (WHERE active)",
            "EXP041 FILTER (WHERE active)",
        ),
        (
            "ROW_NUMBER() FILTER (WHERE active) OVER (ORDER BY SUM(amount))",
            "EXP041 FILTER (WHERE active)",
        ),
        // Nothing else about a frame matters where none can be.
        (
            "RANK() OVER (ORDER BY MIN(day) RANGE 1 PRECEDING)",
            "EXP041 RANGE 1 PRECEDING",
        ),
        ("COUNT()", "EXP041 COUNT()"),
        ("COUNT(id, cost)", "EXP041 COUNT(id, cost)"),
        (
            "COUNT(DISTINCT id, cost)",
            "EXP041 COUNT(DISTINCT id, cost)",
        ),
        ("RANK()", "EXP043 RANK()"),
        ("LAG(SUM(amount))", "EXP043 LAG(SUM(amount))"),
        ("LAG(amount)", "EXP043 LAG(amount)"),
        ("LISTAGG(status)", "EXP040 LISTAGG"),
        ("SUM(amount) FILTER (WHERE 1)", "EXP046 1"),
        (
            "COUNT() FILTER (WHERE 1)",
            "EXP041 COUNT() FILTER (WHERE 1), EXP046 1",
        ),
        (
            "FIRST_VALUE() OVER (ORDER BY SUM(amount) ROWS - 1 PRECEDING)",
            "EXP041 FIRST_VALUE() OVER (ORDER BY SUM(amount) ROWS - 1 PRECEDING), EXP048 - 1",
        ),
        (
            "LOWER('a') FILTER (WHERE 1) || MIN(status)",
            "EXP041 FILTER (WHERE 1)",
        ),
        ("SUM(amount) FILTER (WHERE status)", "EXP046 status"),
        ("COUNT(*) FILTER (WHERE anything)", ""),
        ("SUM(DISTINCT amount) + COUNT(DISTINCT status)", ""),
    ] {
        assert_eq!(faults(&of_orders(sql)).join(", "), expected, "{sql}");
    }
}

#[test]
fn windows_in_dataset_metrics() {
    for (sql, expected) in [
        ("SUM(amount) OVER (ORDER BY day)", "EXP044 amount"),
        ("SUM(amount) + SUM(cost) OVER ()", "EXP044 cost"),
        ("SUM(SUM(amount)) OVER (ORDER BY day)", ""),
        (
            "SUM(SUM(amount)) OVER (PARTITION BY status, LOWER(status))",
            "",
        ),
        (
            "COUNT(*) FILTER (WHERE active) OVER () + COUNT(*)",
            "EXP044 active",
        ),
        ("SUM(SUM(source.x)) OVER (ORDER BY source.y)", ""),
        ("SUM(source.x) OVER ()", "EXP044 source.x"),
    ] {
        assert_eq!(faults(&of_orders(sql)).join(", "), expected, "{sql}");
    }
}

#[test]
fn frames() {
    // In the order in which a frame can start and end, and how SQL writes each.
    let bounds = [
        (0, "UNBOUNDED PRECEDING"),
        (1, "2 PRECEDING"),
        (2, "CURRENT ROW"),
        (3, "2 FOLLOWING"),
        (4, "UNBOUNDED FOLLOWING"),
    ];
    for unit in ["ROWS", "RANGE"] {
        let sql = |frame: &str| format!("SUM(n) OVER (ORDER BY id {unit} {frame})");
        for (start_at, start) in bounds {
            let expected = if start_at <= 2 { "" } else { start };
            let found = field_faults(&sql(start)).join(", ");
            assert_eq!(found.trim_start_matches("EXP041 "), expected, "{start}");
            for (end_at, end) in bounds {
                let frame = format!("BETWEEN {start} AND {end}");
                let is_valid = start_at <= end_at && start_at != 4 && end_at != 0;
                let found = field_faults(&sql(&frame));
                assert_eq!(found.is_empty(), is_valid, "{unit} {frame}: {found:?}");
                assert!(found.len() <= 1 && found.iter().all(|it| it.starts_with("EXP041")));
            }
        }
    }
    for (frame, expected) in [
        ("ORDER BY d ROWS 0 PRECEDING", ""),
        ("ORDER BY d ROWS - 1 PRECEDING", "EXP048 - 1"),
        ("ORDER BY d ROWS 1.5 PRECEDING", "EXP048 1.5"),
        ("ORDER BY d ROWS NULL PRECEDING", "EXP048 NULL"),
        ("ORDER BY d ROWS 'a' PRECEDING", "EXP046 'a'"),
        ("ORDER BY d ROWS d PRECEDING", "EXP048 d"),
        ("ORDER BY d ROWS 1 + 1 PRECEDING", ""),
        ("ORDER BY d RANGE 1.5 PRECEDING", ""),
        ("ORDER BY d RANGE - 1.5 PRECEDING", "EXP048 - 1.5"),
        ("RANGE 1 PRECEDING", "EXP041 RANGE 1 PRECEDING"),
        (
            "ORDER BY d, e RANGE 1 PRECEDING",
            "EXP041 RANGE 1 PRECEDING",
        ),
        ("ORDER BY d, e RANGE UNBOUNDED PRECEDING", ""),
        (
            "ORDER BY CURRENT_DATE RANGE 1 PRECEDING",
            "EXP046 CURRENT_DATE",
        ),
        ("ORDER BY CURRENT_DATE RANGE CURRENT ROW", ""),
        ("ROWS 1 PRECEDING", ""),
    ] {
        let sql = format!("SUM(n) OVER ({frame})");
        assert_eq!(field_faults(&sql).join(", "), expected, "{sql}");
    }
    let text = of_model("SUM(SUM(orders.amount)) OVER (ORDER BY orders.day RANGE 1 PRECEDING)");
    assert_eq!(faults(&text), ["EXP046 orders.day"]);
}

#[test]
fn constants_read_no_rows() {
    for (sql, expected) in [
        ("NTILE(id) OVER (ORDER BY SUM(amount))", "EXP048 id"),
        (
            "NTILE(COUNT(*)) OVER (ORDER BY SUM(amount))",
            "EXP048 COUNT(*)",
        ),
        ("NTILE(NULL) OVER (ORDER BY SUM(amount))", "EXP048 NULL"),
        ("NTILE(0) OVER (ORDER BY SUM(amount))", "EXP048 0"),
        ("NTILE(-NULL) OVER (ORDER BY SUM(amount))", "EXP048 -NULL"),
        (
            "NTILE(COALESCE(NULL, NULL)) OVER (ORDER BY SUM(amount))",
            "EXP048 COALESCE(NULL, NULL)",
        ),
        ("NTILE(2 + 2) OVER (ORDER BY SUM(amount))", ""),
        ("NTILE('a') OVER (ORDER BY SUM(amount))", "EXP046 'a'"),
        ("LAG(SUM(amount), 0) OVER (ORDER BY day)", ""),
        ("LAG(SUM(amount), - 1) OVER (ORDER BY day)", "EXP048 - 1"),
        ("LAG(SUM(amount), 1, 'a') OVER (ORDER BY day)", "EXP046 'a'"),
        ("NTH_VALUE(SUM(amount), 0) OVER (ORDER BY day)", "EXP048 0"),
        (
            "PERCENTILE_CONT(1.5) WITHIN GROUP (ORDER BY amount)",
            "EXP048 1.5",
        ),
        (
            "PERCENTILE_CONT(rate) WITHIN GROUP (ORDER BY amount)",
            "EXP048 rate",
        ),
        (
            "PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY day)",
            "EXP046 day",
        ),
        ("PERCENTILE_DISC(0.5) WITHIN GROUP (ORDER BY day)", ""),
        ("APPROX_PERCENTILE(amount, NULL)", "EXP048 NULL"),
    ] {
        assert_eq!(faults(&of_orders(sql)).join(", "), expected, "{sql}");
    }
}

#[test]
fn aggregates_need_the_right_families() {
    let values = [
        ("number", "amount"),
        ("string", "status"),
        ("boolean", "active"),
        ("date", "day"),
    ];
    for row in rows().iter().filter(|row| row.is_aggregate()) {
        let needed = match row.sort_item {
            Some(item) => item.need,
            None => row.parameters.first().map_or("any", |it| it.need),
        };
        for (family, value) in values {
            let aggregated = format!("MIN({value})");
            let windowed = format!("{} OVER (ORDER BY COUNT(*))", call(row, &aggregated));
            for (sql, value) in [(call(row, value), value), (windowed, &aggregated)] {
                let expected = if needed == "any" || needed == family {
                    String::new()
                } else {
                    format!("EXP046 {value}")
                };
                assert_eq!(faults(&of_orders(&sql)).join(", "), expected, "{sql}");
            }
        }
    }
}

#[test]
fn filters_stay_in_their_dataset() {
    for (sql, expected) in [
        (
            "LOWER(MIN(orders.status)) FILTER (WHERE customers.active)",
            "EXP041 FILTER (WHERE customers.active)",
        ),
        ("SUM(orders.amount) FILTER (WHERE orders.active)", ""),
        (
            "SUM(orders.amount) FILTER (WHERE orders.active AND customers.active AND customers.id = 1)",
            "EXP045 customers.active",
        ),
        (
            "PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY orders.amount) FILTER (WHERE customers.active)",
            "EXP045 customers.active",
        ),
        (
            "SUM(orders.amount * customers.id) FILTER (WHERE customers.active)",
            "",
        ),
        ("COUNT(*) FILTER (WHERE orders.active)", ""),
        (
            "SUM(1) FILTER (WHERE orders.active AND customers.active)",
            "",
        ),
        (
            "SUM(SUM(orders.amount)) FILTER (WHERE customers.active) OVER ()",
            "EXP045 customers.active",
        ),
        (
            "SUM(orders.amount) / SUM(customers.balance) FILTER (WHERE customers.active)",
            "",
        ),
    ] {
        assert_eq!(faults(&of_model(sql)).join(", "), expected, "{sql}");
    }
}

#[test]
fn fields_outside_aggregates() {
    for (sql, expected) in [
        ("SUM(amount) + source.tax", "EXP044 source.tax"),
        ("SUM(amount) - amount", "EXP044 amount"),
        ("AGG(source.revenue) * rate", "EXP044 rate"),
        ("SUM(amount) / NULLIF(COUNT(*), 0)", ""),
        ("CASE WHEN active THEN 1 ELSE COUNT(*) END", "EXP044 active"),
    ] {
        assert_eq!(faults(&of_orders(sql)).join(", "), expected, "{sql}");
    }
    for sql in [
        "SUM(orders.amount) - orders.amount",
        "42",
        "orders.amount",
        "SUM(orders.amount) * customers.balance",
    ] {
        assert_eq!(faults(&of_model(sql)), [""; 0], "{sql}");
    }
}

#[test]
fn a_wrong_field_is_reported_once() {
    let names: Vec<_> = (0..10).map(|at| format!("m{at}")).collect();
    let metrics: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), "SUM(bad) + COUNT(LOWER(bad))", ""))
        .collect();
    let text = shop(&metrics, &[]).replace("sql: o_cost}, datatype: Decimal", "sql: 1 + 'a'}");
    let text = text.replace("name: cost", "name: bad");
    assert_eq!(faults(&text), ["EXP046 'a'"]);
}

#[test]
fn aliased_metrics_stay_apart() {
    let text = shop(&[("a", "SUM(amount)", ""), ("b", "SUM(amount)", "")], &[]);
    let text = text.replacen(
        "expression: {sql: \"SUM(amount)\"}",
        "expression: &e {sql: \"SUM(amount)\"}",
        1,
    );
    let text = text.replacen("expression: {sql: \"SUM(amount)\"}", "expression: *e", 1);
    assert_eq!(text.matches("SUM(amount)").count(), 1);
    let model = checked(&text);
    let owners: Vec<_> = model.resolved().metrics().map(Owner::Metric).collect();
    let ids: Vec<_> = owners[..2]
        .iter()
        .map(|&owner| model.expr_id(owner, root(&model, owner)).expect("an id"))
        .collect();
    assert_ne!(ids[0], ids[1]);
    assert!(model.expr_id(owners[1], root(&model, owners[0])).is_none());
    assert_eq!(model.facts(ids[0]), model.facts(ids[1]));
}

#[test]
fn references_see_declared_types() {
    // Of a metric of `orders` with a field that is replaced by this one.
    let seen = |sql: &str, datatype: &str| {
        let more = match datatype {
            "" => String::new(),
            it => format!(", datatype: {it}"),
        };
        let text = of_orders("MIN(anything)").replace(
            "{name: anything, expression: {sql: o_anything}}",
            &format!("{{name: anything, expression: {{sql: {sql:?}}}{more}}}"),
        );
        assert!(text.contains(sql));
        let facts = metric_facts(&text);
        facts.trim_end_matches(" Nullable").to_owned()
    };
    for (sql, datatype, expected) in [
        ("x", "", "Unknown Unestablished"),
        ("1", "", "Integer Proven"),
        ("1", "Integer", "Integer Proven"),
        ("x / 2", "Integer", "Integer Claimed"),
        ("x", "Date", "Date Claimed"),
        ("CURRENT_TIMESTAMP", "DateTimeTz", "DateTimeTz Claimed"),
        ("NULL", "Decimal", "Decimal Claimed"),
        ("1", "Decimal", "Numeric Claimed"),
        ("CURRENT_DATE", "DateTime", "Temporal Claimed"),
        (
            "TIMESTAMP_NTZ '2026-01-01'",
            "DateTimeTz",
            "Timestamp Claimed",
        ),
        ("x", "Opaque", "Opaque Claimed"),
        ("1", "Opaque", "Unknown Unestablished"),
    ] {
        assert_eq!(seen(sql, datatype), expected, "{sql} {datatype}");
    }
    assert_eq!(
        metric_facts(&of_orders("MIN(NULL)")),
        "Null Proven Nullable"
    );
    assert_eq!(
        metric_facts(&of_orders("MAX(foreign)")),
        "Unknown Unestablished Nullable"
    );
}

#[test]
fn claims_weaken_what_follows() {
    for (sql, expected) in [
        ("MIN(amount + 1)", "Decimal Claimed"),
        ("MIN(amount + rate)", "Numeric Proven"),
        ("MIN(amount / 2)", "Numeric Proven"),
        ("MIN(rate / 2e0)", "Float Claimed"),
        ("MIN(- id)", "Integer Claimed"),
        ("MIN(COALESCE(amount, 0.0))", "Decimal Claimed"),
        ("MIN(COALESCE(amount, 0))", "Numeric Claimed"),
        ("SUM(amount)", "Numeric Proven"),
        ("COUNT(amount)", "Integer Proven"),
        ("MAX(id) % 2", "Integer Claimed"),
        ("MAX(DATE_TRUNC('month', day))", "Temporal Proven"),
    ] {
        let facts = metric_facts(&of_orders(sql));
        assert!(facts.starts_with(&format!("{expected} ")), "{sql}: {facts}");
    }
}

#[test]
fn agg_has_the_type_of_its_metric() {
    let facts = |sql: &str, datatype: &str| {
        let more = match datatype {
            "" => String::new(),
            it => format!(", datatype: {it}"),
        };
        metric_facts(&shop(
            &[("total", sql, &more)],
            &[("m", "AGG(orders.total)", "")],
        ))
    };
    assert_eq!(facts("SUM(amount)", ""), "Numeric Proven Unknown");
    assert_eq!(facts("SUM(amount)", "Decimal"), "Decimal Claimed Unknown");
    assert_eq!(facts("COUNT(*)", "Integer"), "Integer Proven Unknown");
    assert_eq!(facts("COUNT(*)", "Decimal"), "Numeric Claimed Unknown");
    assert_eq!(facts("MAX(day)", ""), "Date Claimed Unknown");
    assert_eq!(facts("AGG(source.x)", ""), "Unknown Unestablished Unknown");
    let text = shop(&[("total", "SUM(amount)", ", datatype: Date")], &[]);
    assert_eq!(faults(&text), ["EXP047 SUM(amount)"]);

    let model = checked(&shop(&[("m", "MAX(id)", ", datatype: Decimal")], &[]));
    let types = *model.metric(metric_m(&model)).expect("the metric").types();
    assert_eq!(types.declared, Some(semaform_model::DataType::Decimal));
    assert_eq!(types.inferred, ValueType::Integer);
}

#[test]
fn stages() {
    let stage = |text: &str| {
        let model = checked(text);
        let owner = Owner::Metric(metric_m(&model));
        facts_of(&model, owner).stage
    };
    assert_eq!(stage(&of_orders("SUM(amount)")), Stage::Aggregate);
    assert_eq!(stage(&of_orders("AGG(source.x)")), Stage::Aggregate);
    assert_eq!(stage(&of_orders("SUM(amount) / 2")), Stage::Combined);
    assert_eq!(stage(&of_orders("- COUNT(*)")), Stage::Combined);
    assert_eq!(
        stage(&of_model("SUM(orders.amount) - orders.amount")),
        Stage::Mixed
    );
    assert_eq!(
        stage(&of_model("SUM(SUM(orders.amount)) OVER () + 1")),
        Stage::Windowed
    );
    // A field with a window is a column like others.
    assert_eq!(stage(&of_model("orders.share")), Stage::Row);

    let field = |sql: &str| {
        let model = checked(&with_fields(&[("f", sql, "")]));
        let id = model.resolved().fields().next().expect("a field");
        model.field(id).expect("the field").stage()
    };
    assert_eq!(field("amount / SUM(amount) OVER ()"), Some(Stage::Windowed));
    assert_eq!(field("ROW_NUMBER() OVER ()"), Some(Stage::Windowed));
}

fn value(need: &str) -> &'static str {
    match need {
        "number" | "any" | "same" => "id",
        other => panic!("a value for {other}"),
    }
}

/// A valid call, with `argument` in place of the first value.
fn call(row: &Row, argument: &str) -> String {
    let arguments = row
        .parameters
        .iter()
        .enumerate()
        .map(|(at, it)| match it.rule {
            Some("fraction") => "0.5",
            Some(_) => "1",
            None if at == 0 => argument,
            None => value(it.need),
        });
    let arguments: Vec<_> = arguments.take(row.least()).collect();
    let within = if row.sort_item.is_some() {
        format!(" WITHIN GROUP (ORDER BY {argument})")
    } else {
        String::new()
    };
    format!("{}({}){within}", row.name, arguments.join(", "))
}

#[test]
fn result_types() {
    let mut tried = 0;
    for row in rows().iter().filter(|row| !row.is_scalar()) {
        let value_type = match row.result {
            "#1" | "sort" | "hold" => "Integer Claimed",
            "Integer" => "Integer Proven",
            "Numeric" => "Numeric Proven",
            other => panic!("a result {other}"),
        };
        let nulls = match row.nulls {
            "never" => "NonNull",
            "always" | "offset" => "Nullable",
            other => panic!("a rule {other}"),
        };
        let expected = format!("{value_type} {nulls}");
        if row.is_aggregate() {
            let sql = call(row, "id");
            assert_eq!(metric_facts(&of_orders(&sql)), expected, "{sql}");
        }
        // Over an aggregate, whose type is claimed too.
        let sql = format!("{} OVER (ORDER BY day)", call(row, "MAX(id)"));
        let text = if row.parameters.is_empty() || row.name == "NTILE" {
            of_orders(&sql.replace("day", "COUNT(*)"))
        } else {
            of_orders(&sql)
        };
        assert_eq!(metric_facts(&text), expected, "{sql}");
        tried += 1;
    }
    assert_eq!(tried, 27);

    for (sql, expected) in [
        ("LAG(1, 1, 2)", "Integer Proven NonNull"),
        ("LAG(1, 1, 2.5)", "Numeric Proven NonNull"),
        ("LEAD(1, 1, x)", "Unknown Unestablished Nullable"),
        ("LAG(x, 1, 1)", "Unknown Unestablished Nullable"),
        ("LAG(1, 1)", "Integer Proven Nullable"),
    ] {
        assert_eq!(
            field_facts(&format!("{sql} OVER (ORDER BY 1)")),
            expected,
            "{sql}"
        );
    }
}

#[test]
fn each_clause_is_only_where_the_specification_has_it() {
    for row in rows() {
        if row.is_scalar() {
            continue;
        }
        let base = call(&row, "id");
        let over = if row.is_aggregate() {
            ""
        } else {
            " OVER (ORDER BY id)"
        };
        let faults_of = |sql: &str| {
            // What a dataset's metric may hold is not the question here.
            let found = faults(&of_model(&sql.replace("id", "orders.id")));
            found
                .into_iter()
                .map(|it| it[..6].to_owned())
                .collect::<Vec<_>>()
        };
        let is = |allowed: bool| {
            if allowed {
                vec![]
            } else {
                vec!["EXP041".to_owned()]
            }
        };
        assert_eq!(faults_of(&format!("{base}{over}")), is(true), "{base}");
        if row.parameters.len() == 1 && row.sort_item.is_none() && row.parameters[0].rule.is_none()
        {
            let sql = format!("{}(DISTINCT id){over}", row.name);
            assert_eq!(faults_of(&sql), is(row.takes("distinct")), "{sql}");
        }
        let sql = format!("{}(*){over}", row.name);
        let found = faults_of(&sql);
        assert_eq!(found.is_empty(), row.takes("star"), "{sql}: {found:?}");
        let sql = format!("{base} FILTER (WHERE orders.active){over}");
        let sql = sql.replace("orders.active", "TRUE");
        assert_eq!(faults_of(&sql), is(row.takes("filter")), "{sql}");
        if row.takes("over") || row.takes("needs-over") {
            let sql = format!("{base} OVER ()");
            assert_eq!(faults_of(&sql), is(!row.takes("needs-order")), "{sql}");
            let sql = format!("{base} OVER (ORDER BY id ROWS 1 PRECEDING)");
            let has_frame = row.is_aggregate() || row.takes("frame");
            assert_eq!(faults_of(&sql), is(has_frame), "{sql}");
        }
        if row.sort_item.is_none() {
            let sql = format!("{base} WITHIN GROUP (ORDER BY id){over}");
            assert_eq!(faults_of(&sql), is(false), "{sql}");
        }
    }
}
