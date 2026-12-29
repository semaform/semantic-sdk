//! What every dialect needs: exact numbers, what is known about a part of an expression, and
//! the walk through it. Nothing here knows which warehouse it writes for.

pub(crate) mod dialect;
pub(crate) mod error;
pub(crate) mod exact;
pub(crate) mod value;
