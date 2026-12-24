//! The zones a calendar part defines, and the instants they turn its times into.
//!
//! A part names a zone and carries that zone's own rules, so a time is resolved from what the
//! sender wrote. **A rule this module does not read resolves nothing**: the time crosses as
//! the clock reading and the zone's name, because an hour that is confidently wrong is worse
//! than one that says where it was read.

use super::Moment;
use super::time::{
    self, DAY, Duration, Form, Stamp, civil, days_from_civil, days_in, offset, weekday,
};

/// One zone, as the part defines it.
#[derive(Debug, Default)]
pub(super) struct Zone {
    pub(super) name: String,
    observances: Vec<Observance>,
}

/// One stretch of standard or daylight time: when it begins, and what it moves the clock by.
#[derive(Debug, Default)]
struct Observance {
    start: Option<i64>,
    from: Option<i64>,
    to: Option<i64>,
    rule: Option<Rule>,
    dates: Vec<i64>,
    /// It is written in a form this module does not read.
    unread: bool,
}

/// A yearly onset. The only recurrence a zone's change is written with in practice.
#[derive(Debug)]
struct Rule {
    month: Option<u32>,
    /// Which weekday, and its place in the month: `(1, 2)` is the second Monday, `(0, -1)`
    /// the last Sunday, and a place of zero the first one among `days`.
    weekday: Option<(i64, i64)>,
    days: Vec<u32>,
    until: Option<Stamp>,
}

impl Zone {
    pub(super) fn begin(&mut self) {
        self.observances.push(Observance::default());
    }

    pub(super) fn take(&mut self, name: &str, value: &str) {
        let Some(o) = self.observances.last_mut() else {
            return;
        };
        match name {
            "DTSTART" => o.start = Stamp::parse(value, None).map(|s| s.wall),
            "TZOFFSETFROM" => o.from = offset(value),
            "TZOFFSETTO" => o.to = offset(value),
            "RRULE" => {
                o.rule = Rule::parse(value);
                o.unread |= o.rule.is_none();
            }
            "RDATE" => o.dates.extend(
                value
                    .split(',')
                    .filter_map(|d| Stamp::parse(d.trim(), None))
                    .map(|s| s.wall),
            ),
            _ => {}
        }
    }

    /// The offset in force at a clock reading, or `None` where the definition does not say.
    fn offset_at(&self, wall: i64) -> Option<i64> {
        let mut latest: Option<(i64, i64, i64)> = None;
        let mut earliest: Option<(i64, i64)> = None;
        for o in &self.observances {
            let (Some(start), Some(from), Some(to), false) = (o.start, o.from, o.to, o.unread)
            else {
                return None;
            };
            if earliest.is_none_or(|(at, _)| start < at) {
                earliest = Some((start, from));
            }
            if let Some(onset) = o.last_onset(wall, start, from)
                && latest.is_none_or(|(at, ..)| onset > at)
            {
                latest = Some((onset, from, to));
            }
        }
        match latest {
            // A reading the clock skipped over is read by the offset before the change.
            Some((onset, from, to)) if to > from && wall - onset < to - from => Some(from),
            Some((_, _, to)) => Some(to),
            // Before the first change it lists, the zone is on whatever that change left.
            None => earliest.map(|(_, from)| from),
        }
    }
}

impl Observance {
    /// The latest time at or before `wall` this observance began.
    fn last_onset(&self, wall: i64, start: i64, from: i64) -> Option<i64> {
        let mut last = (start <= wall).then_some(start);
        for date in &self.dates {
            if *date <= wall && last.is_none_or(|l| *date > l) {
                last = Some(*date);
            }
        }
        if let Some(rule) = &self.rule {
            // This year's change, or last year's where this year's has not come yet — or, past
            // the rule's own end, the one in the year it ended.
            let ended = rule.until.as_ref().map(|u| civil(u.wall).0);
            let onset = [Some(civil(wall).0), ended]
                .into_iter()
                .flatten()
                .flat_map(|year| [year, year - 1])
                .filter_map(|year| rule.onset(year, start))
                .find(|onset| (start..=wall).contains(onset) && rule.reaches(*onset, from));
            last = last.max(onset);
        }
        last
    }
}

impl Rule {
    fn parse(value: &str) -> Option<Self> {
        let mut rule = Self {
            month: None,
            weekday: None,
            days: Vec::new(),
            until: None,
        };
        let mut yearly = false;
        for part in value.split(';').filter(|p| !p.is_empty()) {
            let (key, value) = part.split_once('=')?;
            match key.trim().to_ascii_uppercase().as_str() {
                "FREQ" => yearly = value.eq_ignore_ascii_case("YEARLY"),
                "INTERVAL" if value == "1" => {}
                "WKST" => {}
                "BYMONTH" => {
                    let month = value.parse().ok()?;
                    days_in(2000, month)?;
                    rule.month = Some(month);
                }
                "BYDAY" => {
                    let split = value.len().checked_sub(2)?;
                    let place = value.get(..split)?;
                    let day = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"]
                        .iter()
                        .position(|d| value.get(split..).is_some_and(|v| v == *d))?;
                    let place = match place {
                        "" => 0,
                        place => place.parse::<i64>().ok()?,
                    };
                    if !(-5..=5).contains(&place) {
                        return None;
                    }
                    rule.weekday = Some((i64::try_from(day).ok()?, place));
                }
                "BYMONTHDAY" => {
                    for day in value.split(',') {
                        rule.days
                            .push(day.parse().ok().filter(|d| (1..=31).contains(d))?);
                    }
                }
                "UNTIL" => rule.until = Some(Stamp::parse(value, None)?),
                // A count, a week number, a second interval: legal, unseen, and not guessed at.
                _ => return None,
            }
        }
        // A weekday with no place in the month needs the days it may fall on.
        let placed = !matches!(rule.weekday, Some((_, 0))) || !rule.days.is_empty();
        (yearly && placed).then_some(rule)
    }

    /// When the change falls in `year`, at the time of day it first did.
    fn onset(&self, year: i64, start: i64) -> Option<i64> {
        let (_, start_month, start_day) = civil(start);
        let month = self.month.unwrap_or(start_month);
        let length = days_in(year, month)?;
        let first = days_from_civil(year, month, 1);
        let on = |day: u32| (day <= length).then(|| first + i64::from(day) - 1);
        let days = match self.weekday {
            None => on(self.days.first().copied().unwrap_or(start_day))?,
            Some((day, 0)) => self
                .days
                .iter()
                .filter_map(|d| on(*d))
                .find(|d| weekday(*d) == day)?,
            Some((day, place)) if place > 0 => {
                let ahead = (day - weekday(first)).rem_euclid(7);
                first + ahead + (place - 1) * 7
            }
            Some((day, place)) => {
                let end = first + i64::from(length) - 1;
                let back = (weekday(end) - day).rem_euclid(7);
                end - back + (place + 1) * 7
            }
        };
        (first..first + i64::from(length))
            .contains(&days)
            .then_some(days * DAY + start.rem_euclid(DAY))
    }

    /// Whether the rule still runs at `onset`, a reading of the clock before the change.
    fn reaches(&self, onset: i64, from: i64) -> bool {
        self.until.as_ref().is_none_or(|until| match until.form {
            Form::Utc => onset - from <= until.wall,
            Form::Date => onset < until.wall + DAY,
            _ => onset <= until.wall,
        })
    }
}

/// The moment a stamp names, as far as the part's own definitions settle it.
pub(super) fn resolve(stamp: &Stamp, zones: &[Zone]) -> Moment {
    match &stamp.form {
        Form::Date => Moment::Day(stamp.wall),
        Form::Utc => Moment::Instant(stamp.wall),
        Form::Floating => Moment::Local {
            millis: stamp.wall,
            zone: None,
        },
        Form::Zoned(name) => zones
            .iter()
            .find(|z| z.name == *name)
            .and_then(|z| z.offset_at(stamp.wall))
            .map_or_else(
                || Moment::Local {
                    millis: stamp.wall,
                    zone: Some(name.clone()),
                },
                |offset| Moment::Instant(stamp.wall - offset),
            ),
    }
}

/// The moment `length` after `start`: its days by the clock, and the rest by elapsed time.
pub(super) fn after(start: &Stamp, length: &Duration, zones: &[Zone]) -> Moment {
    let days = Stamp {
        wall: start.wall + length.days * time::DAY,
        form: start.form.clone(),
    };
    match resolve(&days, zones) {
        Moment::Instant(m) => Moment::Instant(m + length.millis),
        Moment::Local { millis, zone } => Moment::Local {
            millis: millis + length.millis,
            zone,
        },
        day @ Moment::Day(_) => day,
    }
}
