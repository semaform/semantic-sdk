//! What every dialect needs: exact numbers, what is known about a part of an expression, and
//! the walk through it. Nothing here knows which warehouse it writes for.

pub(crate) mod aggregates;
pub(crate) mod conditions;
pub(crate) mod datetime;
pub(crate) mod dialect;
pub(crate) mod error;
pub(crate) mod exact;
pub(crate) mod functions;
pub(crate) mod problems;
pub(crate) mod value;
pub(crate) mod walk;
