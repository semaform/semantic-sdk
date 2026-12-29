//! Reads the files with cases.

use std::collections::HashMap;

use semaform_dialect::snowflake::{Error, Refused, Rendered, Type, render};
use semaform_expr::Owner;

use super::{ADDED, Shop, checked, owner};

pub const MODEL: &str = include_str!("../cases/model.yaml");
const COLUMNS: &str = include_str!("../cases/columns.tsv");
const CASES: &str = include_str!("../cases/cases.tsv");
const SNOWFLAKE: &str = include_str!("../cases/snowflake.tsv");
const RESULTS: &str = include_str!("../cases/results.tsv");
const ORDERS: &str = include_str!("../cases/rows/orders.tsv");
pub const EVIDENCE: &str = include_str!("../../docs/snowflake.md");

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

/// By id, in the order of the file.
pub fn expected() -> Vec<(&'static str, Expected)> {
    let expected = lines(SNOWFLAKE).map(|cells| {
        let [id, sql, result, error, rules] = cells[..] else {
            panic!("a line of snowflake.tsv: {cells:?}");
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

fn columns_of(dataset: &'static str) -> impl Iterator<Item = (String, Type)> {
    let columns = lines(COLUMNS).filter(move |it| it[0] == dataset);
    columns.map(|it| (it[1].to_owned(), read_type(it[2])))
}

/// The type for one of the words in the files.
pub fn read_type(text: &str) -> Type {
    if let Some(digits) = text.strip_prefix("decimal(") {
        let (precision, scale) = digits.trim_end_matches(')').split_once(',').expect(text);
        return Type::Number {
            precision: precision.parse().expect(text),
            scale: scale.parse().expect(text),
        };
    }
    match text {
        "float" => Type::Float,
        "text" => Type::Text,
        "boolean" => Type::Boolean,
        "date" => Type::Date,
        "time" => Type::Time,
        "timestamp" => Type::Timestamp,
        "timestamp offset" => Type::OffsetTimestamp,
        "timestamp local" => Type::LocalTimestamp,
        "null" => Type::Null,
        "other" => Type::Other,
        _ => panic!("a type: {text}"),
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
            columns_of(dataset).map(|(name, it)| ((dataset.to_owned(), name), it))
        });
        let columns = columns.collect();
        Ok(Self {
            shop: Shop { model, columns },
            owner,
            document,
        })
    }

    pub fn render(&self) -> Result<Rendered, Refused> {
        render(&self.shop.model, self.owner, &self.shop)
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
