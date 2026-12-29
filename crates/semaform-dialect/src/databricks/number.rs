//! How many digits Databricks' numbers have.

pub(crate) use crate::shared::exact::MAX_DIGITS;
use crate::shared::exact::{Digits, TooWide};

/// The most digits after the point.
pub(crate) const MAX_SCALE: u8 = 38;

/// One type for all of these. `None` if there are none.
pub(crate) fn common(all: &[Digits]) -> Option<Result<Digits, TooWide>> {
    let after = all.iter().map(|it| it.after).max()?;
    let before = all.iter().map(|it| it.before).max()?;
    let room = MAX_DIGITS.saturating_sub(after);
    Some(Digits { before, after }.within(room))
}
