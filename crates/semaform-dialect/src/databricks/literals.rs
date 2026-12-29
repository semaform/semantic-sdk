//! Literals of text, dates and times.

use crate::shared::datetime::{fraction_of_time, is_date};

/// A string literal. `None` if it has a NUL character.
///
/// Two quotes would not be one: Databricks joins texts that are next to each other. It reads
/// an escape that it does not know as the letter, so only those that its page lists are here.
pub(crate) fn text(text: &str) -> Option<String> {
    let mut sql = String::with_capacity(text.len() + 2);
    sql.push('\'');
    for c in text.chars() {
        match c {
            '\0' => return None,
            '\'' => sql.push_str("\\'"),
            '\\' => sql.push_str("\\\\"),
            '\n' => sql.push_str("\\n"),
            '\r' => sql.push_str("\\r"),
            '\t' => sql.push_str("\\t"),
            _ => sql.push(c),
        }
    }
    sql.push('\'');
    Some(sql)
}

/// SQL for a date such as `2024-01-15`. `None` if there is no such date.
pub(crate) fn date(text: &str) -> Option<String> {
    is_date(text).then(|| format!("DATE'{text}'"))
}

/// The most digits of a second that a `TIMESTAMP_NTZ` keeps.
const MICROS: usize = 6;

/// SQL for a timestamp such as `2024-01-15 10:30:00`. `None` if there is no such time, or if it
/// has more digits than fit.
pub(crate) fn timestamp(text: &str) -> Option<String> {
    let (day, time) = text.split_once(' ')?;
    let exists = is_date(day) && fraction_of_time(time)? <= MICROS;
    exists.then(|| format!("TIMESTAMP_NTZ'{text}'"))
}

/// Like [`timestamp`], and a date is its midnight.
pub(crate) fn timestamp_or_midnight(text: &str) -> Option<String> {
    timestamp(text).or_else(|| timestamp(&format!("{text} 00:00:00")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_keeps_every_character() {
        for (given, expected) in [
            ("it's", Some(r"'it\'s'")),
            (r"\'", Some(r"'\\\''")),
            ("a\r\nb\tc", Some(r"'a\r\nb\tc'")),
            ("${x} {{y}} --/*", Some("'${x} {{y}} --/*'")),
            ("\u{b}🙂", Some("'\u{b}🙂'")),
            ("", Some("''")),
            ("a\0", None),
        ] {
            assert_eq!(text(given).as_deref(), expected);
        }
    }

    #[test]
    fn only_what_exists_is_written() {
        assert_eq!(date("2024-02-29").as_deref(), Some("DATE'2024-02-29'"));
        assert_eq!(date("2023-02-29"), None);
        for good in ["2024-01-15 23:59:59", "2024-01-15 00:00:00.123456"] {
            assert_eq!(timestamp(good), Some(format!("TIMESTAMP_NTZ'{good}'")));
        }
        for bad in [
            "2024-01-15",
            "2024-01-15T10:00:00",
            "2024-01-15 24:00:00",
            "2024-01-15 10:00:00.1234567",
            "2024-01-15 10:00:00Z",
        ] {
            assert_eq!(timestamp(bad), None, "{bad}");
        }
        let midnight = timestamp("2024-01-15 00:00:00");
        assert_eq!(timestamp_or_midnight("2024-01-15"), midnight);
    }
}
