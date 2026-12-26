//! #445 — a credential store that refuses a refresh: to hand over the pair it needs, or to hold
//! the pair it was granted. Both at a launch and once a token expires while the app runs.

use super::*;
use sift_credentials::oauth::Broker;
use sift_credentials::store::{CredentialStore, Item, StoreError};
use sift_foundation::limits::L37_UNREACHABLE_AFTER;
use sift_net::condition::{Conditions, LinkClass, Metered, Reachability};
use sift_provider::transport::{Request, Response, Transport, TransportError};
use std::sync::{Arc, Mutex};

/// What the store says of itself as it refuses, which nothing may repeat.
const REFUSAL: &str = "canary-store-text";

/// The items a store refuses, by what is asked of them.
#[derive(Clone, Copy)]
struct Refuses {
    reads: fn(Item) -> bool,
    writes: fn(Item) -> bool,
    deletes: fn(Item) -> bool,
}

const NOTHING: Refuses = Refuses {
    reads: |_| false,
    writes: |_| false,
    deletes: |_| false,
};

/// The store an application had, which now refuses reads, writes and deletions separately.
#[derive(Clone)]
struct Door {
    behind: Credentials,
    refuses: Arc<Mutex<Refuses>>,
}

impl Door {
    fn refuse(&self, refuses: Refuses) {
        *self.refuses.lock().expect("refuses") = refuses;
    }

    fn ask(&self, asked: fn(&Refuses) -> fn(Item) -> bool, item: Item) -> Result<(), StoreError> {
        if asked(&self.refuses.lock().expect("refuses"))(item) {
            return Err(StoreError::Unavailable(REFUSAL.into()));
        }
        Ok(())
    }
}

impl CredentialStore for Door {
    fn write(&self, account: AccountId, item: Item, secret: &str) -> Result<(), StoreError> {
        self.ask(|r| r.writes, item)?;
        self.behind.write(account, item, secret)
    }
    fn read(&self, account: AccountId, item: Item) -> Result<String, StoreError> {
        self.ask(|r| r.reads, item)?;
        self.behind.read(account, item)
    }
    fn delete(&self, account: AccountId, item: Item) -> Result<(), StoreError> {
        self.ask(|r| r.deletes, item)?;
        self.behind.delete(account, item)
    }
}

/// A sign-in server that rotates: it honours the refresh token it granted last, once, and
/// denies the grant to any other.
#[derive(Clone)]
struct Rotating(Arc<Mutex<Grant>>);

struct Grant {
    honoured: String,
    /// The refresh tokens it was asked with, in order.
    presented: Vec<String>,
    down: bool,
}

impl Transport for Rotating {
    fn exchange(&mut self, request: &Request<'_>) -> Result<Response, TransportError> {
        let mut grant = self.0.lock().expect("grant");
        let body = String::from_utf8(request.body.to_vec()).expect("a form");
        let token = body
            .split('&')
            .find_map(|field| field.strip_prefix("refresh_token="))
            .expect("a refresh")
            .to_owned();
        grant.presented.push(token.clone());
        if grant.down {
            return Err(TransportError::Unresolved);
        }
        if token != grant.honoured {
            let mut denied = Response::ok(br#"{"error":"invalid_grant"}"#);
            denied.status = 400;
            return Ok(denied);
        }
        grant.honoured = format!("canary-rt-{}", grant.presented.len());
        Ok(Response::ok(
            format!(
                r#"{{"access_token":"fresh-at","refresh_token":"{}"}}"#,
                grant.honoured
            )
            .as_bytes(),
        ))
    }
}

/// One token account that must renew its token before it can sync.
struct Account {
    app: App,
    id: AccountId,
    name: &'static str,
    door: Door,
    server: Rotating,
    /// Requests the mail server has had, where it is one that refuses an expired token.
    asked: Option<Arc<std::sync::atomic::AtomicUsize>>,
    installation: Option<Installation>,
}

impl Account {
    fn new(mut app: App, id: AccountId, name: &'static str) -> Self {
        let door = Door {
            behind: app.broker.store().clone(),
            refuses: Arc::new(Mutex::new(NOTHING)),
        };
        app.broker = Broker::new(Credentials(Arc::new(door.clone())));
        app.credentials = Credentials(Arc::new(door.clone()));
        let server = Rotating(Arc::new(Mutex::new(Grant {
            honoured: "the-refresh-token".to_owned(),
            presented: Vec::new(),
            down: false,
        })));
        let theirs = server.clone();
        app.token_transport =
            Arc::new(move |_| Ok(Box::new(theirs.clone()) as Box<dyn Transport + Send>));
        app.observe_network(Conditions {
            reachability: Reachability::Online,
            link: LinkClass::Wifi,
            metered: Metered::No,
            constrained: false,
            network_identity: None,
        });
        Self {
            app,
            id,
            name,
            door,
            server,
            asked: None,
            installation: None,
        }
    }

    /// Its token expired while the app ran.
    fn running() -> Self {
        let e = an_hour_after_sign_in(200, "");
        Self {
            asked: Some(e.polls),
            ..Self::new(e.app, e.id, "work")
        }
    }

    /// The app has just been launched.
    fn restored(tag: &str) -> Self {
        let i = Installation::new(tag);
        let id = i.sign_in();
        let app = i.launch(&i.configured(), 200, "");
        Self {
            installation: Some(i),
            ..Self::new(app, id, "Work")
        }
    }

    fn both(tag: &str) -> [Self; 2] {
        [Self::running(), Self::restored(tag)]
    }

    /// A server account whose password is stored and whose adapter is yet to be built.
    fn password() -> Self {
        let kind = authorize::password_kinds()
            .next()
            .expect("the register has a kind added by password")
            .kind;
        let mut app = App::new();
        app.broker = Broker::new(Credentials(Arc::new(Keys::default())));
        app.connect_servers_with(Arc::new(|d, _, _, _| Ok(d.replayed())));
        let id = app
            .add_password_account("home", kind, "mail.example.test", "someone", "a-password")
            .expect("added");
        app.account("home").expect("open").adapter = None;
        let a = Self::new(app, id, "home");
        a.door
            .behind
            .write(id, Item::Password, "a-password")
            .expect("stored");
        a
    }

    /// The wheel's poll of the account: whether it synced.
    fn poll(&mut self) -> bool {
        let mut report = TickReport::default();
        App::perform_held(&mut self.app, &Due::Sync(self.id), &mut report);
        !report.synced.is_empty()
    }

    fn condition(&mut self) -> AccountCondition {
        self.app.condition_of(self.name).expect("open")
    }

    fn unavailable(&mut self) -> bool {
        self.app
            .account(self.name)
            .expect("open")
            .credentials_unavailable
    }

    fn presented(&self) -> Vec<String> {
        self.server.0.lock().expect("grant").presented.clone()
    }

    fn stored(&self, item: Item) -> Option<String> {
        self.door.behind.read(self.id, item).ok()
    }

    /// Left *storage unavailable* by one poll, and the store then opened.
    fn refused_a_read(&mut self) {
        self.door.refuse(Refuses {
            reads: |_| true,
            ..NOTHING
        });
        assert!(!self.poll(), "{}: synced", self.name);
        assert!(self.unavailable(), "{}: never unavailable", self.name);
        self.door.refuse(NOTHING);
    }

    /// Granted a pair the store refuses to hold.
    fn refused_a_grant(&mut self) {
        self.door.refuse(Refuses {
            writes: |_| true,
            ..NOTHING
        });
        assert!(!self.poll(), "{}: synced", self.name);
        assert_eq!(self.presented(), ["the-refresh-token"], "{}", self.name);
        assert_eq!(self.condition(), AccountCondition::StorageUnavailable);
    }
}

/// The application, saying after every held step whether the account's credentials are
/// unavailable.
struct Watched<'a> {
    app: &'a mut App,
    id: AccountId,
    seen: Vec<bool>,
}

impl Locked for Watched<'_> {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        let answer = step(self.app);
        let account = self.app.by_id(self.id).expect("open");
        self.seen.push(account.credentials_unavailable);
        Some(answer)
    }
}

#[test]
fn a_store_that_will_not_hand_over_the_pair_is_storage_unavailable_until_it_does() {
    // The first refuses everything. The others refuse one item, with no superseded one behind
    // it, which used to read as holding no pair at all.
    for reads in [
        (|_| true) as fn(Item) -> bool,
        |i| i == Item::Access,
        |i| i == Item::Refresh,
    ] {
        for mut a in Account::both("store-unread") {
            a.door.refuse(Refuses { reads, ..NOTHING });
            for _ in 0..3 {
                assert!(!a.poll());
                assert_eq!(
                    a.condition(),
                    AccountCondition::StorageUnavailable,
                    "{}",
                    a.name
                );
            }
            assert_eq!(a.presented(), [""; 0], "{}: asked with nothing", a.name);

            // Nobody does anything but unlock it.
            a.door.refuse(NOTHING);
            assert!(a.poll(), "{}: the next poll did not sync", a.name);
            assert_eq!(a.condition(), AccountCondition::Healthy, "{}", a.name);
        }
    }
}

#[test]
fn an_account_with_nothing_stored_needs_authentication_and_its_store_is_available() {
    let [running, restored] = Account::both("store-empty");
    for mut a in [running, restored, Account::password()] {
        a.refused_a_read();
        a.door.behind.erase(a.id).expect("erased");
        assert!(!a.poll());
        assert_eq!(
            a.condition(),
            AccountCondition::NeedsAuthentication,
            "{}",
            a.name
        );
        assert!(!a.unavailable(), "{}: the store answered", a.name);
        assert_eq!(a.presented(), [""; 0], "{}", a.name);
    }
}

#[test]
fn a_granted_pair_the_store_will_not_hold_is_kept_until_it_does_and_never_used_before() {
    // The sign-in server has spent the pair the store still has, so losing the new one locked
    // the account out.
    for writes in [
        (|_| true) as fn(Item) -> bool,
        |i| i == Item::Refresh,
        |i| i == Item::Access,
        |i| i == Item::SupersededRefresh,
    ] {
        for mut a in Account::both("store-unwritten") {
            a.door.refuse(Refuses { writes, ..NOTHING });
            for polls in 1..=3 {
                assert!(!a.poll(), "{}: synced on a pair not stored", a.name);
                assert_eq!(
                    a.condition(),
                    AccountCondition::StorageUnavailable,
                    "{}",
                    a.name
                );
                // D-88: neither server is given anything of it.
                assert_eq!(a.presented(), ["the-refresh-token"], "{}", a.name);
                if let Some(asked) = &a.asked {
                    assert_eq!(count(asked), polls, "walked again without a new token");
                }
            }

            a.door.refuse(NOTHING);
            assert!(a.poll(), "{}: the next poll did not sync", a.name);
            assert_eq!(a.condition(), AccountCondition::Healthy, "{}", a.name);
            assert_eq!(a.presented(), ["the-refresh-token", "canary-rt-1"]);
            assert_eq!(a.stored(Item::Refresh).as_deref(), Some("canary-rt-2"));
        }
    }
}

#[test]
fn a_kept_pair_never_replaces_a_newer_sign_in() {
    for mut a in Account::both("store-newer") {
        a.refused_a_grant();
        // Signed in to again, by whatever way that comes to exist.
        for (item, token) in [(Item::Access, "newer-at"), (Item::Refresh, "newer-rt")] {
            a.door.behind.write(a.id, item, token).expect("stored");
        }
        "newer-rt".clone_into(&mut a.server.0.lock().expect("grant").honoured);

        a.door.refuse(NOTHING);
        assert!(a.poll(), "{}", a.name);
        assert_eq!(a.presented(), ["the-refresh-token", "newer-rt"]);
        for item in Item::ALL {
            assert_ne!(a.stored(*item).as_deref(), Some("canary-rt-1"), "{item:?}");
        }
    }
}

#[test]
fn a_removal_takes_a_kept_pair_with_it() {
    let mut a = Account::restored("kept-removed");
    a.refused_a_grant();
    App::forget_account_held(&mut a.app, a.name).expect("removed");
    a.door.refuse(NOTHING);
    let _ = a.app.tick();
    assert_eq!(a.door.behind.remaining(a.id), Ok(vec![]));
}

#[test]
fn a_refused_removal_puts_a_kept_pair_back() {
    for still_refused in [false, true] {
        let mut a = Account::restored(&format!("kept-put-back-{still_refused}"));
        a.refused_a_grant();
        // The access token goes, and the refresh token is where the store refuses.
        a.door.refuse(Refuses {
            writes: if still_refused {
                |_| true
            } else {
                NOTHING.writes
            },
            deletes: |i| i == Item::Refresh,
            ..NOTHING
        });
        App::forget_account_held(&mut a.app, a.name).expect_err("refused");
        let stored = a.stored(Item::Refresh);
        if still_refused {
            assert_eq!(stored.as_deref(), Some("the-refresh-token"));
        } else {
            assert_eq!(stored.as_deref(), Some("canary-rt-1"));
        }

        a.door.refuse(NOTHING);
        assert!(a.poll(), "still refused: {still_refused}");
        assert_eq!(a.presented(), ["the-refresh-token", "canary-rt-1"]);
        assert_eq!(a.condition(), AccountCondition::Healthy);
    }
}

#[test]
fn a_store_that_opens_again_leaves_what_is_wrong_with_the_server_to_be_said() {
    for mut a in Account::both("store-reopened") {
        a.door.refuse(Refuses {
            reads: |_| true,
            ..NOTHING
        });
        assert!(!a.poll());
        assert!(a.unavailable());

        a.door.refuse(NOTHING);
        a.server.0.lock().expect("grant").down = true;
        assert!(!a.poll());
        assert_eq!(a.condition(), AccountCondition::Healthy, "{}", a.name);
        for _ in 1..L37_UNREACHABLE_AFTER {
            a.app.sync(a.name, 1).expect_err("unreachable");
        }
        assert_eq!(
            a.condition(),
            AccountCondition::ServerUnreachable,
            "{}",
            a.name
        );
    }
}

#[test]
fn a_store_that_opens_again_is_not_blamed_for_what_this_machine_cannot_build() {
    let [mut running, mut restored] = Account::both("store-unbuilt");
    let mut password = Account::password();
    for a in [&mut running, &mut restored, &mut password] {
        a.refused_a_read();
    }
    // Each fails once the store has handed over what it was asked for: before the sign-in
    // server is asked, after it has granted, and with no sign-in server at all.
    let why = "no trust store";
    running.app.token_transport = Arc::new(move |_| Err(why.to_owned()));
    restored.app.bearer = Arc::new(move |_, _| Err(why.to_owned()));
    password
        .app
        .connect_servers_with(Arc::new(move |_, _, _, _| Err(why.to_owned())));

    for (mut a, presented) in [(running, 0), (restored, 1), (password, 0)] {
        let said = a.app.sync(a.name, 1).expect_err("nothing to sync with");
        assert!(said.contains(why), "{}: {said}", a.name);
        assert_eq!(a.presented().len(), presented, "{}", a.name);
        assert!(!a.unavailable(), "{}: the store answered", a.name);
        assert_eq!(a.condition(), AccountCondition::Healthy, "{}", a.name);
    }
}

#[test]
fn a_refused_poll_never_says_the_store_is_back() {
    for mut a in Account::both("store-steady") {
        a.door.refuse(Refuses {
            reads: |_| true,
            ..NOTHING
        });
        assert!(!a.poll());

        // The pair is read, and the one it is exchanged for refused. Then that one is refused
        // again, before anything is read.
        a.door.refuse(Refuses {
            writes: |_| true,
            ..NOTHING
        });
        for _ in 0..2 {
            let mut watched = Watched {
                app: &mut a.app,
                id: a.id,
                seen: Vec::new(),
            };
            let mut report = TickReport::default();
            App::perform_held(&mut watched, &Due::Sync(a.id), &mut report);
            assert!(watched.seen.len() > 1, "{}: watched nothing", a.name);
            assert!(
                watched.seen.iter().all(|unavailable| *unavailable),
                "{}: {:?}",
                a.name,
                watched.seen
            );
        }
    }
}

#[test]
fn a_refresh_already_out_says_nothing_of_the_store() {
    for mut a in Account::both("store-busy") {
        for unavailable in [false, true] {
            a.app.account(a.name).expect("open").credentials_unavailable = unavailable;
            assert!(a.app.broker.claim_refresh(a.id));
            assert!(!a.poll());
            a.app.broker.release_refresh(a.id);
            assert_eq!(a.unavailable(), unavailable, "{}", a.name);
            assert!(!a.app.account(a.name).expect("open").needs_authentication);
        }
    }
}

#[test]
fn a_completed_sync_ends_storage_unavailable_and_not_needs_authentication() {
    let mut a = Account::running();
    assert!(a.poll(), "renewed");
    let account = a.app.account(a.name).expect("open");
    account.credentials_unavailable = true;
    account.needs_authentication = true;
    assert!(a.poll());
    assert_eq!(a.presented().len(), 1, "the token was still good");
    assert!(!a.unavailable());
    assert!(a.app.account(a.name).expect("open").needs_authentication);
}

#[test]
fn nothing_of_a_refused_pair_or_of_the_stores_own_words_is_written_down() {
    let quiet = |text: &str| {
        for secret in ["canary", "fresh-at", "the-refresh-token", "first-at"] {
            assert!(!text.contains(secret), "`{secret}` in {text}");
        }
    };
    let refusals = [
        Refuses {
            reads: |_| true,
            ..NOTHING
        },
        Refuses {
            writes: |_| true,
            ..NOTHING
        },
    ];
    for refuses in refusals {
        // At a launch, and then with an adapter whose token the mail server refuses.
        let mut a = Account::restored("store-quiet");
        a.door.refuse(refuses);
        let mut report = TickReport::default();
        App::perform_held(&mut a.app, &Due::Sync(a.id), &mut report);
        let refused = App::reconnect_held(&mut a.app, a.name)
            .expect("reached")
            .expect_err("refused");
        quiet(&format!("{report:?} {refused:?} {}", refused.why));

        let expired = an_hour_after_sign_in(200, "").app.accounts.remove("work");
        a.app.account(a.name).expect("open").adapter = expired.expect("open").adapter;
        App::perform_held(&mut a.app, &Due::Sync(a.id), &mut report);
        let refused = App::refresh_held(&mut a.app, a.id).expect_err("refused");
        quiet(&format!("{report:?} {refused:?} {}", refused.why));
        quiet(&format!("{:?} {:?}", a.app.grants, a.app.broker));

        let log = a.installation.as_ref().expect("installed").log();
        assert!(
            log.contains(" credentials refresh ") && log.contains(" reason=credential_store"),
            "{log}"
        );
        quiet(&log);
    }
}

#[test]
fn a_reconnect_overtaken_by_a_removal_does_not_present_the_pair_a_kept_one_replaces() {
    let mut a = Account::restored("kept-overtaken");
    a.refused_a_grant();
    a.door.refuse(NOTHING);
    a.app.grants.removing(a.id);
    let refused = App::reconnect_held(&mut a.app, a.name)
        .expect("reached")
        .expect_err("being removed");
    assert_eq!(refused.skip, diagnostics::Skip::Busy);
    assert_eq!(a.presented(), ["the-refresh-token"]);

    // The removal was refused, so the account goes on with the pair it was granted.
    a.app
        .grants
        .kept(a.id, &Credentials(Arc::new(a.door.clone())));
    assert!(a.poll());
    assert_eq!(a.presented(), ["the-refresh-token", "canary-rt-1"]);
}
