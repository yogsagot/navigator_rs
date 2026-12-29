//! Calendar dates and times of day, by hand: std has none, and no allowed
//! crate does.  What the date and time pickers need of Python's `datetime`,
//! `calendar` and `time` modules, and no more.
//!
//! * A [`Date`] is proleptic Gregorian, years 1 to 9999, as Python's `date`
//!   is: an arithmetic step that would leave them is refused (`None`, where
//!   Python raises `OverflowError` or `ValueError`).
//! * [`format()`] and [`parse`] are `strftime` and `strptime` over the
//!   directives a line of digits can hold -- `%d %m %y %Y %H %M %S` -- and
//!   `%%`.  `parse` follows `_strptime`'s patterns and its backtracking (one
//!   or two digits for a day, exactly four for `%Y`, the whole text used up,
//!   a date that does not exist refused); `format` writes `%Y` unpadded, as
//!   glibc's `strftime` does under Python.
//! * [`today`] and [`now`] are the local wall clock, through libc's
//!   `localtime_r`: everything below the UI is UTC, and a picker is the UI's
//!   edge.  [`set_clock`] pins them, for a test.

use std::cell::Cell;

/// `calendar.month_name[1:]`, in the C locale.
pub const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// `calendar.day_abbr`, Monday first.
pub const DAY_ABBREVIATIONS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// The first and last years a [`Date`] holds: Python's `MINYEAR`, `MAXYEAR`.
pub const MIN_YEAR: i32 = 1;
pub const MAX_YEAR: i32 = 9999;

/// A day in the proleptic Gregorian calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

/// A time of day, to the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct TimeOfDay {
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

/// Whether `year` has a 29 February.
pub fn is_leap(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// How many days `month` of `year` has: `calendar.monthrange(..)[1]`.
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days before 1 January of `year`, from 1 January of year 1.
fn days_before_year(year: i32) -> i64 {
    let y = i64::from(year) - 1;
    y * 365 + y / 4 - y / 100 + y / 400
}

/// Days before the first of `month` in `year`.
fn days_before_month(year: i32, month: u32) -> i64 {
    (1..month)
        .map(|earlier| i64::from(days_in_month(year, earlier)))
        .sum()
}

impl Date {
    /// The day `year`-`month`-`day`, or `None` if there is none.
    pub fn new(year: i32, month: u32, day: u32) -> Option<Date> {
        ((MIN_YEAR..=MAX_YEAR).contains(&year)
            && (1..=12).contains(&month)
            && (1..=days_in_month(year, month)).contains(&day))
        .then_some(Date { year, month, day })
    }

    /// Python's `toordinal`: 1 January of year 1 is day 1.
    pub fn ordinal(&self) -> i64 {
        days_before_year(self.year) + days_before_month(self.year, self.month) + i64::from(self.day)
    }

    /// Python's `fromordinal`, or `None` outside the years a date holds.
    pub fn from_ordinal(ordinal: i64) -> Option<Date> {
        let last = Date {
            year: MAX_YEAR,
            month: 12,
            day: 31,
        };
        if !(1..=last.ordinal()).contains(&ordinal) {
            return None;
        }
        // A first guess by the mean year, corrected by at most a year or two.
        let mut year = ((ordinal - 1) * 400 / 146_097 + 1).clamp(1, 9999) as i32;
        while days_before_year(year) >= ordinal {
            year -= 1;
        }
        while days_before_year(year + 1) < ordinal {
            year += 1;
        }
        let mut rest = ordinal - days_before_year(year);
        let mut month = 1;
        while rest > i64::from(days_in_month(year, month)) {
            rest -= i64::from(days_in_month(year, month));
            month += 1;
        }
        Some(Date {
            year,
            month,
            day: rest as u32,
        })
    }

    /// `days` on (or back), or `None` past the years a date holds.
    pub fn add_days(&self, days: i64) -> Option<Date> {
        Date::from_ordinal(self.ordinal().checked_add(days)?)
    }

    /// `months` on, on the same day of the month or the last one there is;
    /// `None` past the years a date holds.  Python's `add_months`.
    pub fn add_months(&self, months: i64) -> Option<Date> {
        let index = i64::from(self.year) * 12 + i64::from(self.month) - 1 + months;
        let year = i32::try_from(index.div_euclid(12)).ok()?;
        let month = index.rem_euclid(12) as u32 + 1;
        if !(MIN_YEAR..=MAX_YEAR).contains(&year) {
            return None;
        }
        Date::new(year, month, self.day.min(days_in_month(year, month)))
    }

    /// The day of the week: 0 is Monday, 6 is Sunday, as Python's `weekday`.
    pub fn weekday(&self) -> u32 {
        // Day 1 (1 January of year 1) was a Monday.
        ((self.ordinal() - 1).rem_euclid(7)) as u32
    }

    /// This day with another day of the month, if there is one.
    pub fn with_day(&self, day: u32) -> Option<Date> {
        Date::new(self.year, self.month, day)
    }
}

impl TimeOfDay {
    /// The time `hour`:`minute`:`second`, or `None` if there is none.
    pub fn new(hour: u32, minute: u32, second: u32) -> Option<TimeOfDay> {
        (hour < 24 && minute < 60 && second < 60).then_some(TimeOfDay {
            hour,
            minute,
            second,
        })
    }

    /// Seconds since midnight.
    pub fn seconds(&self) -> u32 {
        self.hour * 3600 + self.minute * 60 + self.second
    }

    /// The time `seconds` after midnight, wrapping round the day.
    pub fn from_seconds(seconds: i64) -> TimeOfDay {
        let total = seconds.rem_euclid(86_400) as u32;
        TimeOfDay {
            hour: total / 3600,
            minute: total / 60 % 60,
            second: total % 60,
        }
    }
}

thread_local! {
    /// What [`today`] and [`now`] answer instead of the wall clock.
    static PINNED: Cell<Option<(Date, TimeOfDay)>> = const { Cell::new(None) };
}

/// Pin [`today`] and [`now`] on this thread, or let them read the wall
/// clock again with `None` -- Python's tests compare with
/// `datetime.date.today()`, and a test here may not want the date to turn.
pub fn set_clock(pinned: Option<(Date, TimeOfDay)>) {
    PINNED.with(|cell| cell.set(pinned));
}

/// The local date and time now, through `localtime_r`.
fn local_now() -> (Date, TimeOfDay) {
    if let Some(pinned) = PINNED.with(Cell::get) {
        return pinned;
    }
    // SAFETY: `time` with a null pointer only returns.
    local_time(unsafe { libc::time(std::ptr::null_mut()) })
}

/// The local date and time `seconds` after the epoch:
/// `time.localtime(seconds)`, to the second.  The pinned clock does not
/// apply: this is a moment given, not now.
pub fn local_time(seconds: i64) -> (Date, TimeOfDay) {
    let at = seconds as libc::time_t;
    // SAFETY: `localtime_r` writes the zeroed `tm` it is given and nothing
    // else.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&at, &mut tm);
        tm
    };
    let date =
        Date::new(tm.tm_year + 1900, (tm.tm_mon + 1) as u32, tm.tm_mday as u32).unwrap_or(Date {
            year: 2000,
            month: 1,
            day: 1,
        });
    // A leap second reads as the last ordinary one.
    let time = TimeOfDay::new(
        tm.tm_hour as u32,
        tm.tm_min as u32,
        (tm.tm_sec as u32).min(59),
    )
    .unwrap_or_default();
    (date, time)
}

/// Today, on the local calendar: `datetime.date.today()`.
pub fn today() -> Date {
    local_now().0
}

/// The local time now: `datetime.datetime.now().time()`, to the second.
pub fn now() -> TimeOfDay {
    local_now().1
}

/// `strftime`: `format` with each directive replaced by `date`'s or
/// `time`'s.  The date of a bare time is 1 January 1900, and the time of a
/// bare date midnight, as Python's.  A directive not listed in the module is
/// written as it stands.
pub fn format(format: &str, date: Date, time: TimeOfDay) -> String {
    let mut out = String::new();
    let mut chars = format.chars();
    while let Some(char) = chars.next() {
        if char != '%' {
            out.push(char);
            continue;
        }
        match chars.next() {
            Some('d') => out.push_str(&format!("{:02}", date.day)),
            Some('m') => out.push_str(&format!("{:02}", date.month)),
            Some('Y') => out.push_str(&date.year.to_string()),
            Some('y') => out.push_str(&format!("{:02}", date.year % 100)),
            Some('H') => out.push_str(&format!("{:02}", time.hour)),
            Some('M') => out.push_str(&format!("{:02}", time.minute)),
            Some('S') => out.push_str(&format!("{:02}", time.second)),
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

/// `date.strftime(format)`.
pub fn format_date(format_text: &str, date: Date) -> String {
    format(format_text, date, TimeOfDay::default())
}

/// `time.strftime(format)`.
pub fn format_time(format_text: &str, time: TimeOfDay) -> String {
    format(format_text, JANUARY_1900, time)
}

const JANUARY_1900: Date = Date {
    year: 1900,
    month: 1,
    day: 1,
};

/// One piece of a `strptime` format.
enum Piece {
    Literal(char),
    /// A run of whitespace in the format, which matches one or more.
    Space,
    Directive(char),
}

fn pieces(format: &str) -> Option<Vec<Piece>> {
    let mut found = Vec::new();
    let mut chars = format.chars().peekable();
    while let Some(char) = chars.next() {
        if char == '%' {
            match chars.next()? {
                '%' => found.push(Piece::Literal('%')),
                directive @ ('d' | 'm' | 'y' | 'Y' | 'H' | 'M' | 'S') => {
                    found.push(Piece::Directive(directive));
                }
                _ => return None,
            }
        } else if char.is_whitespace() {
            while chars.peek().is_some_and(|next| next.is_whitespace()) {
                chars.next();
            }
            found.push(Piece::Space);
        } else {
            found.push(Piece::Literal(char));
        }
    }
    Some(found)
}

/// The lengths `directive` may take at the start of `text`, in the order
/// `_strptime`'s alternation tries them.
fn candidates(directive: char, text: &[char]) -> Vec<usize> {
    let digit = |at: usize| text.get(at).is_some_and(char::is_ascii_digit);
    let is = |at: usize, set: &str| text.get(at).is_some_and(|c| set.contains(*c));
    // Each alternative: (length, whether it matches).
    let alternatives: Vec<(usize, bool)> = match directive {
        // 3[0-1]|[1-2]\d|0[1-9]|[1-9]| [1-9]
        'd' => vec![
            (2, is(0, "3") && is(1, "01")),
            (2, is(0, "12") && digit(1)),
            (2, is(0, "0") && is(1, "123456789")),
            (1, is(0, "123456789")),
            (2, is(0, " ") && is(1, "123456789")),
        ],
        // 1[0-2]|0[1-9]|[1-9]
        'm' => vec![
            (2, is(0, "1") && is(1, "012")),
            (2, is(0, "0") && is(1, "123456789")),
            (1, is(0, "123456789")),
        ],
        'y' => vec![(2, digit(0) && digit(1))],
        'Y' => vec![(4, (0..4).all(digit))],
        // 2[0-3]|[0-1]\d|\d
        'H' => vec![
            (2, is(0, "2") && is(1, "0123")),
            (2, is(0, "01") && digit(1)),
            (1, digit(0)),
        ],
        // [0-5]\d|\d
        'M' => vec![(2, is(0, "012345") && digit(1)), (1, digit(0))],
        // 6[0-1]|[0-5]\d|\d
        'S' => vec![
            (2, is(0, "6") && is(1, "01")),
            (2, is(0, "012345") && digit(1)),
            (1, digit(0)),
        ],
        _ => Vec::new(),
    };
    alternatives
        .into_iter()
        .filter(|&(_, matches)| matches)
        .map(|(length, _)| length)
        .collect()
}

/// Match `pieces` against all of `text`, filling `fields` (directive, the
/// digits it took), trying each alternative in turn as a regex would.
fn match_pieces(pieces: &[Piece], text: &[char], fields: &mut Vec<(char, String)>) -> bool {
    let Some((first, rest)) = pieces.split_first() else {
        return text.is_empty();
    };
    match first {
        Piece::Literal(char) => {
            text.first()
                .is_some_and(|got| got.to_lowercase().eq(char.to_lowercase()))
                && match_pieces(rest, &text[1..], fields)
        }
        Piece::Space => {
            let run = text.iter().take_while(|c| c.is_whitespace()).count();
            // Greedy, giving back as a regex's `\s+` does.
            (1..=run)
                .rev()
                .any(|taken| match_pieces(rest, &text[taken..], fields))
        }
        Piece::Directive(directive) => {
            for length in candidates(*directive, text) {
                fields.push((*directive, text[..length].iter().collect()));
                if match_pieces(rest, &text[length..], fields) {
                    return true;
                }
                fields.pop();
            }
            false
        }
    }
}

/// `datetime.strptime(text, format)`: the date and time `text` names, or
/// `None` if it does not match all the way or names a day there is not.
/// What the format leaves out is 1 January 1900, midnight.
pub fn parse(text: &str, format: &str) -> Option<(Date, TimeOfDay)> {
    let pieces = pieces(format)?;
    let text: Vec<char> = text.chars().collect();
    let mut fields = Vec::new();
    if !match_pieces(&pieces, &text, &mut fields) {
        return None;
    }
    let (mut year, mut month, mut day) = (1900, 1, 1);
    let (mut hour, mut minute, mut second) = (0, 0, 0);
    for (directive, digits) in fields {
        let number: u32 = digits.trim().parse().ok()?;
        match directive {
            'd' => day = number,
            'm' => month = number,
            'Y' => year = number as i32,
            // POSIX's pivot, as `_strptime`'s: 69 to 99 are the 1900s.
            'y' => year = if number <= 68 { 2000 } else { 1900 } + number as i32,
            'H' => hour = number,
            'M' => minute = number,
            'S' => second = number,
            _ => {}
        }
    }
    Some((
        Date::new(year, month, day)?,
        TimeOfDay::new(hour, minute, second)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i32, month: u32, day: u32) -> Date {
        Date::new(year, month, day).unwrap()
    }

    #[test]
    fn ordinals_round_trip_and_agree_with_python() {
        // `date(2026, 10, 1).toordinal()` and a Thursday.
        assert_eq!(date(2026, 10, 1).ordinal(), 739_890);
        assert_eq!(date(2026, 10, 1).weekday(), 3);
        assert_eq!(date(1, 1, 1).ordinal(), 1);
        for ordinal in [1, 59, 60, 365, 366, 730_000, 739_890, 3_652_059] {
            assert_eq!(Date::from_ordinal(ordinal).unwrap().ordinal(), ordinal);
        }
        assert_eq!(Date::from_ordinal(0), None);
        assert_eq!(Date::from_ordinal(3_652_060), None);
        assert_eq!(date(2024, 2, 28).add_days(1), Some(date(2024, 2, 29)));
        assert_eq!(date(9999, 12, 31).add_days(1), None);
    }

    #[test]
    fn strptime_takes_one_or_two_digits_and_refuses_what_is_no_day() {
        assert_eq!(
            parse("9-1-2026", "%d-%m-%Y"),
            Some((date(2026, 1, 9), TimeOfDay::default()))
        );
        assert_eq!(parse("31-02-2026", "%d-%m-%Y"), None);
        assert_eq!(parse("999", "%Y"), None);
        assert_eq!(parse("01-10-2026x", "%d-%m-%Y"), None);
        assert_eq!(parse("  -  -    ", "%d-%m-%Y"), None);
        // Backtracking: `111` is the 11th of January, not the 1st of month 11 short a digit.
        assert_eq!(
            parse("111", "%d%m").map(|(day, _)| (day.day, day.month)),
            Some((11, 1))
        );
        assert_eq!(
            parse("08:15:00", "%H:%M:%S").map(|(_, time)| time),
            TimeOfDay::new(8, 15, 0)
        );
        assert_eq!(parse("10:20:60", "%H:%M:%S"), None);
        assert_eq!(parse("69", "%y").map(|(day, _)| day.year), Some(1969));
        assert_eq!(parse("68", "%y").map(|(day, _)| day.year), Some(2068));
    }

    #[test]
    fn strftime_pads_all_but_the_year() {
        assert_eq!(format_date("%d-%m-%Y", date(999, 1, 1)), "01-01-999");
        assert_eq!(format_date("%y.%m.%d", date(2026, 3, 5)), "26.03.05");
        assert_eq!(
            format_time("%H:%M:%S", TimeOfDay::new(8, 5, 0).unwrap()),
            "08:05:00"
        );
    }
}
