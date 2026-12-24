//! FR-45 — the event one invitation describes, read out of its iCalendar part.
//!
//! **One message's own part, read for display.** Nothing here is a calendar: no store, no
//! sync, no second event, and no response, which would be an outbound message.
//!
//! # Every byte is the sender's
//!
//! So nothing fails loudly (NFR-19): what cannot be read is left out, and a part that says
//! nothing is `None`, which leaves the message exactly as it was without this module. The
//! part is read once, line by line, and L-45 bounds it. The strings are **raw**: whoever shows
//! one normalizes it first, as NFR-54 requires of a subject.
//!
//! # Times
//!
//! A time is resolved to an instant wherever the part says enough to do it: UTC, or a zone the
//! part itself defines. A name with no definition is handed on beside the wall-clock time
//! rather than guessed at, because the zone database is the platform's and not this crate's.

use crate::select::PartDescriptor;
use sift_foundation::limits::L45_CALENDAR_PART_BYTES;

mod time;
mod zone;

use time::{Stamp, duration};
use zone::Zone;

/// What the organizer sent the message to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Request,
    /// A request that revises one already sent.
    Update,
    Cancellation,
}

/// A point the event starts or ends at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moment {
    /// Milliseconds since the epoch.
    Instant(i64),
    /// A whole day, as the milliseconds of its midnight **in UTC**. It belongs to no zone, so
    /// it is never converted to one.
    Day(i64),
    /// A wall-clock time, as the milliseconds it would be in UTC, and the name of the zone it
    /// was written in. No name is a floating time: the same clock reading wherever it is read.
    Local { millis: i64, zone: Option<String> },
}

impl Moment {
    /// The number each form carries, comparable only between two moments of one form.
    #[must_use]
    pub const fn millis(&self) -> i64 {
        match self {
            Self::Instant(m) | Self::Day(m) | Self::Local { millis: m, .. } => *m,
        }
    }
}

/// Who called the event, as the part or the provider names them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Organizer {
    pub name: Option<String>,
    pub address: Option<String>,
}

/// One invitation's event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invitation {
    pub kind: Kind,
    pub title: Option<String>,
    pub location: Option<String>,
    pub organizer: Organizer,
    pub start: Option<Moment>,
    /// The end — for a whole-day event, its **last day** rather than the day after it, which
    /// is how both sources write one. `None` where nothing after the start was stated.
    pub end: Option<Moment>,
    /// The event repeats, and `start` is its first occurrence.
    pub repeats: bool,
}

/// The part an invitation is read from, where the structure lists one within L-45.
///
/// By its declared type alone, `text/calendar` before `application/ics`: an invitation
/// commonly carries both, and the first is the one the standard names.
#[must_use]
pub fn calendar_part(parts: &[PartDescriptor]) -> Option<&PartDescriptor> {
    ["text/calendar", "application/ics"]
        .iter()
        .find_map(|wanted| {
            parts.iter().find(|p| {
                p.media_type.eq_ignore_ascii_case(wanted) && p.size <= L45_CALENDAR_PART_BYTES
            })
        })
}

/// Read a calendar part.
///
/// `None` where it is past L-45, or is not an organizer's request or cancellation: a reply, a
/// published calendar and a lone `.ics` file are attachments, and calling one an invitation
/// would be untrue.
#[must_use]
pub fn parse(bytes: &[u8]) -> Option<Invitation> {
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > L45_CALENDAR_PART_BYTES {
        return None;
    }
    let mut read = Read::default();
    let mut take = |line: &[u8]| {
        if let Some(property) = Property::of(&String::from_utf8_lossy(line)) {
            read.take(&property);
        }
    };
    // One content line at a time, with its folds joined — as bytes, because a fold may fall
    // inside a character.
    let mut line = Vec::new();
    for raw in bytes.split(|b| *b == b'\n') {
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        if let Some((b' ' | b'\t', rest)) = raw.split_first() {
            line.extend_from_slice(rest);
        } else {
            take(&line);
            line.clear();
            line.extend_from_slice(raw);
        }
    }
    take(&line);
    read.finish()
}

/// One content line: a name, its parameters, and its value.
struct Property<'a> {
    name: String,
    parameters: Vec<(String, &'a str)>,
    value: &'a str,
}

impl<'a> Property<'a> {
    fn of(line: &'a str) -> Option<Self> {
        // A quoted parameter value may hold either separator, so neither is searched for
        // without knowing whether a quote is open.
        let mut quoted = false;
        let mut cuts = Vec::new();
        let mut colon = None;
        for (at, c) in line.char_indices() {
            match c {
                '"' => quoted = !quoted,
                ';' if !quoted => cuts.push(at),
                ':' if !quoted => {
                    colon = Some(at);
                    break;
                }
                _ => {}
            }
        }
        let colon = colon?;
        cuts.push(colon);
        let name = line[..cuts[0]].trim().trim_start_matches('\u{feff}');
        let parameters = cuts
            .windows(2)
            .filter_map(|w| line[w[0] + 1..w[1]].split_once('='))
            .map(|(k, v)| (k.trim().to_ascii_uppercase(), v.trim().trim_matches('"')))
            .collect();
        Some(Self {
            name: name.to_ascii_uppercase(),
            parameters,
            value: &line[colon + 1..],
        })
    }

    fn parameter(&self, name: &str) -> Option<&'a str> {
        self.parameters
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| *v)
    }
}

/// A text value with its escapes undone, or `None` where nothing is left. A line break
/// becomes a space: every value here is shown on one line.
fn text(value: &str) -> Option<String> {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n' | 'N') => out.push(' '),
                Some(other) => out.push(other),
                None => {}
            },
            _ => out.push(c),
        }
    }
    let out = out.trim();
    (!out.is_empty()).then(|| out.to_owned())
}

#[derive(Default)]
struct Event {
    title: Option<String>,
    location: Option<String>,
    organizer: Organizer,
    start: Option<Stamp>,
    end: Option<Stamp>,
    duration: Option<time::Duration>,
    sequence: u64,
    cancelled: bool,
    repeats: bool,
    /// It revises one occurrence of a repeating event, rather than being the event.
    occurrence: bool,
}

#[derive(Default)]
struct Read {
    /// The components open now, outermost first.
    open: Vec<String>,
    method: Option<String>,
    event: Option<Event>,
    current: Option<Event>,
    zones: Vec<Zone>,
}

impl Read {
    fn take(&mut self, p: &Property<'_>) {
        match p.name.as_str() {
            "BEGIN" => {
                let name = p.value.trim().to_ascii_uppercase();
                match (self.open.as_slice(), name.as_str()) {
                    ([_], "VEVENT") => self.current = Some(Event::default()),
                    ([_], "VTIMEZONE") => self.zones.push(Zone::default()),
                    ([_, zone], "STANDARD" | "DAYLIGHT") if zone == "VTIMEZONE" => {
                        if let Some(zone) = self.zones.last_mut() {
                            zone.begin();
                        }
                    }
                    _ => {}
                }
                self.open.push(name);
            }
            "END" => {
                self.open.pop();
                if self.open.len() == 1
                    && let Some(event) = self.current.take()
                {
                    // The event itself over any one occurrence of it, and the first over the
                    // rest: a part describes one event, and every other entry is a detail of it.
                    let better = match &self.event {
                        None => true,
                        Some(held) => held.occurrence && !event.occurrence,
                    };
                    if better {
                        self.event = Some(event);
                    }
                }
            }
            name => match self.open.as_slice() {
                [_] if name == "METHOD" => self.method = Some(p.value.trim().to_ascii_uppercase()),
                // Directly inside the event only: an alarm inside it has a duration and a
                // description of its own.
                [_, inside] if inside == "VEVENT" => {
                    if let Some(event) = &mut self.current {
                        event.take(p);
                    }
                }
                [_, inside] if inside == "VTIMEZONE" && name == "TZID" => {
                    if let Some(zone) = self.zones.last_mut() {
                        zone.name = p.value.trim().to_owned();
                    }
                }
                [_, inside, _] if inside == "VTIMEZONE" => {
                    if let Some(zone) = self.zones.last_mut() {
                        zone.take(name, p.value.trim());
                    }
                }
                _ => {}
            },
        }
    }

    fn finish(self) -> Option<Invitation> {
        let event = self.event?;
        let kind = match self.method?.as_str() {
            "CANCEL" => Kind::Cancellation,
            "REQUEST" if event.cancelled => Kind::Cancellation,
            "REQUEST" if event.sequence > 0 => Kind::Update,
            "REQUEST" => Kind::Request,
            _ => return None,
        };
        if event.title.is_none() && event.start.is_none() {
            return None;
        }
        let start = event.start.as_ref().map(|s| zone::resolve(s, &self.zones));
        let end = match (&event.start, &event.end, &event.duration) {
            (_, Some(end), _) => Some(zone::resolve(end, &self.zones)),
            (Some(start), None, Some(length)) => Some(zone::after(start, length, &self.zones)),
            _ => None,
        };
        Some(Invitation {
            kind,
            title: event.title,
            location: event.location,
            organizer: event.organizer,
            end: shown_end(start.as_ref(), end),
            start,
            repeats: event.repeats,
        })
    }
}

/// How far apart two clocks can read at one instant: twelve hours behind UTC to fourteen ahead.
const CLOCKS_APART: i64 = 26 * 60 * 60 * 1000;

/// The end as it is shown: a whole-day event's last day rather than the day after it, and
/// nothing where it is **known** not to be after the start.
///
/// Two times on clocks this crate cannot relate are each shown as written (D-131), so an end
/// that merely reads earlier is kept, unless no two clocks are far enough apart to explain it.
#[must_use]
pub fn shown_end(start: Option<&Moment>, end: Option<Moment>) -> Option<Moment> {
    let start = start?;
    let end = match end? {
        Moment::Day(m) => Moment::Day(m - time::DAY),
        other => other,
    };
    // Beside a time, a last day runs to its midnight; beside a first day, it is a later one.
    let until = match (start, &end) {
        (Moment::Instant(_) | Moment::Local { .. }, Moment::Day(m)) => m + time::DAY,
        _ => end.millis(),
    };
    let apart = match (start, &end) {
        (Moment::Local { zone: a, .. }, Moment::Local { zone: b, .. }) if a != b => CLOCKS_APART,
        (Moment::Instant(_), Moment::Local { .. } | Moment::Day(_))
        | (Moment::Local { .. } | Moment::Day(_), Moment::Instant(_)) => CLOCKS_APART,
        // One clock, or a date, which is read on whichever clock is beside it.
        _ => 0,
    };
    (until + apart > start.millis()).then_some(end)
}

impl Event {
    fn take(&mut self, p: &Property<'_>) {
        let stamp = || Stamp::parse(p.value.trim(), p.parameter("TZID"));
        match p.name.as_str() {
            "SUMMARY" => self.title = text(p.value),
            "LOCATION" => self.location = text(p.value),
            "ORGANIZER" => {
                let value = p.value.trim();
                let address = match value.get(..7) {
                    Some(scheme) if scheme.eq_ignore_ascii_case("mailto:") => &value[7..],
                    _ => value,
                };
                self.organizer = Organizer {
                    name: p.parameter("CN").and_then(text),
                    // An organizer may be named by something that is not an address, and that
                    // is not shown as one.
                    address: address.contains('@').then(|| address.to_owned()),
                };
            }
            "DTSTART" => self.start = stamp(),
            "DTEND" => self.end = stamp(),
            "DURATION" => self.duration = duration(p.value.trim()),
            "SEQUENCE" => self.sequence = p.value.trim().parse().unwrap_or(0),
            "STATUS" => self.cancelled = p.value.trim().eq_ignore_ascii_case("CANCELLED"),
            "RRULE" | "RDATE" => self.repeats = true,
            "RECURRENCE-ID" => self.occurrence = true,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
