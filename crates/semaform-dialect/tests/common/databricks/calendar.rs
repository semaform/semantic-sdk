//! Days of the Gregorian calendar, counted from 1970-01-01.

/// The days before a year, from the year 0.
fn before_year(year: i64) -> i64 {
    let last = year - 1;
    year * 365 + last.div_euclid(4) - last.div_euclid(100) + last.div_euclid(400)
}

fn month_lengths(year: i64) -> [u32; 12] {
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let february = if is_leap { 29 } else { 28 };
    [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
}

pub fn month_length(year: i64, month: u32) -> u32 {
    month_lengths(year)[month as usize - 1]
}

pub fn days(year: i64, month: u32, day: u32) -> i64 {
    let months: u32 = month_lengths(year)[..month as usize - 1].iter().sum();
    before_year(year) + i64::from(months + day) - 1 - before_year(1970)
}

pub fn date(days: i64) -> (i64, u32, u32) {
    let mut year = 1970 + days.div_euclid(366);
    while self::days(year + 1, 1, 1) <= days {
        year += 1;
    }
    while self::days(year, 1, 1) > days {
        year -= 1;
    }
    let mut left = u32::try_from(days - self::days(year, 1, 1)).expect("a day of a year");
    let mut month = 1;
    while left >= month_length(year, month) {
        left -= month_length(year, month);
        month += 1;
    }
    (year, month, left + 1)
}
