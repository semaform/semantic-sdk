//! Calculates what was read.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt;

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{Signed, ToPrimitive, Zero};

use super::calendar::{date, days, month_length};
use super::read::{Sql, To, parse};
use crate::common::cases::Word;
use crate::common::evaluate::{power, read, round};

const DAY: i64 = 86_400_000_000;

/// A value and its type. `None` is null.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Null,
    Int(Option<i32>),
    Bigint(Option<i64>),
    Decimal {
        value: Option<BigRational>,
        precision: u32,
        scale: u32,
        /// Not after a `CASE` and the like, whose digits must not be relied on.
        is_certain: bool,
    },
    Double(Option<f64>),
    Float(Option<f32>),
    Boolean(Option<bool>),
    Text(Option<String>),
    /// Days since 1970-01-01.
    Date(Option<i64>),
    /// Microseconds since 1970-01-01, in no time zone.
    Timestamp(Option<i64>),
    /// Anything that is only passed on.
    Other(Option<String>),
}

impl Cell {
    pub fn is_null(&self) -> bool {
        match self {
            Self::Null => true,
            Self::Int(it) => it.is_none(),
            Self::Bigint(it) => it.is_none(),
            Self::Decimal { value, .. } => value.is_none(),
            Self::Double(it) => it.is_none(),
            Self::Float(it) => it.is_none(),
            Self::Boolean(it) => it.is_none(),
            Self::Text(it) | Self::Other(it) => it.is_none(),
            Self::Date(it) | Self::Timestamp(it) => it.is_none(),
        }
    }

    /// An exact number.
    pub fn number(&self) -> Option<BigRational> {
        match self {
            Self::Int(it) => it.map(|it| BigRational::from(BigInt::from(it))),
            Self::Bigint(it) => it.map(|it| BigRational::from(BigInt::from(it))),
            Self::Decimal { value, .. } => value.clone(),
            _ => None,
        }
    }

    fn uncertain(self) -> Self {
        match self {
            Self::Decimal {
                value,
                precision,
                scale,
                ..
            } => Self::Decimal {
                value,
                precision,
                scale,
                is_certain: false,
            },
            it => it,
        }
    }
}

fn decimal(value: Option<BigRational>, precision: u32, scale: u32) -> Cell {
    Cell::Decimal {
        value,
        precision,
        scale,
        is_certain: true,
    }
}

fn fixed(value: &BigRational, scale: u32) -> String {
    let digits = (value.abs() * power(scale as i32)).to_integer().to_string();
    let digits = format!("{digits:0>width$}", width = scale as usize + 1);
    let (whole, fraction) = digits.split_at(digits.len() - scale as usize);
    let sign = if value.is_negative() { "-" } else { "" };
    let point = if scale == 0 { "" } else { "." };
    format!("{sign}{whole}{point}{fraction}")
}

fn shown_date(day: i64) -> String {
    let (year, month, day) = date(day);
    format!("{year:04}-{month:02}-{day:02}")
}

impl fmt::Display for Cell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_null() {
            return f.write_str("null");
        }
        match self {
            Self::Null => Ok(()),
            Self::Int(it) => write!(f, "{}", it.unwrap()),
            Self::Bigint(it) => write!(f, "{}", it.unwrap()),
            Self::Decimal { value, scale, .. } => {
                f.write_str(&fixed(value.as_ref().unwrap(), *scale))
            }
            Self::Double(it) if it.unwrap().is_nan() => f.write_str("NaN"),
            Self::Double(it) => write!(f, "{} double", it.unwrap()),
            Self::Float(it) => write!(f, "{} float", it.unwrap()),
            Self::Boolean(it) => write!(f, "{}", it.unwrap()),
            Self::Text(it) | Self::Other(it) => f.write_str(it.as_ref().unwrap()),
            Self::Date(it) => f.write_str(&shown_date(it.unwrap())),
            Self::Timestamp(it) => {
                let (day, time) = (it.unwrap().div_euclid(DAY), it.unwrap().rem_euclid(DAY));
                let (seconds, micros) = (time / 1_000_000, time % 1_000_000);
                let (hour, minute) = (seconds / 3600, seconds / 60 % 60);
                let time = format!("{hour:02}:{minute:02}:{:02}.{micros:06}", seconds % 60);
                let time = time.trim_end_matches('0');
                let time = if micros == 0 {
                    &time[..8.min(time.len())]
                } else {
                    time
                };
                write!(f, "{} {time:0<8}", shown_date(day))
            }
        }
    }
}

pub type Columns = HashMap<String, Cell>;

/// `spark.sql.decimalOperations.allowPrecisionLoss`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Digits38 {
    /// On, as by default.
    Spark,
    /// Off.
    Kept,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub digits: Digits38,
    pub is_ansi: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Evaluation {
    Value(Cell),
    /// An error, or a value that no page tells.
    Fails(String),
    /// SQL that this does not know.
    Unsupported(String),
}

impl fmt::Display for Evaluation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value(it) => it.fmt(f),
            Self::Fails(_) => f.write_str("fails"),
            Self::Unsupported(_) => f.write_str("unsupported"),
        }
    }
}

enum Stop {
    /// Without ANSI mode this is null.
    Ansi(String),
    Fails(String),
    Unsupported(String),
}

type Made<T = Cell> = Result<T, Stop>;

fn unsupported<T>(what: impl Into<String>) -> Made<T> {
    Err(Stop::Unsupported(what.into()))
}

fn fails<T>(what: impl Into<String>) -> Made<T> {
    Err(Stop::Fails(what.into()))
}

fn overflow<T>(what: impl Into<String>) -> Made<T> {
    Err(Stop::Ansi(what.into()))
}

/// What is unsupported about an estimate over rows.
pub const ESTIMATE: &str = "an estimate";

/// The measures of the shop.
const MEASURES: [(&str, &str); 2] = [
    ("m_revenue", "SUM(`f_amount`)"),
    ("m_order_count", "COUNT(*)"),
];

/// Functions whose pages do not say what null gives, by the rules of `docs/databricks.md`.
const SILENT_ON_NULL: [&str; 34] = [
    "ABS",
    "ACOS",
    "ADD_MONTHS",
    "ASIN",
    "ATAN",
    "ATAN2",
    "CEIL",
    "CHAR",
    "COS",
    "DATEDIFF",
    "DATE_ADD",
    "DEGREES",
    "EXP",
    "FLOOR",
    "LEFT",
    "LENGTH",
    "LN",
    "LOG",
    "LOG10",
    "LOWER",
    "POSITION",
    "POWER",
    "RADIANS",
    "REPLACE",
    "RIGHT",
    "ROUND",
    "SIGN",
    "SIN",
    "SPLIT_PART",
    "SQRT",
    "SUBSTR",
    "TAN",
    "TRUNC",
    "UPPER",
];

const AGGREGATES: [&str; 15] = [
    "APPROX_COUNT_DISTINCT",
    "APPROX_PERCENTILE",
    "COUNT",
    "SUM",
    "MIN",
    "MAX",
    "AVG",
    "MEDIAN",
    "STDDEV_SAMP",
    "STDDEV_POP",
    "VAR_SAMP",
    "VAR_POP",
    "PERCENTILE_DISC",
    "PERCENTILE_CONT",
    "MEASURE",
];

/// Works out SQL. `columns` are for the names outside of aggregates, of which a metric has
/// none, and `rows` are for the aggregates.
pub fn evaluate(sql: &str, columns: &Columns, rows: &[Columns], mode: Mode) -> Evaluation {
    let evaluator = Evaluator {
        columns,
        rows,
        mode,
    };
    let made = parse(sql)
        .map_err(Stop::Unsupported)
        .and_then(|sql| evaluator.all_aggregates(&sql).and(evaluator.value(&sql)));
    match made {
        Ok(it) => Evaluation::Value(it),
        Err(Stop::Ansi(it) | Stop::Fails(it)) => Evaluation::Fails(it),
        Err(Stop::Unsupported(it)) => Evaluation::Unsupported(it),
    }
}

/// A cell of a row. A time has no type here.
pub fn read_cell(word: Word, text: Option<&str>) -> Option<Cell> {
    let owned = text.map(str::to_owned);
    Some(match word {
        Word::Decimal(precision, scale) => decimal(text.map(read), precision.into(), scale.into()),
        Word::Int => Cell::Int(text.map(|it| it.parse().expect(it))),
        Word::Bigint => Cell::Bigint(text.map(|it| it.parse().expect(it))),
        Word::Float => Cell::Double(text.map(|it| it.parse().expect(it))),
        Word::Float4 => Cell::Float(text.map(|it| it.parse().expect(it))),
        Word::Text => Cell::Text(owned),
        Word::Boolean => Cell::Boolean(text.map(|it| it == "true")),
        Word::Date => Cell::Date(text.map(|it| read_date(it).expect(it))),
        Word::Timestamp => Cell::Timestamp(text.map(|it| read_timestamp(it).expect(it))),
        _ => Cell::Other(owned),
    })
}

fn read_date(text: &str) -> Option<i64> {
    let parts: Vec<_> = text.split('-').collect();
    let [year, month, day] = parts[..] else {
        return None;
    };
    if (year.len(), month.len(), day.len()) != (4, 2, 2) {
        return None;
    }
    let (year, month, day) = (year.parse().ok()?, month.parse().ok()?, day.parse().ok()?);
    let is_there = (1..=12).contains(&month) && (1..=month_length(year, month)).contains(&day);
    is_there.then(|| days(year, month, day))
}

fn read_timestamp(text: &str) -> Option<i64> {
    let (day, time) = text.split_once(' ')?;
    let (time, fraction) = time.split_once('.').unwrap_or((time, ""));
    let parts: Vec<_> = time.split(':').collect();
    let all_digits = |it: &str| it.bytes().all(|it| it.is_ascii_digit());
    if parts.iter().any(|it| it.len() != 2 || !all_digits(it)) || !all_digits(fraction) {
        return None;
    }
    let parts: Vec<i64> = parts.iter().filter_map(|it| it.parse().ok()).collect();
    let [hour, minute, second] = parts[..] else {
        return None;
    };
    if fraction.len() > 6 || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let micros: i64 = format!("{fraction:0<6}").parse().ok()?;
    Some(read_date(day)? * DAY + (hour * 3600 + minute * 60 + second) * 1_000_000 + micros)
}

/// Whether a text matches, or `None` if the pattern is not valid.
fn matches(text: &[char], pattern: &[char]) -> Option<bool> {
    Some(match pattern {
        [] => text.is_empty(),
        ['%', rest @ ..] => {
            let mut found = false;
            for start in 0..=text.len() {
                found |= matches(&text[start..], rest)?;
            }
            found
        }
        ['\\', it @ ('%' | '_' | '\\'), rest @ ..] => {
            let after = matches(text.get(1..).unwrap_or_default(), rest)?;
            text.first() == Some(it) && after
        }
        ['\\', ..] => return None,
        [it, rest @ ..] => {
            let after = matches(text.get(1..).unwrap_or_default(), rest)?;
            text.first().is_some_and(|found| *it == '_' || found == it) && after
        }
    })
}

fn compare(left: &Cell, right: &Cell) -> Made<Option<Ordering>> {
    use Cell::{Bigint, Boolean, Date, Double, Int, Null, Text, Timestamp};
    Ok(match (left, right) {
        (Null, _) | (_, Null) => None,
        (Int(_) | Bigint(_), Int(_) | Bigint(_)) => {
            left.number().zip(right.number()).map(|(a, b)| a.cmp(&b))
        }
        (
            Cell::Decimal {
                value: a,
                precision,
                scale,
                is_certain: true,
            },
            Cell::Decimal {
                value: b,
                precision: other_precision,
                scale: other_scale,
                is_certain: true,
            },
        ) => {
            if (precision, scale) != (other_precision, other_scale) {
                return unsupported("a comparison of numbers with different digits");
            }
            a.as_ref().zip(b.as_ref()).map(|(a, b)| a.cmp(b))
        }
        (Double(a), Double(b)) => match a.zip(*b) {
            Some((a, b)) if a.is_nan() || b.is_nan() => return fails("NaN is compared"),
            pair => pair.map(|(a, b)| a.partial_cmp(&b).expect("no NaN")),
        },
        (Boolean(a), Boolean(b)) => a.zip(*b).map(|(a, b)| a.cmp(&b)),
        (Text(a), Text(b)) => a.as_ref().zip(b.as_ref()).map(|(a, b)| a.cmp(b)),
        (Date(a), Date(b)) | (Timestamp(a), Timestamp(b)) => a.zip(*b).map(|(a, b)| a.cmp(&b)),
        _ => return unsupported(format!("{left:?} compared with {right:?}")),
    })
}

fn text_of(cell: &Cell) -> Made<&str> {
    match cell {
        Cell::Text(Some(it)) => Ok(it),
        _ => unsupported(format!("{cell:?} as a text")),
    }
}

/// The microseconds since 1970-01-01 after that many units, or an error if there are too many.
fn add(unit: &str, count: i32, moment: i64) -> Made<i64> {
    const SECOND: i128 = 1_000_000;
    const DAY: i64 = 86_400_000_000;
    let count = i64::from(count);
    let after = |length: i128| i128::from(moment) + i128::from(count) * length;
    let after_months = |months: i64| {
        let day = add_months(moment.div_euclid(DAY), months);
        i128::from(day) * i128::from(DAY) + i128::from(moment.rem_euclid(DAY))
    };
    let made = match unit {
        "SECOND" => after(SECOND),
        "MINUTE" => after(60 * SECOND),
        "HOUR" => after(3600 * SECOND),
        "DAY" => after(DAY.into()),
        "WEEK" => after(7 * i128::from(DAY)),
        "MONTH" => after_months(count),
        "QUARTER" => after_months(count * 3),
        "YEAR" => after_months(count * 12),
        _ => return unsupported(format!("DATEADD of {unit}")),
    };
    made.try_into()
        .or_else(|_| fails("the timestamp is out of range"))
}

/// A day that the month does not have is its last one.
fn add_months(day: i64, months: i64) -> i64 {
    let (year, month, day) = date(day);
    let months = year * 12 + i64::from(month) - 1 + months;
    let (year, month) = (months.div_euclid(12), months.rem_euclid(12) as u32 + 1);
    days(year, month, day.min(month_length(year, month)))
}

fn int_of(cell: &Cell) -> Made<i64> {
    match cell {
        Cell::Int(Some(it)) => Ok((*it).into()),
        _ => unsupported(format!("{cell:?} as an INT")),
    }
}

fn double_of(cell: &Cell) -> Made<f64> {
    match cell {
        Cell::Double(Some(it)) => Ok(*it),
        _ => unsupported(format!("{cell:?} as a DOUBLE")),
    }
}

/// The nearest number that is not longer than needed, as Spark reads it.
fn exact(it: f64) -> Made<BigRational> {
    if !it.is_finite() {
        return overflow("NaN or infinity as a DECIMAL");
    }
    Ok(read(&it.to_string()))
}

fn into_double(it: &BigRational) -> f64 {
    let mut text = fixed(it, 0);
    if !it.is_integer() {
        let scale = (0..=38).find(|scale| (it * power(*scale)).is_integer());
        text = fixed(it, scale.expect("a decimal") as u32);
    }
    text.parse().expect("a number")
}

struct Evaluator<'a> {
    columns: &'a Columns,
    rows: &'a [Columns],
    mode: Mode,
}

impl Evaluator<'_> {
    /// Calculates each aggregate, also those in a branch that is not chosen.
    fn all_aggregates(&self, sql: &Sql) -> Made<()> {
        if let Sql::Call { name, .. } = sql
            && AGGREGATES.contains(&name.as_str())
        {
            return match self.value(sql) {
                // It matters only if it is chosen.
                Err(Stop::Unsupported(it)) if it == ESTIMATE => Ok(()),
                made => made.map(|_| ()),
            };
        }
        if let Sql::Call { name, .. } = sql
            && name.starts_with("APPROX_")
        {
            return unsupported(name.as_str());
        }
        let parts: Vec<&Sql> = match sql {
            Sql::Null | Sql::Name(_) | Sql::Text(_) | Sql::Number(_) => vec![],
            Sql::Boolean(_) | Sql::Typed(..) => vec![],
            Sql::Minus(a) | Sql::Not(a) | Sql::IsNull(a) | Sql::Extract(_, a) => vec![a],
            Sql::Cast { value, .. } => vec![value],
            Sql::Pair(_, a, b) | Sql::IsDistinct(a, b) | Sql::Add(_, a, b) => vec![a, b],
            Sql::Between(a, b, c) => vec![a, b, c],
            Sql::In(a, list) => list.iter().chain([&**a]).collect(),
            Sql::Like { text, pattern, .. } => vec![text, pattern],
            Sql::Trim { set, text, .. } => vec![set, text],
            Sql::Case {
                operand,
                branches,
                otherwise,
            } => {
                let branches = branches.iter().flat_map(|(a, b)| [a, b]);
                let others = operand.iter().chain(otherwise).map(|it| &**it);
                branches.chain(others).collect()
            }
            Sql::Call { arguments, .. } => arguments.iter().collect(),
        };
        parts.into_iter().try_for_each(|it| self.all_aggregates(it))
    }

    /// Null in place of an error without ANSI mode.
    fn or_null(&self, made: Made, null: Cell) -> Made {
        match made {
            Err(Stop::Ansi(_)) if !self.mode.is_ansi => Ok(null),
            made => made,
        }
    }

    /// Rounds to the digits, which can be too few.
    fn fit(&self, value: Option<BigRational>, precision: u32, scale: u32) -> Made {
        let value = value.map(|it| round(&it, scale as i32));
        if let Some(it) = &value
            && it.abs() >= power(precision as i32 - scale as i32)
        {
            let made = overflow(format!("{it} as DECIMAL({precision}, {scale})"));
            return self.or_null(made, decimal(None, precision, scale));
        }
        Ok(decimal(value, precision, scale))
    }

    fn truth(&self, sql: &Sql) -> Made<Option<bool>> {
        match self.value(sql)? {
            Cell::Boolean(it) => Ok(it),
            Cell::Null => Ok(None),
            it => unsupported(format!("{it:?} as a condition")),
        }
    }

    fn compared(&self, left: &Sql, right: &Sql) -> Made<Option<Ordering>> {
        compare(&self.value(left)?, &self.value(right)?)
    }

    fn value(&self, sql: &Sql) -> Made {
        Ok(match sql {
            Sql::Null => Cell::Null,
            Sql::Boolean(it) => Cell::Boolean(Some(*it)),
            Sql::Text(it) => Cell::Text(Some(it.clone())),
            Sql::Number(it) => match (it.parse(), it.parse()) {
                (Ok(it), _) => Cell::Int(Some(it)),
                (_, Ok(it)) => Cell::Bigint(Some(it)),
                _ => return unsupported(format!("the number {it}")),
            },
            Sql::Typed(To::Date, it) => match read_date(it) {
                Some(it) => Cell::Date(Some(it)),
                None => return fails(format!("the date {it}")),
            },
            Sql::Typed(_, it) => match read_timestamp(it) {
                Some(it) => Cell::Timestamp(Some(it)),
                None => return fails(format!("the timestamp {it}")),
            },
            Sql::Name(it) => match self.columns.get(it) {
                Some(cell) => cell.clone(),
                None => return unsupported(format!("the name {it}")),
            },
            Sql::Minus(it) => self.minus(self.value(it)?)?,
            Sql::Not(it) => Cell::Boolean(self.truth(it)?.map(|it| !it)),
            Sql::Pair(op @ ("AND" | "OR"), left, right) => {
                let decides = *op == "OR";
                let both = [self.truth(left)?, self.truth(right)?];
                Cell::Boolean(if both.contains(&Some(decides)) {
                    Some(decides)
                } else if both.contains(&None) {
                    None
                } else {
                    Some(!decides)
                })
            }
            Sql::Pair("||", left, right) => {
                let (left, right) = (self.value(left)?, self.value(right)?);
                match (&left, &right) {
                    (Cell::Text(a), Cell::Text(b)) => {
                        Cell::Text(a.as_ref().zip(b.as_ref()).map(|(a, b)| format!("{a}{b}")))
                    }
                    _ => return unsupported(format!("{left:?} || {right:?}")),
                }
            }
            Sql::Pair(op @ ("+" | "-" | "*" | "/" | "%"), left, right) => {
                self.arithmetic(op, &self.value(left)?, &self.value(right)?)?
            }
            Sql::Pair(op, left, right) => {
                let order = self.compared(left, right)?;
                Cell::Boolean(order.map(|it| match *op {
                    "=" => it.is_eq(),
                    "<>" => it.is_ne(),
                    "<" => it.is_lt(),
                    "<=" => it.is_le(),
                    ">" => it.is_gt(),
                    _ => it.is_ge(),
                }))
            }
            Sql::IsNull(it) => Cell::Boolean(Some(self.value(it)?.is_null())),
            Sql::IsDistinct(left, right) => {
                let (left, right) = (self.value(left)?, self.value(right)?);
                let order = compare(&left, &right)?;
                Cell::Boolean(Some(match order {
                    Some(it) => it.is_ne(),
                    None => left.is_null() != right.is_null(),
                }))
            }
            Sql::Between(it, low, high) => {
                let above = self.compared(it, low)?.map(Ordering::is_ge);
                let below = self.compared(it, high)?.map(Ordering::is_le);
                Cell::Boolean(match (above, below) {
                    (Some(false), _) | (_, Some(false)) => Some(false),
                    (Some(true), Some(true)) => Some(true),
                    _ => None,
                })
            }
            Sql::In(it, list) => {
                let orders = list.iter().map(|other| self.compared(it, other));
                let orders = orders.collect::<Made<Vec<_>>>()?;
                Cell::Boolean(if orders.contains(&Some(Ordering::Equal)) {
                    Some(true)
                } else if orders.contains(&None) {
                    None
                } else {
                    Some(false)
                })
            }
            Sql::Like {
                text,
                pattern,
                ignores_case,
            } => {
                let (text, pattern) = (self.value(text)?, self.value(pattern)?);
                if text.is_null() || pattern.is_null() {
                    return Ok(Cell::Boolean(None));
                }
                let chars = |cell: &Cell| -> Made<Vec<char>> {
                    let text = text_of(cell)?;
                    Ok(match ignores_case {
                        true => text.to_lowercase().chars().collect(),
                        false => text.chars().collect(),
                    })
                };
                match matches(&chars(&text)?, &chars(&pattern)?) {
                    Some(it) => Cell::Boolean(Some(it)),
                    None => return fails("a pattern with a wrong escape"),
                }
            }
            Sql::Case {
                operand,
                branches,
                otherwise,
            } => {
                for (condition, result) in branches {
                    let is_met = match operand {
                        Some(it) => self.compared(it, condition)?.map(Ordering::is_eq),
                        None => self.truth(condition)?,
                    };
                    if is_met == Some(true) {
                        return Ok(self.value(result)?.uncertain());
                    }
                }
                match otherwise {
                    Some(it) => self.value(it)?.uncertain(),
                    None => Cell::Null,
                }
            }
            Sql::Cast { value, to, is_try } => {
                let value = self.value(value)?;
                match self.cast(&value, *to) {
                    Err(Stop::Ansi(_)) if *is_try => null_of(*to),
                    made => self.or_null(made, null_of(*to))?,
                }
            }
            Sql::Extract(field, it) => {
                let it = self.value(it)?;
                if it.is_null() {
                    return fails("EXTRACT of null");
                }
                extract(field, &it)?
            }
            Sql::Add(unit, count, moment) => {
                let (count, moment) = (self.value(count)?, self.value(moment)?);
                if count.is_null() || moment.is_null() {
                    return fails("DATEADD of null, which no page tells");
                }
                // Of a `DATE` it gives a `TIMESTAMP`, in the zone of the session.
                let Cell::Timestamp(Some(moment)) = moment else {
                    return unsupported(format!("DATEADD to {moment:?}"));
                };
                // It takes a `BIGINT` too, such as the 2147483648 of the lowest `INT`.
                let count = match count {
                    Cell::Bigint(Some(it)) => i32::try_from(it).ok(),
                    Cell::Int(it) => it,
                    _ => None,
                };
                let Some(count) = count else {
                    return unsupported("DATEADD of a count that is no INT");
                };
                Cell::Timestamp(Some(add(unit, count, moment)?))
            }
            Sql::Trim { side, set, text } => {
                let (set, text) = (self.value(set)?, self.value(text)?);
                if set.is_null() || text.is_null() {
                    return fails("TRIM of null");
                }
                let set = text_of(&set)?;
                let mut text = text_of(&text)?;
                if side != "TRAILING" {
                    text = text.trim_start_matches(|it| set.contains(it));
                }
                if side != "LEADING" {
                    text = text.trim_end_matches(|it| set.contains(it));
                }
                Cell::Text(Some(text.to_owned()))
            }
            Sql::Call {
                name,
                is_distinct,
                has_star,
                arguments,
                order,
            } => {
                if AGGREGATES.contains(&name.as_str()) {
                    let item = match order {
                        Some((key, _)) => Some(&**key),
                        None => arguments.first(),
                    };
                    let is_descending = order.as_ref().is_some_and(|it| it.1);
                    let needed = match name.as_str() {
                        _ if *has_star => 0,
                        "APPROX_PERCENTILE" => 2,
                        _ => 1,
                    };
                    if arguments.len() != needed || order.is_some() != name.starts_with("PERC") {
                        return unsupported(format!("{name} with these arguments"));
                    }
                    return self.aggregate(
                        name,
                        *is_distinct,
                        if *has_star { None } else { item },
                        arguments,
                        is_descending,
                    );
                }
                if *is_distinct || *has_star || order.is_some() {
                    return unsupported(format!("{name} as an aggregate"));
                }
                let cells = arguments.iter().map(|it| self.value(it));
                self.function(name, &cells.collect::<Made<Vec<_>>>()?)?
            }
        })
    }

    fn minus(&self, it: Cell) -> Made {
        Ok(match it {
            Cell::Int(it) => match it.map(i32::checked_neg) {
                Some(None) => return overflow("the lowest INT"),
                it => Cell::Int(it.flatten()),
            },
            Cell::Bigint(it) => match it.map(i64::checked_neg) {
                Some(None) => return overflow("the lowest BIGINT"),
                it => Cell::Bigint(it.flatten()),
            },
            Cell::Double(it) => Cell::Double(it.map(|it| -it)),
            Cell::Decimal {
                value,
                precision,
                scale,
                is_certain,
            } => Cell::Decimal {
                value: value.map(|it| -it),
                precision,
                scale,
                is_certain,
            },
            it => return unsupported(format!("- of {it:?}")),
        })
    }

    fn arithmetic(&self, op: &str, left: &Cell, right: &Cell) -> Made {
        let is_quotient = matches!(op, "/" | "%");
        let exactly = |a: &BigRational, b: &BigRational| match op {
            "+" => a + b,
            "-" => a - b,
            "*" => a * b,
            "/" => a / b,
            _ => a - b * (a / b).trunc(),
        };
        match (left, right) {
            (
                Cell::Decimal {
                    value: a,
                    precision: p1,
                    scale: s1,
                    is_certain: true,
                },
                Cell::Decimal {
                    value: b,
                    precision: p2,
                    scale: s2,
                    is_certain: true,
                },
            ) => {
                let (precision, scale) = self.digits(op, (*p1, *s1), (*p2, *s2));
                let null = decimal(None, precision, scale);
                let Some((a, b)) = a.as_ref().zip(b.as_ref()) else {
                    return Ok(null);
                };
                if is_quotient && b.is_zero() {
                    return self.or_null(overflow("a divisor of 0"), null);
                }
                self.fit(Some(exactly(a, b)), precision, scale)
            }
            (Cell::Int(_) | Cell::Bigint(_), Cell::Int(_) | Cell::Bigint(_)) => {
                let is_int = matches!((left, right), (Cell::Int(_), Cell::Int(_)));
                let typed = |it: Option<BigRational>| -> Made {
                    let it = it.map(|it| it.to_integer());
                    let made = if op == "/" {
                        return Ok(Cell::Double(None));
                    } else if is_int {
                        it.map(|it| it.to_i32())
                            .map(|it| it.map(|it| Cell::Int(Some(it))))
                    } else {
                        it.map(|it| it.to_i64())
                            .map(|it| it.map(|it| Cell::Bigint(Some(it))))
                    };
                    match made {
                        None if is_int => Ok(Cell::Int(None)),
                        None => Ok(Cell::Bigint(None)),
                        Some(Some(it)) => Ok(it),
                        Some(None) => overflow("an integer"),
                    }
                };
                let Some((a, b)) = left.number().zip(right.number()) else {
                    return typed(None);
                };
                if is_quotient && b.is_zero() {
                    return self.or_null(overflow("a divisor of 0"), typed(None)?);
                }
                if op == "/" {
                    let (a, b) = (into_double(&a), into_double(&b));
                    return Ok(Cell::Double(Some(a / b)));
                }
                typed(Some(exactly(&a, &b)))
            }
            // The type of an aggregate without rows is not known here.
            (Cell::Null, Cell::Null | Cell::Double(_)) | (Cell::Double(_), Cell::Null) => {
                Ok(Cell::Double(None))
            }
            (Cell::Double(a), Cell::Double(b)) => {
                let Some((a, b)) = a.zip(*b) else {
                    return Ok(Cell::Double(None));
                };
                if is_quotient && b == 0.0 {
                    return self.or_null(overflow("a divisor of 0"), Cell::Double(None));
                }
                Ok(Cell::Double(Some(match op {
                    "+" => a + b,
                    "-" => a - b,
                    "*" => a * b,
                    "/" => a / b,
                    _ => return unsupported("% of a DOUBLE"),
                })))
            }
            _ => unsupported(format!("{left:?} {op} {right:?}")),
        }
    }

    /// The digits of a result, from Spark's `arithmetic.scala` and `DecimalType.scala`.
    fn digits(&self, op: &str, (p1, s1): (u32, u32), (p2, s2): (u32, u32)) -> (u32, u32) {
        let (l1, l2) = (p1 - s1, p2 - s2);
        let is_kept = self.mode.digits == Digits38::Kept;
        let (before, after) = match op {
            "+" | "-" => (l1.max(l2) + 1, s1.max(s2)),
            "*" => (p1 + p2 + 1 - s1 - s2, s1 + s2),
            "%" => (l1.min(l2), s1.max(s2)),
            _ if is_kept => {
                let before = (l1 + s2).min(38);
                let after = (s1 + p2 + 1).clamp(6, 38);
                if before + after > 38 {
                    let after = after - (before + after - 38) / 2 - 1;
                    (38 - after, after)
                } else {
                    (before, after)
                }
            }
            _ => (l1 + s2, (s1 + p2 + 1).max(6)),
        };
        if before + after <= 38 {
            // Only `%` can have no digits at all.
            return ((before + after).max(1), after);
        }
        match self.mode.digits {
            Digits38::Spark => (38, after.min(6).max(38_u32.saturating_sub(before))),
            Digits38::Kept => (38, after.min(38)),
        }
    }

    fn cast(&self, cell: &Cell, to: To) -> Made {
        if cell.is_null() {
            return Ok(null_of(to));
        }
        Ok(match (to, cell) {
            (To::Decimal(precision, scale), _) => {
                let value = match cell {
                    Cell::Text(Some(it)) if is_plain_number(it) => read(it),
                    Cell::Text(_) => return overflow("a text that is no number"),
                    Cell::Double(Some(it)) => exact(*it)?,
                    _ => match cell.number() {
                        Some(it) => it,
                        None => return unsupported(format!("{cell:?} as a DECIMAL")),
                    },
                };
                let value = round(&value, scale as i32);
                if value.abs() >= power(precision as i32 - scale as i32) {
                    return overflow(format!("{value} as DECIMAL({precision}, {scale})"));
                }
                decimal(Some(value), precision, scale)
            }
            (To::Int, Cell::Int(_)) => cell.clone(),
            (To::Int, Cell::Bigint(_) | Cell::Decimal { .. }) => {
                let value = cell.number().expect("not null").to_integer();
                match value.to_i32() {
                    Some(it) => Cell::Int(Some(it)),
                    None => return overflow(format!("{value} as an INT")),
                }
            }
            (To::Double, Cell::Double(_)) => cell.clone(),
            (To::Double, Cell::Float(it)) => Cell::Double(it.map(f64::from)),
            (To::Double, Cell::Text(Some(it))) if is_plain_number(it) => {
                Cell::Double(Some(it.parse().expect(it)))
            }
            (To::Double, Cell::Text(_)) => return overflow("a text that is no number"),
            (To::Double, Cell::Int(_) | Cell::Bigint(_) | Cell::Decimal { .. }) => {
                Cell::Double(cell.number().map(|it| into_double(&it)))
            }
            (To::Text, Cell::Text(_)) => cell.clone(),
            (To::Text, Cell::Int(_) | Cell::Bigint(_) | Cell::Date(_))
            | (To::Text, Cell::Decimal { scale: 0, .. }) => Cell::Text(Some(cell.to_string())),
            (To::Date, Cell::Date(_)) | (To::Timestamp, Cell::Timestamp(_)) => cell.clone(),
            (To::Date, Cell::Timestamp(it)) => Cell::Date(it.map(|it| it.div_euclid(DAY))),
            (To::Timestamp, Cell::Date(it)) => Cell::Timestamp(it.map(|it| it * DAY)),
            _ => return unsupported(format!("{cell:?} as {to:?}")),
        })
    }

    fn function(&self, name: &str, cells: &[Cell]) -> Made {
        if SILENT_ON_NULL.contains(&name) && cells.iter().any(Cell::is_null) {
            return fails(format!("{name} of null, which no page tells"));
        }
        if let Some(it) = math(name, cells)? {
            return Ok(it);
        }
        if let Some(it) = text_function(name, cells)? {
            return Ok(it);
        }
        Ok(match (name, cells) {
            ("RAISE_ERROR", [Cell::Text(Some(it))]) => return fails(it),
            ("COALESCE", [_, ..]) => {
                let found = cells.iter().find(|it| !it.is_null());
                found.cloned().unwrap_or(Cell::Null).uncertain()
            }
            ("NULLIF", [a, b]) => match compare(&certain(a), &certain(b))? {
                Some(Ordering::Equal) => Cell::Null,
                _ => a.clone().uncertain(),
            },
            // Both skip null.
            ("GREATEST" | "LEAST", [_, _, ..]) => {
                let mut best = Cell::Null;
                for it in cells.iter().filter(|it| !it.is_null()) {
                    match compare(it, &best)? {
                        Some(order) if order.is_gt() != (name == "GREATEST") => {}
                        _ => best = it.clone(),
                    }
                }
                best.uncertain()
            }
            (
                "FLOOR" | "CEIL",
                [
                    Cell::Decimal {
                        value: Some(it),
                        precision,
                        scale,
                        is_certain: true,
                    },
                ],
            ) => {
                let it = if name == "FLOOR" {
                    it.floor()
                } else {
                    it.ceil()
                };
                return self.fit(Some(it), (precision - scale + 1).min(38), 0);
            }
            ("ROUND", [Cell::Double(Some(it)), Cell::Int(Some(digits))]) if it.is_finite() => {
                Cell::Double(Some(into_double(&round(&exact(*it)?, *digits))))
            }
            (
                "SIGN",
                [
                    Cell::Decimal {
                        value: Some(it), ..
                    },
                ],
            ) => Cell::Double(it.signum().to_f64()),
            ("SIGN", [it @ (Cell::Int(_) | Cell::Bigint(_))]) => {
                Cell::Double(it.number().and_then(|it| it.signum().to_f64()))
            }
            ("SIGN", [Cell::Double(Some(it))]) if !it.is_nan() => {
                Cell::Double(Some(if *it == 0.0 { 0.0 } else { it.signum() }))
            }
            ("ABS", [it]) => {
                let is_negative = it.number().is_some_and(|it| it.is_negative())
                    || matches!(it, Cell::Double(Some(it)) if *it < 0.0);
                if is_negative {
                    self.minus(it.clone())?
                } else {
                    it.clone()
                }
            }
            ("DATEDIFF", [Cell::Date(Some(end)), Cell::Date(Some(start))]) => {
                Cell::Int(Some((end - start).try_into().expect("few days")))
            }
            ("DATE_ADD", [Cell::Date(Some(day)), count]) => Cell::Date(Some(day + int_of(count)?)),
            ("ADD_MONTHS", [Cell::Date(Some(day)), count]) => {
                Cell::Date(Some(add_months(*day, int_of(count)?)))
            }
            ("TRUNC", [Cell::Date(Some(day)), unit]) => {
                let (year, month, _) = date(*day);
                Cell::Date(Some(match text_of(unit)? {
                    "YEAR" => days(year, 1, 1),
                    "QUARTER" => days(year, (month - 1) / 3 * 3 + 1, 1),
                    "MONTH" => days(year, month, 1),
                    // 1970-01-01 was a Thursday.
                    "WEEK" => day - (day + 3).rem_euclid(7),
                    it => return unsupported(format!("TRUNC to {it}")),
                }))
            }
            _ => return unsupported(format!("{name} of {cells:?}")),
        })
    }

    fn aggregate(
        &self,
        name: &str,
        is_distinct: bool,
        item: Option<&Sql>,
        arguments: &[Sql],
        is_descending: bool,
    ) -> Made {
        if let ("MEASURE", Some(Sql::Name(measure))) = (name, item) {
            let found = MEASURES.iter().find(|it| it.0 == measure);
            let Some((_, sql)) = found else {
                return unsupported(format!("the measure {measure}"));
            };
            let sql = parse(sql).map_err(Stop::Unsupported)?;
            return Ok(self.value(&sql)?.uncertain());
        }
        let count = |count: usize| Ok(Cell::Bigint(Some(count.try_into().expect("few rows"))));
        let Some(item) = item else {
            return match name {
                "COUNT" => count(self.rows.len()),
                _ => unsupported(format!("{name}(*)")),
            };
        };
        let of_row = |columns| Evaluator {
            columns,
            rows: &[],
            mode: self.mode,
        };
        let cells = self.rows.iter().map(|it| of_row(it).value(item));
        let mut cells = cells.collect::<Made<Vec<_>>>()?;
        cells.retain(|it| !it.is_null());
        if is_distinct {
            let mut unique: Vec<Cell> = Vec::new();
            for cell in cells {
                let mut is_known = false;
                for it in &unique {
                    is_known |= compare(&certain(it), &certain(&cell))? == Some(Ordering::Equal);
                }
                if !is_known {
                    unique.push(cell);
                }
            }
            cells = unique;
        }
        let doubles = || cells.iter().map(double_of).collect::<Made<Vec<_>>>();
        let fraction = match (name, arguments) {
            ("PERCENTILE_DISC" | "PERCENTILE_CONT", [it]) | ("APPROX_PERCENTILE", [_, it]) => {
                match it {
                    Sql::Number(it) => it.parse::<f64>().ok(),
                    _ => None,
                }
                .filter(|it| (0.0..=1.0).contains(it))
            }
            _ => Some(0.0),
        };
        let Some(fraction) = fraction else {
            return unsupported("a percentile without a fraction from 0 to 1");
        };
        let size = cells.len() as f64;
        Ok(match name {
            "COUNT" => return count(cells.len()),
            "APPROX_COUNT_DISTINCT" if cells.is_empty() => Cell::Bigint(Some(-1)),
            "APPROX_PERCENTILE" if cells.is_empty() => Cell::Double(Some(f64::NAN)),
            _ if name.starts_with("APPROX_") => return unsupported(ESTIMATE),
            // What no page tells is NaN.
            "STDDEV_POP" | "VAR_POP" | "STDDEV_SAMP" | "VAR_SAMP" => {
                let values = doubles()?;
                let mean = values.iter().sum::<f64>() / size;
                let squares: f64 = values.iter().map(|it| (it - mean).powi(2)).sum();
                let is_sample = name.ends_with("SAMP");
                let variance = if values.len() <= usize::from(is_sample) {
                    f64::NAN
                } else {
                    squares / (size - f64::from(u8::from(is_sample)))
                };
                let is_root = name.starts_with("STDDEV");
                Cell::Double(Some(if is_root { variance.sqrt() } else { variance }))
            }
            "PERCENTILE_DISC" | "PERCENTILE_CONT" => {
                let keys = cells.iter().map(|it| match self.cast(it, To::Double)? {
                    Cell::Double(Some(it)) => Ok(it),
                    it => unsupported(format!("{it:?} as a key")),
                });
                let mut keys = keys.collect::<Made<Vec<f64>>>()?;
                keys.sort_by(f64::total_cmp);
                if is_descending {
                    keys.reverse();
                }
                Cell::Double(Some(if keys.is_empty() {
                    f64::NAN
                } else if name == "PERCENTILE_DISC" {
                    keys[((size * fraction).ceil() as usize).max(1) - 1]
                } else {
                    interpolated(&keys, fraction)
                }))
            }
            "MEDIAN" => {
                let mut keys = doubles()?;
                keys.sort_by(f64::total_cmp);
                Cell::Double((!keys.is_empty()).then(|| interpolated(&keys, 0.5)))
            }
            // Null without rows, whatever its type.
            "SUM" | "MIN" | "MAX" | "AVG" if cells.is_empty() => Cell::Null,
            "AVG" => Cell::Double(Some(doubles()?.iter().sum::<f64>() / size)),
            "MIN" | "MAX" => {
                let mut best = cells[0].clone();
                for it in &cells[1..] {
                    let order = compare(&certain(it), &certain(&best))?.expect("not null");
                    if order.is_gt() == (name == "MAX") {
                        best = it.clone();
                    }
                }
                best
            }
            "SUM" => match &cells[0] {
                Cell::Double(_) => Cell::Double(Some(doubles()?.iter().sum())),
                Cell::Decimal {
                    precision, scale, ..
                } => {
                    let is_same = |it: &Cell| {
                        matches!(it, Cell::Decimal { precision: p, scale: s, .. }
                            if (p, s) == (precision, scale))
                    };
                    if !cells.iter().all(is_same) {
                        return unsupported("a sum of numbers with different digits");
                    }
                    let sum = cells.iter().filter_map(Cell::number).sum();
                    self.fit(Some(sum), (precision + 10).min(31), *scale)?
                        .uncertain()
                }
                it => return unsupported(format!("SUM of {it:?}")),
            },
            _ => return unsupported(name),
        })
    }
}

/// Whether this is a number as the crate writes it.
fn is_plain_number(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    [whole, fraction]
        .iter()
        .all(|it| !it.is_empty() && it.bytes().all(|it| it.is_ascii_digit()))
}

/// For uses that only need equal digits, and not which.
fn certain(cell: &Cell) -> Cell {
    match cell.clone() {
        Cell::Decimal {
            value,
            precision,
            scale,
            ..
        } => decimal(value, precision, scale),
        it => it,
    }
}

fn interpolated(keys: &[f64], fraction: f64) -> f64 {
    let place = (keys.len() - 1) as f64 * fraction;
    let (low, high) = (keys[place.floor() as usize], keys[place.ceil() as usize]);
    low + (high - low) * place.fract()
}

fn null_of(to: To) -> Cell {
    match to {
        To::Decimal(precision, scale) => decimal(None, precision, scale),
        To::Int => Cell::Int(None),
        To::Double => Cell::Double(None),
        To::Text => Cell::Text(None),
        To::Boolean => Cell::Boolean(None),
        To::Date => Cell::Date(None),
        To::Timestamp => Cell::Timestamp(None),
    }
}

fn extract(field: &str, cell: &Cell) -> Made {
    let (day, time) = match cell {
        Cell::Date(Some(it)) => (*it, None),
        Cell::Timestamp(Some(it)) => (it.div_euclid(DAY), Some(it.rem_euclid(DAY))),
        _ => return unsupported(format!("EXTRACT from {cell:?}")),
    };
    let (year, month, of_month) = date(day);
    let part = match (field, time) {
        ("YEAR", _) => year,
        ("QUARTER", _) => i64::from((month - 1) / 3 + 1),
        ("MONTH", _) => month.into(),
        ("DAY", _) => of_month.into(),
        ("DOY", _) => day - days(year, 1, 1) + 1,
        ("DAYOFWEEK_ISO", _) => (day + 3).rem_euclid(7) + 1,
        ("HOUR", Some(time)) => time / 3_600_000_000,
        ("MINUTE", Some(time)) => time / 60_000_000 % 60,
        ("SECOND", Some(time)) => {
            let second = BigRational::from(BigInt::from(time % 60_000_000)) * power(-6);
            return Ok(decimal(Some(second), 8, 6));
        }
        _ => return unsupported(format!("EXTRACT({field} FROM {cell:?})")),
    };
    Ok(Cell::Int(Some(part.try_into().expect("a small number"))))
}

fn math(name: &str, cells: &[Cell]) -> Made<Option<Cell>> {
    let doubles = || cells.iter().map(double_of).collect::<Made<Vec<_>>>();
    let one: fn(f64) -> f64 = match name {
        "SQRT" => f64::sqrt,
        "EXP" => f64::exp,
        "SIN" => f64::sin,
        "COS" => f64::cos,
        "TAN" => f64::tan,
        "ASIN" => f64::asin,
        "ACOS" => f64::acos,
        "ATAN" => f64::atan,
        "RADIANS" => f64::to_radians,
        "DEGREES" => f64::to_degrees,
        "LN" => f64::ln,
        "LOG10" => f64::log10,
        "PI" | "LOG" | "POWER" | "ATAN2" => f64::abs,
        _ => return Ok(None),
    };
    let value = match (name, &doubles()?[..]) {
        ("PI", []) => std::f64::consts::PI,
        // Out of bounds they are null.
        ("LN" | "LOG10", [it]) if *it <= 0.0 => return Ok(Some(Cell::Double(None))),
        ("LOG", [base, it]) if *base <= 0.0 || *it <= 0.0 => {
            return Ok(Some(Cell::Double(None)));
        }
        ("LOG", [base, _]) if *base == 1.0 => {
            return fails("a logarithm of base 1, which no page tells");
        }
        ("LOG", [base, it]) => it.ln() / base.ln(),
        ("POWER", [a, b]) => a.powf(*b),
        ("ATAN2", [a, b]) => a.atan2(*b),
        ("PI" | "LOG" | "POWER" | "ATAN2", _) => {
            return unsupported(format!("{name} of {cells:?}"));
        }
        (_, [it]) => one(*it),
        _ => return unsupported(format!("{name} of {cells:?}")),
    };
    Ok(Some(Cell::Double(Some(value))))
}

fn text_function(name: &str, cells: &[Cell]) -> Made<Option<Cell>> {
    let text = |it: String| Cell::Text(Some(it));
    let is_test = matches!(name, "CONTAINS" | "STARTSWITH" | "ENDSWITH");
    if is_test && cells.iter().any(Cell::is_null) {
        return Ok(Some(Cell::Boolean(None)));
    }
    let length = |it: &str| it.chars().count();
    let int = |it: usize| Cell::Int(Some(it.try_into().expect("a short text")));
    let least = |it: &Cell| int_of(it).map(|it| usize::try_from(it).unwrap_or(0));
    Ok(Some(match (name, cells) {
        ("LENGTH", [it]) => int(length(text_of(it)?)),
        ("LOWER", [it]) => text(text_of(it)?.to_lowercase()),
        ("UPPER", [it]) => text(text_of(it)?.to_uppercase()),
        ("CHAR", [it]) => {
            let code = u32::try_from(int_of(it)?).ok().and_then(char::from_u32);
            text(code.expect("a character").into())
        }
        ("LEFT", [it, count]) => text(text_of(it)?.chars().take(least(count)?).collect()),
        ("RIGHT", [it, count]) => {
            let it = text_of(it)?;
            let skipped = length(it).saturating_sub(least(count)?);
            text(it.chars().skip(skipped).collect())
        }
        ("SUBSTR", [it, start, rest @ ..]) => {
            let start = least(start)?;
            let count = match rest {
                [] => usize::MAX,
                [it] => least(it)?,
                _ => return unsupported("SUBSTR"),
            };
            if start == 0 {
                return unsupported("SUBSTR from 0 or less");
            }
            let it = text_of(it)?.chars().skip(start - 1);
            text(it.take(count).collect())
        }
        ("REPLACE", [it, from, to]) => {
            let from = text_of(from)?;
            if from.is_empty() {
                return unsupported("an empty text to replace");
            }
            text(text_of(it)?.replace(from, text_of(to)?))
        }
        ("SPLIT_PART", [it, by, number]) => {
            let (by, number) = (text_of(by)?, least(number)?);
            if by.is_empty() || number == 0 {
                return unsupported("SPLIT_PART by nothing, or part 0");
            }
            text(text_of(it)?.split(by).nth(number - 1).unwrap_or("").into())
        }
        ("POSITION", [part, it]) => {
            let (part, it) = (text_of(part)?, text_of(it)?);
            if part.is_empty() {
                return unsupported("the position of an empty text");
            }
            int(it.find(part).map_or(0, |place| length(&it[..place]) + 1))
        }
        ("CONTAINS", [it, part]) => Cell::Boolean(Some(text_of(it)?.contains(text_of(part)?))),
        ("STARTSWITH", [it, part]) => Cell::Boolean(Some(text_of(it)?.starts_with(text_of(part)?))),
        ("ENDSWITH", [it, part]) => Cell::Boolean(Some(text_of(it)?.ends_with(text_of(part)?))),
        _ => return Ok(None),
    }))
}
