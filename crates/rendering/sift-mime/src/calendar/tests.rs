use super::*;

/// 2026-03-10 00:00 UTC.
const MARCH_10: i64 = 1_773_100_800_000;
const HOUR: i64 = 3_600_000;

const NEW_YORK: &str = "BEGIN:VTIMEZONE\nTZID:America/New_York\n\
BEGIN:DAYLIGHT\nTZOFFSETFROM:-0500\nTZOFFSETTO:-0400\nDTSTART:19700308T020000\n\
RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\nEND:DAYLIGHT\n\
BEGIN:STANDARD\nTZOFFSETFROM:-0400\nTZOFFSETTO:-0500\nDTSTART:19701101T020000\n\
RRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\nEND:STANDARD\nEND:VTIMEZONE\n";

fn wrapped(method: &str, before: &str, event: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\nVERSION:2.0\nMETHOD:{method}\n{before}BEGIN:VEVENT\n{event}\nEND:VEVENT\nEND:VCALENDAR\n"
    )
}

fn read(method: &str, before: &str, event: &str) -> Option<Invitation> {
    parse(wrapped(method, before, event).as_bytes())
}

fn starts(zones: &str, start: &str) -> Moment {
    read("REQUEST", zones, &format!("SUMMARY:x\nDTSTART{start}"))
        .expect("read")
        .start
        .expect("a start")
}

#[test]
fn a_request_reads_whole() {
    let raw = wrapped(
        "REQUEST",
        NEW_YORK,
        "ORGANIZER;CN=\"Doe, Jane: Ops\":mailto:jane@example.invalid\n\
         DTSTART;TZID=America/New_York:20260310T090000\n\
         DTEND;TZID=America/New_York:20260310T100000\n\
         SUMMARY:Planning\\, part two\\nand more\n\
         LOCATION:Room 4\\; upstairs\n\
         BEGIN:VALARM\nDURATION:PT5M\nSUMMARY:Alarm\nEND:VALARM",
    )
    .replace('\n', "\r\n");
    assert_eq!(
        parse(raw.as_bytes()),
        Some(Invitation {
            kind: Kind::Request,
            title: Some("Planning, part two and more".into()),
            location: Some("Room 4; upstairs".into()),
            organizer: Organizer {
                name: Some("Doe, Jane: Ops".into()),
                address: Some("jane@example.invalid".into()),
            },
            // Two days after the clocks changed: four hours behind, not five.
            start: Some(Moment::Instant(MARCH_10 + 13 * HOUR)),
            end: Some(Moment::Instant(MARCH_10 + 14 * HOUR)),
            repeats: false,
        })
    );
}

#[test]
fn the_kind_is_the_method_then_the_sequence_then_the_status() {
    let kind = |method, event: &str| {
        read(
            method,
            "",
            &format!("SUMMARY:x\nDTSTART:20260310T090000Z\n{event}"),
        )
        .map(|i| i.kind)
    };
    assert_eq!(kind("REQUEST", "SEQUENCE:0"), Some(Kind::Request));
    assert_eq!(kind("request", "SEQUENCE:2"), Some(Kind::Update));
    assert_eq!(kind("CANCEL", "SEQUENCE:2"), Some(Kind::Cancellation));
    assert_eq!(
        kind("REQUEST", "SEQUENCE:2\nSTATUS:CANCELLED"),
        Some(Kind::Cancellation)
    );
    // Somebody's answer, a published calendar, and a counter-proposal are not invitations.
    for method in ["REPLY", "PUBLISH", "COUNTER", ""] {
        assert_eq!(kind(method, "SEQUENCE:0"), None, "{method}");
    }
    assert_eq!(
        parse(b"BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:x\nEND:VEVENT\nEND:VCALENDAR"),
        None,
        "a calendar that states no method was called an invitation"
    );
}

#[test]
fn a_time_is_resolved_by_the_parts_own_zone_on_either_side_of_its_change() {
    let at = |start: &str| starts(NEW_YORK, &format!(";TZID=America/New_York:{start}"));
    // Standard time: five hours behind.
    assert_eq!(
        at("20260307T090000"),
        Moment::Instant(MARCH_10 - 72 * HOUR + 14 * HOUR)
    );
    // The last minute before the change on 2026-03-08, and the first after it.
    let change = MARCH_10 - 48 * HOUR + 7 * HOUR;
    assert_eq!(at("20260308T015900"), Moment::Instant(change - 60_000));
    assert_eq!(at("20260308T030000"), Moment::Instant(change));
    // A reading the clock skipped is read by the offset before the change.
    assert_eq!(at("20260308T023000"), Moment::Instant(change + HOUR / 2));
    // Back to standard on 2026-11-01.
    let november = 1_793_491_200_000;
    assert_eq!(
        at("20261101T000000"),
        Moment::Instant(november + 4 * HOUR),
        "still daylight time"
    );
    assert_eq!(
        at("20261101T030000"),
        Moment::Instant(november + 8 * HOUR),
        "standard time again"
    );
}

#[test]
fn the_other_ways_a_zone_is_written_are_read() {
    let zone = |rule: &str| {
        format!(
            "BEGIN:VTIMEZONE\nTZID:Z\nBEGIN:STANDARD\nDTSTART:16010101T030000\n\
             TZOFFSETFROM:+0200\nTZOFFSETTO:+0100\n\
             RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\nEND:STANDARD\n\
             BEGIN:DAYLIGHT\nDTSTART:16010101T020000\nTZOFFSETFROM:+0100\nTZOFFSETTO:+0200\n\
             {rule}\nEND:DAYLIGHT\nEND:VTIMEZONE\n"
        )
    };
    let june = 1_781_481_600_000; // 2026-06-15
    let at = |zones: &str| starts(zones, ";TZID=Z:20260615T120000");
    let summer = Moment::Instant(june + 10 * HOUR);
    for rule in [
        "RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=3",
        "RRULE:FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=25,26,27,28,29,30,31;BYDAY=SU",
        "RRULE:FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=29",
        "RDATE:20250330T020000,20260329T020000",
    ] {
        assert_eq!(at(&zone(rule)), summer, "{rule}");
    }
    // A rule that ended before the event leaves the other observance in force.
    assert_eq!(
        at(&zone(
            "RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3;UNTIL=20200329T010000Z"
        )),
        Moment::Instant(june + 11 * HOUR)
    );
    // One this module does not read resolves nothing rather than something wrong.
    for rule in [
        "RRULE:FREQ=MONTHLY;BYDAY=1SU",
        "RRULE:FREQ=YEARLY;COUNT=3",
        "RRULE:FREQ=YEARLY;BYMONTH=13;BYDAY=1SU",
        "RRULE:FREQ=YEARLY;BYDAY=\u{e9}",
    ] {
        assert_eq!(
            at(&zone(rule)),
            Moment::Local {
                millis: june + 12 * HOUR,
                zone: Some("Z".into())
            },
            "{rule}"
        );
    }
}

#[test]
fn a_time_with_no_defined_zone_keeps_its_clock_reading_and_its_zones_name() {
    let nine = MARCH_10 + 9 * HOUR;
    assert_eq!(starts("", ":20260310T090000Z"), Moment::Instant(nine));
    assert_eq!(
        starts("", ":20260310T090000"),
        Moment::Local {
            millis: nine,
            zone: None
        }
    );
    assert_eq!(
        starts(NEW_YORK, ";TZID=\"Tokyo Standard Time\":20260310T090000"),
        Moment::Local {
            millis: nine,
            zone: Some("Tokyo Standard Time".into())
        }
    );
}

#[test]
fn a_whole_day_event_ends_on_its_last_day() {
    let span = |end: &str| {
        let i = read(
            "REQUEST",
            "",
            &format!("SUMMARY:x\nDTSTART;VALUE=DATE:20260310\n{end}"),
        )
        .expect("read");
        (i.start, i.end)
    };
    let first = Some(Moment::Day(MARCH_10));
    assert_eq!(span("DTEND;VALUE=DATE:20260311"), (first.clone(), None));
    assert_eq!(span("DURATION:P1D"), (first.clone(), None));
    assert_eq!(span(""), (first.clone(), None));
    let third = Some(Moment::Day(MARCH_10 + 48 * HOUR));
    assert_eq!(
        span("DTEND;VALUE=DATE:20260313"),
        (first.clone(), third.clone())
    );
    assert_eq!(span("DURATION:P3D"), (first, third));
}

#[test]
fn an_end_is_a_length_after_the_start_and_never_before_it() {
    let end = |rest: &str| {
        read(
            "REQUEST",
            NEW_YORK,
            &format!("SUMMARY:x\nDTSTART;TZID=America/New_York:20260307T120000\n{rest}"),
        )
        .expect("read")
        .end
    };
    let noon = MARCH_10 - 72 * HOUR + 17 * HOUR;
    assert_eq!(
        end("DURATION:PT1H30M"),
        Some(Moment::Instant(noon + 5_400_000))
    );
    // A day by the clock is twenty-three hours across the change.
    assert_eq!(end("DURATION:P1D"), Some(Moment::Instant(noon + 23 * HOUR)));
    for refused in [
        "DTEND:20260307T120000Z",
        "DTEND;VALUE=DATE:20260306",
        "DURATION:-PT1H",
        "DURATION:PT",
        "DURATION:P99999999999D",
        "DURATION:P1M",
        "DTEND:nonsense",
    ] {
        assert_eq!(end(refused), None, "{refused}");
    }
}

/// D-131: a time that cannot be resolved is shown as written, so it is not dropped for reading
/// earlier than a time on another clock.
#[test]
fn an_end_on_another_clock_is_kept_unless_no_clock_could_put_it_after_the_start() {
    let clock = |hours: i64, zone: Option<&str>| Moment::Local {
        millis: MARCH_10 + hours * HOUR,
        zone: zone.map(str::to_owned),
    };
    let instant = |hours: i64| Moment::Instant(MARCH_10 + hours * HOUR);
    let day = |hours: i64| Moment::Day(MARCH_10 + hours * HOUR);
    for (start, end) in [
        // A flight that lands before it left, by the clocks at each end.
        (clock(17, Some("Tokyo")), clock(11, Some("Honolulu"))),
        (clock(17, Some("Tokyo")), clock(11, None)),
        (instant(13), clock(9, Some("Nowhere"))),
        (clock(18, Some("Nowhere")), instant(13)),
        (instant(27), clock(2, Some("Nowhere"))),
    ] {
        assert_eq!(shown_end(Some(&start), Some(end.clone())), Some(end));
    }
    // A last day beside a time, stated as the day after it.
    assert_eq!(shown_end(Some(&instant(17)), Some(day(48))), Some(day(24)));
    assert_eq!(
        shown_end(Some(&clock(17, Some("Tokyo"))), Some(day(24))),
        Some(day(0))
    );
    for (start, end) in [
        (clock(17, Some("Tokyo")), clock(11, Some("Tokyo"))),
        (clock(17, None), clock(17, None)),
        (clock(17, None), day(0)),
        (instant(13), instant(13)),
        (instant(28), clock(2, Some("Nowhere"))),
        (clock(17, Some("Tokyo")), clock(-9, Some("Honolulu"))),
        (instant(50), day(24)),
    ] {
        assert_eq!(shown_end(Some(&start), Some(end)), None, "{start:?}");
    }
}

#[test]
fn a_repeating_event_says_so_and_is_read_from_the_event_not_one_occurrence() {
    let i = read(
        "REQUEST",
        "",
        "RECURRENCE-ID:20260317T090000Z\nSUMMARY:Moved\nDTSTART:20260317T100000Z\nEND:VEVENT\n\
         BEGIN:VEVENT\nSUMMARY:Weekly\nDTSTART:20260310T090000Z\nRRULE:FREQ=WEEKLY",
    )
    .expect("read");
    assert_eq!(i.title.as_deref(), Some("Weekly"));
    assert!(i.repeats);
    // An occurrence sent on its own is what the message is about.
    let one = read(
        "CANCEL",
        "",
        "RECURRENCE-ID:20260317T090000Z\nSUMMARY:Weekly\nDTSTART:20260317T090000Z",
    )
    .expect("read");
    assert!(!one.repeats);
}

#[test]
fn folded_lines_join_even_inside_a_character() {
    let mut raw = b"BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nSUMMARY:caf\xc3".to_vec();
    raw.extend_from_slice(b"\r\n \xa9 at\r\n\t noon\r\nEND:VEVENT\r\nEND:VCALENDAR");
    let i = parse(&raw).expect("read");
    assert_eq!(i.title.as_deref(), Some("caf\u{e9} at noon"));
}

#[test]
fn an_organizer_that_is_not_an_address_is_not_shown_as_one() {
    let organizer = |line: &str| {
        read("REQUEST", "", &format!("SUMMARY:x\n{line}"))
            .expect("read")
            .organizer
    };
    assert_eq!(
        organizer("ORGANIZER:MAILTO:a@example.invalid").address,
        Some("a@example.invalid".into())
    );
    assert_eq!(
        organizer("ORGANIZER;CN=Someone:urn:uuid:1"),
        Organizer {
            name: Some("Someone".into()),
            address: None
        }
    );
}

#[test]
fn hostile_parts_are_nothing_and_never_a_panic() {
    for raw in [
        "",
        ":",
        "BEGIN:VCALENDAR",
        "END:VEVENT\nEND:VCALENDAR\nMETHOD:REQUEST",
        "BEGIN:VCALENDAR\nMETHOD:REQUEST\nBEGIN:VEVENT\nEND:VEVENT\nEND:VCALENDAR",
        " \n \n;;;=:\n\"",
    ] {
        assert_eq!(parse(raw.as_bytes()), None, "{raw:?}");
    }
    let dates = [
        "20260230",
        "20261301",
        "00000000",
        "99991231T235960Z",
        "2026031\u{e9}",
        "20260310T250000",
        "T",
        "\u{e9}T\u{e9}",
    ];
    for date in dates {
        let _ = read("REQUEST", NEW_YORK, &format!("SUMMARY:x\nDTSTART:{date}"));
    }
    assert_eq!(
        read("REQUEST", "", "SUMMARY:x\nDTSTART:20260230")
            .expect("read")
            .start,
        None,
        "a day that does not exist became one that does"
    );
}

#[test]
fn a_part_past_l45_is_not_read() {
    let limit = usize::try_from(L45_CALENDAR_PART_BYTES).expect("fits");
    let mut raw = wrapped("REQUEST", "", "SUMMARY:x\nDTSTART:20260310T090000Z").into_bytes();
    raw.resize(limit, b'\n');
    assert!(parse(&raw).is_some());
    raw.push(b'\n');
    assert_eq!(parse(&raw), None);
}

#[test]
fn the_calendar_part_is_chosen_by_its_type_and_within_l45() {
    let part = |id: &str, media_type: &str, size| PartDescriptor {
        id: id.into(),
        media_type: media_type.into(),
        filename: None,
        size,
    };
    let chosen = |parts: &[PartDescriptor]| calendar_part(parts).map(|p| p.id.clone());
    let html = part("0", "text/html", 5);
    let file = part("1", "application/ics", 5);
    let inline = part("2", "text/calendar", 5);
    assert_eq!(
        chosen(&[html.clone(), file.clone(), inline]),
        Some("2".into())
    );
    assert_eq!(chosen(&[html.clone(), file]), Some("1".into()));
    assert_eq!(chosen(core::slice::from_ref(&html)), None);
    let large = part("3", "text/calendar", L45_CALENDAR_PART_BYTES + 1);
    assert_eq!(chosen(&[html, large]), None);
}
