use super::*;
use sift_block::engine::Blocker;
use sift_block::origin::Authentication;
use sift_foundation::limits::{L10_IMAGE_BYTES, L11_DECODE_PIXELS};

fn attested(domain: &str) -> Origin {
    Origin::derive(&Authentication {
        signing_domain: Some(domain.to_owned()),
        ..Authentication::default()
    })
}

fn position(url: &str) -> Position {
    Position {
        url: url.to_owned(),
        declared_length: Some(1024),
        declared_width: Some(600),
        declared_height: Some(400),
        declared_pixels: Some(240_000),
        style: None,
        alt: Some("an image".to_owned()),
        in_zero_height_container: false,
        request_type: "image".to_owned(),
    }
}

fn authority() -> Authority {
    Authority::Loaded(Box::new(Blocker::from_rules(&[
        "||tracker.test^".to_owned()
    ])))
}

fn broker_with(origin: Origin, positions: Vec<Position>) -> (Broker, Token) {
    let mut b = Broker::new();
    let t = b.open_document(origin, positions);
    (b, t)
}

#[test]
fn remote_content_is_blocked_by_default() {
    // FR-8. The user has allowed nothing, so nothing loads — and the reason says which
    // of the several possible reasons it was.
    let (mut b, t) = broker_with(
        attested("sender.test"),
        vec![position("https://cdn.other.test/x.png")],
    );
    let url = Address {
        token: t,
        position: 0,
    }
    .to_url();
    let a = b.answer(
        &Request {
            url,
            transferred_length: None,
        },
        &authority(),
        &Infrastructure::default(),
    );
    assert_eq!(a, Answer::Blocked(Reason::NotAllowedBySender));
}

#[test]
fn what_a_reader_is_told_was_withheld_is_what_a_request_is_answered() {
    // The count and the disclosure are drawn from `withheld`, the fetches from `answer`.
    // One disagreement is a reader told nothing was withheld over images that never load,
    // which is what the count said while it came from the authority's verdicts alone.
    let positions = vec![
        position("https://cdn.other.test/x.png"),
        position("https://tracker.test/p.gif"),
    ];
    for allow in [false, true] {
        for loaded in [false, true] {
            let (mut b, t) = broker_with(attested("sender.test"), positions.clone());
            if allow {
                assert!(b.allow_once(t.as_str()));
            }
            let authority = if loaded {
                authority()
            } else {
                Authority::Absent
            };
            let infrastructure = Infrastructure::default();
            let told = b
                .withheld(t.as_str(), &authority, &infrastructure)
                .expect("live");
            for (i, reason) in told.into_iter().enumerate() {
                let answered = b.answer(
                    &Request {
                        url: Address {
                            token: t.clone(),
                            position: i,
                        }
                        .to_url(),
                        transferred_length: None,
                    },
                    &authority,
                    &infrastructure,
                );
                match reason {
                    Some(r) => assert_eq!(answered, Answer::Blocked(r)),
                    None => assert!(matches!(answered, Answer::Bytes { .. }), "{answered:?}"),
                }
            }
        }
    }
}

#[test]
fn a_revoked_document_has_nothing_withheld_to_report() {
    let (mut b, t) = broker_with(attested("sender.test"), vec![position("https://x.test/")]);
    assert!(b.revoke(&t));
    assert!(
        b.withheld(t.as_str(), &authority(), &Infrastructure::default())
            .is_none()
    );
}

/// FR-8's *load once*, at the layer that decides it.
///
/// Asserted here, at the layer that decides it, rather than through a document's
/// `blocked` count — which is derived from [`Broker::withheld`] and so from this.
#[test]
fn loading_once_permits_this_document_and_no_other() {
    let origin = attested("sender.test");
    let (mut b, first) = broker_with(
        origin.clone(),
        vec![position("https://cdn.other.test/x.png")],
    );
    assert!(b.allow_once(first.as_str()));

    let ask = |b: &mut Broker, token: &Token| {
        b.answer(
            &Request {
                url: Address {
                    token: token.clone(),
                    position: 0,
                }
                .to_url(),
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        )
    };

    assert_ne!(
        ask(&mut b, &first),
        Answer::Blocked(Reason::NotAllowedBySender),
        "the document the user allowed is still refused for that reason"
    );

    // A second render of the same sender is a second decision. This is the case the
    // re-render produces, and the one an allowance keyed on the token could not express.
    let second = b.open_document(origin, vec![position("https://cdn.other.test/x.png")]);
    assert_eq!(
        ask(&mut b, &second),
        Answer::Blocked(Reason::NotAllowedBySender),
        "`once` leaked into a document the user was never asked about"
    );
}

/// A durable allowance is the sender's, so it applies to the next document too — which is
/// exactly what distinguishes it from the one above.
#[test]
fn a_durable_allowance_applies_to_the_next_document_from_that_sender() {
    let origin = attested("sender.test");
    let (mut b, _) = broker_with(
        origin.clone(),
        vec![position("https://cdn.other.test/x.png")],
    );
    assert!(b.allow_origin("", &origin));

    let next = b.open_document(origin, vec![position("https://cdn.other.test/x.png")]);
    let answer = b.answer(
        &Request {
            url: Address {
                token: next,
                position: 0,
            }
            .to_url(),
            transferred_length: None,
        },
        &authority(),
        &Infrastructure::default(),
    );
    assert_ne!(answer, Answer::Blocked(Reason::NotAllowedBySender));
}

/// **A spoof does not inherit the real sender's allowance.**
///
/// The allowance is stored as a domain, and an unauthenticated origin carries the same
/// domain string taken from a header the sender wrote. Matching on the string alone would
/// hand every `From: bank.test` message whatever the real `bank.test` was granted, which
/// is the property `Origin` exists to hold.
#[test]
fn an_unauthenticated_origin_does_not_match_a_durable_allowance() {
    let attested_origin = attested("bank.test");
    let mut b = Broker::new();
    assert!(b.allow_origin("", &attested_origin));

    // A `From:` header and nothing behind it — no signature, no envelope check. Same
    // domain string, no authentication.
    let spoof = Origin::derive(&Authentication {
        from_domain: Some("bank.test".to_owned()),
        ..Authentication::default()
    });
    assert!(
        !spoof.can_carry_a_durable_allowance(),
        "the fixture did not produce an unauthenticated origin"
    );

    let token = b.open_document(spoof, vec![position("https://cdn.other.test/x.png")]);
    let answer = b.answer(
        &Request {
            url: Address { token, position: 0 }.to_url(),
            transferred_length: None,
        },
        &authority(),
        &Infrastructure::default(),
    );
    assert_eq!(
        answer,
        Answer::Blocked(Reason::NotAllowedBySender),
        "a spoofed sender inherited the real sender's allowance"
    );
}

/// #269: a document drawn under null is judged by the verdict that arrives after it, so a
/// sender allowed durably loads in the document already open — and an attested origin is
/// never rewritten by another.
#[test]
fn a_null_document_is_attested_in_place_and_an_attested_one_never_rewritten() {
    let mut b = Broker::new();
    assert!(b.allow_origin("", &attested("sender.test")));
    let token = b.open_document(Origin::Null, vec![position("https://cdn.other.test/x.png")]);
    let withheld = |b: &Broker| {
        b.withheld(token.as_str(), &authority(), &Infrastructure::default())
            .expect("live")
    };
    assert_eq!(withheld(&b), vec![Some(Reason::NotAllowedBySender)]);

    assert!(b.attest(token.as_str(), attested("sender.test")));
    assert_eq!(b.origin_of(token.as_str()), Some(attested("sender.test")));
    assert_eq!(withheld(&b), vec![None]);

    assert!(!b.attest(token.as_str(), attested("other.test")));
    assert_eq!(b.origin_of(token.as_str()), Some(attested("sender.test")));
    assert!(!b.attest("not-a-token", attested("sender.test")));
}

#[test]
fn a_durable_allowance_is_recorded_once_however_often_it_is_granted() {
    let origin = attested("sender.test");
    let mut b = Broker::new();
    for _ in 0..5 {
        assert!(b.allow_origin("", &origin));
    }
    assert_eq!(
        b.allowed_origins.len(),
        1,
        "each click added an entry, so every resource request scans a list that only grows"
    );
}

/// #219: a stored allowance read back at launch is matched exactly as a granted one is,
/// and a replacement drops what it does not name.
#[test]
fn a_restored_allowance_is_the_key_a_grant_records() {
    let origin = attested("Sender.TEST");
    assert_eq!(Broker::durable_key(&origin).as_deref(), Some("sender.test"));
    assert_eq!(Broker::durable_key(&Origin::Null), None);

    let (mut b, _) = broker_with(
        origin.clone(),
        vec![position("https://cdn.other.test/x.png")],
    );
    b.replace_allowances([
        (String::new(), "SENDER.test ".to_owned()),
        (String::new(), "sender.test".to_owned()),
    ]);
    assert_eq!(b.allowances(), [(String::new(), "sender.test".to_owned())]);
    let next = b.open_document(origin, vec![position("https://cdn.other.test/x.png")]);
    let ask = |b: &mut Broker| {
        b.answer(
            &Request {
                url: Address {
                    token: next.clone(),
                    position: 0,
                }
                .to_url(),
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        )
    };
    assert_ne!(
        ask(&mut b),
        Answer::Blocked(Reason::NotAllowedBySender),
        "a restored allowance did not apply"
    );

    b.replace_allowances(std::iter::empty());
    assert!(b.allowances().is_empty());
    assert_eq!(ask(&mut b), Answer::Blocked(Reason::NotAllowedBySender));
}

/// The data model files the allowlist under account policy: a sender allowed while
/// reading one account loads there, and nowhere else.
#[test]
fn a_durable_allowance_applies_only_in_the_account_it_was_granted_in() {
    let origin = attested("sender.test");
    let mut b = Broker::new();
    assert!(b.allow_origin("first", &origin));
    let ask = |b: &mut Broker, scope: &str| {
        let token = b.open_document(
            origin.clone(),
            vec![position("https://cdn.other.test/x.png")],
        );
        assert!(b.scope(token.as_str(), scope));
        b.answer(
            &Request {
                url: Address { token, position: 0 }.to_url(),
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        )
    };
    assert_ne!(
        ask(&mut b, "first"),
        Answer::Blocked(Reason::NotAllowedBySender)
    );
    assert_eq!(
        ask(&mut b, "second"),
        Answer::Blocked(Reason::NotAllowedBySender),
        "an allowance granted in one account applied in another"
    );
    assert!(!b.scope("no-such-token", "first"));
}

#[test]
fn an_allowed_sender_loads() {
    let origin = attested("sender.test");
    let (mut b, t) = broker_with(
        origin.clone(),
        vec![position("https://cdn.other.test/x.png")],
    );
    assert!(b.allow_origin("", &origin));
    let url = Address {
        token: t,
        position: 0,
    }
    .to_url();
    let a = b.answer(
        &Request {
            url,
            transferred_length: None,
        },
        &authority(),
        &Infrastructure::default(),
    );
    assert!(matches!(a, Answer::Bytes { .. }), "{a:?}");
}

#[test]
fn a_null_origin_cannot_be_allowed_durably() {
    // FR-8's allowlist keys on the origin. For a null origin there is nothing to key on,
    // and the interface must not have offered the control — so this refuses rather than
    // inventing a key.
    let mut b = Broker::new();
    assert!(!b.allow_origin("", &Origin::Null));
}

#[test]
fn a_fabricated_address_resolves_to_unavailable_rather_than_blocked() {
    // "A denied address resolves to a deterministic blocked answer, not to nothing" —
    // and the converse matters as much: an address that names no position is **a defect
    // being caught**, and conflating it with a block would hide it.
    let (mut b, _t) = broker_with(attested("sender.test"), vec![position("https://a.test/x")]);
    let a = b.answer(
        &Request {
            url: "sift-resource://deadbeef/0".to_owned(),
            transferred_length: None,
        },
        &authority(),
        &Infrastructure::default(),
    );
    assert_eq!(a, Answer::Unavailable(Unavailable::Revoked));
}

#[test]
fn a_position_that_does_not_exist_is_unavailable() {
    let (mut b, t) = broker_with(attested("sender.test"), vec![position("https://a.test/x")]);
    let url = Address {
        token: t,
        position: 99,
    }
    .to_url();
    let a = b.answer(
        &Request {
            url,
            transferred_length: None,
        },
        &authority(),
        &Infrastructure::default(),
    );
    assert_eq!(a, Answer::Unavailable(Unavailable::UnknownAddress));
}

#[test]
fn revoking_cancels_everything_under_the_token() {
    // D-90 revokes at navigation rather than at teardown, which is earlier and more
    // often. Anything in flight is answered rather than left to race — an unanswered
    // request is one the engine waits on forever.
    let (mut b, t) = broker_with(attested("sender.test"), vec![position("https://a.test/x")]);
    assert!(b.revoke(&t));
    let url = Address {
        token: t,
        position: 0,
    }
    .to_url();
    let a = b.answer(
        &Request {
            url,
            transferred_length: None,
        },
        &authority(),
        &Infrastructure::default(),
    );
    assert_eq!(a, Answer::Unavailable(Unavailable::Revoked));
    assert_eq!(b.live_documents(), 0);
}

#[test]
fn two_documents_do_not_share_an_address_space() {
    // What the per-document token buys: an address minted for one document names nothing
    // in another, so two messages cannot correlate through a guessed address.
    let mut b = Broker::new();
    let first = b.open_document(attested("a.test"), vec![position("https://a.test/x")]);
    let second = b.open_document(attested("b.test"), vec![position("https://b.test/y")]);
    assert_ne!(first.as_str(), second.as_str());

    let crossed = Address {
        token: first,
        position: 0,
    }
    .to_url();
    let parsed = Address::parse(&crossed).expect("well formed");
    assert_ne!(parsed.token.as_str(), second.as_str());
}

#[test]
fn bounds_are_checked_before_anything_is_decoded() {
    // "Dimensions and resource limits are checked before any decoder is handed bytes."
    // A decode bomb is a denial of service under NFR-19, and checking after handing the
    // bytes over is checking too late.
    let mut oversized = position("https://a.test/x.png");
    oversized.declared_pixels = Some(L11_DECODE_PIXELS + 1);
    let origin = attested("sender.test");
    let (mut b, t) = broker_with(origin.clone(), vec![oversized]);
    b.allow_origin("", &origin);
    let url = Address {
        token: t,
        position: 0,
    }
    .to_url();
    let a = b.answer(
        &Request {
            url,
            transferred_length: None,
        },
        &authority(),
        &Infrastructure::default(),
    );
    assert_eq!(a, Answer::Blocked(Reason::Bounds("L-11 decoded pixels")));
}

#[test]
fn the_transferred_length_is_checked_as_well_as_the_declared_one() {
    // A sender controls both. A small declaration with a large body is the obvious way
    // around a declared-length check, so L-10 is enforced against what actually arrives.
    let origin = attested("sender.test");
    let (mut b, t) = broker_with(origin.clone(), vec![position("https://a.test/x.png")]);
    b.allow_origin("", &origin);
    let url = Address {
        token: t,
        position: 0,
    }
    .to_url();
    let a = b.answer(
        &Request {
            url,
            transferred_length: Some(L10_IMAGE_BYTES + 1),
        },
        &authority(),
        &Infrastructure::default(),
    );
    assert_eq!(a, Answer::Blocked(Reason::Bounds("L-10 image bytes")));
}

#[test]
fn an_absent_authority_names_the_shed_rather_than_a_rule() {
    // L1 may be ordinary on a machine short of memory, so this is a state users will meet.
    // Telling them their image matched a filter would send them looking for a rule that
    // does not exist.
    let origin = attested("sender.test");
    let (mut b, t) = broker_with(origin.clone(), vec![position("https://a.test/x.png")]);
    b.allow_origin("", &origin);
    let url = Address {
        token: t,
        position: 0,
    }
    .to_url();
    let a = b.answer(
        &Request {
            url,
            transferred_length: None,
        },
        &Authority::Absent,
        &Infrastructure::default(),
    );
    assert_eq!(a, Answer::Blocked(Reason::Shed));
}

#[test]
fn a_constrained_tier_refuses_before_asking_anything_else() {
    // NFR-32: zero speculative prefetch in Conservative or Minimal. The tier's answer
    // does not depend on the message, so it is asked before the message is consulted.
    let origin = attested("sender.test");
    let (mut b, t) = broker_with(origin.clone(), vec![position("https://a.test/x.png")]);
    b.allow_origin("", &origin);
    b.tier_permits_fetch = false;
    let url = Address {
        token: t,
        position: 0,
    }
    .to_url();
    let a = b.answer(
        &Request {
            url,
            transferred_length: None,
        },
        &authority(),
        &Infrastructure::default(),
    );
    assert_eq!(a, Answer::Blocked(Reason::NetworkPolicy));
    assert!(!b.may_prefetch(), "prefetch survived a constrained tier");
}

#[test]
fn a_held_document_is_refused_as_paused_until_it_is_released() {
    // D-95: the account's pause stops fetching even where the tier would permit it.
    let origin = attested("sender.test");
    let (mut b, t) = broker_with(origin.clone(), vec![position("https://a.test/x.png")]);
    b.allow_origin("", &origin);
    let request = Request {
        url: Address {
            token: t.clone(),
            position: 0,
        }
        .to_url(),
        transferred_length: None,
    };
    let infrastructure = Infrastructure::default();
    assert!(b.grant(&request, &authority(), &infrastructure).is_ok());

    assert!(b.hold(t.as_str(), true));
    assert_eq!(
        b.answer(&request, &authority(), &infrastructure),
        Answer::Blocked(Reason::Paused)
    );
    assert_eq!(
        b.grant(&request, &authority(), &infrastructure)
            .unwrap_err(),
        Answer::Blocked(Reason::Paused)
    );
    assert_eq!(
        b.withheld(t.as_str(), &authority(), &infrastructure),
        Some(vec![Some(Reason::Paused)])
    );

    assert!(b.hold(t.as_str(), false));
    assert!(b.grant(&request, &authority(), &infrastructure).is_ok());
    assert!(b.revoke(&t));
    assert!(!b.hold(t.as_str(), true), "a revoked token held nothing");
}

#[test]
fn prefetch_is_gated_on_the_same_decision_as_display() {
    // "If the broker prefetches remote images, that prefetch **is** the tracking event."
    let mut b = Broker::new();
    assert!(b.may_prefetch());
    b.tier_permits_fetch = false;
    assert!(!b.may_prefetch());
}

#[test]
fn a_tracking_pixel_is_blocked_by_heuristic_even_when_no_rule_matches() {
    // FR-29: public filter lists cover email tracking poorly, so the heuristics run
    // whether or not a list matched — and the block names the heuristic rather than a
    // rule, because there was no rule.
    let mut pixel = position("https://unlisted.test/open.gif");
    pixel.declared_width = Some(1);
    pixel.declared_height = Some(1);
    pixel.declared_pixels = Some(1);
    pixel.alt = None;

    let origin = attested("sender.test");
    let (mut b, t) = broker_with(origin.clone(), vec![pixel]);
    b.allow_origin("", &origin);
    let url = Address {
        token: t,
        position: 0,
    }
    .to_url();
    let a = b.answer(
        &Request {
            url,
            transferred_length: None,
        },
        &authority(),
        &Infrastructure::default(),
    );
    match a {
        Answer::Blocked(Reason::Heuristic(findings)) => {
            assert!(!findings.is_empty());
            for f in findings {
                assert!(
                    !f.evidence.is_empty(),
                    "a heuristic blocked without evidence"
                );
            }
        }
        other => panic!("a 1x1 pixel from an unlisted host loaded: {other:?}"),
    }
}

#[test]
fn after_consent_a_content_hash_loads_and_a_per_recipient_token_is_held() {
    // FR-29's token heuristic runs after consent, so a false positive withholds an image
    // the user allowed. A CDN's content hash names the file for everyone; a mixed-case
    // token in the path names the recipient.
    let origin = attested("sender.test");
    let (mut b, t) = broker_with(
        origin.clone(),
        vec![
            position("https://cdn.other.test/a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6/hero.png"),
            position("https://open.other.test/o/a8Fk29xQ7bLm3PzR6vT1/banner.png"),
        ],
    );
    b.allow_origin("", &origin);
    let told = b
        .withheld(t.as_str(), &authority(), &Infrastructure::default())
        .expect("live");
    assert_eq!(told[0], None, "a content hash was withheld after consent");
    assert!(
        matches!(&told[1], Some(Reason::Heuristic(f))
            if f.iter().any(|f| f.evidence == "a8Fk29xQ7bLm3PzR6vT1")),
        "a per-recipient token was not held after consent: {:?}",
        told[1]
    );
}

#[test]
fn a_listed_tracker_is_blocked_by_the_authority() {
    let origin = attested("sender.test");
    let (mut b, t) = broker_with(origin.clone(), vec![position("https://tracker.test/p.png")]);
    b.allow_origin("", &origin);
    let url = Address {
        token: t,
        position: 0,
    }
    .to_url();
    let a = b.answer(
        &Request {
            url,
            transferred_length: None,
        },
        &authority(),
        &Infrastructure::default(),
    );
    assert!(matches!(a, Answer::Blocked(Reason::Rule(_))), "{a:?}");
}

#[test]
fn attested_infrastructure_loads_without_a_per_sender_allowance() {
    // D-37, gated on attestation. This is the case that makes real mail work: a bank's
    // images live on a mail provider's infrastructure, and refusing them would break
    // legitimate mail for everybody.
    let origin = attested("bank.test");
    let (mut b, t) = broker_with(
        origin,
        vec![position("https://img.mailinfra.test/logo.png")],
    );
    let list = Infrastructure::new(vec!["mailinfra.test".to_owned()]);
    let url = Address {
        token: t,
        position: 0,
    }
    .to_url();
    let a = b.answer(
        &Request {
            url,
            transferred_length: None,
        },
        &authority(),
        &list,
    );
    assert!(matches!(a, Answer::Bytes { .. }), "{a:?}");
}

#[test]
fn an_unauthenticated_sender_gets_nothing_from_the_infrastructure_list() {
    let spoof = Origin::derive(&Authentication {
        from_domain: Some("bank.test".to_owned()),
        ..Authentication::default()
    });
    let (mut b, t) = broker_with(spoof, vec![position("https://img.mailinfra.test/logo.png")]);
    let list = Infrastructure::new(vec!["mailinfra.test".to_owned()]);
    let url = Address {
        token: t,
        position: 0,
    }
    .to_url();
    let a = b.answer(
        &Request {
            url,
            transferred_length: None,
        },
        &authority(),
        &list,
    );
    assert_eq!(a, Answer::Blocked(Reason::NotAllowedBySender));
}

#[test]
fn every_request_receives_exactly_one_answer() {
    // D-91. "Leaving a failed or timed-out load unanswered" was rejected: an unanswered
    // request is one the engine waits on forever, and a document that never finishes
    // loading is worse than one that finishes incomplete.
    let origin = attested("sender.test");
    let (mut b, t) = broker_with(origin.clone(), vec![position("https://a.test/x.png")]);
    for url in [
        Address {
            token: t,
            position: 0,
        }
        .to_url(),
        "sift-resource://nope/0".to_owned(),
        "https://external.test/x".to_owned(),
        "not-a-url".to_owned(),
        String::new(),
    ] {
        let _: Answer = b.answer(
            &Request {
                url,
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
    }
}

#[test]
fn an_external_scheme_never_resolves_here() {
    // N-1 rejects every other scheme at the engine's policy layer; this is the second
    // check rather than the first, and it must not accept what the first refused.
    let (mut b, _t) = broker_with(attested("a.test"), vec![position("https://a.test/x")]);
    for url in [
        "https://a.test/x",
        "file:///etc/passwd",
        "data:text/html,x",
        "about:blank",
    ] {
        let a = b.answer(
            &Request {
                url: url.to_owned(),
                transferred_length: None,
            },
            &authority(),
            &Infrastructure::default(),
        );
        assert_eq!(
            a,
            Answer::Unavailable(Unavailable::UnknownAddress),
            "{url} resolved"
        );
    }
}
