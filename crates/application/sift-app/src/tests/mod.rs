//! The crate root's tests, one concern to a module (#300), and the fixtures more than one of
//! them shares.

mod accounts;
mod allowances;
mod announce;
mod backoff;
mod lending;
mod minimal;
mod network;
mod push;
mod refresh;
mod refused_open;
mod reindex;
mod removal;
mod removed_grant;
mod restart;
mod standing;

use super::*;
use sift_credentials::store::CredentialStore as _;
use sift_foundation::condition::AccountCondition;
use sift_provider::capability::Capabilities;

/// A credential store in memory, so a unit test can open a container. The platform's
/// would write to the developer's login keychain and prompt for permission.
#[derive(Default)]
pub(crate) struct Keys(std::sync::Mutex<BTreeMap<(u128, &'static str), String>>);

impl sift_credentials::store::CredentialStore for Keys {
    fn write(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
        secret: &str,
    ) -> Result<(), sift_credentials::store::StoreError> {
        self.0
            .lock()
            .expect("keys")
            .insert((account.as_u128(), item.name()), secret.to_owned());
        Ok(())
    }

    fn read(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
    ) -> Result<String, sift_credentials::store::StoreError> {
        self.0
            .lock()
            .expect("keys")
            .get(&(account.as_u128(), item.name()))
            .cloned()
            .ok_or(sift_credentials::store::StoreError::NotFound)
    }

    fn delete(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
    ) -> Result<(), sift_credentials::store::StoreError> {
        self.0
            .lock()
            .expect("keys")
            .remove(&(account.as_u128(), item.name()));
        Ok(())
    }
}

/// A container directory the test owns, removed on drop whether or not it passed (#137).
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// [`Keys`], shared with the test, refusing to hold a password while `refusing` is set —
/// a keychain that is locked, or that turned the write down, at the one write that adds
/// a server account's secret.
struct RefusesPasswords {
    keys: std::sync::Arc<Keys>,
    refusing: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl sift_credentials::store::CredentialStore for RefusesPasswords {
    fn write(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
        secret: &str,
    ) -> Result<(), sift_credentials::store::StoreError> {
        if item == sift_credentials::store::Item::Password
            && self.refusing.load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(sift_credentials::store::StoreError::Unavailable(
                "refused".into(),
            ));
        }
        self.keys.write(account, item, secret)
    }

    fn read(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
    ) -> Result<String, sift_credentials::store::StoreError> {
        self.keys.read(account, item)
    }

    fn delete(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
    ) -> Result<(), sift_credentials::store::StoreError> {
        self.keys.delete(account, item)
    }
}

/// A container under `root` opened the way a launch opens it, with an in-memory credential
/// store and FR-1's server check answered by the recorded server.
fn launch(root: &std::path::Path, keys: &std::sync::Arc<Keys>) -> App {
    let mut app = App::new();
    app.credentials = Credentials(std::sync::Arc::new(RefusesPasswords {
        keys: keys.clone(),
        refusing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    }));
    app.open_container(root).expect("container");
    app.connect_servers_with(std::sync::Arc::new(|d, _, _, _| Ok(d.replayed())));
    app
}

/// A token endpoint that answers every refresh with `body` under `status`, and counts.
struct TokenEndpoint {
    status: u16,
    body: &'static str,
    asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl sift_provider::transport::Transport for TokenEndpoint {
    fn exchange(
        &mut self,
        request: &sift_provider::transport::Request<'_>,
    ) -> Result<sift_provider::transport::Response, sift_provider::transport::TransportError> {
        assert_eq!(request.exchange.verb, "POST");
        self.asked
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut response = sift_provider::transport::Response::ok(self.body.as_bytes());
        response.status = self.status;
        Ok(response)
    }
}

// A token account restored from its container.

/// [`Keys`], shared across launches, refusing to read a token pair while `refusing` is set
/// — a keychain that is locked, or that turned the read down.
#[derive(Clone)]
struct TokenKeys {
    keys: std::sync::Arc<Keys>,
    refusing: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl sift_credentials::store::CredentialStore for TokenKeys {
    fn write(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
        secret: &str,
    ) -> Result<(), sift_credentials::store::StoreError> {
        self.keys.write(account, item, secret)
    }

    fn read(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
    ) -> Result<String, sift_credentials::store::StoreError> {
        use sift_credentials::store::Item;
        if matches!(
            item,
            Item::Access | Item::Refresh | Item::SupersededAccess | Item::SupersededRefresh
        ) && self.refusing.load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(sift_credentials::store::StoreError::Unavailable(
                "interaction is not allowed".into(),
            ));
        }
        self.keys.read(account, item)
    }

    fn delete(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
    ) -> Result<(), sift_credentials::store::StoreError> {
        self.keys.delete(account, item)
    }
}

/// A clock the test moves: monotonic nanoseconds and wall milliseconds, together.
#[derive(Clone, Default)]
pub(crate) struct Hand(pub(crate) std::sync::Arc<std::sync::Mutex<(u64, u64)>>);

impl sift_scheduler::clock::Clock for Hand {
    fn monotonic(&self) -> sift_scheduler::clock::Monotonic {
        sift_scheduler::clock::Monotonic(self.0.lock().expect("clock").0)
    }
    fn wall_millis(&self) -> u64 {
        self.0.lock().expect("clock").1
    }
}

impl Hand {
    pub(crate) fn advance(&self, by: core::time::Duration) {
        let mut state = self.0.lock().expect("clock");
        state.0 += u64::try_from(by.as_nanos()).expect("fits");
        state.1 += u64::try_from(by.as_millis()).expect("fits");
    }
}

const CLIENT: &str = "a-client";

/// One installation across launches: its container, its keychain, its clock, and what
/// its token endpoint and its adapter constructor were asked.
struct Installation {
    // Declared first so it drops last, after the container that holds its registry open.
    scratch: Scratch,
    keys: TokenKeys,
    hand: Hand,
    kind: sift_registry::ProviderKind,
    refreshes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// The access tokens adapters were built with, in order.
    connected: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl Installation {
    fn new(tag: &str) -> Self {
        let scratch = Scratch(
            std::env::temp_dir().join(format!("sift-app-restored-{tag}-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&scratch.0);
        let hand = Hand::default();
        hand.advance(core::time::Duration::from_secs(1_000_000_000));
        Self {
            scratch,
            keys: TokenKeys {
                keys: std::sync::Arc::new(Keys::default()),
                refusing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            },
            hand,
            kind: authorize::offered(|_| true)
                .next()
                .expect("the register has a kind added through a browser")
                .kind,
            refreshes: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            connected: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    /// A launch: the container opened, the log opened, and the bundle's clients stated as
    /// `clients`. The token endpoint answers with `status` and `body`; the adapter is the
    /// recorded corpus, so a sync reaches no network.
    fn launch(&self, clients: &str, status: u16, body: &'static str) -> App {
        let mut app = App::with_clock(Box::new(self.hand.clone()));
        app.credentials = Credentials(std::sync::Arc::new(self.keys.clone()));
        app.broker = sift_credentials::oauth::Broker::new(Credentials(std::sync::Arc::new(
            self.keys.clone(),
        )));
        app.configure_oauth_clients(clients);
        let asked = self.refreshes.clone();
        app.token_transport = std::sync::Arc::new(move |_| {
            Ok(Box::new(TokenEndpoint {
                status,
                body,
                asked: asked.clone(),
            })
                as Box<dyn sift_provider::transport::Transport + Send>)
        });
        let connected = self.connected.clone();
        app.bearer = std::sync::Arc::new(move |_, access| {
            connected.lock().expect("connected").push(access.to_owned());
            Ok(authorize::replayed())
        });
        app.open_container(&self.scratch.0).expect("container");
        app.open_diagnostic_log(true).expect("log");
        app
    }

    fn configured(&self) -> String {
        format!("{}={CLIENT}", self.kind)
    }

    /// The session that adds the account: the whole sign-in, from the address the
    /// browser is sent to through the callback the platform hands back.
    fn sign_in(&self) -> AccountId {
        let mut app = self.launch(
            &self.configured(),
            200,
            r#"{"access_token":"first-at","refresh_token":"the-refresh-token"}"#,
        );
        let url = authorize::begin(&mut app.broker, self.kind, CLIENT, true, 0).expect("began");
        let state = sift_provider::oauth::callback_parameter(&url, "state").expect("state");
        let callback = format!(
            "{}?state={state}&code=the-code",
            authorize::redirect_uri(CLIENT)
        );
        let id = app
            .complete_authorization("Work", self.kind, CLIENT, &callback, 0)
            .expect("signed in");
        app.sync("Work", 1)
            .expect("the session that added it syncs");
        id
    }

    /// The wheel's first fire after a launch: armed, a poll period on, and fired.
    fn poll(&self, app: &mut App) -> TickReport {
        app.arm_periodic();
        self.hand.advance(sift_foundation::limits::L30_SYNC_POLL);
        app.tick()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(
            self.scratch
                .0
                .join(sift_observe::log::DIRECTORY)
                .join(sift_observe::log::CURRENT),
        )
        .unwrap_or_default()
    }

    /// The sync lines this account has written since the log was `before` long.
    fn sync_lines(&self, id: AccountId, before: usize) -> Vec<String> {
        let account = format!(" sync sync account={:032x} ", id.as_u128());
        self.log()[before..]
            .lines()
            .filter(|l| l.contains(&account))
            .map(str::to_owned)
            .collect()
    }
}
