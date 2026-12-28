//! Parses portable Apache Ossie expressions.

mod debug;
mod error;
mod explain;
mod parser;
mod token;
mod tree;

pub use error::{Code, ParseError};
pub use tree::{
    Arguments, ArithmeticOp, Between, Call, Case, CaseBranch, Cast, CastTarget, Chain, ChainStep,
    Comparison, ComparisonOp, DatetimeKind, Direction, Expr, ExprKind, Extract, Filter, Frame,
    FrameBound, FrameBoundKind, FrameUnit, Ident, InList, IsDistinctFrom, IsNull, Like, Literal,
    LiteralType, Logic, LogicOp, Not, NullPlacement, NumberText, OrderBy, PartitionBy, Position,
    QualifiedName, Sign, SortItem, TypedLiteral, Window,
};

/// Parses text that did not come from a document, so errors have no place in one.
///
/// # Errors
///
/// Returns the first problem if the text is not a portable expression.
pub fn parse_text(sql: &str) -> Result<Expr, ParseError> {
    parser::parse(sql)
}
