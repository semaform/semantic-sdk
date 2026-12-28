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

use semaform_model::{Expression, SourceText};

/// What an expression has for every warehouse.
#[derive(Clone, Debug)]
pub enum Portable {
    /// The parsed portable SQL.
    Sql(Expr),
    /// There is only text for single dialects. It is not portable, whatever its dialect
    /// is called, and has not been parsed.
    DialectOnly,
}

/// Parses the portable SQL of an expression from a document.
///
/// # Errors
///
/// Returns the first problem, with its place in the document, if the SQL is not a
/// portable expression.
pub fn parse(expression: &Expression) -> Result<Portable, ParseError> {
    let Some(source) = expression.sql() else {
        return Ok(Portable::DialectOnly);
    };
    match parse_text(source.as_str()) {
        Ok(expr) => Ok(Portable::Sql(expr)),
        Err(error) => Err(place(error, source)),
    }
}

fn place(error: ParseError, source: &SourceText) -> ParseError {
    // Without an exact map, `source_span` gives the start of the text for an empty range.
    let exact = Some(source).filter(|source| source.has_exact_source_map());
    let exact = exact.and_then(|source| source.source_span(error.range.clone()));
    ParseError {
        span: Some(exact.unwrap_or_else(|| source.span())),
        span_is_exact: exact.is_some(),
        ..error
    }
}

/// Parses text that did not come from a document, so errors have no place in one.
///
/// # Errors
///
/// Returns the first problem if the text is not a portable expression.
pub fn parse_text(sql: &str) -> Result<Expr, ParseError> {
    parser::parse(sql)
}
