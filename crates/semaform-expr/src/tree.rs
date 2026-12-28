//! The syntax tree.
//!
//! Ranges are bytes of the expression text. The range of a parenthesized expression
//! leaves out its parentheses.

use std::ops::Range;
use std::sync::Arc;

/// A part of an expression. Clones share the tree below it.
///
/// `Debug` prints a short form, such as `(chain a (- b))` for `a - b`.
#[derive(Clone)]
pub struct Expr {
    // The pointer also gives the recursive types a size.
    kind: Arc<ExprKind>,
    range: Range<usize>,
}

impl Expr {
    pub(crate) fn new(kind: ExprKind, range: Range<usize>) -> Self {
        Self {
            kind: Arc::new(kind),
            range,
        }
    }

    /// Whether this is the same node of the same tree, or a clone of it. Equal text is not
    /// enough.
    pub(crate) fn is_same_node(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.kind, &other.kind)
    }

    #[must_use]
    pub fn kind(&self) -> &ExprKind {
        &self.kind
    }

    /// Where the expression is written.
    #[must_use]
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ExprKind {
    Name(QualifiedName),
    Literal(Literal),
    TypedLiteral(TypedLiteral),
    /// `CURRENT_DATE`, with or without `()`, and the like.
    CurrentDatetime(DatetimeKind),
    Sign(Sign),
    Chain(Chain),
    Not(Not),
    Logic(Logic),
    Comparison(Comparison),
    Between(Between),
    InList(InList),
    Like(Like),
    IsNull(IsNull),
    IsDistinctFrom(IsDistinctFrom),
    Case(Case),
    Cast(Cast),
    Extract(Extract),
    Position(Position),
    Call(Box<Call>),
}

/// A value and where it is written.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Ranged<T> {
    pub value: T,
    pub range: Range<usize>,
}

/// One part of a name.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Ident {
    /// The name in its written case, without quotes, and with `""` read as `"`.
    pub value: String,
    pub quoted: bool,
    pub range: Range<usize>,
}

/// A name of one or more parts, such as `orders.amount`. What it refers to is not
/// checked.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct QualifiedName {
    pub parts: Vec<Ident>,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Literal {
    /// The number as written, so that no precision is lost.
    Number(String),
    /// The text without quotes, and with `''` read as `'`.
    String(String),
    Boolean(bool),
    Null,
}

/// `DATE '2024-01-15'` and the like. The text is not checked.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct TypedLiteral {
    pub literal_type: LiteralType,
    pub type_range: Range<usize>,
    pub value: String,
    /// Where the text is, with its quotes.
    pub value_range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LiteralType {
    Date,
    Time,
    Timestamp,
    TimestampNtz,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DatetimeKind {
    Date,
    Time,
    Timestamp,
}

/// A sign before an operand.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Sign {
    pub negative: bool,
    pub op_range: Range<usize>,
    pub operand: Expr,
}

/// Operators of one precedence, applied left to right: `*`, `/` and `%`, or `+`, `-`
/// and `||`.
///
/// `a - b - c` is one chain. `a - (b - c)` is a chain whose last operand is another.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Chain {
    pub first: Expr,
    /// At least one step.
    pub rest: Vec<ChainStep>,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ChainStep {
    pub op: ArithmeticOp,
    pub op_range: Range<usize>,
    pub operand: Expr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ArithmeticOp {
    Add,
    Subtract,
    /// `||`.
    Concat,
    Multiply,
    /// True division: `5 / 2` is `2.5`.
    Divide,
    Remainder,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Not {
    pub op_range: Range<usize>,
    pub operand: Expr,
}

/// `AND` or `OR` between two or more operands.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Logic {
    pub op: LogicOp,
    pub operands: Vec<Expr>,
    /// Where each operator is, one fewer than the operands.
    pub op_ranges: Vec<Range<usize>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LogicOp {
    And,
    Or,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Comparison {
    pub op: ComparisonOp,
    pub op_range: Range<usize>,
    pub left: Expr,
    pub right: Expr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComparisonOp {
    Equal,
    /// `<>` or `!=`.
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

/// `operand [NOT] BETWEEN low AND high`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Between {
    pub negated: bool,
    /// `BETWEEN`, with any `NOT` before it.
    pub op_range: Range<usize>,
    pub operand: Expr,
    pub low: Expr,
    pub high: Expr,
}

/// `operand [NOT] IN (items)`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct InList {
    pub negated: bool,
    /// `IN`, with any `NOT` before it.
    pub op_range: Range<usize>,
    pub operand: Expr,
    /// At least one item.
    pub items: Vec<Expr>,
}

/// `operand [NOT] LIKE pattern`, or `ILIKE`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Like {
    pub negated: bool,
    /// True for `ILIKE`.
    pub ignores_case: bool,
    /// `LIKE` or `ILIKE`, with any `NOT` before it.
    pub op_range: Range<usize>,
    pub operand: Expr,
    pub pattern: Expr,
}

/// `operand IS [NOT] NULL`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct IsNull {
    pub negated: bool,
    /// From `IS` to `NULL`.
    pub op_range: Range<usize>,
    pub operand: Expr,
}

/// `left IS [NOT] DISTINCT FROM right`, a comparison that treats nulls as equal.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct IsDistinctFrom {
    pub negated: bool,
    /// From `IS` to `FROM`.
    pub op_range: Range<usize>,
    pub left: Expr,
    pub right: Expr,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Case {
    /// Present in `CASE operand WHEN value …`, absent in `CASE WHEN condition …`.
    pub operand: Option<Expr>,
    /// At least one branch, in the order written.
    pub branches: Vec<CaseBranch>,
    pub otherwise: Option<Expr>,
}

/// `WHEN condition THEN result`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct CaseBranch {
    pub condition: Expr,
    pub result: Expr,
    pub range: Range<usize>,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Cast {
    /// True for `TRY_CAST`.
    pub null_on_failure: bool,
    pub operand: Expr,
    pub target: CastTarget,
}

/// The type in a cast, such as `DECIMAL(10, 2)`. Whether it exists is not checked.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct CastTarget {
    pub name: Ident,
    /// Up to two numbers.
    pub arguments: Vec<NumberText>,
    pub range: Range<usize>,
}

/// A number as written.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct NumberText {
    pub text: String,
    pub range: Range<usize>,
}

/// `EXTRACT(field FROM operand)`. Whether the field exists is not checked.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Extract {
    pub field: Ident,
    pub operand: Expr,
}

/// `POSITION(needle IN haystack)`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Position {
    pub needle: Expr,
    pub haystack: Expr,
}

/// A function call. Whether the function exists, and what it takes, is not checked.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Call {
    pub name: Ident,
    pub arguments: Arguments,
    pub within_group: Option<OrderBy>,
    pub filter: Option<Filter>,
    pub over: Option<Window>,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Arguments {
    /// `*`, as in `COUNT(*)`, and where it is.
    Star(Range<usize>),
    /// Any number of arguments, including none.
    Ordinary(Vec<Expr>),
    /// `DISTINCT` and at least one argument.
    Distinct {
        keyword: Range<usize>,
        items: Vec<Expr>,
    },
}

/// `FILTER (WHERE predicate)`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Filter {
    pub predicate: Expr,
    pub range: Range<usize>,
}

/// `OVER (…)`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Window {
    pub partition_by: Option<PartitionBy>,
    pub order_by: Option<OrderBy>,
    pub frame: Option<Frame>,
    pub range: Range<usize>,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct PartitionBy {
    pub items: Vec<Expr>,
    pub range: Range<usize>,
}

/// `ORDER BY …` in a window, or `WITHIN GROUP (ORDER BY …)`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct OrderBy {
    pub items: Vec<SortItem>,
    pub range: Range<usize>,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct SortItem {
    pub expr: Expr,
    /// `None` if not written.
    pub direction: Option<Ranged<Direction>>,
    /// `None` if not written. The range is that of both words.
    pub nulls: Option<Ranged<NullPlacement>>,
    pub range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Ascending,
    Descending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NullPlacement {
    First,
    Last,
}

/// Which rows around the current one a window covers.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Frame {
    pub unit: FrameUnit,
    pub start: FrameBound,
    /// `None` if written without `BETWEEN`.
    pub end: Option<FrameBound>,
    pub range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FrameUnit {
    Rows,
    Range,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct FrameBound {
    pub kind: FrameBoundKind,
    pub range: Range<usize>,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum FrameBoundKind {
    UnboundedPreceding,
    UnboundedFollowing,
    CurrentRow,
    Preceding(Expr),
    Following(Expr),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn expressions_are_small() {
        assert_eq!(size_of::<Expr>(), 24);
        assert!(size_of::<ExprKind>() <= 256, "{}", size_of::<ExprKind>());
    }
}
