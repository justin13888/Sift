//! FR-1's other sign-in: an account added by server address, user name and password.
//!
//! The kind is the register's own and is never named here — these take the first kind the
//! register says is added by password, so the application is tested against the flow rather
//! than against a provider.
//!
//! What a refused password does is tested over an adapter of the test's own, because the claim
//! is the application's: an explicit refusal latches *needs authentication*, nothing more is
//! sent until a new password is entered, and a transport failure latches nothing (D-88).

use sift_app::App;
use sift_app::signin::ServerCheck;
use sift_foundation::condition::AccountCondition;
use sift_provider::adapter::{
    Adapter, Cursor, Delta, Envelope, Failure, MutationOutcome, PartDescriptor, Reason,
    RemoteFolder, RemoteFolderId, RemoteMessageId, SearchTerm, WireMutation,
};
use sift_provider::capability::Capabilities;
use sift_provider::transport::Stage;
use sift_registry::ProviderKind;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

fn password_kind() -> ProviderKind {
    sift_app::authorize::password_kinds()
        .next()
        .expect("the register has a kind added by password")
        .kind
}

fn oauth_kind() -> ProviderKind {
    sift_app::authorize::offered(|_| true)
        .next()
        .expect("the register has a kind added through a browser")
        .kind
}

/// An application whose server accounts are reached through the register's recorded server,
/// which answers session discovery and nothing else.
fn replayed_servers() -> App {
    let mut app = App::new();
    app.connect_servers_with(Arc::new(|descriptor, _, _, _| Ok(descriptor.replayed())));
    app
}

#[test]
fn a_server_account_is_added_read_only_with_its_server_recorded_once_its_session_answers() {
    let mut app = replayed_servers();
    let id = app
        .add_password_account(
            "home",
            password_kind(),
            " Mail.Example.Test:8443/ ",
            " someone@example.test ",
            "a-made-up-password",
        )
        .expect("added");
    let account = app.account("home").expect("open");
    assert_eq!(account.id, id);
    assert_eq!(account.kind, password_kind().as_str());
    assert!(
        !account.writes_enabled,
        "D-110: an account starts read-only"
    );
    assert!(!account.needs_authentication);
    let server = account.server.as_ref().expect("the server is recorded");
    assert_eq!(server.address, "https://mail.example.test:8443");
    assert_eq!(server.username, "someone@example.test");
    assert!(account.adapter.is_some(), "the adapter that asked is kept");
    assert!(sift_app::takes_password(&account.kind));
}

#[test]
fn an_unusable_server_user_or_password_is_refused_and_adds_nothing() {
    let mut app = App::new();
    let kind = password_kind();
    for (server, user, password) in [
        // HTTPS only (D-30): a plain address is refused rather than upgraded.
        ("http://mail.example.test", "someone", "p"),
        ("https://mail.example.test/jmap", "someone", "p"),
        ("", "someone", "p"),
        ("mail.example.test", "  ", "p"),
        // Basic authentication cannot carry a colon in the name.
        ("mail.example.test", "some:one", "p"),
        ("mail.example.test", "someone", ""),
    ] {
        let refused = app.add_password_account("home", kind, server, user, password);
        assert!(refused.is_err(), "{server:?} {user:?} was accepted");
    }
    assert!(
        app.account("home").is_err(),
        "a refused sign-in added an account"
    );

    let refused = app.add_password_account("work", oauth_kind(), "mail.example.test", "u", "p");
    assert!(refused.is_err(), "a browser kind was added by password");
    assert!(app.account("work").is_err());
}

#[test]
fn a_password_is_set_only_on_an_account_that_signs_in_with_one() {
    let mut app = replayed_servers();
    app.add_replayed_account("fixtures").expect("added");
    assert!(app.set_password("fixtures", "p").is_err());
    app.add_password_account("home", password_kind(), "mail.example.test", "u", "p")
        .expect("added");
    assert!(app.set_password("home", "").is_err(), "an empty password");
    app.set_password("home", "another").expect("set");
}

/// A server that accepts one password, and counts every request it is sent.
#[derive(Clone)]
struct Server {
    capabilities: Capabilities,
    accepts: &'static str,
    presented: Arc<Mutex<String>>,
    requests: Arc<AtomicUsize>,
    /// Answer every request as a transport failure instead.
    unreachable: bool,
}

#[derive(Debug)]
struct Said(&'static str);

impl core::fmt::Display for Said {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.0)
    }
}

impl Server {
    fn new(accepts: &'static str, presented: &str) -> Self {
        Self {
            capabilities: sift_app::authorize::password_kinds()
                .next()
                .expect("a password kind")
                .replayed()
                .capabilities()
                .clone(),
            accepts,
            presented: Arc::new(Mutex::new(presented.to_owned())),
            requests: Arc::new(AtomicUsize::new(0)),
            unreachable: false,
        }
    }

    fn answer<T>(&self, ok: T) -> Result<T, Said> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        if self.unreachable {
            return Err(Said("unreachable"));
        }
        if *self.presented.lock().expect("lock") == self.accepts {
            Ok(ok)
        } else {
            Err(Said("refused"))
        }
    }
}

impl Adapter for Server {
    type Error = Said;

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Said> {
        self.answer(Vec::new())
    }
    fn delta(&self, _: &RemoteFolderId, _: Option<&Cursor>) -> Result<Delta, Said> {
        Err(Said("not asked"))
    }
    fn fetch_envelopes(&self, _: &[RemoteMessageId]) -> Result<Vec<Envelope>, Said> {
        Err(Said("not asked"))
    }
    fn structure(&self, _: &RemoteMessageId) -> Result<Vec<PartDescriptor>, Said> {
        self.answer(Vec::new())
    }
    fn fetch_part(&self, _: &RemoteMessageId, _: &str) -> Result<Vec<u8>, Said> {
        self.answer(Vec::new())
    }
    fn apply(&self, _: &[WireMutation]) -> Result<Vec<MutationOutcome>, Said> {
        Err(Said("not asked"))
    }
    fn watch(&self, _: &[RemoteFolderId]) -> Result<(), Said> {
        Ok(())
    }
    fn search(&self, _: &[SearchTerm], _: usize) -> Result<Vec<RemoteMessageId>, Said> {
        Err(Said("not asked"))
    }
    fn classify(&self, error: &Said) -> Failure {
        match error.0 {
            "refused" => Failure::CredentialRefused,
            "unreachable" => Failure::Transient,
            _ => Failure::Permanent,
        }
    }
    fn present_credential(&self, secret: &str) {
        secret.clone_into(&mut self.presented.lock().expect("lock"));
    }
}

fn add(app: &mut App, server: &Server) {
    app.add_account_of_kind("home", Box::new(server.clone()), password_kind().as_str())
        .expect("added");
}

#[test]
fn a_refused_password_needs_authentication_and_sends_nothing_until_a_new_one_is_entered() {
    let mut app = App::new();
    let server = Server::new("right", "wrong");
    add(&mut app, &server);

    app.sync("home", 1).expect_err("the password is refused");
    assert!(app.account("home").expect("open").needs_authentication);
    assert_eq!(
        app.condition_of("home").expect("a condition"),
        AccountCondition::NeedsAuthentication
    );
    let sent = server.requests.load(Ordering::Relaxed);

    // Every later sync is refused here, before the server is asked again.
    app.sync("home", 1)
        .expect_err("still waiting for a password");
    app.sync("home", 1)
        .expect_err("still waiting for a password");
    assert_eq!(server.requests.load(Ordering::Relaxed), sent);

    app.set_password("home", "right").expect("a new password");
    assert!(!app.account("home").expect("open").needs_authentication);
    assert_eq!(*server.presented.lock().expect("lock"), "right");
    app.sync("home", 1).expect("the new password is accepted");
    assert!(!app.account("home").expect("open").needs_authentication);
}

#[test]
fn a_transport_failure_does_not_ask_for_a_password() {
    // D-88's captive-portal rule: only an explicit refusal of the credential latches.
    let mut app = App::new();
    let mut server = Server::new("right", "right");
    server.unreachable = true;
    add(&mut app, &server);
    app.sync("home", 1).expect_err("unreachable");
    assert!(!app.account("home").expect("open").needs_authentication);
}

#[test]
fn a_refused_token_is_not_latched_as_a_refused_password() {
    // A browser kind's refused token is the one its next refresh replaces; this latch is the
    // password flow's alone.
    let mut app = App::new();
    let server = Server::new("right", "wrong");
    app.add_account_of_kind("work", Box::new(server), oauth_kind().as_str())
        .expect("added");
    app.sync("work", 1).expect_err("refused");
    assert!(!app.account("work").expect("open").needs_authentication);
}

#[test]
fn a_server_account_with_no_server_recorded_says_so_rather_than_reaching_anywhere() {
    // A row whose server was never recorded names the missing piece instead of building a
    // transport to nowhere.
    let mut app = replayed_servers();
    app.add_password_account("home", password_kind(), "mail.example.test", "u", "p")
        .expect("added");
    app.account("home").expect("open").adapter = None;
    app.account("home").expect("open").server = None;
    let why = app.reconnect("home").expect_err("no server");
    assert!(why.contains("no server recorded"), "{why}");
}

/// A hold that runs `act` once, before the first of a job's held steps taken while the
/// account's adapter is out — where a person's gesture lands while a sync talks to the server.
struct WhileLent<F: FnMut(&mut App)> {
    app: App,
    acted: bool,
    act: F,
}

impl<F: FnMut(&mut App)> sift_app::Locked for WhileLent<F> {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        if !self.acted && self.app.account("home").expect("open").lent {
            self.acted = true;
            (self.act)(&mut self.app);
        }
        Some(step(&mut self.app))
    }
}

#[test]
fn a_password_entered_while_a_refused_sync_is_out_is_not_overruled_by_that_refusal() {
    // The sync in flight carries the old password and is refused. The new one, entered while
    // it was out, is what decides: no latch, and the adapter is given the new password as it
    // comes back, so the next sync presents it.
    let mut app = App::new();
    let server = Server::new("right", "wrong");
    add(&mut app, &server);
    let mut hold = WhileLent {
        app,
        acted: false,
        act: |app: &mut App| app.set_password("home", "right").expect("a new password"),
    };

    App::sync_held(&mut hold, "home", 1).expect_err("the old password is refused");
    assert!(
        hold.acted,
        "the password was not entered while the sync was out"
    );
    let account = hold.app.account("home").expect("open");
    assert!(
        !account.needs_authentication,
        "the refusal of the old password latched over the new one"
    );
    assert!(!account.lent);
    assert_eq!(*server.presented.lock().expect("lock"), "right");
    hold.app
        .sync("home", 1)
        .expect("the new password is accepted");
}

#[test]
fn a_refused_password_opens_no_message_and_lists_or_saves_no_attachment() {
    // Reading reaches the server as surely as a sync does, so the latch holds there too: the
    // held adapter is not asked, rather than being sent the refused password on every open.
    let mut app = App::new();
    app.add_replayed_account("home").expect("added");
    app.sync("home", 1).expect("sync");
    let (id, _) = sift_app::list_messages(app.account("home").expect("open"))
        .expect("list")
        .into_iter()
        .next()
        .expect("the corpus has a message");

    let server = Server::new("right", "wrong");
    let account = app.account("home").expect("open");
    account.kind = password_kind().as_str().to_owned();
    account.adapter = Some(Box::new(server.clone()));
    account.needs_authentication = true;

    let why = app
        .open_document(id, false, false)
        .expect_err("nothing is opened");
    assert!(why.contains("password was refused"), "{why}");
    let why = app.attachments(id).expect_err("nothing is listed");
    assert!(why.contains("password was refused"), "{why}");
    let plan = sift_app::attachment::SavePlan {
        message: id,
        part: "2".to_owned(),
        media_type: "application/octet-stream".to_owned(),
        file_name: "never-written".to_owned(),
        final_path: std::env::temp_dir().join("sift-never-written-refused-password"),
        renamed: false,
        declared_size: 0,
    };
    let why = app.write_attachment(&plan).expect_err("nothing is saved");
    assert!(why.contains("password was refused"), "{why}");
    assert!(!plan.final_path.exists(), "a file was written");
    assert_eq!(
        server.requests.load(Ordering::Relaxed),
        0,
        "the refused password was sent"
    );
}

/// A server that fails every exchange, as its adapter names the failure.
struct Failing(Reason);

impl Adapter for Failing {
    type Error = Said;

    fn capabilities(&self) -> &Capabilities {
        static TABLE: std::sync::OnceLock<Capabilities> = std::sync::OnceLock::new();
        TABLE.get_or_init(password_kind_capabilities)
    }
    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Said> {
        Err(Said("failing"))
    }
    fn delta(&self, _: &RemoteFolderId, _: Option<&Cursor>) -> Result<Delta, Said> {
        Err(Said("failing"))
    }
    fn fetch_envelopes(&self, _: &[RemoteMessageId]) -> Result<Vec<Envelope>, Said> {
        Err(Said("failing"))
    }
    fn structure(&self, _: &RemoteMessageId) -> Result<Vec<PartDescriptor>, Said> {
        Err(Said("failing"))
    }
    fn fetch_part(&self, _: &RemoteMessageId, _: &str) -> Result<Vec<u8>, Said> {
        Err(Said("failing"))
    }
    fn apply(&self, _: &[WireMutation]) -> Result<Vec<MutationOutcome>, Said> {
        Err(Said("failing"))
    }
    fn watch(&self, _: &[RemoteFolderId]) -> Result<(), Said> {
        Err(Said("failing"))
    }
    fn search(&self, _: &[SearchTerm], _: usize) -> Result<Vec<RemoteMessageId>, Said> {
        Err(Said("failing"))
    }
    fn classify(&self, _: &Said) -> Failure {
        Failure::Transient
    }
    fn reason(&self, _: &Said) -> Reason {
        self.0
    }
    fn mailbox_address(&self) -> Result<Option<String>, Said> {
        Err(Said("failing"))
    }
}

fn password_kind_capabilities() -> Capabilities {
    sift_app::authorize::password_kinds()
        .next()
        .expect("a password kind")
        .replayed()
        .capabilities()
        .clone()
}

#[test]
fn a_server_that_does_not_accept_the_sign_in_adds_nothing_and_says_which_failure_it_was() {
    // #248: the add asks the server first, and a failure is one of the classes the add window
    // words for the person — the name, the connection, the certificate, the kind of server,
    // the password. Nothing is created, so nothing is stored.
    for (reason, class) in [
        (Reason::NameUnresolved, ServerCheck::NameUnresolved),
        (Reason::Unreachable, ServerCheck::Unreachable),
        (Reason::NoAnswer(Stage::Reset), ServerCheck::Unreachable),
        (
            Reason::CertificateUntrusted,
            ServerCheck::CertificateUntrusted,
        ),
        (Reason::Status(404), ServerCheck::NotAServer),
        (Reason::Malformed, ServerCheck::NotAServer),
        (Reason::CredentialRejected, ServerCheck::PasswordRefused),
        (Reason::Status(503), ServerCheck::ServerTrouble),
    ] {
        let mut app = App::new();
        app.connect_servers_with(Arc::new(move |_, _, _, _| Ok(Box::new(Failing(reason)))));
        let sign_in = app
            .prepare_password_account(
                "home",
                password_kind(),
                "mail.example.com",
                "someone",
                "a-made-up-password",
            )
            .expect("what was typed is usable");
        assert_eq!(sign_in.check().map(|_| ()), Err(class), "{reason:?}");

        let why = app
            .add_password_account(
                "home",
                password_kind(),
                "mail.example.com",
                "someone",
                "a-made-up-password",
            )
            .expect_err("the server did not accept it");
        assert!(why.contains(class.name()), "{reason:?}: {why}");
        assert!(
            app.account("home").is_err(),
            "{reason:?}: an account was added"
        );
    }
}

#[test]
fn a_server_that_answers_its_session_is_added_and_a_taken_name_is_refused_before_asking() {
    let mut app = replayed_servers();
    let sign_in = app
        .prepare_password_account(
            "home",
            password_kind(),
            "mail.example.com",
            "someone",
            "a-made-up-password",
        )
        .expect("usable");
    assert_eq!(sign_in.name(), "home");
    let checked = sign_in.check().expect("the session answered");
    // The recorded session's user name is not shaped like an address, so none is claimed.
    assert_eq!(checked.address(), None);
    app.add_checked_password_account(checked).expect("added");
    assert!(app.account("home").is_ok());

    let asked = Arc::new(AtomicUsize::new(0));
    let counted = asked.clone();
    app.connect_servers_with(Arc::new(move |descriptor, _, _, _| {
        counted.fetch_add(1, Ordering::Relaxed);
        Ok(descriptor.replayed())
    }));
    let taken =
        app.prepare_password_account("home", password_kind(), "mail.example.com", "someone", "p");
    assert!(taken.is_err(), "a taken label was accepted");
    assert_eq!(
        asked.load(Ordering::Relaxed),
        0,
        "the server was asked anyway"
    );
}
