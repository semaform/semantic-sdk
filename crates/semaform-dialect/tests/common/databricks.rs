//! Works out the SQL that the crate writes for Databricks, as its documentation describes it.
//!
//! This is a model of the documentation. It shows that the SQL and the documentation fit
//! together, and proves nothing about a workspace. Where the documentation is silent, it takes
//! the bad case: a function whose page does not say what null gives fails with null.

pub mod calendar;
mod evaluate;
mod read;

pub use evaluate::{Cell, Columns, Digits38, ESTIMATE, Evaluation, Mode, evaluate, read_cell};

use super::cases::{Row, columns_of};

/// Each column with its own name, and with that of its field.
pub fn cells(row: &Row) -> Columns {
    let mut cells = Columns::new();
    for (name, word) in columns_of("orders") {
        let Some(cell) = read_cell(word, row[&name].as_deref()) else {
            continue;
        };
        cells.insert(format!("f_{}", name.to_lowercase()), cell.clone());
        cells.insert(name, cell);
    }
    cells
}
