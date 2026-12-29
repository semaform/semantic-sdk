//! What differs between warehouses.

use std::fmt::Debug;

use super::exact::Digits;

/// What a warehouse decides. It is private, so that no caller can add one.
pub(crate) trait Dialect: Sized + Clone + Debug + 'static {
    /// The public type of a value.
    type Type: Kind;
}

/// A type of values.
pub(crate) trait Kind: Copy + Debug + PartialEq {
    const BOOLEAN: Self;
    /// The type of `NULL` without a cast.
    const NULL: Self;

    /// `None` if it is no exact number.
    fn digits(self) -> Option<Digits>;

    /// How to call a value of this type in a message.
    fn describe(self) -> String;
}
