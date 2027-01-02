//! Parses and checks portable [Apache Ossie](https://github.com/apache/ossie) expressions.
//!
//! An Ossie field or metric is defined by an expression in a small SQL language that is
//! the same for every warehouse. [`parse`] turns the expression of a loaded model into a
//! tree, and [`parse_text`] does it for any text. An error says where it is. [`resolve`]
//! parses all expressions of a model and finds what their names refer to. [`check`] then
//! finds their types, what a query needs to compute each metric, and what only the
//! warehouse can confirm.
//!
//! ```
//! use semaform_expr::{Code, ExprKind, parse_text};
//!
//! let expr = parse_text("SUM(price) - SUM(cost)")?;
//! assert!(matches!(expr.kind(), ExprKind::Chain(_)));
//! assert_eq!(format!("{expr:?}"), "(chain (call SUM price) (- (call SUM cost)))");
//!
//! let error = parse_text("a = b = c").unwrap_err();
//! assert_eq!(error.code, Code::NeedsParentheses);
//! assert_eq!(error.range, 6..7);
//! # Ok::<(), semaform_expr::ParseError>(())
//! ```
//!
//! # Names
//!
//! What a name means depends on where it is written:
//!
//! | Where | Written | Refers to |
//! |---|---|---|
//! | Field | `column` | A column of the dataset's source |
//! | Dataset's metric | `field` | A declared field of that dataset |
//! | Dataset's metric | `source.column` | A column of the source |
//! | Dataset's metric | `AGG(source.measure)` | A measure of the source |
//! | Model's metric | `dataset.field` | A declared field |
//! | Model's metric | `AGG(dataset.metric)` | A dataset's metric |
//!
//! Every other reference is an error. If the dataset has a field named `source`, its
//! metrics cannot use the two forms with `source.`. The unit in `DATEADD(day, …)` and
//! `DATEDIFF(day, …)` is not a reference. Names compare as in SQL: `id` and `ID` are the same, and
//! `"id"` is different from both. A declared name such as `Order Count` has to be written
//! `"Order Count"`. So does a reserved word, in upper case: a field `order` is `"ORDER"`, also
//! after a qualifier. These words are reserved: `AND`, `AS`, `BETWEEN`, `BY`, `CASE`, `CAST`,
//! `CURRENT_DATE`, `CURRENT_TIME`, `CURRENT_TIMESTAMP`, `DISTINCT`, `ELSE`, `END`, `EXTRACT`,
//! `FALSE`, `FROM`, `ILIKE`, `IN`, `IS`, `LIKE`, `NOT`, `NULL`, `OR`, `ORDER`, `THEN`, `TRUE`,
//! `TRY_CAST`, `WHEN` and `WHERE`.
//!
//! ```
//! use std::sync::Arc;
//!
//! use semaform_expr::{Code, ResolvedExpression, Target, resolve};
//! use semaform_model::{Format, load_str};
//!
//! let text = r#"
//! version: "0.3.0.dev0"
//! name: shop
//! datasets:
//!   - name: orders
//!     source: sales.public.orders
//!     fields:
//!       - {name: amount, expression: {sql: amount_cents / 100}}
//! metrics:
//!   - {name: revenue, expression: {sql: SUM(orders.amount)}}
//! "#;
//! let model = load_str("shop.yaml", text, Format::Yaml)?.model;
//! let shop = resolve(Arc::new(model))?.model;
//!
//! let revenue = shop.metrics().next().expect("the metric");
//! let Some(ResolvedExpression::Portable(sql)) = shop.metric_expression(revenue) else {
//!     panic!("it has portable SQL");
//! };
//! let Target::Field(field) = sql.references()[0].target else {
//!     panic!("it uses a field");
//! };
//! assert_eq!(shop.field(field).expect("a field").name().value, "amount");
//!
//! let wrong = text.replace("orders.amount", "orders.total");
//! let model = load_str("shop.yaml", &wrong, Format::Yaml)?.model;
//! let error = resolve(Arc::new(model)).unwrap_err();
//! assert_eq!(error.report.diagnostics[0].code, Code::UnknownField);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Resolving does not check that source columns and measures exist, because the document
//! does not list them. Functions, types and the places of aggregates are for [`check`].
//!
//! # Joins
//!
//! [`ResolvedModel::path`] finds the relationships that lead from one dataset to another.
//! It follows the specification: a path uses each relationship only in the directions that
//! its `cardinality` allows, from `from` to `to` if none is written, and two paths are
//! ambiguous even if one is shorter.
//!
//! ```
//! use std::sync::Arc;
//!
//! use semaform_expr::{PathError, UniqueBy, resolve};
//! use semaform_model::{Format, load_str};
//!
//! let text = r#"
//! version: "0.3.0.dev0"
//! name: shop
//! datasets:
//!   - name: orders
//!     source: sales.public.orders
//!     fields: [{name: customer, expression: {sql: o_custkey}}]
//!   - name: customers
//!     source: sales.public.customers
//!     fields: [{name: id, expression: {sql: c_custkey}}]
//!     primary_key: [id]
//! relationships:
//!   - name: orders_to_customers
//!     from: orders
//!     to: customers
//!     from_columns: [customer]
//!     to_columns: [id]
//! "#;
//! let shop = resolve(Arc::new(load_str("shop.yaml", text, Format::Yaml)?.model))?.model;
//! let datasets: Vec<_> = shop.datasets().collect();
//! let (orders, customers) = (datasets[0], datasets[1]);
//!
//! let path = shop.path(orders, customers)?;
//! assert_eq!(path.steps().len(), 1);
//! assert_eq!(path.steps()[0].unique_by, UniqueBy::DeclaredKey);
//!
//! // One customer can have several orders.
//! let error = shop.path(customers, orders).unwrap_err();
//! match &error {
//!     PathError::WrongDirection { route, .. } => assert_eq!(route.len(), 1),
//!     PathError::Ambiguous(two) => panic!("{:?} and {:?}", two.first, two.second),
//!     PathError::Unconnected { .. } => panic!("no relationships connect them"),
//!     other => panic!("{other}"),
//! }
//! assert_eq!(
//!     error.message(&shop),
//!     "no path leads from `customers` to `orders`: `orders_to_customers` goes only from \
//!      `orders` to `customers`, and the other way a row can match several"
//! );
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! If a metric needs the path, [`PathError::diagnostic`] gives an error with its place in
//! the document.
//!
//! A step says in [`UniqueBy`] why it should match at most one row: a declared key, a
//! written cardinality, or only the default. Code that must not guess can refuse the last.
//! **None of this is checked against data.** A wrong key or cardinality gives wrong joins.
//! Rows without a match and null values are not considered either.
//!
//! The columns of keys and relationships are compared with field names as in SQL. That is
//! stricter than loading the model: `"ID"` does not stand for a field declared as `"id"`.
//!
//! # Checking
//!
//! [`check`] refuses what cannot be right, such as `SUM(SUM(x))` or `amount + 'a'`. For
//! everything else it says what is known, and how.
//!
//! ```
//! use std::sync::Arc;
//!
//! use semaform_expr::{
//!     BlockerKind, EmptyInput, Family, Queryable, RequirementKind, check, resolve,
//! };
//! use semaform_model::{Format, load_str};
//!
//! let text = r#"
//! version: "0.3.0.dev0"
//! name: shop
//! datasets:
//!   - name: orders
//!     source: sales.public.orders
//!     fields:
//!       - {name: amount, expression: {sql: o_amount}}
//! metrics:
//!   - {name: revenue, expression: {sql: SUM(orders.amount)}}
//!   - {name: row_count, expression: {sql: COUNT(*)}}
//! "#;
//! let model = load_str("shop.yaml", text, Format::Yaml)?.model;
//! let shop = check(resolve(Arc::new(model))?.model)?.model;
//! let metrics: Vec<_> = shop.resolved().metrics().collect();
//!
//! // `revenue` is computed over `orders`, before anything is joined.
//! let revenue = shop.metric(metrics[0]).expect("the metric");
//! let Queryable::Yes([component]) = revenue.queryable() else {
//!     panic!("it has one component");
//! };
//! assert_eq!(Some(component.home), shop.resolved().datasets().next());
//! assert_eq!(component.empty_input, EmptyInput::Null);
//!
//! // Nothing says whose rows `row_count` counts.
//! let row_count = shop.metric(metrics[1]).expect("the metric");
//! let blocker = row_count.primary_blocker().expect("a reason");
//! assert_eq!(blocker.kind, BlockerKind::NoHomeDataset);
//!
//! // The document does not say that `o_amount` exists, or that it is a number.
//! let kinds: Vec<_> = shop.requirements().iter().map(|it| &it.kind).collect();
//! assert_eq!(
//!     kinds,
//!     [
//!         &RequirementKind::SourceColumn,
//!         &RequirementKind::Family(Family::Number),
//!     ]
//! );
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! **What is never confirmed.** Nothing here has seen the warehouse.
//! [`CheckedModel::requirements`] lists what it must confirm: columns, declared types, keys,
//! and joins. Never show these as passed. A type with the basis [`Basis::Claimed`] rests on a
//! `datatype` in the document, which can be wrong. Text for single dialects is not read at
//! all, and a metric that needs it is [`Queryable::Unknown`], unless something else already
//! blocks it.
//!
//! **Only the portable SQL is checked.** A field or metric can also have text for single
//! dialects beside its `sql`. All types, components and requirements, and what a metric gives
//! for groups without rows, are about the `sql`. If you use the text of a dialect instead,
//! nothing here is known about it, also if the `sql` was checked without an error.
//!
//! **Blocked metrics are not errors.** A model may declare a metric that no query can use.
//! [`CheckedMetric::queryable`] says so, and [`Blocker::diagnostic`] gives the error for a
//! query that needs it.
//!
//! **Division.** Warehouses differ on dividing two integers, so the type of `/` is
//! [`ValueType::Numeric`] unless both sides are `Float`. Before writing a division for a
//! warehouse, look at the types of its operands. For the second division of `a / b / c`,
//! [`CheckedModel::chain_step`] has the first.
//!
//! **Telling rows apart.** [`CheckedModel::row_identity`] gives only a primary key. A unique
//! key allows several rows with nulls, and removing repeated rows by it would lose them.
//!
//! **Groups without rows.** [`Component::empty_input`] is what a component gives if another
//! one has rows for a group and it has none. `Null` and `Zero` are certain once the warehouse has
//! confirmed the requirements. For the others, ask the warehouse or refuse, but do not guess.
//!
//! # What a tree does not promise
//!
//! Parsing checks only the syntax. A tree can name fields, functions and types that do not
//! exist, give a function the wrong arguments, or compare a date with a number. [`resolve`]
//! and [`check`] find these.
//!
//! The tree keeps the order of evaluation that the author wrote: `a + (b + c)` and
//! `a + b + c` differ. Nothing is reordered or simplified.
//!
//! Some keywords are also names, as in the reference grammar: `date` and `rows` are valid
//! columns. So is `SELECT` alone, because the language has no queries.
//!
//! Names may use letters from newer Unicode versions than the reference parser knows.
//!
//! Later versions of the language may add kinds of nodes, literals, operators and clauses.
//! Code that reads a tree must refuse an expression with a kind it does not know.
//!
//! # Limits
//!
//! Text may have 1 MiB, 100,000 words and symbols, and 128 levels of nesting. These add
//! a level: an expression in parentheses, a sign, a `NOT` before a condition, `CASE`,
//! `CAST`, `EXTRACT`, `POSITION` and a call. Lists, clauses of a call, and chains such as
//! `a + b + c` add none. Going over a limit is an error, and never a stack overflow on a thread with
//! 1 MiB of stack. `POSITION(x IN y)` can be read in several ways, and reaching the limit
//! in one of them is an error even if another would fit.
//!
//! [`resolve`] also limits the expressions of a model together. See [`ResolveLimits`].
//! [`check`] adds no limit but on how much it reports. See [`CheckLimits`].
//!
//! # Error codes
//!
//! Codes are stable. Messages and hints may change.
//!
//! | Code | Meaning |
//! |---|---|
//! | EXP001 | An unexpected word or symbol, or the text ends too early |
//! | EXP002 | A string, quoted name or comment is not closed |
//! | EXP003 | A character the language does not use |
//! | EXP004 | SQL that the portable language leaves out |
//! | EXP005 | Parentheses are needed |
//! | EXP006 | The expression is over a limit |
//! | EXP007 | There is no expression, only spaces or comments |
//! | EXP020 | The dataset has no such field |
//! | EXP021 | The model has no such dataset |
//! | EXP022 | The dataset has no such metric, inside `AGG` |
//! | EXP023 | A name has the wrong number of parts, or a qualifier that is not allowed |
//! | EXP024 | A metric is used without `AGG`, or where metrics cannot be used |
//! | EXP025 | `AGG` is not allowed here, or its call has the wrong form |
//! | EXP026 | `METRIC` cannot be called |
//! | EXP027 | SQL does not tell two declared names apart |
//! | EXP028 | `source` names a field here, so source columns cannot be used |
//! | EXP029 | Not a part of a date that the function knows |
//! | EXP030 | A name is over 128 characters |
//! | EXP031 | Warning: the name is a source column, though a field has the same name |
//! | EXP032 | The expressions of the model are too long together |
//! | EXP033 | In SQL, a key or relationship column names no field, or another one than the loader matched |
//! | EXP034 | Several paths lead from one dataset to the other |
//! | EXP035 | The datasets are connected only against the direction of a relationship |
//! | EXP036 | No relationships connect the datasets |
//! | EXP037 | Finding which relationships have a key takes too many lookups |
//! | EXP040 | Not a function of the portable language |
//! | EXP041 | The function does not take these arguments, this clause, or this frame |
//! | EXP042 | An aggregate is not allowed here |
//! | EXP043 | A window function is not allowed here, or needs `OVER` |
//! | EXP044 | A dataset's metric uses a field or source column outside every aggregate, or has no aggregate |
//! | EXP045 | A `FILTER` reads another dataset than its aggregate |
//! | EXP046 | The value has the wrong type here |
//! | EXP047 | The expression cannot have the declared type |
//! | EXP048 | A constant is needed here, or this one is out of range |
//! | EXP049 | Not a type that `CAST` knows |
//! | EXP050 | A source column cannot have the types that its uses need |
//! | EXP051 | A name of the source is used both as a column and as a measure |
//! | EXP060 | No query can use the metric: it has a field outside every aggregate |
//! | EXP061 | No query can use the metric: it has a window function |
//! | EXP062 | No query can use the metric: the arguments of an aggregate read no dataset |
//! | EXP063 | No query can use the metric: the arguments of an aggregate read several datasets |
//! | EXP064 | No query can use the metric: it has no aggregate |
//! | EXP065 | No query can use the metric: one that it uses with `AGG` is blocked |

mod check;
mod debug;
mod error;
mod explain;
mod names;
mod parser;
mod resolve;
mod token;
mod tree;

pub use check::depend::Dependencies;
pub use check::function::{Function, Level, ValueRule};
pub use check::limits::CheckLimits;
pub use check::metric::{Blocker, BlockerKind, Component, ComponentSource, EmptyInput, Queryable};
pub use check::model::{
    CheckedField, CheckedMetric, CheckedModel, ExprFacts, ExprId, Owner, Stage,
};
pub use check::require::{Requirement, RequirementKind, RequirementSubject};
pub use check::types::{Basis, Family, Nullability, TypeEvidence, ValueType};
pub use check::{CheckError, Checked, check, check_with};
pub use error::{Code, Diagnostic, ParseError, Report, Subject};
pub use names::excerpt;
pub use resolve::ids::{
    DatasetId, DatasetMetricId, FieldId, KeyId, MetricId, ModelMetricId, RelationshipId,
};
pub use resolve::limits::ResolveLimits;
pub use resolve::path::{Ambiguity, Crossing, CrossingKind, JoinPath, PathError};
pub use resolve::resolved::{
    DatePart, FieldPair, KeyKind, Reference, ResolvedExpression, ResolvedModel, ResolvedSql, Step,
    Target, UniqueBy,
};
pub use resolve::{ResolveError, Resolved, resolve, resolve_with};
pub use tree::{
    Arguments, ArithmeticOp, Between, Call, Case, CaseBranch, Cast, CastTarget, Chain, ChainStep,
    Comparison, ComparisonOp, DatetimeKind, Direction, Expr, ExprKind, Extract, Filter, Frame,
    FrameBound, FrameBoundKind, FrameUnit, Ident, InList, IsDistinctFrom, IsNull, Like, Literal,
    LiteralType, Logic, LogicOp, Not, NullPlacement, NumberText, OrderBy, PartitionBy, Position,
    QualifiedName, Ranged, Sign, SortItem, TypedLiteral, Window,
};

use std::ops::Range;

use semaform_model::{Expression, SourceText, Span};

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
        Err(error) => {
            let (span, span_is_exact) = place(source, error.range.clone());
            Err(ParseError {
                span: Some(span),
                span_is_exact,
                ..error
            })
        }
    }
}

/// Where part of an expression's text is in the document, and whether that is exact.
fn place(source: &SourceText, range: Range<usize>) -> (Span, bool) {
    // Without an exact map, `source_span` gives the start of the text for an empty range.
    let exact = Some(source).filter(|source| source.has_exact_source_map());
    let exact = exact.and_then(|source| source.source_span(range));
    (exact.unwrap_or_else(|| source.span()), exact.is_some())
}

/// Parses text that did not come from a document, so errors have no place in one.
///
/// # Errors
///
/// Returns the first problem if the text is not a portable expression.
pub fn parse_text(sql: &str) -> Result<Expr, ParseError> {
    parser::parse(sql, token::lex(sql)?)
}
