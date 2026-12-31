//! Writes checked Ossie expressions as the SQL of a warehouse.
//!
//! Each warehouse has its own module, with its own types and rules. There are two:
//! [`snowflake`] writes for Semantic Views, and [`databricks`] for Metric Views. The model comes
//! from `semaform-expr`, and the caller adds what only it knows: how things are named in the
//! view, and the types that the warehouse has for the columns.
//!
//! **No Snowflake account has run this SQL yet**, and a Databricks SQL warehouse has run only the
//! test cases, once. It rests on documentation. The files
//! `docs/snowflake.md` and `docs/databricks.md` of this crate list the page behind each rule,
//! and what is still open.
//!
//! ```
//! use std::sync::Arc;
//!
//! use semaform_dialect::snowflake::{Column, Error, Source, Type, part, render};
//! use semaform_dialect::{Code, Name};
//! use semaform_expr::{DatasetId, DatasetMetricId, FieldId, Ident, Owner, check, resolve};
//! use semaform_model::{Format, load_str};
//!
//! /// A real caller reads the types from the catalog, and names the fields as its view does.
//! struct View;
//!
//! impl Source for View {
//!     fn column(&self, _: DatasetId, column: &Ident) -> Option<Column> {
//!         let name = part(column).ok()?;
//!         let (precision, scale) = match name.as_str() {
//!             "O_TOTALPRICE" => (12, 2),
//!             _ => return None,
//!         };
//!         let column_type = Type::from_catalog("NUMBER", Some(precision), Some(scale)).ok()?;
//!         Some(Column { name: Name::new([name]).ok()?, column_type })
//!     }
//!
//!     fn field(&self, _: FieldId) -> Option<Name> {
//!         Name::new(["AMOUNT"]).ok()
//!     }
//!
//!     fn metric(&self, _: DatasetMetricId) -> Option<Name> {
//!         None
//!     }
//! }
//!
//! let text = r#"
//! version: "0.3.0.dev0"
//! name: shop
//! datasets:
//!   - name: orders
//!     source: sales.public.orders
//!     fields:
//!       - {name: amount, expression: {sql: o_totalprice}}
//! metrics:
//!   - {name: revenue, expression: {sql: SUM(orders.amount)}}
//!   - {name: thirds, expression: {sql: SUM(orders.amount / 3)}}
//! "#;
//! let model = load_str("shop.yaml", text, Format::Yaml)?.model;
//! let shop = check(resolve(Arc::new(model))?.model)?.model;
//! let metrics: Vec<_> = shop.resolved().metrics().map(Owner::Metric).collect();
//!
//! let revenue = render(&shop, metrics[0], &View)?;
//! assert_eq!(revenue.sql, r#"SUM("AMOUNT")"#);
//! assert_eq!(revenue.error, Error::None);
//!
//! // Each row would be rounded, and a sum adds up what that loses.
//! let refused = render(&shop, metrics[1], &View).unwrap_err();
//! assert_eq!(refused.refusals[0].code, Code::TooInexact);
//! assert_eq!(refused.refusals[0].place.expect("a place").start.line, 11);
//! println!("{refused}");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! For Databricks the names have backticks, and the types are its own:
//!
//! ```
//! # use std::sync::Arc;
//! use semaform_dialect::Name;
//! use semaform_dialect::databricks::{Column, Error, Source, Type, part, render};
//! # use semaform_expr::{DatasetId, DatasetMetricId, FieldId, Ident, Owner, check, resolve};
//! # use semaform_model::{Format, load_str};
//!
//! struct View;
//!
//! impl Source for View {
//!     fn column(&self, _: DatasetId, column: &Ident) -> Option<Column> {
//!         let name = part(column).ok()?;
//!         let column_type = Type::from_catalog("decimal(12,2)").ok()?;
//!         let is_known = name.eq_ignore_ascii_case("o_totalprice");
//!         is_known.then_some(Column { name: Name::new([name]).ok()?, column_type })
//!     }
//!
//!     fn field(&self, _: FieldId) -> Option<Name> {
//!         Name::new(["amount"]).ok()
//!     }
//!
//!     fn metric(&self, _: DatasetMetricId) -> Option<Name> {
//!         None
//!     }
//! }
//!
//! # let text = r#"
//! # version: "0.3.0.dev0"
//! # name: shop
//! # datasets:
//! #   - name: orders
//! #     source: sales.public.orders
//! #     fields:
//! #       - {name: amount, expression: {sql: o_totalprice}}
//! # metrics:
//! #   - {name: revenue, expression: {sql: SUM(orders.amount)}}
//! # "#;
//! # let model = load_str("shop.yaml", text, Format::Yaml)?.model;
//! # let shop = check(resolve(Arc::new(model))?.model)?.model;
//! # let revenue = shop.resolved().metrics().next().map(Owner::Metric).expect("a metric");
//! let revenue = render(&shop, revenue, &View)?;
//! // Around it stands an error for a reader without ANSI mode.
//! assert!(revenue.sql.contains(" THEN SUM(`amount`) ELSE RAISE_ERROR("));
//! assert_eq!(revenue.result, Type::Decimal { precision: 22, scale: 2 });
//! assert_eq!(revenue.error, Error::None);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # What is refused
//!
//! An expression is written only if its meaning in the warehouse is established. Everything
//! else is a [`Refusal`] with a [`Code`], often a hint, and the place in the document, if the
//! field or metric is from this model. That
//! includes functions that warehouses read differently, such as regular expressions, and
//! whatever depends on the session, such as the current date. A new function of
//! `semaform-expr` is refused until somebody adds a rule for it.

pub mod databricks;
mod name;
mod part;
mod refusal;
mod shared;
pub mod snowflake;

pub use name::{Name, NameError};
pub use refusal::{Code, Refusal, Refused};
pub use shared::error::{Bound, Error};
