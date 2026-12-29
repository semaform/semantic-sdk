//! The functions of the portable language, and what each takes and gives.

use super::types::ValueType;
use crate::tree::Ident;

macro_rules! functions {
    ($($(#[$doc:meta])* $name:ident,)*) => {
        /// A function of the portable language. Names for the same function, such as `CEIL`
        /// and `CEILING`, share one.
        ///
        /// There may be more later. Refuse one that you do not know.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum Function {
            $($(#[$doc])* $name,)*
        }
    };
}

functions! {
    Sum, Count, Avg, Min, Max,
    /// Of a sample: `STDDEV` and `STDDEV_SAMP`.
    Stddev,
    StddevPop,
    /// Of a sample: `VARIANCE` and `VAR_SAMP`.
    Variance,
    VarPop, Median, PercentileCont, PercentileDisc, ApproxCountDistinct, ApproxPercentile,
    /// Evaluates a metric of a dataset, or a measure of a source.
    Agg,
    RowNumber, Rank, DenseRank, Ntile, PercentRank, CumeDist, Lag, Lead, FirstValue,
    LastValue, NthValue,
    Year, Quarter, Month, Day, DayOfYear, Hour, Minute, Second,
    /// `DATE_PART`, and also `EXTRACT`.
    DatePart,
    DateTrunc, DateAdd, DateDiff, ToDate, ToTimestamp, ToChar,
    Concat, Length, Lower, Upper, Trim, Ltrim, Rtrim, Left, Right, Substring, Replace,
    SplitPart,
    /// `POSITION`, in both forms, and `CHARINDEX`.
    Position,
    Contains, StartsWith, EndsWith, RegexpLike, RegexpExtract, RegexpReplace, RegexpCount,
    Abs, Round, Floor,
    /// `CEIL` and `CEILING`.
    Ceil,
    /// `TRUNC` and `TRUNCATE`.
    Trunc,
    Mod, Sign, Power, Sqrt, Exp, Ln, Log, Log10, Sin, Cos, Tan, Asin, Acos, Atan, Atan2,
    Radians, Degrees, Pi, Greatest, Least,
    /// `IF` and `IFF`.
    If,
    Nullif,
    /// `COALESCE`, `IFNULL` and `NVL`.
    Coalesce,
    Nvl2, ZeroIfNull, NullIfZero,
}

/// How far the specification expects warehouses to support a function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Level {
    Required,
    /// A warehouse may lack it.
    Recommended,
    /// A warehouse may lack it, or read its arguments in another way.
    Experimental,
}

impl Function {
    /// Finds a function by its name, in any case. `None` for `METRIC`, which cannot be
    /// called.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        signature(name).map(|it| it.function)
    }

    /// The name of every function, in upper case. A function can have several.
    pub fn names() -> impl Iterator<Item = &'static str> {
        TABLE.iter().map(|it| it.name)
    }

    /// The function that a call names. `None` if the name is quoted, since the language has
    /// no quoted functions.
    #[must_use]
    pub fn of(name: &Ident) -> Option<Self> {
        signature_of(name).map(|it| it.function)
    }

    /// The level for a call with this many arguments.
    #[must_use]
    pub fn level(self, arguments: usize) -> Level {
        match self {
            Self::ToChar => Level::Experimental,
            Self::ToDate | Self::ToTimestamp if arguments > 1 => Level::Experimental,
            Self::ApproxCountDistinct
            | Self::ApproxPercentile
            | Self::RegexpExtract
            | Self::RegexpReplace
            | Self::RegexpCount
            | Self::Sin
            | Self::Cos
            | Self::Tan
            | Self::Asin
            | Self::Acos
            | Self::Atan
            | Self::Atan2
            | Self::Radians
            | Self::Degrees
            | Self::Pi => Level::Recommended,
            _ => Level::Required,
        }
    }
}

/// What a value has to be, beyond a number.
///
/// There may be more later. Treat one that you do not know as unsupported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValueRule {
    /// A whole number, such as `-1` or `2.0`.
    Whole,
    /// A whole number that is not negative.
    WholeFromZero,
    /// A whole number over zero.
    WholeOverZero,
    /// A number that is not negative.
    FromZero,
    /// A number from 0 to 1.
    Fraction,
}

impl ValueRule {
    /// What keeps the rule, in a message.
    pub(crate) fn a(self) -> &'static str {
        match self {
            Self::Whole => "a whole number",
            Self::WholeFromZero => "a whole number that is not negative",
            Self::WholeOverZero => "a whole number over zero",
            Self::FromZero => "a number that is not negative",
            Self::Fraction => "a number from 0 to 1",
        }
    }

    /// Whether a number literal keeps the rule, or it with a minus. Exact for any number.
    pub(crate) fn holds(self, number: &str, negative: bool) -> bool {
        let Some(size) = Size::of(number) else {
            // Zero, with or without a minus.
            return self != Self::WholeOverZero;
        };
        match self {
            Self::Whole => size.is_whole,
            Self::WholeFromZero | Self::WholeOverZero => size.is_whole && !negative,
            Self::FromZero => !negative,
            Self::Fraction => size.is_at_most_one && !negative,
        }
    }
}

/// Whether a number literal is zero.
pub(crate) fn is_zero_number(number: &str) -> bool {
    Size::of(number).is_none()
}

struct Size {
    is_whole: bool,
    is_at_most_one: bool,
}

impl Size {
    /// `None` for zero. Looks only at the digits, because no number type holds them all.
    fn of(number: &str) -> Option<Self> {
        let (mantissa, exponent) = number.split_once(['e', 'E']).unwrap_or((number, "0"));
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let digits = whole.len() + fraction.len();
        let mut nonzero = whole
            .bytes()
            .chain(fraction.bytes())
            .enumerate()
            .filter(|(_, digit)| *digit != b'0');
        let (first, first_digit) = nonzero.next()?;
        let last = nonzero.last().map_or(first, |(last, _)| last);
        // An exponent that does not fit is so far from the length of any text that only
        // its sign matters.
        let exponent = exponent.parse().unwrap_or(match exponent.starts_with('-') {
            true => i64::MIN / 4,
            false => i64::MAX / 4,
        });
        let exponent = exponent.clamp(i64::MIN / 4, i64::MAX / 4);
        let signed = |length: usize| i64::try_from(length).unwrap_or(i64::MAX / 4);
        // The power of ten of the last digit that is not zero, and of the first.
        let units = exponent - signed(fraction.len());
        let lowest = units + signed(digits - 1 - last);
        let highest = units + signed(digits - 1 - first);
        Some(Self {
            is_whole: lowest >= 0,
            is_at_most_one: highest < 0 || (highest == 0 && lowest == 0 && first_digit == b'1'),
        })
    }
}

/// What a parameter takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Need {
    Any,
    Number,
    String,
    Boolean,
    /// A date or timestamp.
    Date,
    /// Also a time.
    DateOrTime,
    /// A date or timestamp, and also a time if the part before it is an hour or smaller.
    DateForPart,
    /// A string, or something that a warehouse converts to one.
    Text,
    /// A unit without quotes.
    Unit,
    /// The name of a date part, as a string literal.
    Part(PartsOf),
    /// In one family with all others marked so.
    Same,
    /// Can be compared with the other marked so.
    Comparable,
    /// The name of a metric or measure.
    Reference,
}

/// Which date parts are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PartsOf {
    /// `EXTRACT` and `DATE_PART`.
    Extract,
    DateTrunc,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Parameter {
    pub(crate) need: Need,
    pub(crate) rule: Option<ValueRule>,
    /// Whether it must not read a row, and must not be null.
    pub(crate) is_constant: bool,
}

/// The type of a result. Parameters are counted from 0.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Gives {
    Type(ValueType),
    Parameter(usize),
    /// That of a parameter, but `Temporal` for a date, since the result may have a time.
    MovedDate(usize),
    /// That of the item in `WITHIN GROUP`.
    SortItem,
    /// The smallest type that holds all parameters that need the `Same`.
    Same,
    /// The smallest type that holds the first parameter and `Integer`.
    ParameterAndInteger,
    /// As for `%`.
    Remainder,
    /// That of what `AGG` names.
    Reference,
}

/// Whether the result can be null.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Nulls {
    Never,
    /// Only if an input is.
    Inputs,
    /// If an input is, and in some warehouses for other inputs.
    Maybe,
    /// Whatever the inputs are.
    Always,
    /// Not if no input is, and otherwise it is up to the warehouse.
    Concat,
    /// Only if a parameter that needs the `Same` is.
    Choice,
    /// Only if all are.
    First,
    /// Unless there is a default, and neither it nor the value is.
    Offset,
    /// As for `%`.
    Remainder,
}

/// What an aggregate gives without any rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OverNoRows {
    Null,
    Zero,
    /// It is up to the warehouse.
    Unknown,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Kind {
    /// Takes no clauses.
    Scalar,
    /// Needs `OVER` and takes no other clause.
    Window {
        /// Whether the window has to have an `ORDER BY`.
        needs_order: bool,
        takes_frame: bool,
    },
    /// Takes `FILTER`, and with `OVER` it is a window function.
    Aggregate(Aggregate),
    /// `AGG`. Resolving names has checked its form.
    Agg,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Aggregate {
    pub(crate) takes_distinct: bool,
    pub(crate) takes_star: bool,
    /// What the one item in `WITHIN GROUP` has to be, if the function needs that clause.
    pub(crate) within_group: Option<Need>,
    pub(crate) over_no_rows: OverNoRows,
}

/// One row of the table: a name, and all rules for its calls.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Signature {
    pub(crate) name: &'static str,
    pub(crate) function: Function,
    pub(crate) parameters: &'static [Parameter],
    /// How many arguments are needed.
    pub(crate) least: usize,
    /// Whether there may be more arguments, each like the last parameter.
    pub(crate) repeats_last: bool,
    pub(crate) result: Gives,
    /// Whether the result is null if any argument is.
    pub(crate) null_for_null: bool,
    pub(crate) nulls: Nulls,
    pub(crate) kind: Kind,
}

/// The rules for a name, in any case.
pub(crate) fn signature(name: &str) -> Option<&'static Signature> {
    TABLE.iter().find(|it| it.name.eq_ignore_ascii_case(name))
}

/// The rules for the function that a call names.
pub(crate) fn signature_of(name: &Ident) -> Option<&'static Signature> {
    signature(&name.value).filter(|_| !name.quoted)
}

const fn needs(need: Need) -> Parameter {
    Parameter {
        need,
        rule: None,
        is_constant: false,
    }
}

const fn number(rule: ValueRule) -> Parameter {
    Parameter {
        need: Need::Number,
        rule: Some(rule),
        is_constant: false,
    }
}

const fn constant(rule: ValueRule) -> Parameter {
    Parameter {
        need: Need::Number,
        rule: Some(rule),
        is_constant: true,
    }
}

impl Signature {
    /// A scalar function that gives null only for null.
    const fn new(
        name: &'static str,
        function: Function,
        parameters: &'static [Parameter],
        result: Gives,
    ) -> Self {
        Self {
            name,
            function,
            parameters,
            least: parameters.len(),
            repeats_last: false,
            result,
            null_for_null: true,
            nulls: Nulls::Inputs,
            kind: Kind::Scalar,
        }
    }

    const fn aggregate(
        name: &'static str,
        function: Function,
        parameters: &'static [Parameter],
        result: Gives,
    ) -> Self {
        Self {
            null_for_null: false,
            nulls: Nulls::Always,
            kind: Kind::Aggregate(Aggregate {
                takes_distinct: false,
                takes_star: false,
                within_group: None,
                over_no_rows: OverNoRows::Null,
            }),
            ..Self::new(name, function, parameters, result)
        }
    }

    const fn window(
        name: &'static str,
        function: Function,
        parameters: &'static [Parameter],
        result: Gives,
        nulls: Nulls,
    ) -> Self {
        Self {
            null_for_null: false,
            nulls,
            kind: Kind::Window {
                needs_order: false,
                takes_frame: false,
            },
            ..Self::new(name, function, parameters, result)
        }
    }

    /// A window function that depends on the order of the rows.
    const fn ordered(self) -> Self {
        Self {
            kind: Kind::Window {
                needs_order: true,
                takes_frame: false,
            },
            ..self
        }
    }

    /// A window function that reads the rows of a frame.
    const fn framed(self) -> Self {
        Self {
            kind: Kind::Window {
                needs_order: false,
                takes_frame: true,
            },
            ..self
        }
    }

    /// One that can give a value for null.
    const fn own_nulls(self, nulls: Nulls) -> Self {
        Self {
            null_for_null: false,
            nulls,
            ..self
        }
    }

    /// One that gives null for null, and perhaps for more.
    const fn nulls(self, nulls: Nulls) -> Self {
        Self { nulls, ..self }
    }

    const fn least(self, least: usize) -> Self {
        Self { least, ..self }
    }

    const fn repeats_last(self) -> Self {
        Self {
            repeats_last: true,
            ..self
        }
    }

    const fn distinct(self, takes_star: bool, over_no_rows: OverNoRows) -> Self {
        Self {
            kind: Kind::Aggregate(Aggregate {
                takes_distinct: true,
                takes_star,
                within_group: None,
                over_no_rows,
            }),
            ..self
        }
    }

    const fn within_group(self, item: Need) -> Self {
        Self {
            kind: Kind::Aggregate(Aggregate {
                takes_distinct: false,
                takes_star: false,
                within_group: Some(item),
                over_no_rows: OverNoRows::Null,
            }),
            ..self
        }
    }

    const fn unknown_over_no_rows(self) -> Self {
        Self {
            kind: Kind::Aggregate(Aggregate {
                takes_distinct: false,
                takes_star: false,
                within_group: None,
                over_no_rows: OverNoRows::Unknown,
            }),
            ..self
        }
    }
}

const ANY: Parameter = needs(Need::Any);
const N: Parameter = needs(Need::Number);
const S: Parameter = needs(Need::String);
const D: Parameter = needs(Need::Date);
const DT: Parameter = needs(Need::DateOrTime);
const SAME: Parameter = needs(Need::Same);
const TEXT: Parameter = needs(Need::Text);
const UNIT: Parameter = needs(Need::Unit);
const WHOLE: Parameter = number(ValueRule::Whole);
const LENGTH: Parameter = number(ValueRule::WholeFromZero);
const FRACTION: Parameter = constant(ValueRule::Fraction);
const OFFSET: Parameter = constant(ValueRule::WholeFromZero);
const COUNT: Parameter = constant(ValueRule::WholeOverZero);

const NUMERIC: Gives = Gives::Type(ValueType::Numeric);
const INTEGER: Gives = Gives::Type(ValueType::Integer);
const STRING: Gives = Gives::Type(ValueType::String);
const BOOLEAN: Gives = Gives::Type(ValueType::Boolean);

use Function as F;
use Signature as Sig;

/// Every name that can be called.
#[rustfmt::skip]
pub(crate) const TABLE: &[Signature] = &[
    Sig::aggregate("SUM", F::Sum, &[N], NUMERIC).distinct(false, OverNoRows::Null),
    Sig::aggregate("COUNT", F::Count, &[ANY], INTEGER).distinct(true, OverNoRows::Zero).own_nulls(Nulls::Never),
    Sig::aggregate("AVG", F::Avg, &[N], NUMERIC),
    Sig::aggregate("MIN", F::Min, &[ANY], Gives::Parameter(0)),
    Sig::aggregate("MAX", F::Max, &[ANY], Gives::Parameter(0)),
    Sig::aggregate("STDDEV", F::Stddev, &[N], NUMERIC),
    Sig::aggregate("STDDEV_SAMP", F::Stddev, &[N], NUMERIC),
    Sig::aggregate("STDDEV_POP", F::StddevPop, &[N], NUMERIC),
    Sig::aggregate("VARIANCE", F::Variance, &[N], NUMERIC),
    Sig::aggregate("VAR_SAMP", F::Variance, &[N], NUMERIC),
    Sig::aggregate("VAR_POP", F::VarPop, &[N], NUMERIC),
    Sig::aggregate("MEDIAN", F::Median, &[N], NUMERIC),
    Sig::aggregate("PERCENTILE_CONT", F::PercentileCont, &[FRACTION], NUMERIC).within_group(Need::Number),
    Sig::aggregate("PERCENTILE_DISC", F::PercentileDisc, &[FRACTION], Gives::SortItem).within_group(Need::Any),
    Sig::aggregate("APPROX_COUNT_DISTINCT", F::ApproxCountDistinct, &[ANY], NUMERIC).unknown_over_no_rows(),
    Sig::aggregate("APPROX_PERCENTILE", F::ApproxPercentile, &[N, FRACTION], NUMERIC).unknown_over_no_rows(),
    Sig::window("ROW_NUMBER", F::RowNumber, &[], INTEGER, Nulls::Never),
    Sig::window("RANK", F::Rank, &[], INTEGER, Nulls::Never).ordered(),
    Sig::window("DENSE_RANK", F::DenseRank, &[], INTEGER, Nulls::Never).ordered(),
    Sig::window("NTILE", F::Ntile, &[COUNT], INTEGER, Nulls::Never).ordered(),
    Sig::window("PERCENT_RANK", F::PercentRank, &[], NUMERIC, Nulls::Never).ordered(),
    Sig::window("CUME_DIST", F::CumeDist, &[], NUMERIC, Nulls::Never).ordered(),
    Sig::window("LAG", F::Lag, &[SAME, OFFSET, SAME], Gives::Same, Nulls::Offset).least(1).ordered(),
    Sig::window("LEAD", F::Lead, &[SAME, OFFSET, SAME], Gives::Same, Nulls::Offset).least(1).ordered(),
    Sig::window("FIRST_VALUE", F::FirstValue, &[ANY], Gives::Parameter(0), Nulls::Always).framed(),
    Sig::window("LAST_VALUE", F::LastValue, &[ANY], Gives::Parameter(0), Nulls::Always).framed(),
    Sig::window("NTH_VALUE", F::NthValue, &[ANY, COUNT], Gives::Parameter(0), Nulls::Always).framed(),
    Sig::new("YEAR", F::Year, &[D], INTEGER),
    Sig::new("QUARTER", F::Quarter, &[D], INTEGER),
    Sig::new("MONTH", F::Month, &[D], INTEGER),
    Sig::new("DAY", F::Day, &[D], INTEGER),
    Sig::new("DAYOFYEAR", F::DayOfYear, &[D], INTEGER),
    Sig::new("HOUR", F::Hour, &[DT], INTEGER),
    Sig::new("MINUTE", F::Minute, &[DT], INTEGER),
    Sig::new("SECOND", F::Second, &[DT], INTEGER),
    Sig::new("DATE_PART", F::DatePart, &[needs(Need::Part(PartsOf::Extract)), needs(Need::DateForPart)], INTEGER),
    Sig::new("DATE_TRUNC", F::DateTrunc, &[needs(Need::Part(PartsOf::DateTrunc)), D], Gives::MovedDate(1)),
    Sig::new("DATEADD", F::DateAdd, &[UNIT, WHOLE, D], Gives::MovedDate(2)),
    Sig::new("DATEDIFF", F::DateDiff, &[UNIT, D, D], INTEGER),
    Sig::new("TO_DATE", F::ToDate, &[S, S], Gives::Type(ValueType::Date)).least(1).nulls(Nulls::Maybe),
    Sig::new("TO_TIMESTAMP", F::ToTimestamp, &[S, S], Gives::Type(ValueType::Timestamp)).least(1).nulls(Nulls::Maybe),
    Sig::new("TO_CHAR", F::ToChar, &[DT, S], STRING),
    Sig::new("CONCAT", F::Concat, &[TEXT, TEXT], STRING).repeats_last().own_nulls(Nulls::Concat),
    Sig::new("LENGTH", F::Length, &[S], INTEGER),
    Sig::new("LOWER", F::Lower, &[S], STRING),
    Sig::new("UPPER", F::Upper, &[S], STRING),
    Sig::new("TRIM", F::Trim, &[S], STRING),
    Sig::new("LTRIM", F::Ltrim, &[S], STRING),
    Sig::new("RTRIM", F::Rtrim, &[S], STRING),
    Sig::new("LEFT", F::Left, &[S, LENGTH], STRING),
    Sig::new("RIGHT", F::Right, &[S, LENGTH], STRING),
    Sig::new("SUBSTRING", F::Substring, &[S, WHOLE, LENGTH], STRING),
    Sig::new("REPLACE", F::Replace, &[S, S, S], STRING),
    Sig::new("SPLIT_PART", F::SplitPart, &[S, S, WHOLE], STRING),
    Sig::new("POSITION", F::Position, &[S, S], INTEGER),
    Sig::new("CHARINDEX", F::Position, &[S, S], INTEGER),
    Sig::new("CONTAINS", F::Contains, &[S, S], BOOLEAN),
    Sig::new("STARTSWITH", F::StartsWith, &[S, S], BOOLEAN),
    Sig::new("ENDSWITH", F::EndsWith, &[S, S], BOOLEAN),
    Sig::new("REGEXP_LIKE", F::RegexpLike, &[S, S], BOOLEAN),
    Sig::new("REGEXP_EXTRACT", F::RegexpExtract, &[S, S], STRING).nulls(Nulls::Always),
    Sig::new("REGEXP_REPLACE", F::RegexpReplace, &[S, S, S], STRING),
    Sig::new("REGEXP_COUNT", F::RegexpCount, &[S, S], INTEGER),
    Sig::new("ABS", F::Abs, &[N], Gives::Parameter(0)),
    Sig::new("ROUND", F::Round, &[N, WHOLE], NUMERIC),
    Sig::new("FLOOR", F::Floor, &[N], NUMERIC),
    Sig::new("CEIL", F::Ceil, &[N], NUMERIC),
    Sig::new("CEILING", F::Ceil, &[N], NUMERIC),
    Sig::new("TRUNC", F::Trunc, &[N, WHOLE], NUMERIC),
    Sig::new("TRUNCATE", F::Trunc, &[N, WHOLE], NUMERIC),
    Sig::new("MOD", F::Mod, &[N, N], Gives::Remainder).nulls(Nulls::Remainder),
    Sig::new("SIGN", F::Sign, &[N], NUMERIC),
    Sig::new("POWER", F::Power, &[N, N], NUMERIC).nulls(Nulls::Maybe),
    Sig::new("SQRT", F::Sqrt, &[N], NUMERIC).nulls(Nulls::Maybe),
    Sig::new("EXP", F::Exp, &[N], NUMERIC),
    Sig::new("LN", F::Ln, &[N], NUMERIC).nulls(Nulls::Maybe),
    Sig::new("LOG", F::Log, &[N, N], NUMERIC).nulls(Nulls::Maybe),
    Sig::new("LOG10", F::Log10, &[N], NUMERIC).nulls(Nulls::Maybe),
    Sig::new("SIN", F::Sin, &[N], NUMERIC),
    Sig::new("COS", F::Cos, &[N], NUMERIC),
    Sig::new("TAN", F::Tan, &[N], NUMERIC),
    Sig::new("ASIN", F::Asin, &[N], NUMERIC).nulls(Nulls::Maybe),
    Sig::new("ACOS", F::Acos, &[N], NUMERIC).nulls(Nulls::Maybe),
    Sig::new("ATAN", F::Atan, &[N], NUMERIC),
    Sig::new("ATAN2", F::Atan2, &[N, N], NUMERIC),
    Sig::new("RADIANS", F::Radians, &[N], NUMERIC),
    Sig::new("DEGREES", F::Degrees, &[N], NUMERIC),
    Sig::new("PI", F::Pi, &[], NUMERIC).own_nulls(Nulls::Never),
    Sig::new("GREATEST", F::Greatest, &[SAME, SAME], Gives::Same).repeats_last(),
    Sig::new("LEAST", F::Least, &[SAME, SAME], Gives::Same).repeats_last(),
    Sig::new("IF", F::If, &[needs(Need::Boolean), SAME, SAME], Gives::Same).own_nulls(Nulls::Choice),
    Sig::new("IFF", F::If, &[needs(Need::Boolean), SAME, SAME], Gives::Same).own_nulls(Nulls::Choice),
    Sig::new("NULLIF", F::Nullif, &[needs(Need::Comparable), needs(Need::Comparable)], Gives::Parameter(0)).own_nulls(Nulls::Always),
    Sig::new("COALESCE", F::Coalesce, &[SAME, SAME], Gives::Same).repeats_last().own_nulls(Nulls::First),
    Sig::new("IFNULL", F::Coalesce, &[SAME, SAME], Gives::Same).own_nulls(Nulls::First),
    Sig::new("NVL", F::Coalesce, &[SAME, SAME], Gives::Same).own_nulls(Nulls::First),
    Sig::new("NVL2", F::Nvl2, &[ANY, SAME, SAME], Gives::Same).own_nulls(Nulls::Choice),
    Sig::new("ZEROIFNULL", F::ZeroIfNull, &[N], Gives::ParameterAndInteger).own_nulls(Nulls::Never),
    Sig::new("NULLIFZERO", F::NullIfZero, &[N], Gives::Parameter(0)).nulls(Nulls::Always),
    Sig {
        kind: Kind::Agg,
        ..Sig::new("AGG", F::Agg, &[needs(Need::Reference)], Gives::Reference).own_nulls(Nulls::Maybe)
    },
];

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    /// The rows of the fixture, which was written from the specification.
    fn rows() -> Vec<Vec<&'static str>> {
        let lines = include_str!("../../tests/signatures.tsv").lines();
        let rows = lines.filter(|line| !line.starts_with('#'));
        let rows: Vec<Vec<_>> = rows.map(|line| line.split('\t').collect()).collect();
        assert!(rows.iter().all(|row| row.len() == 9));
        rows
    }

    #[test]
    fn every_function_of_the_specification_is_known() {
        let in_fixture: BTreeSet<_> = rows().iter().map(|row| row[0]).collect();
        let mut listed: BTreeSet<_> = include_str!("../../tests/fixtures/functions.txt")
            .lines()
            .collect();
        // The specification has these two in its text and not in a table.
        assert!(listed.insert("DATE_PART"));
        assert_eq!(in_fixture, listed);
        assert!(listed.insert("AGG"));
        let known: BTreeSet<_> = TABLE.iter().map(|row| row.name).collect();
        assert_eq!(known, listed);
        assert_eq!(known.len(), TABLE.len());
        assert!(Function::names().eq(TABLE.iter().map(|row| row.name)));
        for name in known {
            assert!(Function::named(name).is_some(), "{name}");
            assert_eq!(Function::named(&name.to_lowercase()), Function::named(name));
        }
        assert_eq!(Function::named("METRIC"), None);
        assert_eq!(Function::named("SUMM"), None);
        assert_eq!(Function::named(""), None);
    }

    #[test]
    fn signatures_match_the_specification() {
        for row in rows() {
            let [
                name,
                parameters,
                result,
                null_for_null,
                nulls,
                empty,
                clauses,
                level,
                _,
            ] = row[..]
            else {
                panic!("{row:?}");
            };
            let signature = signature(name).expect(name);
            let function = Function::named(name).expect(name);
            // Where the number of arguments changes the level, a row has just that number.
            let count = parameters
                .split([',', ';'])
                .filter(|it| !it.is_empty())
                .count();
            let level_found = format!("{:?}", function.level(count)).to_lowercase();
            assert_eq!(level_found, level, "{name}");
            let parameters: Vec<_> = parameters.split("; ").collect();
            let shown = show_parameters(signature);
            if matches!(name, "TO_DATE" | "TO_TIMESTAMP") {
                // The number of arguments changes the level, so each has its own row.
                assert_eq!(shown, "string, string?", "{name}");
                assert!(shown.replace('?', "").starts_with(parameters[0]), "{name}");
            } else {
                assert_eq!(shown, parameters[0], "{name}");
            }
            let sort_item = match signature.kind {
                Kind::Aggregate(it) => it.within_group.map(show_need),
                _ => None,
            };
            assert_eq!(
                sort_item,
                parameters.get(1).map(|it| (*it).to_owned()),
                "{name}"
            );
            assert_eq!(show_result(signature.result), result, "{name}");
            let propagates = if signature.null_for_null { "yes" } else { "no" };
            assert_eq!(propagates, null_for_null, "{name}");
            assert_eq!(show_nulls(signature.nulls), nulls, "{name}");
            let (found_empty, found_clauses) = show_kind(signature.kind);
            assert_eq!(found_empty, empty, "{name}");
            assert_eq!(found_clauses, clauses, "{name}");
        }
    }

    fn show_need(need: Need) -> String {
        match need {
            Need::Any => "any",
            Need::Number => "number",
            Need::String => "string",
            Need::Boolean => "boolean",
            Need::Date => "date",
            Need::DateOrTime => "datetime",
            Need::DateForPart => "date/part",
            Need::Text => "text",
            Need::Unit => "unit",
            Need::Part(PartsOf::Extract) => "part/EXTRACT",
            Need::Part(PartsOf::DateTrunc) => "part/DATE_TRUNC",
            Need::Same => "same",
            Need::Comparable => "like",
            Need::Reference => "reference",
        }
        .to_owned()
    }

    fn show_parameters(signature: &Signature) -> String {
        let all = signature.parameters.iter().enumerate();
        let shown = all.map(|(index, it)| {
            let mut text = show_need(it.need);
            if let Some(rule) = it.rule {
                text.push(if it.is_constant { '!' } else { ':' });
                text += match rule {
                    ValueRule::Whole => "whole",
                    ValueRule::WholeFromZero => "whole>=0",
                    ValueRule::WholeOverZero => "whole>0",
                    ValueRule::FromZero => ">=0",
                    ValueRule::Fraction => "fraction",
                };
            }
            if index >= signature.least {
                text.push('?');
            }
            text
        });
        let mut shown: Vec<_> = shown.collect();
        if signature.repeats_last {
            let last = shown.last().expect("one repeats").clone();
            shown.push(last + "...");
        }
        shown.join(", ")
    }

    fn show_result(result: Gives) -> String {
        match result {
            Gives::Type(it) => format!("{it:?}"),
            Gives::Parameter(index) => format!("#{}", index + 1),
            Gives::MovedDate(index) => format!("moved#{}", index + 1),
            Gives::SortItem => "sort".to_owned(),
            Gives::Same => "hold".to_owned(),
            Gives::ParameterAndInteger => "hold+Integer".to_owned(),
            Gives::Remainder => "remainder".to_owned(),
            Gives::Reference => "reference".to_owned(),
        }
    }

    fn show_nulls(nulls: Nulls) -> &'static str {
        match nulls {
            Nulls::Never => "never",
            Nulls::Inputs => "inputs",
            Nulls::Maybe => "maybe",
            Nulls::Always => "always",
            Nulls::Concat => "concat",
            Nulls::Choice => "choice",
            Nulls::First => "first",
            Nulls::Offset => "offset",
            Nulls::Remainder => "remainder",
        }
    }

    fn show_kind(kind: Kind) -> (&'static str, String) {
        let it = match kind {
            Kind::Scalar => return ("-", String::new()),
            Kind::Window {
                needs_order,
                takes_frame,
            } => {
                let order = if needs_order { " needs-order" } else { "" };
                let frame = if takes_frame { " frame" } else { "" };
                return ("-", format!("needs-over{order}{frame}"));
            }
            Kind::Agg => return ("-", "agg".to_owned()),
            Kind::Aggregate(it) => it,
        };
        let empty = match it.over_no_rows {
            OverNoRows::Null => "null",
            OverNoRows::Zero => "zero",
            OverNoRows::Unknown => "unknown",
        };
        let clauses = [
            ("distinct", it.takes_distinct),
            ("star", it.takes_star),
            ("within", it.within_group.is_some()),
            ("filter", true),
            ("over", true),
        ];
        let clauses = clauses.iter().filter(|it| it.1).map(|it| it.0);
        (empty, clauses.collect::<Vec<_>>().join(" "))
    }

    #[test]
    fn names_lead_to_their_function() {
        let aliases = [
            ("CEILING", "CEIL"),
            ("CHARINDEX", "POSITION"),
            ("IFF", "IF"),
            ("IFNULL", "COALESCE"),
            ("NVL", "COALESCE"),
            ("STDDEV_SAMP", "STDDEV"),
            ("TRUNCATE", "TRUNC"),
            ("VAR_SAMP", "VARIANCE"),
        ];
        for row in TABLE {
            let alias = aliases.iter().find(|it| it.0 == row.name);
            let expected = alias.map_or(row.name, |it| it.1).replace('_', "");
            let found = format!("{:?}", Function::named(row.name).expect(row.name));
            assert_eq!(found.to_uppercase(), expected);
        }
    }

    #[test]
    fn aliases_share_a_function() {
        let mut names: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for row in TABLE {
            let function = format!("{:?}", row.function);
            names.entry(function).or_default().push(row.name);
        }
        let mut shared: Vec<_> = names.into_values().filter(|it| it.len() > 1).collect();
        for names in &mut shared {
            names.sort_unstable();
        }
        shared.sort_unstable();
        let expected: [&[&str]; 7] = [
            &["CEIL", "CEILING"],
            &["CHARINDEX", "POSITION"],
            &["COALESCE", "IFNULL", "NVL"],
            &["IF", "IFF"],
            &["STDDEV", "STDDEV_SAMP"],
            &["TRUNC", "TRUNCATE"],
            &["VARIANCE", "VAR_SAMP"],
        ];
        assert_eq!(shared, expected);
    }

    #[test]
    fn value_rules_are_exact() {
        // Whether it is whole, from zero, over zero, and from zero to one.
        let digits = "123456789012345678901234567890";
        let cases = [
            ("0", [true, true, false, true]),
            ("0.0", [true, true, false, true]),
            (".0e5", [true, true, false, true]),
            ("0e99999999999999999999999", [true, true, false, true]),
            ("1", [true, true, true, true]),
            ("1.0", [true, true, true, true]),
            ("1.", [true, true, true, true]),
            ("01", [true, true, true, true]),
            ("1e0", [true, true, true, true]),
            ("10e-1", [true, true, true, true]),
            ("0.1E+1", [true, true, true, true]),
            ("0.5", [false, true, true, true]),
            (".5", [false, true, true, true]),
            ("1e-1", [false, true, true, true]),
            ("1.5", [false, true, true, false]),
            (
                "1.0000000000000000000000000000001",
                [false, true, true, false],
            ),
            (
                "0.9999999999999999999999999999999",
                [false, true, true, true],
            ),
            ("15e-1", [false, true, true, false]),
            ("1.5e1", [true, true, true, false]),
            ("2", [true, true, true, false]),
            (digits, [true, true, true, false]),
            ("1e999999999", [true, true, true, false]),
            ("1e-999999999", [false, true, true, true]),
            ("1e99999999999999999999999", [true, true, true, false]),
            ("1e-99999999999999999999999", [false, true, true, true]),
        ];
        for (text, [whole, from_zero, over_zero, fraction]) in cases {
            for negative in [false, true] {
                let is_zero = !over_zero;
                let holds = |rule: ValueRule| rule.holds(text, negative);
                let place = format!("{text} {negative}");
                let sign_fits = !negative || is_zero;
                assert_eq!(holds(ValueRule::Whole), whole, "{place}");
                assert_eq!(
                    holds(ValueRule::WholeFromZero),
                    whole && sign_fits,
                    "{place}"
                );
                assert_eq!(
                    holds(ValueRule::WholeOverZero),
                    whole && over_zero && !negative
                );
                assert_eq!(
                    holds(ValueRule::FromZero),
                    from_zero && sign_fits,
                    "{place}"
                );
                assert_eq!(holds(ValueRule::Fraction), fraction && sign_fits, "{place}");
                assert_eq!(is_zero_number(text), is_zero, "{place}");
            }
        }
    }

    #[test]
    fn quoted_names_are_not_functions() {
        for name in ["SUM", "sum", "ROUND"] {
            let ident = |quoted| Ident {
                value: name.to_owned(),
                quoted,
                range: 0..0,
            };
            assert!(Function::of(&ident(false)).is_some());
            assert_eq!(Function::of(&ident(true)), None);
        }
    }
}
