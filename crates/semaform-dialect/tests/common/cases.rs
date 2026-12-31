//! Reads the files with cases.

use std::collections::HashMap;

use semaform_dialect::databricks;
use semaform_dialect::snowflake::{Error, Refused, Rendered, Type, render};
use semaform_expr::Owner;

use super::evaluate::{Cell, Columns, Digits, read};
use super::{ADDED, Lake, Shop, checked, owner};

pub const MODEL: &str = include_str!("../cases/model.yaml");
const COLUMNS: &str = include_str!("../cases/columns.tsv");
const CASES: &str = include_str!("../cases/cases.tsv");
const SNOWFLAKE: &str = include_str!("../cases/snowflake.tsv");
const DATABRICKS: &str = include_str!("../cases/databricks.tsv");
const GUARD: &str = include_str!("../cases/databricks-guard.tsv");
const RESULTS: &str = include_str!("../cases/results.tsv");
const ORDERS: &str = include_str!("../cases/rows/orders.tsv");

/// The lines of a file, without comments, in cells.
fn lines(text: &'static str) -> impl Iterator<Item = Vec<&'static str>> {
    let lines = text
        .lines()
        .filter(|it| !it.starts_with('#') && !it.is_empty());
    lines.map(|it| it.split('\t').collect())
}

pub struct Case {
    pub id: &'static str,
    /// `field`, `dataset_metric` or `model_metric`.
    pub kind: &'static str,
    pub expression: &'static str,
}

pub fn cases() -> Vec<Case> {
    let cases = lines(CASES).map(|cells| {
        let [id, kind, expression] = cells[..] else {
            panic!("a line of cases.tsv: {cells:?}");
        };
        Case {
            id,
            kind,
            expression,
        }
    });
    cases.collect()
}

pub struct Expected {
    /// SQL, or a code and the text at fault, such as `DIA002 at raw`.
    pub sql: &'static str,
    pub result: &'static str,
    /// Or what the hint shows.
    pub error: &'static str,
    pub rules: Vec<&'static str>,
}

impl Expected {
    pub fn is_written(&self) -> bool {
        !self.sql.starts_with("DIA0")
    }
}

/// What a warehouse gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warehouse {
    Snowflake,
    Databricks,
}

impl Warehouse {
    pub const ALL: [Self; 2] = [Self::Snowflake, Self::Databricks];

    /// The page that says what its SQL rests on.
    pub fn evidence(self) -> &'static str {
        match self {
            Self::Snowflake => include_str!("../../docs/snowflake.md"),
            Self::Databricks => include_str!("../../docs/databricks.md"),
        }
    }

    /// The name of a session, a parameter and its value.
    pub fn sessions(self) -> Vec<[&'static str; 3]> {
        let file = match self {
            Self::Snowflake => include_str!("../cases/snowflake-sessions.tsv"),
            Self::Databricks => include_str!("../cases/databricks-sessions.tsv"),
        };
        let sessions = lines(file).map(|cells| cells.try_into().expect("three cells"));
        sessions.collect()
    }
}

/// By id, in the order of the file.
pub fn expected_of(warehouse: Warehouse) -> Vec<(&'static str, Expected)> {
    let file = match warehouse {
        Warehouse::Snowflake => SNOWFLAKE,
        Warehouse::Databricks => DATABRICKS,
    };
    let expected = lines(file).map(|cells| {
        let [id, sql, result, error, rules] = cells[..] else {
            panic!("a line for {warehouse:?}: {cells:?}");
        };
        let rules = rules.split(' ').collect();
        let expected = Expected {
            sql,
            result,
            error,
            rules,
        };
        (id, expected)
    });
    expected.collect()
}

/// What stands before and after all SQL for Databricks.
pub fn guard() -> [&'static str; 2] {
    let mut lines = lines(GUARD);
    let guard = lines.next().expect("a line").try_into().expect("two cells");
    assert!(lines.next().is_none(), "one guard");
    guard
}

/// The SQL inside of the guard, which has to be there.
fn unguarded(made: Result<databricks::Rendered, Refused>) -> Result<databricks::Rendered, Refused> {
    let [before, after] = guard();
    made.map(|mut it| {
        let inner = it.sql.strip_prefix(before);
        let inner = inner.and_then(|it| it.strip_suffix(after));
        it.sql = inner
            .unwrap_or_else(|| panic!("no guard: {}", it.sql))
            .to_owned();
        it
    })
}

/// `None` is null.
pub type Text = Option<String>;

fn unescape(cell: &str) -> Text {
    if cell == r"\N" {
        return None;
    }
    let mut text = String::new();
    let mut chars = cell.chars();
    while let Some(c) = chars.next() {
        text.push(match c {
            '\\' => match chars.next() {
                Some('t') => '\t',
                Some('n') => '\n',
                Some('v') => '\u{b}',
                Some('f') => '\u{c}',
                Some('\\') => '\\',
                other => panic!("an escape in {cell}: {other:?}"),
            },
            c => c,
        });
    }
    Some(text)
}

pub struct Outcome {
    pub id: &'static str,
    pub set: &'static str,
    /// `None` for a metric.
    pub row: Option<&'static str>,
    /// The text of the file, without escapes. `error` and `open` have a meaning of their own.
    pub value: Text,
    pub comparison: &'static str,
}

pub fn results() -> Vec<Outcome> {
    let results = lines(RESULTS).map(|cells| {
        let [id, set, row, value, comparison] = cells[..] else {
            panic!("a line of results.tsv: {cells:?}");
        };
        Outcome {
            id,
            set,
            row: (row != "-").then_some(row),
            value: unescape(value),
            comparison,
        }
    });
    results.collect()
}

/// A row of `orders`, by the names of the columns.
pub type Row = HashMap<String, Text>;

/// The rows of each set, with their numbers.
pub fn rows() -> HashMap<&'static str, Vec<(&'static str, Row)>> {
    let mut sets: HashMap<_, Vec<_>> = HashMap::new();
    let names: Vec<_> = columns_of("orders").map(|(name, _)| name).collect();
    for cells in lines(ORDERS) {
        let rows = sets.entry(cells[0]).or_default();
        if cells[1] == "-" {
            continue;
        }
        assert_eq!(cells.len(), names.len() + 2, "a row: {cells:?}");
        let values = cells[2..].iter().map(|it| unescape(it));
        rows.push((cells[1], names.iter().cloned().zip(values).collect()));
    }
    sets
}

/// The cells of a row, by the names of the columns. Dates and times are left out.
pub fn cells(row: &Row) -> Columns {
    let cells = columns_of("orders").filter_map(|(name, column_type)| {
        let text = row.get(&name)?.clone();
        let cell = match column_type.snowflake() {
            Type::Number { precision, scale } => Cell::Number {
                value: text.map(|it| read(&it)),
                digits: Digits {
                    before: (precision - scale).into(),
                    after: scale.into(),
                },
            },
            Type::Float => Cell::Double(text.map(|it| it.parse().expect("a number"))),
            Type::Text => Cell::Text(text),
            Type::Boolean => Cell::Boolean(text.map(|it| it == "true")),
            _ => return None,
        };
        Some((name, cell))
    });
    cells.collect()
}

pub fn columns_of(dataset: &'static str) -> impl Iterator<Item = (String, Word)> {
    let columns = lines(COLUMNS).filter(move |it| it[0] == dataset);
    columns.map(|it| (it[1].to_owned(), Word::read(it[2])))
}

/// A type, in the words of the files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    Decimal(u8, u8),
    Int,
    Bigint,
    Float,
    /// With four bytes, where a warehouse has that.
    Float4,
    Text,
    Boolean,
    Date,
    Time,
    Timestamp,
    OffsetTimestamp,
    LocalTimestamp,
    Null,
    Other,
}

impl Word {
    pub fn read(text: &str) -> Self {
        if let Some(digits) = text.strip_prefix("decimal(") {
            let (precision, scale) = digits.trim_end_matches(')').split_once(',').expect(text);
            return Self::Decimal(precision.parse().expect(text), scale.parse().expect(text));
        }
        match text {
            "int" => Self::Int,
            "bigint" => Self::Bigint,
            "float" | "double" => Self::Float,
            "float4" => Self::Float4,
            "text" => Self::Text,
            "boolean" => Self::Boolean,
            "date" => Self::Date,
            "time" => Self::Time,
            "timestamp" => Self::Timestamp,
            "timestamp offset" => Self::OffsetTimestamp,
            "timestamp local" => Self::LocalTimestamp,
            "null" => Self::Null,
            "other" => Self::Other,
            _ => panic!("a type: {text}"),
        }
    }

    pub fn databricks(self) -> databricks::Type {
        use databricks::Type;
        match self {
            Self::Decimal(precision, scale) => Type::Decimal { precision, scale },
            Self::Int => Type::Int,
            Self::Bigint => Type::BigInt,
            Self::Float => Type::Double,
            Self::Float4 => Type::Float,
            Self::Text => Type::Text,
            Self::Boolean => Type::Boolean,
            Self::Date => Type::Date,
            Self::Time => Type::Time,
            Self::Timestamp => Type::Timestamp,
            Self::LocalTimestamp => Type::LocalTimestamp,
            Self::Null => Type::Null,
            // No type of Databricks keeps an offset.
            Self::OffsetTimestamp => Type::Other,
            // A `VARIANT`.
            Self::Other => Type::Ungroupable,
        }
    }

    pub fn snowflake(self) -> Type {
        match self {
            Self::Decimal(precision, scale) => Type::Number { precision, scale },
            Self::Int | Self::Bigint => Type::Number {
                precision: 38,
                scale: 0,
            },
            Self::Float | Self::Float4 => Type::Float,
            Self::Text => Type::Text,
            Self::Boolean => Type::Boolean,
            Self::Date => Type::Date,
            Self::Time => Type::Time,
            Self::Timestamp => Type::Timestamp,
            Self::OffsetTimestamp => Type::OffsetTimestamp,
            Self::LocalTimestamp => Type::LocalTimestamp,
            Self::Null => Type::Null,
            Self::Other => Type::Other,
        }
    }
}

/// The word in the files.
pub fn show_error(error: Error) -> String {
    match error {
        Error::None => "none".to_owned(),
        Error::AtMost(bound) => bound.to_string(),
        Error::Floating => "floating".to_owned(),
        Error::Estimate => "estimate".to_owned(),
        _ => panic!("a new kind of error"),
    }
}

/// The model with an expression in one of the three places.
pub fn document(kind: &str, expression: &str) -> String {
    let marker = format!("# case: {kind}\n");
    assert!(MODEL.contains(&marker), "{kind}");
    let quoted = expression.replace('\\', "\\\\").replace('"', "\\\"");
    let added = format!("- {{name: {ADDED}, expression: {{sql: \"{quoted}\"}}}}\n");
    MODEL.replace(&marker, &added)
}

/// The shop with an expression in one of the three places.
pub struct Setting {
    pub shop: Shop,
    pub owner: Owner,
    pub document: String,
}

impl Setting {
    pub fn new(kind: &str, expression: &str) -> Result<Self, String> {
        Self::of(document(kind, expression))
    }

    /// Any document with the datasets of the shop, and something that has the added name.
    pub fn of(document: String) -> Result<Self, String> {
        let model = checked(&document)?;
        let owner = owner(&model, ADDED);
        let columns = ["orders", "customers"].into_iter().flat_map(|dataset| {
            columns_of(dataset).map(|(name, it)| ((dataset.to_owned(), name), it.snowflake()))
        });
        let columns = columns.collect();
        Ok(Self {
            shop: Shop { model, columns },
            owner,
            document,
        })
    }

    /// A field over a dataset with just these columns, whose names are in lower case.
    pub fn small(expression: &str, columns: &[(&str, Type)]) -> Self {
        let document = format!(
            "version: \"0.3.0.dev0\"\nname: m\ndatasets:\n  - name: t\n    source: s.t\n    \
             fields:\n      - {{name: {ADDED}, expression: {{sql: \"{expression}\"}}}}\n"
        );
        Self::with(&document, columns)
    }

    /// The added field of a document whose dataset is `t`.
    pub fn with(document: &str, columns: &[(&str, Type)]) -> Self {
        let document = document.to_owned();
        let model = checked(&document).unwrap_or_else(|it| panic!("{it}\n{document}"));
        let columns = columns
            .iter()
            .map(|(name, it)| (("t".to_owned(), name.to_uppercase()), *it));
        Self {
            owner: owner(&model, ADDED),
            shop: Shop {
                model,
                columns: columns.collect(),
            },
            document,
        }
    }

    pub fn render(&self) -> Result<Rendered, Refused> {
        render(&self.shop.model, self.owner, &self.shop)
    }

    /// The same for Databricks, with the columns of the files.
    pub fn render_databricks_whole(&self) -> Result<databricks::Rendered, Refused> {
        let lake = Lake::of_files(&self.shop.model);
        databricks::render(&self.shop.model, self.owner, &lake)
    }

    /// The same. This and the next two leave out the guard, after they have checked that it is
    /// there.
    pub fn render_databricks(&self) -> Result<databricks::Rendered, Refused> {
        unguarded(self.render_databricks_whole())
    }

    /// The same, with just these columns.
    pub fn render_databricks_of(
        &self,
        columns: &[(&str, databricks::Type)],
    ) -> Result<databricks::Rendered, Refused> {
        let model = &self.shop.model;
        let dataset = model.resolved().datasets().next().expect("a dataset");
        let dataset = &model
            .resolved()
            .dataset(dataset)
            .expect("a dataset")
            .name()
            .value;
        let columns = columns.iter();
        let columns = columns.map(|(name, it)| (dataset.clone(), name.to_uppercase(), *it));
        let lake = Lake {
            model,
            columns: columns.collect(),
        };
        unguarded(databricks::render(model, self.owner, &lake))
    }

    /// The same, with another type for a column of the orders.
    pub fn render_databricks_with(
        &self,
        column: &str,
        column_type: databricks::Type,
    ) -> Result<databricks::Rendered, Refused> {
        let mut lake = Lake::of_files(&self.shop.model);
        for it in &mut lake.columns {
            if it.0 == "orders" && it.1 == column {
                it.2 = column_type;
            }
        }
        unguarded(databricks::render(&self.shop.model, self.owner, &lake))
    }

    /// The code of each refusal and the text of the document at its place.
    pub fn refusals(&self, refused: &Refused) -> Vec<String> {
        let refusals = refused.refusals.iter().map(|it| {
            let place = it.place.expect("a place");
            let text = &self.document[place.start.offset..place.end.offset];
            let text = text.replace("\\\"", "\"").replace("\\\\", "\\");
            if let Some(part) = it.part {
                assert_eq!(self.shop.model.place(part), it.place);
            }
            format!("{} at {text}", it.code)
        });
        refusals.collect()
    }
}

const SESSIONS: &str = include_str!("../cases/snowflake-sessions.tsv");
