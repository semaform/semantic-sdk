//! The SQL for Snowflake and for Databricks, against each other.

mod common;

use std::collections::HashMap;

use common::cases::{Row, Setting, Warehouse, cells, columns_of, expected_of, rows};
use common::databricks::{self as lake, Digits38, ESTIMATE, Mode};
use common::evaluate::{Cell, Evaluation, Products, evaluate, evaluate_rows, read};
use common::generate::{Random, each};
use num_rational::BigRational;
use num_traits::Signed;
use semaform_dialect::databricks::Error;

/// Any value that fits its column, or null.
fn random_row(random: &mut Random) -> Row {
    let columns = columns_of("orders").map(|(name, _)| name);
    let row = columns.map(|name| {
        let values: &[&str] = match name.as_str() {
            "ID" | "CUSTOMER_ID" => &["1", "2", "77"],
            "QUANTITY" => &["0", "1", "-3", "7", "12", "1000001"],
            "AMOUNT" | "PRICE" => &[
                "0.00", "0.05", "-0.05", "2.50", "10.00", "-7.25", "99999.99",
            ],
            "RATE" => &["0.000000000", "0.125000000", "-1.000000001", "3.333333333"],
            "TOTAL" => &["0.00", "100.00", "-12345678.91", "4000000000.05"],
            "SCORE" => &["0", "1.5", "-0.25", "1000"],
            "STATUS" | "NOTE" => &["", "a", "open", "it's, a", "5"],
            "FLAG" => &["true", "false"],
            "we\"ird" => &["0.000", "1.235", "-99.995"],
            "order" => &["0", "7", "-12"],
            "ORDERED" => &["2024-01-15", "2023-12-31"],
            "SHIPPED" => &["2024-01-15 10:30:00", "2024-02-29 00:00:00"],
            "UNITS" | "VIEWS" => &["0", "12"],
            "WEIGHT" => &["0.5"],
            _ => &[],
        };
        let is_null = values.is_empty() || random.below(6) == 0;
        let value = (!is_null).then(|| random.of(values).to_owned());
        (name, value)
    });
    row.collect()
}

/// A value of either warehouse.
#[derive(Debug, PartialEq)]
enum Shown {
    Null,
    Number(BigRational),
    Double(f64),
    Other(String),
}

fn of_snowflake(cell: &Cell) -> Shown {
    match cell {
        it if it.is_null() => Shown::Null,
        Cell::Number {
            value: Some(it), ..
        } => Shown::Number(it.clone()),
        Cell::Double(Some(it)) => Shown::Double(*it),
        Cell::Boolean(Some(it)) => Shown::Other(it.to_string()),
        Cell::Text(Some(it)) => Shown::Other(it.clone()),
        it => Shown::Other(format!("{it:?}")),
    }
}

fn of_databricks(cell: &lake::Cell) -> Shown {
    match cell {
        it if it.is_null() => Shown::Null,
        lake::Cell::Double(Some(it)) => Shown::Double(*it),
        lake::Cell::Float(Some(it)) => Shown::Double((*it).into()),
        it => it
            .number()
            .map_or_else(|| Shown::Other(it.to_string()), Shown::Number),
    }
}

/// As far as an exact number can be off.
fn bound(error: Error) -> BigRational {
    match error {
        Error::AtMost(it) => read(&it.to_string()),
        _ => read("0"),
    }
}

fn agree(a: &Shown, b: &Shown, room: &BigRational) -> bool {
    match (a, b) {
        (Shown::Number(a), Shown::Number(b)) => (a - b).abs() <= *room,
        (Shown::Double(a), Shown::Double(b)) => {
            let is_close = (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0);
            let is_finite = a.is_finite() && b.is_finite();
            a == b || (a.is_nan() && b.is_nan()) || (is_finite && is_close)
        }
        _ => a == b,
    }
}

#[test]
fn infinity_is_close_to_nothing() {
    const FAR: f64 = f64::INFINITY;
    let agree = |a, b| agree(&Shown::Double(a), &Shown::Double(b), &read("0"));
    assert!(agree(FAR, FAR) && agree(f64::NAN, f64::NAN) && agree(1.0, 1.0 + 1e-12));
    assert!(!agree(FAR, 1.0) && !agree(-FAR, FAR) && !agree(f64::NAN, FAR) && !agree(1.0, 1.1));
}

#[test]
fn both_give_the_same_for_generated_expressions() {
    const SPARK: Mode = Mode {
        digits: Digits38::Spark,
        is_ansi: true,
    };
    const KEPT: Mode = Mode {
        digits: Digits38::Kept,
        is_ansi: true,
    };
    /// Longer than this, evaluating takes too long.
    const LONGEST: usize = 100_000;
    let mut random = Random(5);
    let (mut compared, mut failed) = (0, 0);
    let mut wrong = Vec::new();
    each(20_261_231, 10_000, |kind, expression, setting| {
        let (Ok(snow), Ok(brick)) = (setting.render(), setting.render_databricks()) else {
            return;
        };
        let room = bound(snow.error) + bound(brick.error);
        if snow.sql.len().max(brick.sql.len()) > LONGEST {
            return;
        }
        for (products, mode) in [(Products::Rounded, SPARK), (Products::Cut, KEPT)] {
            let count = if kind == "field" { 1 } else { random.below(6) };
            let rows: Vec<_> = (0..count).map(|_| random_row(&mut random)).collect();
            let snow_rows: Vec<_> = rows.iter().map(cells).collect();
            let brick_rows: Vec<_> = rows.iter().map(lake::cells).collect();
            let (a, b) = if kind == "field" {
                (
                    evaluate(&snow.sql, &snow_rows[0], products),
                    lake::evaluate(&brick.sql, &brick_rows[0], &[], mode),
                )
            } else {
                let shape = cells(&random_row(&mut random));
                (
                    evaluate_rows(&snow.sql, &shape, &snow_rows, products),
                    lake::evaluate(&brick.sql, &lake::Columns::new(), &brick_rows, mode),
                )
            };
            let is_right = match (&a, &b) {
                (Evaluation::Unsupported(_), _) => continue,
                (_, lake::Evaluation::Unsupported(what)) => {
                    // A plain `NULL` has no type that the model could use.
                    if what != ESTIMATE && !what.contains("Null") {
                        wrong.push(format!("{expression}\n  {}\n  {what}", brick.sql));
                    }
                    continue;
                }
                // The model of Snowflake knows no error for a root of less than 0.
                (Evaluation::Value(Cell::Double(Some(a))), lake::Evaluation::Fails(_))
                    if a.is_nan() =>
                {
                    failed += 1;
                    true
                }
                // And the deviation of a single one is null.
                (Evaluation::Value(Cell::Double(None)), lake::Evaluation::Fails(why))
                    if why.contains("outside the range of SQRT")
                        && snow.sql.contains("STDDEV_SAMP(") =>
                {
                    failed += 1;
                    true
                }
                (Evaluation::Fails(_), lake::Evaluation::Fails(_)) => {
                    failed += 1;
                    true
                }
                (Evaluation::Value(a), lake::Evaluation::Value(b)) => {
                    compared += 1;
                    agree(&of_snowflake(a), &of_databricks(b), &room)
                }
                (Evaluation::Fails(_), lake::Evaluation::Value(_)) => EAGER.contains(&expression),
                _ => false,
            };
            if !is_right {
                wrong.push(format!(
                    "{kind}: {expression}\n  {a:?}\n  {b:?}\n  {}\n  {}",
                    snow.sql, brick.sql
                ));
            }
        }
    });
    assert!(
        wrong.is_empty(),
        "{} of {compared}\n{}",
        wrong.len(),
        wrong[..wrong.len().min(40)].join("\n")
    );
    assert!(compared > 2_000 && failed > 20, "{compared} {failed}");
}

/// One argument is an error and another one decides without it. The model of Snowflake works
/// out all of them. No page of either warehouse gives an order.
const EAGER: &[&str] = &[
    "SUM(IFF(orders.flag IS NOT NULL, orders.amount, CEIL(orders.\"we\"\"ird\" / orders.amount)))",
    "SUM(IFF(orders.amount IN (orders.\"we\"\"ird\", 7, 1), ROUND(100 / orders.\"we\"\"ird\", 1), \
     QUARTER(TIMESTAMP '2024-01-15 10:30:00')))",
    "ATAN2(LOG(4, 0), amount)",
    "NVL2(price, IFF(flag, LOG(11, score), TRUNC(\"order\", 12)), 2)",
    "GREATEST(LOG10(0), (LENGTH(note) - score))",
];

fn kind_of(error: &str) -> &str {
    match error {
        "none" | "floating" | "estimate" => error,
        _ => "bound",
    }
}

#[test]
fn both_promise_the_same_kind_of_result() {
    let [snow, brick] = Warehouse::ALL.map(expected_of);
    let brick: HashMap<_, _> = brick.into_iter().collect();
    let different = snow.iter().filter_map(|(id, a)| {
        let b = &brick[id];
        let is_same = !a.is_written() || !b.is_written() || kind_of(a.error) == kind_of(b.error);
        (!is_same).then(|| format!("{id}: {} and {}", a.error, b.error))
    });
    let different: Vec<_> = different.collect();
    assert_eq!(different, DIFFERENT);
}

/// Snowflake rounds `rate * rate` to 12 digits, and Databricks keeps all 18.
const DIFFERENT: &[&str] = &["times-rounded: 0.000000000001 and none"];

/// The expression that a hint shows.
fn shown(hint: &str) -> Option<&str> {
    let text = hint.split('`').nth(1)?;
    (text.contains(['(', ' ']) && !text.starts_with("DECIMAL(")).then_some(text)
}

/// The hint is right for its step, but the next one divides the quotient again.
const DIVIDED_LATER: &str = "rate / amount + total / \"order\" * quantity / score + amount / NULL \
                             + 0 * price + 100 / price";

#[test]
fn hints_can_be_written() {
    let mut wrong = Vec::new();
    let mut tried = 0;
    let mut check = |kind: &str, expression: &str, setting: &Setting| {
        let Err(refused) = setting.render_databricks() else {
            return;
        };
        let [refusal] = &refused.refusals[..] else {
            return;
        };
        let Some(text) = refusal.hint.as_deref().and_then(shown) else {
            return;
        };
        if text.contains('…') {
            return;
        }
        // Put where the part is that it is about, or else instead of everything.
        let place = refusal.place.expect("a place");
        let (start, end) = (place.start.offset, place.end.offset);
        let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
        let (before, after) = (&setting.document[..start], &setting.document[end..]);
        let replaced = Setting::of(format!("{before}{escaped}{after}")).ok();
        let Some(made) = replaced.or_else(|| Setting::new(kind, text).ok()) else {
            wrong.push(format!("{expression}\n  not valid: {text}"));
            return;
        };
        tried += 1;
        // Something else can still have a problem of its own.
        let Err(again) = made.render_databricks() else {
            return;
        };
        let inside = again.refusals.iter().filter_map(|it| it.place);
        let mut inside =
            inside.filter(|it| start <= it.start.offset && it.end.offset <= start + escaped.len());
        if inside.next().is_some() && expression != DIVIDED_LATER {
            wrong.push(format!(
                "{expression}\n  {}\n  {text}\n  {again}",
                refusal.message
            ));
        }
    };
    for case in common::cases::cases() {
        let setting = Setting::new(case.kind, case.expression).expect("valid");
        check(case.kind, case.expression, &setting);
    }
    each(20_261_232, 10_000, |kind, expression, setting| {
        check(kind, expression, &setting);
    });
    assert!(
        wrong.is_empty(),
        "{} of {tried}\n{}",
        wrong.len(),
        wrong[..wrong.len().min(60)].join("\n")
    );
    assert!(tried > 200, "{tried}");
}

#[test]
fn both_read_the_same_rows() {
    let rows = rows();
    let row = &rows["one"][0].1;
    let (snow, brick) = (cells(row), lake::cells(row));
    for (name, cell) in &snow {
        assert!(
            agree(
                &of_snowflake(cell),
                &of_databricks(&brick[name]),
                &read("0")
            ),
            "{name}"
        );
    }
}

/// What is refused and at which place, and the hint.
type Refusals = Vec<(String, Option<String>)>;

/// The refusals of both warehouses, and `None` for one that writes it.
fn refusals_of(setting: &Setting) -> [Option<Refusals>; 2] {
    let show = |it: &semaform_dialect::Refused| {
        let hints = it.refusals.iter().map(|it| it.hint.clone());
        setting.refusals(it).into_iter().zip(hints).collect()
    };
    [
        setting.render().err().map(|it| show(&it)),
        setting.render_databricks().err().map(|it| show(&it)),
    ]
}

#[test]
fn a_whole_number_with_a_point_is_no_text() {
    // Warehouses differ in the zeros that they write.
    for (kind, expression, place) in [
        ("field", "status || 5.0", "5.0"),
        ("field", "CONCAT(status, 5.0)", "5.0"),
        ("field", "CAST(5.0 AS VARCHAR)", "5.0"),
        ("field", "CAST(-5.0 AS VARCHAR)", "-5.0"),
        ("field", "CAST(0.0 AS VARCHAR)", "0.0"),
        ("field", "CAST(5e0 AS VARCHAR)", "5e0"),
        ("field", "CAST(quantity + 5.0 AS VARCHAR)", "quantity + 5.0"),
        ("field", "CAST(quantity * 2.0 AS VARCHAR)", "quantity * 2.0"),
        (
            "field",
            "CAST(-(quantity + 5.0) AS VARCHAR)",
            "-(quantity + 5.0)",
        ),
        (
            "field",
            "CAST(MOD(quantity, 5.0) AS VARCHAR)",
            "MOD(quantity, 5.0)",
        ),
        ("field", "CAST(ABS(-5.0) AS VARCHAR)", "ABS(-5.0)"),
        (
            "field",
            "CAST(ABS(units - 5.0) AS VARCHAR)",
            "ABS(units - 5.0)",
        ),
        ("field", "CAST(ROUND(5.0, 1) AS VARCHAR)", "ROUND(5.0, 1)"),
        (
            "field",
            "CAST(CAST(5.0 AS DECIMAL(5, 2)) + 1 AS VARCHAR)",
            "CAST(5.0 AS DECIMAL(5, 2)) + 1",
        ),
        (
            "field",
            "CAST(CAST(5 AS DECIMAL(5, 2)) + 1 AS VARCHAR)",
            "CAST(5 AS DECIMAL(5, 2)) + 1",
        ),
        (
            "field",
            "CAST(COALESCE(quantity, 0.0) AS VARCHAR)",
            "COALESCE(quantity, 0.0)",
        ),
        (
            "field",
            "CAST(GREATEST(quantity, 5.0) AS VARCHAR)",
            "GREATEST(quantity, 5.0)",
        ),
        (
            "field",
            "CAST(CASE WHEN flag THEN 5.0 ELSE quantity END AS VARCHAR)",
            "CASE WHEN flag THEN 5.0 ELSE quantity END",
        ),
        (
            "dataset_metric",
            "CAST(SUM(quantity * 1.0) AS VARCHAR)",
            "SUM(quantity * 1.0)",
        ),
        (
            "dataset_metric",
            "CAST(MAX(5.0) FILTER (WHERE flag) AS VARCHAR)",
            "MAX(5.0) FILTER (WHERE flag)",
        ),
    ] {
        let setting = Setting::new(kind, expression).expect(expression);
        for refused in refusals_of(&setting) {
            let refused = refused.unwrap_or_else(|| panic!("{expression} is written"));
            let [(found, Some(hint))] = refused.as_slice() else {
                panic!("{expression}: {refused:?}");
            };
            assert_eq!(*found, format!("DIA002 at {place}"), "{expression}");
            let whole = format!("CAST({place} AS INTEGER)");
            assert!(hint.contains(&whole), "{expression}: {hint}");
            let corrected = expression.replacen(place, &whole, 1);
            let corrected = Setting::new(kind, &corrected).expect(&corrected);
            assert_eq!(refusals_of(&corrected), [None, None], "{expression}");
        }
    }
}

#[test]
fn a_point_behind_a_name_is_not_forgotten() {
    let five = "- {name: five, expression: {sql: \"5.0\"}}\n      # case: field\n";
    let metric = |sql: &str| {
        let document = common::cases::document("dataset_metric", sql);
        Setting::of(document.replace("# case: field\n", five)).expect(sql)
    };
    for refused in refusals_of(&metric("CAST(MAX(five) AS VARCHAR)")) {
        assert_eq!(refused.expect("a refusal")[0].0, "DIA002 at MAX(five)");
    }
    let sum = metric("MAX(CAST(five AS DECIMAL(5, 0)))");
    assert_eq!(refusals_of(&sum), [None, None]);
}

#[test]
fn a_point_does_not_matter_in_other_places() {
    for (kind, expression) in [
        ("field", "CAST(5 AS VARCHAR)"),
        ("field", "CAST(quantity + 5 AS VARCHAR)"),
        ("field", "CAST(CAST(5.0 AS DECIMAL(5, 0)) AS VARCHAR)"),
        ("field", "CAST(ROUND(5.0, 0) AS VARCHAR)"),
        ("field", "CAST(ROUND(quantity + 5.0, 0) AS VARCHAR)"),
        ("field", "CAST(FLOOR(price + 5.0) AS VARCHAR)"),
        (
            "field",
            "CAST(CASE WHEN quantity = 5.0 THEN quantity END AS VARCHAR)",
        ),
        ("field", "CAST(DATEADD(day, 1.0, ordered) AS VARCHAR)"),
        ("field", "CAST(LENGTH(LEFT(status, 2.0)) AS VARCHAR)"),
        ("field", "quantity + 5.0"),
        ("field", "CAST(SIGN(5.0) AS VARCHAR)"),
        ("field", "CAST(SIGN(quantity + 5.0) AS VARCHAR)"),
        (
            "field",
            "CAST(CAST(units + 5.0 AS DECIMAL(3, 0)) AS VARCHAR)",
        ),
        (
            "dataset_metric",
            "CAST(APPROX_COUNT_DISTINCT(quantity + 5.0) AS VARCHAR)",
        ),
        ("dataset_metric", "CAST(COUNT(quantity + 5.0) AS VARCHAR)"),
        (
            "dataset_metric",
            "CAST(COUNT(DISTINCT quantity + 5.0) AS VARCHAR)",
        ),
    ] {
        let setting = Setting::new(kind, expression).expect(expression);
        assert_eq!(refusals_of(&setting), [None, None], "{expression}");
    }
}

#[test]
fn a_try_cast_to_a_whole_number_forgets_the_point() {
    // Snowflake refuses the inner cast, which can fail.
    let expression = "CAST(TRY_CAST(units + 5.0 AS DECIMAL(3, 0)) AS VARCHAR)";
    let setting = Setting::new("field", expression).expect(expression);
    let made = setting.render_databricks().expect(expression);
    assert!(made.sql.contains("TRY_CAST("), "{}", made.sql);
}

#[test]
fn a_sign_keeps_the_digits_of_a_cast() {
    let setting = |sql: &str| Setting::new("field", sql).expect("a model");
    let made = setting("-CAST(5 AS DECIMAL(5, 2))");
    let snow = made.render().expect("SQL");
    assert_eq!(snow.sql, "CAST('-5' AS NUMBER(5, 2))");
    let brick = made.render_databricks().expect("SQL");
    assert_eq!(brick.sql, "CAST('-5' AS DECIMAL(5, 2))");
    let text = setting("CAST(-CAST(5 AS DECIMAL(5, 2)) AS VARCHAR)");
    for refused in refusals_of(&text) {
        let place = &refused.expect("a refusal")[0].0;
        assert_eq!(place, "DIA002 at -CAST(5 AS DECIMAL(5, 2))");
    }
}
