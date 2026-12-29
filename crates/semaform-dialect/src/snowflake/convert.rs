//! Literals of text, dates and times.

/// A string literal. `None` if it has a NUL character.
pub(crate) fn text_literal(text: &str) -> Option<String> {
    let mut sql = String::with_capacity(text.len() + 2);
    sql.push('\'');
    for c in text.chars() {
        match c {
            '\0' => return None,
            '\'' => sql.push_str("''"),
            '\\' => sql.push_str("\\\\"),
            '\n' => sql.push_str("\\n"),
            '\r' => sql.push_str("\\r"),
            _ => sql.push(c),
        }
    }
    sql.push('\'');
    Some(sql)
}

pub(crate) const DATE: &str = "YYYY-MM-DD";
const TIME: &str = "HH24:MI:SS";
/// For fractions of a second, up to nine digits.
const FRACTION: &str = ".FF9";

/// Whether this is a date that exists, as `2024-01-15`.
fn is_date(text: &str) -> bool {
    let Some([year, month, day]) = numbers(text, '-', [4, 2, 2]) else {
        return false;
    };
    let is_leap = year.is_multiple_of(4) && !year.is_multiple_of(100) || year.is_multiple_of(400);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap => 29,
        2 => 28,
        _ => return false,
    };
    year > 0 && (1..=days).contains(&day)
}

/// The numbers between the separators, each with just as many digits.
fn numbers(text: &str, separator: char, lengths: [usize; 3]) -> Option<[u32; 3]> {
    let mut parts = text.split(separator);
    let mut found = [0; 3];
    for (value, length) in found.iter_mut().zip(lengths) {
        let part = parts.next()?;
        if part.len() != length || !part.bytes().all(|it| it.is_ascii_digit()) {
            return None;
        }
        *value = part.parse().ok()?;
    }
    parts.next().is_none().then_some(found)
}

/// Whether this is a time as `10:30:00`, with up to nine digits of a second, and whether
/// it has any of them.
fn time(text: &str) -> Option<bool> {
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (text, None),
    };
    let [hour, minute, second] = numbers(whole, ':', [2, 2, 2])?;
    let fraction_is_valid = fraction.is_none_or(|it| {
        (1..=9).contains(&it.len()) && it.bytes().all(|digit| digit.is_ascii_digit())
    });
    let is_valid = hour < 24 && minute < 60 && second < 60 && fraction_is_valid;
    is_valid.then_some(fraction.is_some())
}

/// SQL for a date such as `2024-01-15`. `None` if there is no such date.
pub(crate) fn date(text: &str) -> Option<String> {
    is_date(text).then(|| format!("TO_DATE('{text}', '{DATE}')"))
}

/// SQL for a time such as `10:30:00.5`. `None` if there is no such time.
pub(crate) fn time_of_day(text: &str) -> Option<String> {
    let fraction = if time(text)? { FRACTION } else { "" };
    Some(format!("TO_TIME('{text}', '{TIME}{fraction}')"))
}

/// SQL for a timestamp such as `2024-01-15 10:30:00`. `None` if there is no such time.
pub(crate) fn timestamp(text: &str) -> Option<String> {
    let (day, rest) = text.split_once(' ')?;
    let fraction = if time(rest)? { FRACTION } else { "" };
    let format = format!("{DATE} {TIME}{fraction}");
    is_date(day).then(|| format!("TO_TIMESTAMP_NTZ('{text}', '{format}')"))
}

/// Like [`timestamp`], and a date is its midnight.
pub(crate) fn timestamp_or_midnight(text: &str) -> Option<String> {
    timestamp(text).or_else(|| timestamp(&format!("{text} 00:00:00")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_dates_are_written() {
        for good in ["2024-02-29", "2000-02-29", "0001-01-01", "9999-12-31"] {
            let expected = format!("TO_DATE('{good}', 'YYYY-MM-DD')");
            assert_eq!(date(good), Some(expected));
        }
        for bad in [
            "2023-02-29",
            "1900-02-29",
            "0000-01-01",
            "2024-13-01",
            "2024-00-10",
            "2024-04-31",
            "2024-01-00",
            "2024-1-5",
            "24-01-05",
            "12024-01-05",
            " 2024-01-05",
            "2024-01-05 ",
            "2024/01/05",
            "2024-01-05-",
            "2024-01",
            "٢٠٢٤-01-05",
            "+024-01-05",
            "",
        ] {
            assert_eq!(date(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_real_times_are_written() {
        for (good, format) in [
            ("00:00:00", "HH24:MI:SS"),
            ("23:59:59", "HH24:MI:SS"),
            ("10:30:00.5", "HH24:MI:SS.FF9"),
            ("10:30:00.123456789", "HH24:MI:SS.FF9"),
        ] {
            let expected = format!("TO_TIME('{good}', '{format}')");
            assert_eq!(time_of_day(good), Some(expected));
            let expected = format!("TO_TIMESTAMP_NTZ('2024-01-15 {good}', 'YYYY-MM-DD {format}')");
            assert_eq!(timestamp(&format!("2024-01-15 {good}")), Some(expected));
        }
        for bad in [
            "24:00:00",
            "10:60:00",
            "10:00:60",
            "10:00",
            "1:00:00",
            "10:00:00.",
            "10:00:00.1234567890",
            "10:00:00.x",
            "10:00:00Z",
            " 10:00:00",
            "10:00:00+01",
        ] {
            assert_eq!(time_of_day(bad), None, "{bad}");
            assert_eq!(timestamp(&format!("2024-01-15 {bad}")), None, "{bad}");
        }
        for bad in [
            "2024-01-15T10:00:00",
            "2024-01-15  10:00:00",
            "2024-02-30 10:00:00",
            "2024-01-15",
        ] {
            assert_eq!(timestamp(bad), None, "{bad}");
        }
        assert_eq!(
            timestamp_or_midnight("2024-01-15"),
            timestamp("2024-01-15 00:00:00")
        );
        assert_eq!(timestamp_or_midnight("2024-01-32"), None);
    }

    #[test]
    fn text_keeps_every_character() {
        for (text, expected) in [
            ("it's", Some("'it''s'")),
            (r"a\b", Some(r"'a\\b'")),
            ("a\r\nb\tc", Some("'a\\r\\nb\tc'")),
            ("--/*$$", Some("'--/*$$'")),
            ("", Some("''")),
            ("a\0", None),
        ] {
            assert_eq!(text_literal(text).as_deref(), expected);
        }
    }
}
