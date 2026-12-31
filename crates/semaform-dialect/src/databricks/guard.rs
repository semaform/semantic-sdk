//! An error for a reader without ANSI mode.

/// In a Metric View, fields and measures follow the mode of the session that reads them. An
/// `INT` next to text gives a `BIGINT` with ANSI mode and a `STRING` without it, and fails in
/// neither, so the type tells which mode it is. The optimizer decides this before it reads rows.
/// Each expression asks for itself: the `filter` of a view keeps the mode that it was made with.
const BEFORE: &str = "CASE WHEN TYPEOF(COALESCE(1, '1')) = 'bigint' THEN ";
const AFTER: &str = " ELSE RAISE_ERROR('this view can only be read with ANSI_MODE = true') END";

/// The bytes that it adds.
pub(super) const LENGTH: usize = BEFORE.len() + AFTER.len();

pub(super) fn guarded(sql: &str) -> String {
    format!("{BEFORE}{sql}{AFTER}")
}
