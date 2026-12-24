//! Dates, times and durations, as iCalendar writes them.

const SECOND: i64 = 1_000;
pub(super) const DAY: i64 = 86_400 * SECOND;

/// A date or a date-time, before its zone is resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Stamp {
    /// The clock reading, as the milliseconds it would be in UTC.
    pub(super) wall: i64,
    pub(super) form: Form,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Form {
    Date,
    Utc,
    Zoned(String),
    Floating,
}

impl Stamp {
    /// `YYYYMMDD`, `YYYYMMDDTHHMMSS`, or the second with a trailing `Z`.
    pub(super) fn parse(value: &str, zone: Option<&str>) -> Option<Self> {
        let (date, clock) = match value.split_once(['T', 't']) {
            Some((date, clock)) => (date, Some(clock)),
            None => (value, None),
        };
        let [year, month, day] = digits(date, [4, 2, 2])?;
        let month = u32::try_from(month).ok()?;
        let day = u32::try_from(day).ok()?;
        if day == 0 || day > days_in(year, month)? {
            return None;
        }
        let midnight = days_from_civil(year, month, day) * DAY;
        let Some(clock) = clock else {
            return Some(Self {
                wall: midnight,
                form: Form::Date,
            });
        };
        let (clock, utc) = match clock.strip_suffix(['Z', 'z']) {
            Some(clock) => (clock, true),
            None => (clock, false),
        };
        let [hour, minute, second] = digits(clock, [2, 2, 2])?;
        // Sixty is a leap second, which the format allows and the epoch count folds.
        if hour > 23 || minute > 59 || second > 60 {
            return None;
        }
        Some(Self {
            wall: midnight + ((hour * 60 + minute) * 60 + second) * SECOND,
            form: match zone.map(str::trim).filter(|z| !z.is_empty()) {
                _ if utc => Form::Utc,
                Some(zone) => Form::Zoned(zone.to_owned()),
                None => Form::Floating,
            },
        })
    }
}

/// A run of digits cut into fields of the given widths, using all of it.
fn digits<const N: usize>(value: &str, widths: [usize; N]) -> Option<[i64; N]> {
    if value.len() != widths.iter().sum::<usize>() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut out = [0; N];
    let mut at = 0;
    for (field, width) in out.iter_mut().zip(widths) {
        *field = value[at..at + width].parse().ok()?;
        at += width;
    }
    Some(out)
}

/// A length of time: whole days, which follow the clock across a zone's change, and the rest,
/// which does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Duration {
    pub(super) days: i64,
    pub(super) millis: i64,
}

/// `P1W`, `P1DT2H30M`. A negative one is no length an event can have.
pub(super) fn duration(value: &str) -> Option<Duration> {
    let rest = value.strip_prefix('+').unwrap_or(value).strip_prefix('P')?;
    let mut out = Duration { days: 0, millis: 0 };
    let mut number = String::new();
    let mut clock = false;
    for c in rest.chars() {
        if c.is_ascii_digit() {
            // Nine digits of the largest unit stay far inside the arithmetic below.
            if number.len() >= 9 {
                return None;
            }
            number.push(c);
            continue;
        }
        if c == 'T' && number.is_empty() && !clock {
            clock = true;
            continue;
        }
        let n: i64 = number.parse().ok()?;
        number.clear();
        match (c, clock) {
            ('W', false) => out.days += n * 7,
            ('D', false) => out.days += n,
            ('H', true) => out.millis += n * 3_600 * SECOND,
            ('M', true) => out.millis += n * 60 * SECOND,
            ('S', true) => out.millis += n * SECOND,
            _ => return None,
        }
        // One of each unit at most is legal; a longer run is refused before it can add up.
        if out.days > 10_000_000_000 || out.millis > 10_000_000_000_000_000 {
            return None;
        }
    }
    number.is_empty().then_some(out)
}

/// `+HHMM` or `-HHMMSS`, in milliseconds.
pub(super) fn offset(value: &str) -> Option<i64> {
    let (sign, rest) = match value.as_bytes().first()? {
        b'+' => (1, &value[1..]),
        b'-' => (-1, &value[1..]),
        _ => return None,
    };
    let [h, m, s] = match rest.len() {
        4 => {
            let [h, m] = digits(rest, [2, 2])?;
            [h, m, 0]
        }
        _ => digits(rest, [2, 2, 2])?,
    };
    Some(sign * ((h * 60 + m) * 60 + s) * SECOND)
}

/// Days since 1970-01-01 in the proleptic Gregorian calendar.
pub(super) fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The year, month and day a wall-clock time falls on.
pub(super) fn civil(wall: i64) -> (i64, u32, u32) {
    let days = wall.div_euclid(DAY) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (
        year,
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
    )
}

/// The day of the week, Sunday first.
pub(super) fn weekday(days: i64) -> i64 {
    (days + 4).rem_euclid(7)
}

/// How many days a month has, or `None` where there is no such month.
pub(super) fn days_in(year: i64, month: u32) -> Option<u32> {
    Some(match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    })
}
