//! Works out the SQL that the crate writes, as Snowflake's documentation describes it.
//!
//! This is a model of the documentation. It shows that the SQL and the documentation fit
//! together, and proves nothing about a warehouse.

use std::collections::HashMap;

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{Signed, ToPrimitive, Zero};
use semaform_expr::{
    Arguments, ArithmeticOp, Call, ComparisonOp, Expr, ExprKind, Literal, LogicOp, parse_text,
};

/// Digits before and after the point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Digits {
    pub before: u32,
    pub after: u32,
}

impl Digits {
    /// The crate must never write anything that has more digits.
    fn new(before: u32, after: u32) -> Self {
        assert!(
            before + after <= 38 && after <= 37,
            "({before}, {after}) is too wide"
        );
        Self { before, after }
    }
}

/// A value and its type. `None` is null.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Number {
        value: Option<BigRational>,
        digits: Digits,
    },
    Double(Option<f64>),
    Boolean(Option<bool>),
    Text(Option<String>),
    /// Null without a type.
    Null,
}

impl Cell {
    pub fn is_null(&self) -> bool {
        match self {
            Self::Number { value, .. } => value.is_none(),
            Self::Double(it) => it.is_none(),
            Self::Boolean(it) => it.is_none(),
            Self::Text(it) => it.is_none(),
            Self::Null => true,
        }
    }
}

/// Whether products are rounded or cut to their scale, which is not documented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Products {
    Rounded,
    Cut,
}

/// What a warehouse would report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    OutOfRange,
    ZeroDivisor,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Evaluation {
    Value(Cell),
    Fails(Failure),
    /// SQL that this does not know.
    Unsupported(String),
}

enum Stop {
    Fails(Failure),
    Unsupported(String),
}

type Made<T = Cell> = Result<T, Stop>;

pub type Columns = HashMap<String, Cell>;

pub fn evaluate(sql: &str, columns: &Columns, products: Products) -> Evaluation {
    let expr = parse_text(sql).unwrap_or_else(|it| panic!("{it}\n{sql}"));
    let evaluator = Evaluator { columns, products };
    match evaluator.value(&expr) {
        Ok(cell) => Evaluation::Value(cell),
        Err(Stop::Fails(failure)) => Evaluation::Fails(failure),
        Err(Stop::Unsupported(what)) => Evaluation::Unsupported(what),
    }
}

struct Evaluator<'a> {
    columns: &'a Columns,
    products: Products,
}

pub fn ten_to(exponent: u32) -> BigInt {
    BigInt::from(10).pow(exponent)
}

/// `10^exponent`
pub fn power(exponent: i32) -> BigRational {
    let size = BigRational::from(ten_to(exponent.unsigned_abs()));
    if exponent < 0 { size.recip() } else { size }
}

/// Reads a decimal number, or a fraction such as `10/3`.
pub fn read(text: &str) -> BigRational {
    if let Some((numerator, denominator)) = text.split_once('/') {
        return read(numerator) / read(denominator);
    }
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits: BigInt = format!("{whole}{fraction}").parse().expect(text);
    BigRational::new(digits, ten_to(fraction.len().try_into().expect(text)))
}

fn on_grid(value: &BigRational, digits: i32, how: fn(&BigRational) -> BigRational) -> BigRational {
    how(&(value * power(digits))) * power(-digits)
}

/// Half away from zero.
pub fn round(value: &BigRational, digits: i32) -> BigRational {
    on_grid(value, digits, BigRational::round)
}

pub fn truncate(value: &BigRational, digits: i32) -> BigRational {
    on_grid(value, digits, BigRational::trunc)
}

pub fn floor(value: &BigRational, digits: i32) -> BigRational {
    on_grid(value, digits, BigRational::floor)
}

pub fn ceiling(value: &BigRational, digits: i32) -> BigRational {
    on_grid(value, digits, BigRational::ceil)
}

fn signed(digits: u32) -> i32 {
    digits.try_into().expect("few digits")
}

fn number(value: Option<BigRational>, digits: Digits) -> Made {
    if let Some(it) = &value
        && it.abs() >= power(signed(digits.before))
    {
        return Err(Stop::Fails(Failure::OutOfRange));
    }
    Ok(Cell::Number { value, digits })
}

fn unsupported<T>(what: impl Into<String>) -> Made<T> {
    Err(Stop::Unsupported(what.into()))
}

fn compare(left: &Cell, right: &Cell) -> Made<Option<std::cmp::Ordering>> {
    Ok(match (left, right) {
        (Cell::Null, _) | (_, Cell::Null) => None,
        (
            Cell::Number {
                value: a,
                digits: x,
            },
            Cell::Number {
                value: b,
                digits: y,
            },
        ) => {
            if x != y {
                return unsupported("a comparison of numbers with different types");
            }
            a.as_ref().zip(b.as_ref()).map(|(a, b)| a.cmp(b))
        }
        (Cell::Double(a), Cell::Double(b)) => a.zip(*b).and_then(|(a, b)| a.partial_cmp(&b)),
        (Cell::Boolean(a), Cell::Boolean(b)) => a.zip(*b).map(|(a, b)| a.cmp(&b)),
        (Cell::Text(a), Cell::Text(b)) => a.as_ref().zip(b.as_ref()).map(|(a, b)| a.cmp(b)),
        _ => return unsupported("a comparison of different types"),
    })
}

impl Evaluator<'_> {
    fn values(&self, parts: &[Expr]) -> Made<Vec<Cell>> {
        parts.iter().map(|it| self.value(it)).collect()
    }

    fn truth(&self, part: &Expr) -> Made<Option<bool>> {
        match self.value(part)? {
            Cell::Boolean(it) => Ok(it),
            Cell::Null => Ok(None),
            _ => unsupported("a condition that is not true or false"),
        }
    }

    fn value(&self, part: &Expr) -> Made {
        Ok(match part.kind() {
            ExprKind::Name(name) => {
                let name = &name.parts[0];
                assert!(name.quoted, "every name has quotes");
                match self.columns.get(&name.value) {
                    Some(cell) => cell.clone(),
                    None => return unsupported(format!("the column {}", name.value)),
                }
            }
            ExprKind::Literal(Literal::Null) => Cell::Null,
            ExprKind::Literal(Literal::Boolean(it)) => Cell::Boolean(Some(*it)),
            ExprKind::Literal(Literal::String(it)) => {
                let text = it.replace("\\\\", "\\");
                if it.replace("\\\\", "").contains('\\') {
                    return unsupported("an escape");
                }
                Cell::Text(Some(text))
            }
            ExprKind::Sign(it) => match self.value(&it.operand)? {
                Cell::Number { value, digits } => Cell::Number {
                    value: value.map(|value| if it.negative { -value } else { value }),
                    digits,
                },
                Cell::Double(value) => {
                    Cell::Double(value.map(|value| if it.negative { -value } else { value }))
                }
                _ => return unsupported("a sign"),
            },
            ExprKind::Chain(it) => {
                let mut left = self.value(&it.first)?;
                for step in &it.rest {
                    left = self.arithmetic(step.op, left, self.value(&step.operand)?)?;
                }
                left
            }
            ExprKind::Not(it) => Cell::Boolean(self.truth(&it.operand)?.map(|it| !it)),
            ExprKind::Logic(it) => {
                let decides = it.op == LogicOp::Or;
                let operands = it.operands.iter().map(|it| self.truth(it));
                let operands = operands.collect::<Made<Vec<_>>>()?;
                Cell::Boolean(if operands.contains(&Some(decides)) {
                    Some(decides)
                } else if operands.contains(&None) {
                    None
                } else {
                    Some(!decides)
                })
            }
            ExprKind::Comparison(it) => {
                let order = compare(&self.value(&it.left)?, &self.value(&it.right)?)?;
                Cell::Boolean(order.map(|order| match it.op {
                    ComparisonOp::Equal => order.is_eq(),
                    ComparisonOp::NotEqual => order.is_ne(),
                    ComparisonOp::Less => order.is_lt(),
                    ComparisonOp::LessOrEqual => order.is_le(),
                    ComparisonOp::Greater => order.is_gt(),
                    ComparisonOp::GreaterOrEqual => order.is_ge(),
                }))
            }
            ExprKind::Between(it) => {
                let operand = self.value(&it.operand)?;
                let low = compare(&operand, &self.value(&it.low)?)?.map(|it| it.is_ge());
                let high = compare(&operand, &self.value(&it.high)?)?.map(|it| it.is_le());
                let both = match (low, high) {
                    (Some(false), _) | (_, Some(false)) => Some(false),
                    (Some(true), Some(true)) => Some(true),
                    _ => None,
                };
                Cell::Boolean(both.map(|both| both != it.negated))
            }
            ExprKind::InList(it) => {
                let operand = self.value(&it.operand)?;
                let mut found = Some(false);
                for item in self.values(&it.items)? {
                    match compare(&operand, &item)? {
                        Some(order) if order.is_eq() => {
                            found = Some(true);
                            break;
                        }
                        Some(_) => {}
                        None => found = None,
                    }
                }
                Cell::Boolean(found.map(|found| found != it.negated))
            }
            ExprKind::IsNull(it) => {
                Cell::Boolean(Some(self.value(&it.operand)?.is_null() != it.negated))
            }
            ExprKind::IsDistinctFrom(it) => {
                let (left, right) = (self.value(&it.left)?, self.value(&it.right)?);
                let is_distinct = match compare(&left, &right)? {
                    Some(order) => order.is_ne(),
                    None => left.is_null() != right.is_null(),
                };
                Cell::Boolean(Some(is_distinct != it.negated))
            }
            ExprKind::Case(it) => {
                let operand = it.operand.as_ref().map(|it| self.value(it)).transpose()?;
                for branch in &it.branches {
                    let is_met = match &operand {
                        Some(operand) => compare(operand, &self.value(&branch.condition)?)?
                            .map(|order| order.is_eq()),
                        None => self.truth(&branch.condition)?,
                    };
                    if is_met == Some(true) {
                        return self.value(&branch.result);
                    }
                }
                match &it.otherwise {
                    Some(it) => self.value(it)?,
                    None => Cell::Null,
                }
            }
            ExprKind::Cast(it) => {
                let arguments: Vec<u32> = it
                    .target
                    .arguments
                    .iter()
                    .map(|it| it.text.parse().expect("digits"))
                    .collect();
                let operand = self.value(&it.operand)?;
                match (it.target.name.value.as_str(), &arguments[..]) {
                    ("NUMBER", [precision, scale]) => {
                        let digits = Digits::new(precision - scale, *scale);
                        let value = match operand {
                            Cell::Number { value, .. } => value,
                            Cell::Text(text) => text.map(|it| read(&it)),
                            Cell::Null => None,
                            _ => return unsupported("a cast to a number"),
                        };
                        number(value.map(|it| round(&it, signed(*scale))), digits)?
                    }
                    ("VARCHAR", []) if operand.is_null() => Cell::Text(None),
                    ("DOUBLE", []) => match operand {
                        Cell::Number { value, .. } => {
                            Cell::Double(value.map(|it| it.to_f64().expect("a number")))
                        }
                        Cell::Double(it) => Cell::Double(it),
                        Cell::Null => Cell::Double(None),
                        _ => return unsupported("a cast to floating point"),
                    },
                    (name, _) => return unsupported(format!("a cast to {name}")),
                }
            }
            ExprKind::Call(it) => self.call(it)?,
            other => return unsupported(format!("{other:?}")),
        })
    }

    fn arithmetic(&self, op: ArithmeticOp, left: Cell, right: Cell) -> Made {
        if op == ArithmeticOp::Concat {
            let (Cell::Text(a), Cell::Text(b)) = (left, right) else {
                return unsupported("`||` of other types");
            };
            return Ok(Cell::Text(a.zip(b).map(|(a, b)| a + &b)));
        }
        if let (Cell::Double(a), Cell::Double(b)) = (&left, &right) {
            let Some((a, b)) = a.zip(*b) else {
                return Ok(Cell::Double(None));
            };
            return Ok(Cell::Double(Some(match op {
                ArithmeticOp::Add => a + b,
                ArithmeticOp::Subtract => a - b,
                ArithmeticOp::Multiply => a * b,
                ArithmeticOp::Divide if b == 0.0 => {
                    return Err(Stop::Fails(Failure::ZeroDivisor));
                }
                ArithmeticOp::Divide => a / b,
                _ => return unsupported("an operator for floating point"),
            })));
        }
        let (
            Cell::Number {
                value: a,
                digits: l,
            },
            Cell::Number {
                value: b,
                digits: r,
            },
        ) = (left, right)
        else {
            return unsupported("arithmetic with other types");
        };
        let widest = l.after.max(r.after);
        let digits = match op {
            ArithmeticOp::Add | ArithmeticOp::Subtract => {
                Digits::new(l.before.max(r.before) + 1, widest)
            }
            ArithmeticOp::Multiply => {
                Digits::new(l.before + r.before, (l.after + r.after).min(widest.max(12)))
            }
            ArithmeticOp::Divide => {
                Digits::new(l.before + r.after, l.after.max((l.after + 6).min(12)))
            }
            _ => return unsupported("an operator"),
        };
        let Some((a, b)) = a.zip(b) else {
            return number(None, digits);
        };
        let scale = signed(digits.after);
        let value = match op {
            ArithmeticOp::Add => a + b,
            ArithmeticOp::Subtract => a - b,
            ArithmeticOp::Multiply => match self.products {
                Products::Rounded => round(&(a * b), scale),
                Products::Cut => truncate(&(a * b), scale),
            },
            _ if b.is_zero() => return Err(Stop::Fails(Failure::ZeroDivisor)),
            _ => round(&(a / b), scale),
        };
        number(Some(value), digits)
    }

    fn call(&self, call: &Call) -> Made {
        let Arguments::Ordinary(items) = &call.arguments else {
            return unsupported("a call");
        };
        let name = call.name.value.as_str();
        if matches!(
            name,
            "DATE_PART" | "DATEADD" | "DATEDIFF" | "DATE_TRUNC" | "DAYOFWEEKISO"
        ) {
            return unsupported("dates");
        }
        if matches!(name, "ROUND" | "TRUNC" | "FLOOR" | "CEIL") {
            return self.rounding(name, items);
        }
        let cells = self.values(items)?;
        if let Some(cell) = text_function(name, &cells) {
            return Ok(cell);
        }
        match (name, &cells[..]) {
            ("POWER", [Cell::Double(a), Cell::Double(b)]) => {
                Ok(Cell::Double(a.zip(*b).map(|(a, b)| a.powf(b))))
            }
            (
                "MOD",
                [
                    Cell::Number {
                        value: a,
                        digits: l,
                    },
                    Cell::Number {
                        value: b,
                        digits: r,
                    },
                ],
            ) => {
                let digits = Digits::new(l.before.max(r.before), l.after.max(r.after));
                let Some((a, b)) = a.as_ref().zip(b.as_ref()) else {
                    return number(None, digits);
                };
                if b.is_zero() {
                    return Err(Stop::Fails(Failure::ZeroDivisor));
                }
                number(Some(a - b * (a / b).trunc()), digits)
            }
            ("TO_CHAR", [Cell::Number { value, digits }, Cell::Text(Some(format))])
                if digits.after == 0 && format == "TM9" =>
            {
                Ok(Cell::Text(value.as_ref().map(ToString::to_string)))
            }
            ("SIGN", [Cell::Number { value, .. }]) => {
                number(value.as_ref().map(BigRational::signum), Digits::new(1, 0))
            }
            ("SIGN", [Cell::Double(value)]) => {
                let sign = value.map(|it| if it == 0.0 { 0.0 } else { it.signum() });
                let sign = sign.map(|it| BigRational::from_float(it).expect("a sign"));
                number(sign, Digits::new(1, 0))
            }
            ("ABS", [Cell::Number { value, digits }]) => {
                number(value.as_ref().map(BigRational::abs), *digits)
            }
            ("ABS", [Cell::Double(it)]) => Ok(Cell::Double(it.map(f64::abs))),
            ("COALESCE", cells) => Ok(cells
                .iter()
                .find(|it| !it.is_null())
                .cloned()
                .unwrap_or(Cell::Null)),
            ("NULLIF", [a, b]) => Ok(match compare(a, b)? {
                Some(order) if order.is_eq() => match a {
                    Cell::Number { digits, .. } => Cell::Number {
                        value: None,
                        digits: *digits,
                    },
                    _ => Cell::Null,
                },
                _ => a.clone(),
            }),
            ("GREATEST" | "LEAST", [first, rest @ ..]) => {
                let mut best = first.clone();
                for cell in rest {
                    match compare(cell, &best)? {
                        None => return Ok(Cell::Null),
                        Some(order) if order.is_gt() == (name == "GREATEST") => {
                            best = cell.clone();
                        }
                        Some(_) => {}
                    }
                }
                Ok(best)
            }
            ("IFF", [Cell::Boolean(condition), yes, no]) => {
                Ok(if *condition == Some(true) { yes } else { no }.clone())
            }
            _ => unsupported(format!("{name} of {cells:?}")),
        }
    }

    fn rounding(&self, name: &str, items: &[Expr]) -> Made {
        let places = match items {
            [_] => 0,
            [_, places] => constant(places)?,
            _ => return unsupported("too many arguments"),
        };
        let how = match name {
            "ROUND" => round,
            "TRUNC" => truncate,
            "FLOOR" => floor,
            _ => ceiling,
        };
        match self.value(&items[0])? {
            Cell::Number { value, digits } => {
                let after = u32::try_from(places).unwrap_or(0);
                let before = digits.before.max(places.min(0).unsigned_abs());
                let before = if name == "TRUNC" {
                    before.max(1)
                } else {
                    before + 1
                };
                number(value.map(|it| how(&it, places)), Digits::new(before, after))
            }
            Cell::Double(it) => Ok(Cell::Double(it.map(|it| {
                let factor = 10_f64.powi(places);
                match name {
                    "ROUND" => (it * factor).round() / factor,
                    "TRUNC" => (it * factor).trunc() / factor,
                    "FLOOR" => (it * factor).floor() / factor,
                    _ => (it * factor).ceil() / factor,
                }
            }))),
            _ => unsupported("rounding of other types"),
        }
    }
}

/// A whole number that is written without a cast, such as the digits of `ROUND`.
fn constant(part: &Expr) -> Made<i32> {
    match part.kind() {
        ExprKind::Literal(Literal::Number(it)) => Ok(it.parse().expect("a whole number")),
        ExprKind::Sign(it) if it.negative => Ok(-constant(&it.operand)?),
        _ => unsupported("a constant"),
    }
}

/// Functions of text with just characters, or `None` if it is another function. All of them
/// are documented to give null for null, except where the SQL has a test for it.
fn text_function(name: &str, cells: &[Cell]) -> Option<Cell> {
    let known = [
        "LENGTH",
        "LOWER",
        "UPPER",
        "LEFT",
        "RIGHT",
        "SUBSTR",
        "REPLACE",
        "SPLIT_PART",
        "POSITION",
        "CONTAINS",
        "STARTSWITH",
        "ENDSWITH",
    ];
    if !known.contains(&name) {
        return None;
    }
    let number = |value: Option<usize>| Cell::Number {
        value: value.map(|it| BigRational::from(BigInt::from(it))),
        digits: Digits::new(15, 0),
    };
    if cells.iter().any(Cell::is_null) {
        return Some(match name {
            "LENGTH" | "POSITION" => number(None),
            "CONTAINS" | "STARTSWITH" | "ENDSWITH" => Cell::Boolean(None),
            _ => Cell::Text(None),
        });
    }
    let text = |index: usize| match &cells[index] {
        Cell::Text(Some(it)) => it.as_str(),
        other => panic!("{name} of {other:?}"),
    };
    let count = |index: usize| match &cells[index] {
        Cell::Number {
            value: Some(it), ..
        } => it.to_usize().expect("a small number"),
        other => panic!("{name} of {other:?}"),
    };
    let length = |it: &str| it.chars().count();
    let part = |it: &str, start: usize, count: usize| -> Cell {
        Cell::Text(Some(it.chars().skip(start).take(count).collect()))
    };
    Some(match name {
        "LENGTH" => number(Some(length(text(0)))),
        "LOWER" => Cell::Text(Some(text(0).to_lowercase())),
        "UPPER" => Cell::Text(Some(text(0).to_uppercase())),
        "LEFT" => part(text(0), 0, count(1)),
        "RIGHT" => part(text(0), length(text(0)).saturating_sub(count(1)), count(1)),
        "SUBSTR" => part(text(0), count(1) - 1, count(2)),
        "REPLACE" => Cell::Text(Some(text(0).replace(text(1), text(2)))),
        "SPLIT_PART" => {
            let found = text(0).split(text(1)).nth(count(2) - 1);
            Cell::Text(Some(found.unwrap_or_default().to_owned()))
        }
        "POSITION" => {
            let found = text(1).find(text(0));
            number(Some(found.map_or(0, |it| length(&text(1)[..it]) + 1)))
        }
        "CONTAINS" => Cell::Boolean(Some(text(0).contains(text(1)))),
        "STARTSWITH" => Cell::Boolean(Some(text(0).starts_with(text(1)))),
        _ => Cell::Boolean(Some(text(0).ends_with(text(1)))),
    })
}
