//! Works out the SQL that the crate writes for Databricks, as its documentation describes it.
//!
//! This is a model of the documentation. It shows that the SQL and the documentation fit
//! together, and proves nothing about a workspace. Where the documentation is silent, it takes
//! the bad case: a function whose page does not say what null gives fails with null.

pub mod calendar;
mod evaluate;
mod read;

pub use evaluate::{Cell, Columns, Digits38, ESTIMATE, Evaluation, Mode, evaluate, read_cell};
