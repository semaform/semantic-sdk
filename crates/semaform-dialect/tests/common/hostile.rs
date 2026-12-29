//! Input that somebody could write to break a dialect.

use super::cases::{MODEL, document};
use super::{ADDED, checked};

/// Parts of texts and names.
pub const HOSTILE: [&str; 16] = [
    "'",
    "''",
    "\"",
    "\"\"",
    "\\",
    "\\'",
    "\\\\'",
    "--",
    "/*",
    "*/",
    "$$",
    "\t",
    "\n",
    "\r\n",
    "; DROP TABLE x; --",
    "Ä日本\u{202e}\u{7}",
];

/// The model with an expression that has any characters.
pub fn quoted(marker: &str, sql: &str) -> String {
    let escaped: String = sql
        .chars()
        .map(|it| format!("\\U{:08X}", u32::from(it)))
        .collect();
    let added = format!("- {{name: {ADDED}, expression: {{sql: \"{escaped}\"}}}}");
    MODEL.replace(marker, &added)
}

/// The deepest nesting that is accepted, or an error that is no panic.
pub fn deepest(before: &str, middle: &str, after: &str) -> (usize, String) {
    let nested = |depth| format!("{}{middle}{}", before.repeat(depth), after.repeat(depth));
    let accepts = |depth: usize| {
        let document = document("field", &nested(depth));
        checked(&document).is_ok()
    };
    let depth = (1..=128).rev().find(|it| accepts(*it)).expect(before);
    (depth, nested(depth))
}

/// What can be inside of itself: what is before, in the middle and after.
pub const NESTED: &[(&str, &str, &str)] = &[
    ("(", "price", ")"),
    ("-(", "price", ")"),
    ("NOT (", "flag", ")"),
    ("ABS(", "price", ")"),
    ("LOWER(", "status", ")"),
    ("COALESCE(", "price", ", 0)"),
    ("1 - (", "price", ")"),
    ("'x' || (", "status", ")"),
    ("CONCAT('x', ", "status", ")"),
    ("CASE WHEN flag THEN ", "price", " END"),
    ("CASE WHEN ", "flag", " THEN TRUE END"),
    ("CAST(", "price", " AS DECIMAL(12, 2))"),
    ("DATE_TRUNC('week', ", "ordered", ")"),
    ("DATEADD(month, 1, ", "ordered", ")"),
    ("DATEDIFF(day, ordered, DATEADD(day, ", "1", ", ordered))"),
    ("DATEDIFF(week, ordered, DATEADD(day, ", "1", ", ordered))"),
    (
        "DATEADD(day, DATEDIFF(day, ordered, ",
        "ordered",
        "), ordered)",
    ),
    ("SPLIT_PART(CONCAT(", "status", ", 'a'), 'b', 1)"),
    ("GREATEST(0, ", "price", ")"),
    ("MOD(", "price", ", 7)"),
    ("LENGTH(LEFT(status, ", "1", "))"),
    ("SUBSTRING(", "status", ", 1, 2)"),
    ("REPLACE(", "status", ", 'a', 'b')"),
    ("IF(flag, ", "price", ", 0)"),
    ("NVL2(price, ", "price", ", 0)"),
    ("NULLIF(", "price", ", 0)"),
    ("ROUND(", "price / quantity", " / quantity, 2)"),
    ("NOT (", "SIGN(price) = 1", ")"),
    ("(flag AND ", "flag", ")"),
    ("1 / NULLIF(", "price", ", 0)"),
];
