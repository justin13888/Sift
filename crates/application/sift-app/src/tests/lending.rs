//! #271 — the account work that waits lets go of the application across the shell's loop.

use super::*;
use crate::search::Shown;

// ── #271: the account work that waits lets go of the application ──────────────────────

/// A hold that says whether one of its steps is running, so a step made with the
/// application let go of can be told from a held one.
struct Watched {
    app: App,
    held: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Locked for Watched {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        use std::sync::atomic::Ordering;
        self.held.store(true, Ordering::SeqCst);
        let r = step(&mut self.app);
        self.held.store(false, Ordering::SeqCst);
        Some(r)
    }
}

/// What touched the credential store or the token endpoint, and whether a held step was
/// running when it did.
type Seen = std::sync::Arc<std::sync::Mutex<Vec<(&'static str, bool)>>>;

/// A credential store that records every read, write and delete against [`Seen`].
struct WatchedStore {
    inner: std::sync::Arc<Keys>,
    held: std::sync::Arc<std::sync::atomic::AtomicBool>,
    seen: Seen,
}

impl WatchedStore {
    fn note(&self, what: &'static str) {
        let held = self.held.load(std::sync::atomic::Ordering::SeqCst);
        self.seen.lock().expect("seen").push((what, held));
    }
}

impl sift_credentials::store::CredentialStore for WatchedStore {
    fn write(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
        secret: &str,
    ) -> Result<(), sift_credentials::store::StoreError> {
        self.note("write");
        self.inner.write(account, item, secret)
    }

    fn read(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
    ) -> Result<String, sift_credentials::store::StoreError> {
        self.note("read");
        self.inner.read(account, item)
    }

    fn delete(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
    ) -> Result<(), sift_credentials::store::StoreError> {
        self.note("delete");
        self.inner.delete(account, item)
    }
}

/// A token endpoint that grants `body` and records against [`Seen`].
struct WatchedEndpoint {
    body: &'static str,
    held: std::sync::Arc<std::sync::atomic::AtomicBool>,
    seen: Seen,
}

impl sift_provider::transport::Transport for WatchedEndpoint {
    fn exchange(
        &mut self,
        _: &sift_provider::transport::Request<'_>,
    ) -> Result<sift_provider::transport::Response, sift_provider::transport::TransportError> {
        let held = self.held.load(std::sync::atomic::Ordering::SeqCst);
        self.seen
            .lock()
            .expect("seen")
            .push(("token endpoint", held));
        Ok(sift_provider::transport::Response::ok(self.body.as_bytes()))
    }
}

/// Put `keys` behind both of the application's credential stores and a granting token
/// endpoint in front of it, every one of them recording whether it was reached held.
fn watch(
    app: &mut App,
    keys: std::sync::Arc<Keys>,
    body: &'static str,
) -> (std::sync::Arc<std::sync::atomic::AtomicBool>, Seen) {
    let held = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen: Seen = std::sync::Arc::default();
    let store = || {
        Credentials(std::sync::Arc::new(WatchedStore {
            inner: keys.clone(),
            held: held.clone(),
            seen: seen.clone(),
        }))
    };
    app.credentials = store();
    app.broker = sift_credentials::oauth::Broker::new(store());
    let (h, s) = (held.clone(), seen.clone());
    app.token_transport = std::sync::Arc::new(move |_| {
        Ok(Box::new(WatchedEndpoint {
            body,
            held: h.clone(),
            seen: s.clone(),
        })
            as Box<dyn sift_provider::transport::Transport + Send>)
    });
    app.bearer = std::sync::Arc::new(|_, _| Ok(authorize::replayed()));
    (held, seen)
}

fn assert_released(seen: &Seen, what: &str) {
    let seen = seen.lock().expect("seen");
    assert!(!seen.is_empty(), "{what} reached nothing");
    assert!(
        seen.iter().all(|(_, held)| !held),
        "{what} waited on the credential store or a provider while holding the \
             application: {seen:?}"
    );
}

/// A container with a password account in it, its credential store watched.
fn password_account(
    tag: &str,
) -> (
    Scratch,
    App,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    Seen,
) {
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-released-{tag}-{}", std::process::id())),
    );
    let _ = std::fs::remove_dir_all(&scratch.0);
    let mut app = App::new();
    let (held, seen) = watch(&mut app, std::sync::Arc::new(Keys::default()), "{}");
    app.open_container(&scratch.0).expect("container");
    app.connect_servers_with(std::sync::Arc::new(|d, _, _, _| Ok(d.replayed())));
    let kind = crate::authorize::password_kinds()
        .next()
        .expect("the register has a kind added by password")
        .kind;
    app.add_password_account("home", kind, "mail.example.test", "someone", "a-password")
        .expect("added");
    seen.lock().expect("seen").clear();
    (scratch, app, held, seen)
}

#[test]
fn a_sign_in_lets_go_of_the_application_across_its_exchange_and_its_pair() {
    let kind = authorize::offered(|_| true)
        .next()
        .expect("the register has a kind added through a browser")
        .kind;
    let mut app = App::new();
    let keys = std::sync::Arc::new(Keys::default());
    let (held, seen) = watch(
        &mut app,
        keys.clone(),
        r#"{"access_token":"first-at","refresh_token":"the-refresh-token"}"#,
    );
    app.configure_oauth_clients(&format!("{kind}={CLIENT}"));
    let url = authorize::begin(&mut app.broker, kind, CLIENT, true, 0).expect("began");
    let state = sift_provider::oauth::callback_parameter(&url, "state").expect("state");
    let callback = format!(
        "{}?state={state}&code=the-code",
        authorize::redirect_uri(CLIENT)
    );
    let mut watched = Watched { app, held };
    let id = App::complete_authorization_held(&mut watched, "Work", kind, CLIENT, &callback, 0)
        .expect("signed in");
    assert_released(&seen, "a sign-in's completion");
    assert!(
        seen.lock()
            .expect("seen")
            .iter()
            .any(|(what, _)| *what == "token endpoint"),
        "the code was never redeemed"
    );
    assert_eq!(
        keys.read(id, sift_credentials::store::Item::Refresh)
            .expect("the pair is stored under the account's identity"),
        "the-refresh-token"
    );
    assert!(watched.app.account("Work").is_ok());
}

#[test]
fn a_reconnect_lets_go_of_the_application_across_its_refresh() {
    let i = Installation::new("released-reconnect");
    let _ = i.sign_in();
    let mut app = i.launch(&i.configured(), 200, r#"{"access_token":"fresh-at"}"#);
    let (held, seen) = watch(
        &mut app,
        i.keys.keys.clone(),
        r#"{"access_token":"fresh-at"}"#,
    );
    assert!(
        app.account("Work").expect("restored").adapter.is_none(),
        "a restored account opened connected"
    );
    let mut watched = Watched { app, held };
    App::sync_held(&mut watched, "Work", 1).expect("synced");
    assert_released(&seen, "a restored account's reconnect");
    assert!(
        seen.lock()
            .expect("seen")
            .iter()
            .any(|(what, _)| *what == "token endpoint"),
        "the reconnect did not refresh"
    );
    let account = watched.app.account("Work").expect("open");
    assert!(account.adapter.is_some() && !account.lent);
}

#[test]
fn a_new_password_lets_go_of_the_application_across_its_write() {
    let (_scratch, app, held, seen) = password_account("password");
    let mut watched = Watched { app, held };
    App::set_password_held(&mut watched, "home", "a-new-password").expect("stored");
    assert_released(&seen, "a new password");
    assert!(
        !watched
            .app
            .account("home")
            .expect("open")
            .needs_authentication
    );
}

#[test]
fn a_removal_lets_go_of_the_application_across_its_erasure() {
    let (scratch, app, held, seen) = password_account("forget");
    let mut watched = Watched { app, held };
    let id = watched.app.account("home").expect("open").id;
    App::forget_account_held(&mut watched, "home").expect("forgotten");
    assert_released(&seen, "a removal");
    assert!(watched.app.account("home").is_err());
    assert!(
        watched
            .app
            .container
            .as_ref()
            .expect("container")
            .accounts()
            .expect("registry")
            .is_empty(),
        "the registry still lists it"
    );
    let stem = format!("{id}");
    assert!(
        std::fs::read_dir(&scratch.0)
            .expect("readable")
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .all(|n| !n.starts_with(&stem)),
        "its files survived"
    );
}

/// Run `work` as the shell's loop, and answer the words it panicked with.
#[cfg(debug_assertions)]
fn on_the_loop(work: impl FnOnce()) -> String {
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        sift_foundation::shell_loop::enter();
        work();
    }));
    sift_foundation::shell_loop::leave();
    let payload = caught.expect_err("it ran on the shell's loop and nothing failed");
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

#[cfg(debug_assertions)]
fn tripped(why: &str, what: &str) {
    assert!(why.contains("shell's loop"), "{what}: {why}");
}

/// D-158 — a search, its next page and the selection of every hit read every account's store, so
/// one that is started, or taken one step further, on the shell's loop fails a debug build.
#[test]
#[cfg(debug_assertions)]
fn a_search_on_the_shells_loop_fails_a_debug_build() {
    let mut app = App::new();
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 4).expect("synced");
    let query = "before:2999-01-01";
    let first = app.search(query, None, 1).expect("searched");
    let next = first.next.expect("more than one message");

    tripped(
        &on_the_loop(|| drop(app.search(query, None, 1))),
        "a search",
    );
    tripped(
        &on_the_loop(|| drop(app.search_after(query, None, None, next, 1))),
        "a next page",
    );
    tripped(
        &on_the_loop(|| drop(app.every_hit(query, None, None, &Shown::default()))),
        "every hit",
    );
    let mut begun = app.begin_search(query, None, None, None, 1).expect("begun");
    tripped(
        &on_the_loop(|| drop(begun.step(&app, 1))),
        "a search's next step",
    );
    let arrived = app.arrived();
    let mut every = app
        .begin_every_hit(query, None, None, Shown::default(), arrived)
        .expect("begun");
    tripped(
        &on_the_loop(|| drop(every.step(&app, 1))),
        "every hit's next step",
    );
}

/// #262's guard, extended (#271): each of these waits on the credential store, the disk or
/// a provider, and a debug build fails it on the thread that is the shell's loop.
#[test]
#[cfg(debug_assertions)]
fn the_account_work_that_waits_fails_a_debug_build_on_the_shells_loop() {
    // Opening the container.
    let scratch =
        Scratch(std::env::temp_dir().join(format!("sift-app-guard-open-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&scratch.0);
    tripped(
        &on_the_loop(|| {
            let _ = App::new().open_container(&scratch.0);
        }),
        "opening the container",
    );

    // A new password, and the reconnect that reads it.
    let mut app = App::new();
    app.connect_servers_with(std::sync::Arc::new(|d, _, _, _| Ok(d.replayed())));
    let kind = crate::authorize::password_kinds()
        .next()
        .expect("the register has a kind added by password")
        .kind;
    app.add_password_account("home", kind, "mail.example.test", "someone", "a-password")
        .expect("added");
    tripped(
        &on_the_loop(|| {
            let _ = app.set_password("home", "a-new-password");
        }),
        "a new password",
    );
    tripped(
        &on_the_loop(|| {
            let _ = app.reconnect("home");
        }),
        "a reconnect",
    );

    // A removal.
    let mut app = App::new();
    app.add_replayed_account("mail").expect("added");
    tripped(
        &on_the_loop(|| {
            let _ = app.forget_account("mail");
        }),
        "a removal",
    );

    // A sign-in's completion, before the token endpoint is reached.
    let kind = authorize::offered(|_| true)
        .next()
        .expect("the register has a kind added through a browser")
        .kind;
    let mut app = App::new();
    let (_, seen) = watch(&mut app, std::sync::Arc::new(Keys::default()), "{}");
    app.configure_oauth_clients(&format!("{kind}={CLIENT}"));
    let url = authorize::begin(&mut app.broker, kind, CLIENT, true, 0).expect("began");
    let state = sift_provider::oauth::callback_parameter(&url, "state").expect("state");
    let callback = format!(
        "{}?state={state}&code=the-code",
        authorize::redirect_uri(CLIENT)
    );
    tripped(
        &on_the_loop(|| {
            let _ = app.complete_authorization("Work", kind, CLIENT, &callback, 0);
        }),
        "a sign-in's completion",
    );
    assert!(
        seen.lock().expect("seen").is_empty(),
        "the token endpoint was reached from the shell's loop"
    );
}
