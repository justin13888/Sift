//! The authorization flow's tests.

use super::*;
use crate::store::Unconfirmed;
use sift_provider::adapter::Reason;
use sift_provider::oauth::Endpoint;
use sift_provider::transport::{Replay, Response, Stage};
use std::cell::RefCell;
use std::collections::BTreeMap;

/// A store that keeps items in memory, so the flow can be tested without a keychain.
///
/// **Not a substitute for the platform store** — it exists only here, and the real one
/// has its own round-trip test against the platform.
#[derive(Debug, Default)]
struct InMemory(RefCell<BTreeMap<String, String>>);

impl CredentialStore for InMemory {
    fn write(&self, a: AccountId, i: Item, secret: &str) -> Result<(), StoreError> {
        self.0
            .borrow_mut()
            .insert(crate::store::key_for(a, i), secret.to_owned());
        Ok(())
    }
    fn read(&self, a: AccountId, i: Item) -> Result<String, StoreError> {
        self.0
            .borrow()
            .get(&crate::store::key_for(a, i))
            .cloned()
            .ok_or(StoreError::NotFound)
    }
    fn delete(&self, a: AccountId, i: Item) -> Result<(), StoreError> {
        self.0.borrow_mut().remove(&crate::store::key_for(a, i));
        Ok(())
    }
}

fn profile() -> OAuthProfile {
    OAuthProfile {
        authorize: Endpoint::new("auth.example.test", "/authorize"),
        token: Endpoint::new("token.example.test", "/token"),
        revoke: None,
        scopes: vec!["read".into(), "modify".into()],
        authorize_parameters: vec![],
        sending_scopes: vec!["https://mail.example.test/".into()],
    }
}

fn broker() -> Broker<InMemory> {
    Broker::new(InMemory::default())
}

fn registration() -> Registration {
    Registration {
        profile: profile(),
        client_id: "c".into(),
        redirect_uri: "net.example:/cb".into(),
    }
}

fn account() -> AccountId {
    AccountId::from_u128(1)
}

fn granting(body: &str) -> Replay {
    let mut r = Replay::new();
    r.on("POST", "/token", body.as_bytes());
    r
}

fn state_of(url: &str) -> String {
    oauth::callback_parameter(url, "state").expect("no state in the authorization url")
}

#[test]
fn an_authorization_does_not_begin_without_somewhere_to_return_to() {
    // D-36, checked before the user is sent to a browser rather than after they come
    // back to nothing.
    let mut b = broker();
    assert_eq!(
        b.begin(&registration(), false, 0),
        Err(AuthError::NoCallbackRegistration)
    );
    assert_eq!(b.flows_in_progress(), 0);
}

#[test]
fn an_authorization_that_would_ask_for_a_sending_scope_never_starts() {
    // D-88's check against scopes wider than the minimum, made before the user is sent
    // to a browser. It refuses a sending scope; it does not prove the minimum cannot send.
    let mut sending = registration();
    sending
        .profile
        .scopes
        .push("https://mail.example.test/".into());
    let mut b = broker();
    assert_eq!(
        b.begin(&sending, true, 0),
        Err(AuthError::ScopeWouldAuthorizeSending)
    );
}

#[test]
fn a_completed_flow_stores_the_pair_before_anything_uses_it() {
    // D-88's fourth point. The write precedes the use.
    let mut b = broker();
    let url = b.begin(&registration(), true, 0).unwrap();
    let mut t = granting(r#"{"access_token":"at","refresh_token":"rt","scope":"read modify"}"#);
    let pair = b
        .complete(
            &mut t,
            &registration(),
            account(),
            &format!("net.example:/cb?state={}&code=abc", state_of(&url)),
            0,
        )
        .unwrap();
    assert_eq!(pair.access, "at");
    assert_eq!(b.store().read(account(), Item::Access).unwrap(), "at");
    assert_eq!(b.store().read(account(), Item::Refresh).unwrap(), "rt");
}

#[test]
fn the_exchange_sends_the_verifier_that_matches_the_challenge_and_no_secret() {
    let mut b = broker();
    let url = b.begin(&registration(), true, 0).unwrap();
    let challenge = oauth::callback_parameter(&url, "code_challenge").unwrap();
    let mut t = granting(r#"{"access_token":"at","refresh_token":"rt"}"#);
    b.complete(
        &mut t,
        &registration(),
        account(),
        &format!("net.example:/cb?state={}&code=abc", state_of(&url)),
        0,
    )
    .unwrap();
    let sent = String::from_utf8(t.bodies[0].clone()).unwrap();
    let verifier = sent
        .split('&')
        .find_map(|f| f.strip_prefix("code_verifier="))
        .expect("no verifier was sent");
    assert!(
        !sent.contains("client_secret"),
        "a public client sent a secret"
    );
    // The verifier's own challenge is the one the browser was given. Without this the
    // exchange could send any verifier at all and the test would still pass.
    assert_eq!(
        oauth::base64url(&sha256(verifier.as_bytes())),
        challenge,
        "the verifier does not match the challenge the user authorized against"
    );
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes).into()
}

#[test]
fn a_forged_callback_is_discarded_and_does_not_disturb_the_real_flow() {
    // Any process running as the user can invoke the registered scheme.
    let mut b = broker();
    let _ = b.begin(&registration(), true, 0).unwrap();
    let mut t = granting(r#"{"access_token":"at"}"#);
    assert_eq!(
        b.complete(
            &mut t,
            &registration(),
            account(),
            "net.example:/cb?state=forged&code=abc",
            0,
        ),
        Err(AuthError::NoSuchFlow)
    );
    assert_eq!(b.flows_in_progress(), 1, "the real flow was disturbed");
    assert!(
        t.performed.is_empty(),
        "a forged callback reached the network"
    );
}

#[test]
fn a_user_who_declines_is_told_that_rather_than_shown_a_failure() {
    let mut b = broker();
    let url = b.begin(&registration(), true, 0).unwrap();
    let mut t = granting(r#"{"access_token":"at"}"#);
    assert_eq!(
        b.complete(
            &mut t,
            &registration(),
            account(),
            &format!(
                "net.example:/cb?error=access_denied&state={}",
                state_of(&url)
            ),
            0,
        ),
        Err(AuthError::Declined("access_denied".into()))
    );
}

#[test]
fn a_narrower_grant_than_was_asked_for_stops_the_account_being_added() {
    // The scope set is already the minimum. A narrower grant is an account that will
    // fail later in a way nothing connects back to the consent screen.
    let mut b = broker();
    let url = b.begin(&registration(), true, 0).unwrap();
    let mut t = granting(r#"{"access_token":"at","refresh_token":"rt","scope":"read"}"#);
    assert_eq!(
        b.complete(
            &mut t,
            &registration(),
            account(),
            &format!("net.example:/cb?state={}&code=abc", state_of(&url)),
            0,
        ),
        Err(AuthError::NarrowerThanAsked {
            granted: "read".into()
        })
    );
    assert!(
        b.store().read(account(), Item::Access).is_err(),
        "a pair that does not cover the scope set was stored"
    );
}

#[test]
fn a_refresh_keeps_the_previous_pair_until_the_new_one_is_confirmed() {
    let mut b = broker();
    b.store_pair(
        account(),
        &Pair {
            access: "old-at".into(),
            refresh: "old-rt".into(),
        },
    )
    .unwrap();
    let mut t = granting(r#"{"access_token":"new-at","refresh_token":"new-rt"}"#);
    b.refresh(&mut t, &registration(), account()).unwrap();

    assert_eq!(
        b.store().read(account(), Item::SupersededRefresh).unwrap(),
        "old-rt",
        "the previous pair was discarded before the new one proved itself"
    );
    b.confirm(account()).unwrap();
    assert!(b.store().read(account(), Item::SupersededRefresh).is_err());
}

#[test]
fn a_refresh_split_around_its_round_trip_stays_single_flight() {
    // D-122 lets the token endpoint's round trip run with the application let go of, so
    // the slot D-88's third point needs has to span the gap rather than one call.
    let mut b = broker();
    b.store_pair(
        account(),
        &Pair {
            access: "old-at".into(),
            refresh: "old-rt".into(),
        },
    )
    .unwrap();
    let out = b.begin_refresh(&registration(), account()).unwrap();
    assert_eq!(out.host(), "token.example.test");
    assert!(
        !format!("{out:?}").contains("old-rt"),
        "a begun refresh printed its token"
    );
    assert_eq!(
        b.begin_refresh(&registration(), account()).unwrap_err(),
        AuthError::Failed(FailureKind::AlreadyRunning),
        "a second refresh began while one was out"
    );

    let mut t = granting(r#"{"access_token":"new-at"}"#);
    let answer = out.exchange(&mut t);
    let sent = String::from_utf8(t.bodies[0].clone()).unwrap();
    assert!(sent.contains("refresh_token=old-rt"), "{sent}");
    let pair = b.finish_refresh(out, answer).unwrap();
    assert_eq!(pair.access, "new-at");
    assert_eq!(
        pair.refresh, "old-rt",
        "a non-rotating provider lost the token"
    );
    assert_eq!(b.store().read(account(), Item::Access).unwrap(), "new-at");

    // Finished, whatever the answer, so the next one may begin.
    let again = b.begin_refresh(&registration(), account()).unwrap();
    b.finish_refresh(again, Err(AuthError::Failed(FailureKind::Throttled)))
        .unwrap_err();
    assert!(b.begin_refresh(&registration(), account()).is_ok());
}

#[test]
fn a_refresh_that_cannot_read_its_token_gives_its_slot_back() {
    let mut b = broker();
    assert!(b.begin_refresh(&registration(), account()).is_err());
    b.store_pair(
        account(),
        &Pair {
            access: "at".into(),
            refresh: "rt".into(),
        },
    )
    .unwrap();
    assert!(b.begin_refresh(&registration(), account()).is_ok());
}

#[test]
fn a_provider_that_does_not_rotate_does_not_lose_the_refresh_token() {
    let mut b = broker();
    b.store_pair(
        account(),
        &Pair {
            access: "old-at".into(),
            refresh: "kept-rt".into(),
        },
    )
    .unwrap();
    let mut t = granting(r#"{"access_token":"new-at"}"#);
    let pair = b.refresh(&mut t, &registration(), account()).unwrap();
    assert_eq!(pair.refresh, "kept-rt");
}

#[test]
fn a_captive_portal_does_not_log_the_user_out() {
    // NFR-34's cascade, arriving from the credential store rather than the network. An
    // unparseable answer treated as authoritative prompts for re-authentication on
    // every account at once.
    let mut b = broker();
    b.store_pair(
        account(),
        &Pair {
            access: "at".into(),
            refresh: "rt".into(),
        },
    )
    .unwrap();
    let mut t = Replay::new();
    t.respond(
        "POST",
        "/token",
        Response {
            status: 200,
            headers: vec![],
            body: b"<html>Sign in to the network</html>".to_vec(),
        },
    );
    let outcome = b.refresh(&mut t, &registration(), account());
    assert_eq!(outcome, Err(AuthError::Failed(FailureKind::Unparseable)));
    assert!(!FailureKind::Unparseable.is_non_transient());
    assert_eq!(
        b.store().read(account(), Item::Refresh).unwrap(),
        "rt",
        "a hotel network discarded the account's credentials"
    );
}

#[test]
fn only_a_well_formed_denial_asks_the_user_to_sign_in_again() {
    let mut b = broker();
    b.store_pair(
        account(),
        &Pair {
            access: "at".into(),
            refresh: "rt".into(),
        },
    )
    .unwrap();
    let mut t = Replay::new();
    t.respond(
        "POST",
        "/token",
        Response {
            status: 400,
            headers: vec![],
            body: br#"{"error":"invalid_grant"}"#.to_vec(),
        },
    );
    let Err(AuthError::Failed(kind)) = b.refresh(&mut t, &registration(), account()) else {
        panic!("the refresh did not fail");
    };
    assert!(kind.is_non_transient());
}

#[test]
fn a_throttled_refresh_goes_to_the_scheduler_rather_than_to_the_user() {
    let mut b = broker();
    b.store_pair(
        account(),
        &Pair {
            access: "at".into(),
            refresh: "rt".into(),
        },
    )
    .unwrap();
    let mut t = Replay::new();
    t.on("POST", "/token", b"{}").fail_nth(
        "POST",
        "/token",
        0,
        TransportError::Throttled {
            retry_after_millis: 1000,
        },
    );
    assert_eq!(
        b.refresh(&mut t, &registration(), account()),
        Err(AuthError::Failed(FailureKind::Throttled))
    );
    assert!(!FailureKind::Throttled.is_non_transient());
}

#[test]
fn a_refresh_lost_in_transport_keeps_the_transports_own_reason() {
    for (error, kind) in [
        (
            TransportError::Unresolved,
            FailureKind::Transport(Reason::NameUnresolved),
        ),
        (
            TransportError::Unreachable,
            FailureKind::Transport(Reason::Unreachable),
        ),
        (
            TransportError::Untrusted,
            FailureKind::Transport(Reason::CertificateUntrusted),
        ),
        (
            TransportError::Unknown(Stage::Tls),
            FailureKind::Transport(Reason::NoAnswer(Stage::Tls)),
        ),
        (
            TransportError::Unknown(Stage::FirstByte),
            FailureKind::Transport(Reason::NoAnswer(Stage::FirstByte)),
        ),
        (
            TransportError::ServerError { status: 502 },
            FailureKind::ServerError,
        ),
    ] {
        let mut b = broker();
        b.store_pair(
            account(),
            &Pair {
                access: "at".into(),
                refresh: "rt".into(),
            },
        )
        .unwrap();
        let mut t = Replay::new();
        t.on("POST", "/token", b"{}")
            .fail_nth("POST", "/token", 0, error);
        assert_eq!(
            b.refresh(&mut t, &registration(), account()),
            Err(AuthError::Failed(kind))
        );
        assert!(!kind.is_non_transient());
    }
}

#[test]
fn a_profile_with_no_revocation_endpoint_sends_nothing() {
    let mut t = Replay::new();
    assert_eq!(revoke(&mut t, &profile(), "rt"), Ok(Revoked::NoEndpoint));
    assert!(t.performed.is_empty(), "a revocation reached the network");
}

#[test]
fn a_revocation_posts_the_refresh_token_to_the_declared_endpoint() {
    let mut p = profile();
    p.revoke = Some(Endpoint::new("token.example.test", "/revoke"));
    let mut t = Replay::new();
    t.on("POST", "/revoke", b"");
    assert_eq!(revoke(&mut t, &p, "the-rt"), Ok(Revoked::Accepted));
    let sent = String::from_utf8(t.bodies[0].clone()).unwrap();
    assert!(sent.contains("token=the-rt"), "{sent}");
    assert!(!sent.contains("client_secret"));
}

#[test]
fn a_refused_or_unreachable_revocation_is_reported_rather_than_retried() {
    let mut p = profile();
    p.revoke = Some(Endpoint::new("token.example.test", "/revoke"));
    let mut refused = Replay::new();
    refused.respond(
        "POST",
        "/revoke",
        Response {
            status: 400,
            headers: vec![],
            body: br#"{"error":"invalid_request"}"#.to_vec(),
        },
    );
    assert!(matches!(
        revoke(&mut refused, &p, "rt"),
        Err(AuthError::Failed(_))
    ));
    let mut down = Replay::new();
    down.on("POST", "/revoke", b"").fail_nth(
        "POST",
        "/revoke",
        0,
        TransportError::Unknown(Stage::FirstByte),
    );
    assert!(matches!(
        revoke(&mut down, &p, "rt"),
        Err(AuthError::Failed(_))
    ));
}

#[test]
fn erasure_leaves_nothing_and_says_so_by_enumeration() {
    // FR-4, and the enumeration is what makes the claim checkable rather than hopeful.
    let b = broker();
    b.store_pair(
        account(),
        &Pair {
            access: "at".into(),
            refresh: "rt".into(),
        },
    )
    .unwrap();
    b.store_pair(
        account(),
        &Pair {
            access: "at2".into(),
            refresh: "rt2".into(),
        },
    )
    .unwrap();
    assert_eq!(b.store().remaining(account()).unwrap().len(), 4);
    b.erase(account()).unwrap();
    assert_eq!(b.store().remaining(account()), Ok(vec![]));
}

/// A store that refuses to read the items `refuses` names, as a locked one refuses them all.
struct Refusing {
    items: InMemory,
    refuses: fn(Item) -> bool,
}

impl CredentialStore for Refusing {
    fn write(&self, a: AccountId, i: Item, secret: &str) -> Result<(), StoreError> {
        self.items.write(a, i, secret)
    }
    fn read(&self, a: AccountId, i: Item) -> Result<String, StoreError> {
        if (self.refuses)(i) {
            return Err(StoreError::Unavailable("locked".into()));
        }
        self.items.read(a, i)
    }
    fn delete(&self, a: AccountId, i: Item) -> Result<(), StoreError> {
        self.items.delete(a, i)
    }
}

#[test]
fn a_store_that_refuses_every_read_is_not_reported_as_erased() {
    // FR-4: a locked store cannot say an account's credentials are gone, whether or not they
    // are.
    let store = Refusing {
        items: InMemory::default(),
        refuses: |_| true,
    };
    let unconfirmed = Unconfirmed {
        found: vec![],
        unread: Item::ALL.to_vec(),
        why: StoreError::Unavailable("locked".into()),
    };
    assert_eq!(store.remaining(account()), Err(unconfirmed.clone()));
    store.write(account(), Item::Refresh, "rt").unwrap();
    assert_eq!(store.remaining(account()), Err(unconfirmed));
}

#[test]
fn one_refused_item_leaves_the_erasure_unconfirmed_and_what_was_found_reported() {
    // The refused item is the first asked for, so the later ones are found only if the check
    // goes on past the refusal.
    let store = Refusing {
        items: InMemory::default(),
        refuses: |i| i == Item::Access,
    };
    for item in [Item::Access, Item::Refresh, Item::Password] {
        store.write(account(), item, "a-secret").unwrap();
    }
    let unconfirmed = store.remaining(account()).unwrap_err();
    assert_eq!(unconfirmed.found, vec![Item::Refresh, Item::Password]);
    assert_eq!(unconfirmed.unread, vec![Item::Access]);
    assert_eq!(
        unconfirmed.to_string(),
        "the credential store is unavailable: locked; could not check access; \
         still present: refresh, password"
    );
}

#[test]
fn erasing_one_account_leaves_another_alone() {
    let b = broker();
    let other = AccountId::from_u128(2);
    for id in [account(), other] {
        b.store_pair(
            id,
            &Pair {
                access: "at".into(),
                refresh: "rt".into(),
            },
        )
        .unwrap();
    }
    b.erase(account()).unwrap();
    assert_eq!(b.store().remaining(other).unwrap().len(), 2);
}

/// A broker over a store that holds a pair, and refuses the reads `refuses` names.
fn refusing(refuses: fn(Item) -> bool) -> Broker<Refusing> {
    let items = InMemory::default();
    let pair = Pair {
        access: "at".into(),
        refresh: "rt".into(),
    };
    store_pair(&items, account(), &pair).unwrap();
    Broker::new(Refusing { items, refuses })
}

#[test]
fn a_token_the_store_will_not_read_is_unavailable_and_not_absent() {
    // D-88: *not there* asks for a sign-in, and a store that refused has not said that. There is
    // no superseded pair, so falling back to one answered *not there*.
    for refuses in [(|i| i == Item::Access) as fn(Item) -> bool, |i| {
        i == Item::Refresh
    }] {
        assert_eq!(
            refusing(refuses).usable(account()),
            Err(AuthError::Store(StoreError::Unavailable("locked".into())))
        );
    }
}

#[test]
fn a_superseded_token_stands_in_for_one_that_is_gone_and_not_for_one_refused() {
    // A provider that rotates has spent the superseded token, and presenting it can end the
    // grant.
    let b = refusing(|i| i == Item::Refresh);
    b.store()
        .write(account(), Item::SupersededRefresh, "spent-rt")
        .unwrap();
    assert!(matches!(
        b.usable(account()),
        Err(AuthError::Store(StoreError::Unavailable(_)))
    ));

    let b = refusing(|_| false);
    b.store()
        .write(account(), Item::SupersededRefresh, "previous-rt")
        .unwrap();
    b.store().delete(account(), Item::Refresh).unwrap();
    assert_eq!(b.usable(account()).unwrap().refresh, "previous-rt");
}

#[test]
fn a_pair_the_store_will_not_read_is_not_replaced() {
    // D-88's fourth point: the previous pair is kept, which takes reading it.
    let b = refusing(|i| i == Item::Refresh);
    let next = Pair {
        access: "new-at".into(),
        refresh: "new-rt".into(),
    };
    assert!(matches!(
        b.store_pair(account(), &next),
        Err(AuthError::Store(StoreError::Unavailable(_)))
    ));
    assert_eq!(
        b.store().items.read(account(), Item::Refresh).unwrap(),
        "rt"
    );
}
