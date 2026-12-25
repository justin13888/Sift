//! FR-42, D-138 — where the unsubscribe destination comes from, what its confirmation has to
//! say, and that offering it asks nobody anything.

use super::*;
use crate::body::{Answer, Kind, Reconsidered, Request};
use crate::document::link::{shown, unsubscribe_among};
use sift_provider::adapter::{AuthenticationReport, OpenedHeaders};
use sift_provider::unsubscribe::{UnsubscribeReport, declared};

const HEADER: &str = "<mailto:leave@list.test>, <https://list.test/leave/9f2c41>";
const DECLARED: &str = "https://list.test/leave/9f2c41";
const IN_BODY: &str = "https://body.test/unsubscribe?u=1";

/// What a per-message read says of a message carrying `header`, from a sender it `attests`.
fn read(header: &str, attests: bool) -> OpenedHeaders {
    OpenedHeaders {
        authentication: if attests {
            signed().authentication
        } else {
            AuthenticationReport::Reported(None)
        },
        unsubscribe: UnsubscribeReport::Reported(declared(&[header])),
    }
}

/// [`offering`]'s message, its body cached with one link to `href`.
fn linking(
    report: OpenedHeaders,
    href: &str,
) -> (App, LocalId, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let (mut app, id, counter) = offering(Ok(report));
    let html = format!(r#"<p>Hello <a href="{href}">leave</a></p>"#).into_bytes();
    let body = crate::body_cache::Body {
        structure: vec![PartDescriptor {
            id: "1".to_owned(),
            media_type: "text/html".to_owned(),
            filename: None,
            size: html.len() as u64,
        }],
        parts: vec![("1".to_owned(), html)],
        invitation: None,
    };
    let now = app.clock.wall_millis();
    let store = &app.account("mail").expect("open").store.store;
    crate::body_cache::put(store, id, &body, now).expect("cached");
    (app, id, counter)
}

fn store(app: &mut App, id: LocalId, headers: &OpenedHeaders) {
    let store = &app.account("mail").expect("open").store.store;
    sift_sync::ingest::store_opened_headers(store, id, headers).expect("stored");
}

/// The header outranks the body, the body is the fallback, and a stored header is offered with
/// **no adapter at all** behind the account: nothing was asked of anyone to offer it, and the
/// document fetches nothing for it.
#[test]
fn the_declared_destination_wins_and_is_offered_from_the_cache_with_nothing_asked() {
    for (header, offered) in [
        (HEADER, DECLARED),
        ("", IN_BODY),
        ("<javascript:alert(1)>", IN_BODY),
    ] {
        let (mut app, id, counter) = linking(read(header, false), IN_BODY);
        store(&mut app, id, &read(header, false));
        let account = app.account("mail").expect("open");
        account.adapter = None;

        assert!(!app.request_body(document_request(1, id)), "{header}");
        let document = drawn(&mut app);
        assert_eq!(document.unsubscribe.expect("offered").link.target, offered);
        assert_eq!(document.fetching_positions, 0);
        assert!(!app.bodies_pending());
        assert_eq!(asked(&counter), 0);
    }
}

/// What the confirmation is told: the host, that `http` is not encrypted, and that nobody
/// attests the sender — which is the origin's answer and not the link's.
#[test]
fn the_confirmation_is_told_the_host_and_what_to_warn_of() {
    for (header, host, unencrypted, mail) in [
        ("<https://list.test:8443/u>", "list.test", false, false),
        ("<http://list.test/u>", "list.test", true, false),
        ("<mailto:leave@list.test>", "list.test", false, true),
        // A punycode label is marked, as it is in the address beside it.
        (
            "<https://xn--80ak6aa92e.test/u>",
            "[80ak6aa92e].test",
            false,
            false,
        ),
    ] {
        for attested in [false, true] {
            let (mut app, id, _) = linking(read(header, attested), IN_BODY);
            let offered = app
                .open_document(id, false, false)
                .expect("opened")
                .unsubscribe
                .expect("offered");
            assert_eq!(offered.host, host, "{header}");
            assert_eq!(offered.unencrypted, unencrypted, "{header}");
            assert_eq!(offered.link.needs_a_mail_handler, mail, "{header}");
            assert_eq!(offered.unattested, !attested, "{header}");
        }
    }
}

/// A message whose verdict an earlier build stored never had its header read, so it is asked
/// about once more: drawn at once with the body's guess, told the header when it arrives, and
/// not asked again.
#[test]
fn a_message_stored_before_the_header_was_read_gains_it_at_its_next_open() {
    let (mut app, id, counter) = linking(read(HEADER, true), IN_BODY);
    store(&mut app, id, &read("", true));
    app.account("mail")
        .expect("open")
        .store
        .store
        .execute("DELETE FROM unsubscribe_destination", [])
        .expect("as an earlier build left it");

    assert!(
        app.request_body(document_request(1, id)),
        "no read was queued"
    );
    let first = drawn(&mut app);
    assert!(first.verifying && first.may_always_allow);
    assert_eq!(
        first.unsubscribe.as_ref().expect("guessed").link.target,
        IN_BODY
    );

    let verdict = Request {
        ticket: 2,
        message: id,
        kind: Kind::Verdict,
    };
    assert!(app.request_body(verdict));
    App::serve_bodies_held(&mut app, None);
    let Ok(Answer::Reconsidered(reconsidered)) = app.take_answered().remove(0).result else {
        panic!("not a verdict's answer");
    };
    let now = first.reconsidered(&reconsidered).expect("offered");
    assert_eq!(now.link.target, DECLARED);
    assert!(!now.unattested);

    assert!(!app.request_body(document_request(3, id)), "asked again");
    assert_eq!(drawn(&mut app).unsubscribe, Some(now));
    assert_eq!(asked(&counter), 1);
}

/// A message that declares nothing is held as read too, and what its document already offers
/// stays — with its warning taken back where the verdict attests the sender.
#[test]
fn a_header_that_declares_nothing_is_read_once_and_leaves_the_guess() {
    let (mut app, id, counter) = linking(read("", true), IN_BODY);
    let first = app.open_document(id, false, false).expect("opened");
    app.open_document(id, false, false).expect("opened again");
    assert_eq!(asked(&counter), 1);

    let mut unverified = first;
    let guessed = unverified.unsubscribe.as_mut().expect("guessed");
    guessed.unattested = true;
    let attested = Reconsidered {
        may_always_allow: true,
        permits_more: false,
        unsubscribe: None,
    };
    let now = unverified.reconsidered(&attested).expect("still offered");
    assert_eq!(now.link.target, IN_BODY);
    assert!(!now.unattested);
}

/// The body's guess is held to the schemes and hosts the header is, whatever its address says,
/// and one refused does not hide the next.
#[test]
fn the_guess_offers_no_address_the_header_could_not() {
    let among = |targets: &[&str]| {
        let links: Vec<Link> = targets.iter().map(|t| shown(t)).collect();
        unsubscribe_among(&links, true).map(|u| u.link.target)
    };
    for refused in [
        "tel:+1555unsubscribe",
        "ftp://list.test/unsubscribe",
        "https://bank.test@evil.test/unsubscribe",
        "https://list.test/preferences",
    ] {
        assert_eq!(among(&[refused]), None);
        assert_eq!(
            among(&[refused, IN_BODY]).as_deref(),
            Some(IN_BODY),
            "{refused} hid the next"
        );
    }
    // A wrapper holding another scheme is not unwrapped into it.
    let wrapper = "https://click.test/unsubscribe?url=file%3A%2F%2Fetc";
    assert_eq!(among(&[wrapper]).as_deref(), Some(wrapper));
}

/// The address carries a token naming the recipient, so nothing that holds one prints it.
#[test]
fn no_debug_output_carries_the_address() {
    let (mut app, id, _) = linking(read(HEADER, false), IN_BODY);
    let document = app.open_document(id, false, false).expect("opened");
    let reconsidered = app.reconsider(id).expect("settled");
    for printed in [
        format!("{:?}", document.unsubscribe),
        format!("{:?}", document.links),
        format!("{reconsidered:?}"),
        format!("{:?}", sift_block::link::unwrap(DECLARED, &[])),
        format!("{:?}", read(HEADER, false)),
    ] {
        for secret in ["9f2c41", "list.test", "body.test"] {
            assert!(!printed.contains(secret), "{printed}");
        }
    }
}
