//! Dates and times as an expression writes them.

/// Whether this is a date that exists, as `2024-01-15`.
pub(crate) fn is_date(text: &str) -> bool {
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

/// How many digits of a second a time such as `10:30:00.5` has after the point, at most nine.
/// `None` if there is no such time.
pub(crate) fn fraction_of_time(text: &str) -> Option<usize> {
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (text, None),
    };
    let [hour, minute, second] = numbers(whole, ':', [2, 2, 2])?;
    let fraction_is_valid = fraction.is_none_or(|it| {
        (1..=9).contains(&it.len()) && it.bytes().all(|digit| digit.is_ascii_digit())
    });
    let is_valid = hour < 24 && minute < 60 && second < 60 && fraction_is_valid;
    is_valid.then_some(fraction.map_or(0, str::len))
}
