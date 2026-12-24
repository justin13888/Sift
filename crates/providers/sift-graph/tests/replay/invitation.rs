//! FR-45 over this provider's meeting fields.
//!
//! **The shapes are the published ones and not a recording**: no live mailbox has been asked.

use super::*;
use sift_provider::adapter::calendar::{Invitation, Kind, Moment, Organizer};

/// 2026-03-10 00:00 UTC.
const MARCH_10: i64 = 1_773_100_800_000;
const HOUR: i64 = 3_600_000;

fn read(change: impl FnOnce(&mut serde_json::Value)) -> Option<Invitation> {
    let mut message: serde_json::Value = serde_json::from_slice(INVITATION).unwrap();
    change(&mut message);
    wire::parse_invitation(message.to_string().as_bytes()).unwrap()
}

#[test]
fn an_invitation_is_read_from_the_message_alone_and_never_from_the_calendar() {
    let target = wire::rooted(&wire::invitation_target(&id("AAMk-m1")));
    let mut r = Replay::new();
    r.on("GET", &target, INVITATION);
    let g = graph(r);
    assert_eq!(
        g.invitation(&id("AAMk-m1")).unwrap(),
        Some(Invitation {
            kind: Kind::Request,
            title: Some("Planning".into()),
            location: Some("Room 4".into()),
            organizer: Organizer {
                name: Some("Jane Doe".into()),
                address: Some("jane@example.invalid".into()),
            },
            start: Some(Moment::Instant(MARCH_10 + 13 * HOUR)),
            end: Some(Moment::Instant(MARCH_10 + 14 * HOUR)),
            repeats: false,
        })
    );
    assert_eq!(wire_log(&g), [format!("GET {target}")]);
    assert_eq!(
        g.transport().header_of(0, "prefer"),
        Some("outlook.timezone=\"UTC\"")
    );
    // The event itself needs a calendar scope, and the body is another request's.
    let fields = sift_graph::schema::selected(&target);
    assert!(!target.contains("$expand"), "{target}");
    assert!(
        !fields.iter().any(|f| f.ends_with("/event") || f == "body"),
        "{target}"
    );
}

#[test]
fn an_ordinary_message_and_an_attendees_answer_are_not_invitations() {
    assert_eq!(
        wire::parse_invitation(br#"{"id": "AAMk-m1", "subject": "Hello"}"#).unwrap(),
        None
    );
    for answer in [
        "none",
        "meetingAccepted",
        "meetingTenativelyAccepted",
        "meetingDeclined",
    ] {
        assert_eq!(read(|m| m["meetingMessageType"] = answer.into()), None);
    }
    assert!(wire::parse_invitation(b"<html>").is_err());
}

#[test]
fn an_update_and_a_cancellation_say_which_they_are() {
    let kind = |change: &dyn Fn(&mut serde_json::Value)| read(|m| change(m)).unwrap().kind;
    for update in ["fullUpdate", "informationalUpdate", "silentUpdate"] {
        assert_eq!(
            kind(&|m| m["meetingRequestType"] = update.into()),
            Kind::Update
        );
    }
    assert_eq!(
        kind(&|m| m["meetingRequestType"] = serde_json::Value::Null),
        Kind::Request
    );
    // A cancellation is not a request, so it carries no request type.
    assert_eq!(
        kind(&|m| {
            m["meetingMessageType"] = "meetingCancelled".into();
            m.as_object_mut().unwrap().remove("meetingRequestType");
        }),
        Kind::Cancellation
    );
}

#[test]
fn a_whole_day_is_its_days_and_a_zone_given_anyway_is_kept() {
    let at = |text: &str, zone: &str| serde_json::json!({"dateTime": text, "timeZone": zone});
    let day = |start: &str, end: &str| {
        let i = read(|m| {
            m["isAllDay"] = true.into();
            m["startDateTime"] = at(start, "UTC");
            m["endDateTime"] = at(end, "UTC");
            m["recurrence"] = serde_json::json!({"pattern": {"type": "weekly"}});
        })
        .unwrap();
        assert!(i.repeats);
        (i.start, i.end)
    };
    let first = Some(Moment::Day(MARCH_10));
    assert_eq!(
        day("2026-03-10T00:00:00.0000000", "2026-03-11T00:00:00.0000000"),
        (first.clone(), None)
    );
    // A midnight moved into UTC, from either side of it, is still that day's.
    let both = (first, Some(Moment::Day(MARCH_10 + 24 * HOUR)));
    assert_eq!(day("2026-03-10T05:00:00", "2026-03-12T04:00:00"), both);
    assert_eq!(day("2026-03-09T23:00:00", "2026-03-11T23:00:00"), both);
    // The furthest offsets one cut can tell apart: Hawaii's, New Zealand's and Chatham's summer.
    assert_eq!(day("2026-03-10T10:00:00", "2026-03-12T10:00:00"), both);
    assert_eq!(day("2026-03-09T11:00:00", "2026-03-11T11:00:00"), both);
    assert_eq!(day("2026-03-09T10:15:00", "2026-03-11T10:15:00"), both);

    let start = read(|m| {
        m["startDateTime"] = at("2026-03-10T09:00:00", "Pacific Standard Time");
    })
    .unwrap()
    .start;
    assert_eq!(
        start,
        Some(Moment::Local {
            millis: MARCH_10 + 9 * HOUR,
            zone: Some("Pacific Standard Time".into())
        })
    );
    // An event with no readable time is still an invitation with a title.
    let bare = read(|m| {
        m["startDateTime"] = serde_json::Value::Null;
        m["location"] = serde_json::Value::Null;
    })
    .unwrap();
    assert_eq!((bare.start, bare.end, bare.location), (None, None, None));
}
