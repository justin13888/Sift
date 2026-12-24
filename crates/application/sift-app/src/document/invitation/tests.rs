use super::*;
use crate::App;
use crate::body::Failure as Refused;
use crate::document::{BodyTarget, fetch_body};
use core::cell::RefCell;
use sift_foundation::identity::{AccountId, LocalId};
use sift_mime::calendar::Organizer;
use sift_provider::adapter as wire;
use sift_provider::capability::Capabilities;

const ICS: &[u8] = b"BEGIN:VCALENDAR\nMETHOD:REQUEST\nBEGIN:VEVENT\n\
SUMMARY:Planning\nDTSTART:20260310T090000Z\nEND:VEVENT\nEND:VCALENDAR\n";

/// A provider of one message, which answers each part from a list and records what it was
/// asked for.
struct Provider {
    capabilities: Capabilities,
    parts: Vec<(PartDescriptor, Result<Vec<u8>, Failure>)>,
    own: Result<Option<Invitation>, Failure>,
    asked: RefCell<Vec<String>>,
}

fn refusal(failure: Failure) -> ProviderError {
    ProviderError {
        failure,
        reason: wire::Reason::Unstated,
        detail: String::new(),
    }
}

impl wire::Adapter for Provider {
    type Error = ProviderError;

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn enumerate_folders(&self) -> Result<Vec<wire::RemoteFolder>, Self::Error> {
        Ok(Vec::new())
    }
    fn delta(
        &self,
        _: &wire::RemoteFolderId,
        _: Option<&wire::Cursor>,
    ) -> Result<wire::Delta, Self::Error> {
        unreachable!("an open walks nothing")
    }
    fn fetch_envelopes(&self, _: &[RemoteMessageId]) -> Result<Vec<wire::Envelope>, Self::Error> {
        Ok(Vec::new())
    }
    fn structure(&self, _: &RemoteMessageId) -> Result<Vec<PartDescriptor>, Self::Error> {
        Ok(self.parts.iter().map(|(p, _)| p.clone()).collect())
    }
    fn fetch_part(&self, _: &RemoteMessageId, part: &str) -> Result<Vec<u8>, Self::Error> {
        self.asked.borrow_mut().push(part.to_owned());
        let (_, bytes) = self
            .parts
            .iter()
            .find(|(p, _)| p.id == part)
            .expect("listed");
        bytes.clone().map_err(refusal)
    }
    fn invitation(&self, _: &RemoteMessageId) -> Result<Option<Invitation>, Self::Error> {
        self.asked.borrow_mut().push("provider".to_owned());
        self.own.clone().map_err(refusal)
    }
    fn apply(&self, _: &[wire::WireMutation]) -> Result<Vec<wire::MutationOutcome>, Self::Error> {
        Ok(Vec::new())
    }
    fn watch(&self, _: &[wire::RemoteFolderId]) -> Result<(), Self::Error> {
        Ok(())
    }
    fn search(
        &self,
        _: &[wire::SearchTerm],
        _: usize,
    ) -> Result<Vec<RemoteMessageId>, Self::Error> {
        Ok(Vec::new())
    }
    fn classify(&self, error: &Self::Error) -> Failure {
        error.failure
    }
}

/// A part's identifier, its media type, and what asking for it answers.
type Listed<'a> = (&'a str, &'a str, Result<&'a [u8], Failure>);

fn provider(parts: &[Listed<'_>]) -> Provider {
    let mut app = App::new();
    app.add_replayed_account("mail").expect("added");
    Provider {
        capabilities: app.account("mail").expect("open").capabilities.clone(),
        parts: parts
            .iter()
            .map(|(id, media_type, bytes)| {
                let part = PartDescriptor {
                    id: (*id).to_owned(),
                    media_type: (*media_type).to_owned(),
                    filename: None,
                    size: 10,
                };
                (part, bytes.map(<[u8]>::to_vec))
            })
            .collect(),
        own: Ok(None),
        asked: RefCell::default(),
    }
}

fn target() -> BodyTarget {
    BodyTarget {
        account: AccountId::from_u128(1),
        owner: "mail".to_owned(),
        remote: RemoteMessageId("r1".to_owned()),
        authentication: false,
    }
}

const THROTTLED: Failure = Failure::Throttled {
    retry_after_millis: 5,
};

#[test]
fn an_invitations_part_is_read_beside_the_body_and_kept_as_its_event() {
    let p = provider(&[
        ("1", "text/html", Ok(b"<p>Join us</p>")),
        ("2", "text/calendar", Ok(ICS)),
    ]);
    let got = fetch_body(&p, &target()).expect("fetched");
    let event = got.body.invitation.expect("an invitation");
    assert_eq!(event.title.as_deref(), Some("Planning"));
    assert_eq!(*p.asked.borrow(), ["1", "2"], "the provider was asked too");
    let kept: Vec<String> = got
        .kept
        .expect("kept")
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(kept, ["1"], "the calendar's bytes were kept");
}

#[test]
fn a_message_with_no_calendar_part_is_asked_of_the_provider() {
    let mut p = provider(&[("1", "text/plain", Ok(b"Join us"))]);
    p.own = Ok(calendar::parse(ICS));
    let got = fetch_body(&p, &target()).expect("fetched");
    assert_eq!(got.body.invitation, calendar::parse(ICS));
    assert_eq!(*p.asked.borrow(), ["1", "provider"]);
}

#[test]
fn a_failed_read_withholds_nothing_and_is_kept_only_where_it_is_settled() {
    for (failure, kept) in [
        (THROTTLED, false),
        (Failure::Transient, false),
        (Failure::Unknown, false),
        (Failure::Permanent, true),
    ] {
        let p = provider(&[
            ("1", "text/plain", Ok(b"Join us")),
            ("2", "text/calendar", Err(failure)),
        ]);
        let got = fetch_body(&p, &target()).expect("the body still opens");
        assert_eq!(got.body.selected.text.as_deref(), Some("Join us"));
        assert_eq!(got.body.invitation, None);
        assert_eq!(got.kept.is_some(), kept, "{failure:?}");
    }
}

#[test]
fn a_message_that_is_only_its_calendar_part_opens_on_its_event_or_not_at_all() {
    let only = |bytes| provider(&[("1", "text/calendar", bytes)]);
    let got = fetch_body(&only(Ok(ICS)), &target()).expect("opens");
    assert_eq!(got.body.selected.text.as_deref(), Some(""));
    assert!(got.body.invitation.is_some());

    assert!(matches!(
        fetch_body(&only(Ok(b"not a calendar")), &target()),
        Err(Refused::Failed(_))
    ));
    assert!(matches!(
        fetch_body(&only(Err(THROTTLED)), &target()),
        Err(Refused::Throttled {
            retry_after_millis: 5
        })
    ));
}

/// L-1: the event does not stand in for a body that was withheld.
#[test]
fn an_invitation_whose_only_body_is_past_l1_is_refused_rather_than_opened_empty() {
    let mut p = provider(&[
        ("1", "text/html", Ok(b"<p>Join us</p>")),
        ("2", "text/calendar", Ok(ICS)),
    ]);
    p.parts[0].0.size = sift_foundation::limits::L1_BODY_PART_BYTES + 1;
    let Err(Refused::Failed(why)) = fetch_body(&p, &target()) else {
        panic!("opened on its event with nothing saying its body was withheld");
    };
    assert_eq!(why, crate::document::NOTHING_TO_RENDER);
    assert!(p.asked.borrow().is_empty());
}

#[test]
fn a_sealed_message_is_not_read_for_an_event() {
    let mut p = provider(&[(
        "1",
        "text/plain",
        Ok(b"-----BEGIN PGP MESSAGE-----\n\nx\n-----END PGP MESSAGE-----\n"),
    )]);
    p.own = Ok(calendar::parse(ICS));
    let got = fetch_body(&p, &target()).expect("fetched");
    assert!(got.body.sealed.is_some());
    assert_eq!(got.body.invitation, None);
    assert_eq!(*p.asked.borrow(), ["1"]);
}

/// A cached invitation opens with its event and no provider behind the account at all.
#[test]
fn a_cached_invitation_opens_with_its_summary_and_asks_nobody() {
    let mut app = App::new();
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 5).expect("sync");
    let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
    let id: LocalId = listed.first().expect("a message").0;
    let now = app.clock.wall_millis();
    let account = app.account("mail").expect("open");
    account.adapter = None;
    crate::body_cache::put(
        &account.store.store,
        id,
        &crate::body_cache::Body {
            structure: vec![PartDescriptor {
                id: "1".to_owned(),
                media_type: "text/calendar".to_owned(),
                filename: None,
                size: 10,
            }],
            parts: Vec::new(),
            invitation: calendar::parse(ICS),
        },
        now,
    )
    .expect("cached");
    let document = app.open_document(id, false, false).expect("opens");
    let summary = document.invitation.expect("a summary");
    assert_eq!(summary.kind, Kind::Request);
    assert_eq!(
        summary.start.map(|w| w.moment),
        Some(Moment::Instant(1_773_133_200_000))
    );
}

/// NFR-54: a sender's value reaches chrome normalized, isolated and bounded, and one with
/// nothing visible in it does not reach chrome at all.
#[test]
fn every_value_is_normalized_as_a_subject_is() {
    let summary = Summary::of(&Invitation {
        kind: Kind::Request,
        title: Some("Pla\u{7}nning\u{202e}".to_owned()),
        location: Some("x".repeat(5_000)),
        organizer: Organizer {
            name: Some("\u{200b}\u{1}".to_owned()),
            address: Some("jane@example.test".to_owned()),
        },
        start: Some(Moment::Local {
            millis: 0,
            zone: Some("Mars\u{1}/Olympus".to_owned()),
        }),
        end: None,
        repeats: false,
    });
    let text = |v: &Option<ContentValue>| v.as_ref().map(|v| v.as_str().to_owned());
    assert_eq!(
        text(&summary.title).as_deref(),
        Some("\u{2068}Planning\u{202e}\u{2069}")
    );
    assert_eq!(
        text(&summary.location).map(|l| l.chars().count()),
        Some(998 + 2)
    );
    assert_eq!(summary.organizer_name, None);
    assert_eq!(
        text(&summary.start.expect("a start").zone).as_deref(),
        Some("\u{2068}Mars/Olympus\u{2069}")
    );
}
