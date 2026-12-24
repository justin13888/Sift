//! D-89 — adding a mailbox that is already configured is warned about, not refused.
//!
//! The address is read by the adapter at sign-in and held with the account. These drive the
//! sign-in path the shells take (`add_provider_account`) over the recorded corpus, whose
//! profile names the mailbox, rather than setting the address by hand — the claim is that a
//! sign-in reads it, not that a field can hold it.

use sift_app::App;
use sift_provider::adapter::{
    Adapter, Cursor, Delta, Envelope, Failure, MutationOutcome, PartDescriptor, RemoteFolder,
    RemoteFolderId, RemoteMessageId, SearchTerm, WireMutation,
};
use sift_provider::capability::Capabilities;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn first_kind() -> sift_registry::ProviderKind {
    sift_registry::KINDS[0].kind
}

fn signed_in(app: &mut App, name: &str) {
    app.add_provider_account(name, first_kind(), sift_app::authorize::replayed())
        .expect("added");
}

#[test]
fn a_sign_in_reads_whose_mailbox_it_reached() {
    let mut app = App::new();
    signed_in(&mut app, "work");
    assert_eq!(
        app.account("work").expect("open").address.as_deref(),
        Some("someone@example.test")
    );
}

#[test]
fn a_second_sign_in_to_one_mailbox_names_the_first_and_both_are_kept() {
    let mut app = App::new();
    signed_in(&mut app, "work");
    signed_in(&mut app, "work again");
    // Warned, not refused: both accounts exist, and each names the other.
    assert_eq!(app.same_mailbox("work again"), ["work"]);
    assert_eq!(app.same_mailbox("work"), ["work again"]);
}

#[test]
fn a_different_mailbox_or_an_unknown_one_raises_no_warning() {
    let mut app = App::new();
    signed_in(&mut app, "work");
    signed_in(&mut app, "personal");
    app.account("personal").expect("open").address = Some("someone-else@example.test".into());
    assert!(app.same_mailbox("personal").is_empty());

    // The recorded corpus is not a sign-in, so it says nothing about whose mailbox it is —
    // and a warning on no evidence is one a person learns to dismiss.
    app.add_replayed_account("fixtures").expect("added");
    assert_eq!(app.account("fixtures").expect("open").address, None);
    assert!(app.same_mailbox("fixtures").is_empty());
    assert_eq!(app.same_mailbox("work"), Vec::<String>::new());
}

#[test]
fn one_mailbox_reached_through_two_provider_kinds_is_still_warned_about() {
    // An address names a mailbox whichever protocol reaches it, so the warning compares
    // across kinds; only revocation, which protects one client's grant, stays within a kind.
    let [first, second, ..] = sift_registry::KINDS else {
        panic!("two kinds");
    };
    let mut app = App::new();
    app.add_provider_account("one", first.kind, sift_app::authorize::replayed())
        .expect("added");
    app.add_provider_account("other", second.kind, sift_app::authorize::replayed())
        .expect("added");
    assert_eq!(app.same_mailbox("other"), ["one"]);
    assert_eq!(app.same_mailbox("one"), ["other"]);
}

#[test]
fn the_comparison_ignores_case_because_the_provider_may_not_preserve_it() {
    let mut app = App::new();
    signed_in(&mut app, "work");
    signed_in(&mut app, "again");
    app.account("again").expect("open").address = Some("Someone@Example.TEST".into());
    assert_eq!(app.same_mailbox("again"), ["work"]);
}

/// A server reached by password, whose discovery names `address`, and which counts how often
/// it is asked whose mailbox it is.
#[derive(Clone)]
struct Session {
    capabilities: Capabilities,
    address: Option<&'static str>,
    reachable: Arc<AtomicBool>,
    asked: Arc<AtomicUsize>,
}

#[derive(Debug)]
struct Unreachable;

impl core::fmt::Display for Unreachable {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("unreachable")
    }
}

impl Session {
    fn new(address: Option<&'static str>) -> Self {
        Self {
            capabilities: password_kind().replayed().capabilities().clone(),
            address,
            reachable: Arc::new(AtomicBool::new(true)),
            asked: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn answer<T>(&self, ok: T) -> Result<T, Unreachable> {
        if self.reachable.load(Ordering::Relaxed) {
            Ok(ok)
        } else {
            Err(Unreachable)
        }
    }
}

impl Adapter for Session {
    type Error = Unreachable;

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Unreachable> {
        self.answer(Vec::new())
    }
    fn delta(&self, _: &RemoteFolderId, _: Option<&Cursor>) -> Result<Delta, Unreachable> {
        Err(Unreachable)
    }
    fn fetch_envelopes(&self, _: &[RemoteMessageId]) -> Result<Vec<Envelope>, Unreachable> {
        Err(Unreachable)
    }
    fn structure(&self, _: &RemoteMessageId) -> Result<Vec<PartDescriptor>, Unreachable> {
        Err(Unreachable)
    }
    fn fetch_part(&self, _: &RemoteMessageId, _: &str) -> Result<Vec<u8>, Unreachable> {
        Err(Unreachable)
    }
    fn apply(&self, _: &[WireMutation]) -> Result<Vec<MutationOutcome>, Unreachable> {
        Err(Unreachable)
    }
    fn watch(&self, _: &[RemoteFolderId]) -> Result<(), Unreachable> {
        Ok(())
    }
    fn search(&self, _: &[SearchTerm], _: usize) -> Result<Vec<RemoteMessageId>, Unreachable> {
        Err(Unreachable)
    }
    fn classify(&self, _: &Unreachable) -> Failure {
        Failure::Transient
    }
    fn mailbox_address(&self) -> Result<Option<String>, Unreachable> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        self.answer(self.address.map(str::to_owned))
    }
}

fn password_kind() -> &'static sift_registry::Descriptor {
    sift_app::authorize::password_kinds()
        .next()
        .expect("the register has a kind added by password")
}

fn added_by_password(app: &mut App, name: &str, session: &Session) {
    app.add_account_of_kind(
        name,
        Box::new(session.clone()),
        password_kind().kind.as_str(),
    )
    .expect("added");
}

#[test]
fn a_password_account_reads_its_address_at_its_first_sync_and_is_then_warned_about() {
    // Its add makes no request, so the duplicate is not known until the server has answered.
    let mut app = App::new();
    signed_in(&mut app, "work");
    let session = Session::new(Some("someone@example.test"));
    added_by_password(&mut app, "home", &session);
    assert_eq!(app.account("home").expect("open").address, None);
    assert!(app.same_mailbox("home").is_empty());
    assert_eq!(session.asked.load(Ordering::Relaxed), 0, "the add asked");

    app.sync("home", 1).expect("synced");
    assert_eq!(
        app.account("home").expect("open").address.as_deref(),
        Some("someone@example.test")
    );
    assert_eq!(app.same_mailbox("home"), ["work"]);
    assert_eq!(app.same_mailbox("work"), ["home"]);

    // Read once: a known address is not asked for again.
    app.sync("home", 1).expect("synced");
    assert_eq!(session.asked.load(Ordering::Relaxed), 1);
}

#[test]
fn a_failed_sync_does_not_ask_and_a_later_one_that_succeeds_does() {
    let mut app = App::new();
    let session = Session::new(Some("someone@example.test"));
    added_by_password(&mut app, "home", &session);
    session.reachable.store(false, Ordering::Relaxed);
    app.sync("home", 1).expect_err("unreachable");
    assert_eq!(session.asked.load(Ordering::Relaxed), 0);
    assert_eq!(app.account("home").expect("open").address, None);

    session.reachable.store(true, Ordering::Relaxed);
    app.sync("home", 1).expect("synced");
    assert_eq!(
        app.account("home").expect("open").address.as_deref(),
        Some("someone@example.test")
    );
}

#[test]
fn a_session_that_names_no_address_leaves_it_unknown_and_raises_no_warning() {
    // A server that signs in by a bare name says nothing about whose mailbox it is.
    let mut app = App::new();
    added_by_password(&mut app, "home", &Session::new(None));
    added_by_password(&mut app, "lab", &Session::new(None));
    app.sync("home", 1).expect("synced");
    app.sync("lab", 1).expect("synced");
    assert_eq!(app.account("home").expect("open").address, None);
    assert!(app.same_mailbox("home").is_empty());
}

#[test]
fn a_sync_of_an_account_signed_in_through_a_browser_does_not_ask_again() {
    // Its sign-in already asked; an address it could not learn there stays unknown rather
    // than costing a request on every sync.
    let oauth = sift_app::authorize::offered(|_| true)
        .next()
        .expect("the register has a kind added through a browser");
    let mut app = App::new();
    let session = Session::new(Some("someone@example.test"));
    app.add_account_of_kind("work", Box::new(session.clone()), oauth.kind.as_str())
        .expect("added");
    app.sync("work", 1).expect("synced");
    assert_eq!(session.asked.load(Ordering::Relaxed), 0);
    assert_eq!(app.account("work").expect("open").address, None);
}
