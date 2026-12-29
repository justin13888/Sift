//! The assembled application: accounts, their stores, their queues, and the adapters behind
//! them.
//!
//! # Why this is not in a shell any more
//!
//! This was `sift-harness`'s `app` module, and it could not have been anywhere else. It holds
//! an adapter, and until the error type was erased an adapter could only be held by naming
//! the provider that defines its error — which D-12 forbids in `application`, `presentation`
//! and `abi`, and `cargo xtask invariants` enforces. A shell was the one layer left.
//!
//! That was survivable while the harness was the only shell. It stops being survivable for
//! the macOS shell, which is Swift: it cannot construct a Rust adapter, so it cannot assemble
//! the application, so the application has to already exist below the boundary for it to
//! reach. Two shells assembling their own would also be two applications, which is the drift
//! `docs/architecture/shell-boundary.md` calls a defect.
//!
//! It holds no window, no selection and no observation. Those are the presentation layer's,
//! which sits above this one.

mod ahead;
pub mod attachment;
pub mod attention;
pub mod authorize;
pub mod body;
pub mod body_cache;
pub mod budget;
pub mod container;
pub mod diagnostics;
pub mod document;
pub mod envelopes;
pub mod folder;
pub mod pending;
mod prefetch;
mod released;
pub mod relevance;
pub mod rows;
pub mod saved;
pub mod search;
pub mod settings;
pub mod signin;

// `App`'s behaviour, one concern to a module (#300). Private: each is re-exported below where
// an item of it is public, so every path a shell names is the one it named before.
mod accounts;
mod announce;
mod drain;
mod flush;
mod journal;
mod loan;
mod network;
mod open_account;
mod pressure;
mod push;
mod reach;
mod schedule;
mod selection;
mod stopped;
mod sync;
mod writes;

pub use announce::NewMail;
pub use drain::Drained;
pub use flush::Flushed;
pub use open_account::{
    Live, Locked, OpenAccount, PROVIDER_KIND, REPLAYED_KIND, Remote, insert_message, list_messages,
};
pub use pressure::Annunciator;
pub use push::{Opening, Rang};
pub use reach::{AccessRefusal, OutOfReach};
pub use released::{Completion, Exchanged, Forgetting, PasswordChange};
pub use schedule::{Due, TickReport};
pub use selection::takes_password;
/// Where an exchange with no answer was lost, as [`OutOfReach::NoAnswer`] carries it — named
/// here so the ABI layer reads it without an edge to the adapter contract.
pub use sift_provider::transport::Stage;
pub use sync::SyncReport;
pub use writes::{Forgotten, Revocation};

use open_account::{UNREACHABLE, Unreached};
use selection::{may_be_one_mailbox, shape_named, stored_capabilities};
use sift_foundation::identity::{AccountId, LocalId};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The credential store [`App`] reaches — its own `credentials`, and the one under its token
/// broker.
///
/// A type of its own rather than the trait object, because the container's functions and the
/// broker take a sized store. **Constructed only in this crate**: its field is private, so no
/// shell or harness can put anything but the platform's store behind either (D-88, NFR-23).
///
/// **Shared rather than owned** (#271): a job holds a handle to it across a step it makes with
/// the application let go of — a password written, a pair stored, an account erased — so the
/// credential store's own latency is never spent under the session. A clone is the same store,
/// never a copy of what it holds.
#[derive(Clone)]
pub struct Credentials(std::sync::Arc<dyn sift_credentials::store::CredentialStore + Send + Sync>);

impl core::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Credentials")
    }
}

/// How the application reaches a token endpoint: a transport bound to the host it is given.
///
/// The platform's HTTPS everywhere but this crate's own unit tests, which cannot reach a
/// network and replace it with a replay.
///
/// Shared, so a job can bind one with the application let go of (#271).
type TokenTransport = std::sync::Arc<
    dyn Fn(&str) -> Result<Box<dyn sift_provider::transport::Transport + Send>, String>
        + Send
        + Sync,
>;

/// The token transport outside a unit test.
fn token_transport() -> TokenTransport {
    std::sync::Arc::new(|host| {
        sift_http::Https::to(host)
            .map(|https| Box::new(https) as Box<dyn sift_provider::transport::Transport + Send>)
            .map_err(|why| format!("the trust store could not be consulted: {why}"))
    })
}

/// How the application builds a token account's adapter from an access token.
///
/// The register's own constructor everywhere but this crate's unit tests, which cannot reach a
/// provider and put the recorded corpus behind a signed-in account instead.
///
/// Shared, so a sign-in can build the adapter — and ask it the mailbox's address — with the
/// application let go of (#271).
type BearerConnect = std::sync::Arc<
    dyn Fn(&'static sift_registry::Descriptor, &str) -> sift_registry::Connected + Send + Sync,
>;

/// The adapter constructor outside a unit test.
fn bearer_connect() -> BearerConnect {
    std::sync::Arc::new(|descriptor, access| descriptor.connect(access))
}

impl sift_credentials::store::CredentialStore for Credentials {
    fn write(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
        secret: &str,
    ) -> Result<(), sift_credentials::store::StoreError> {
        self.0.write(account, item, secret)
    }

    fn read(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
    ) -> Result<String, sift_credentials::store::StoreError> {
        self.0.read(account, item)
    }

    fn delete(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
    ) -> Result<(), sift_credentials::store::StoreError> {
        self.0.delete(account, item)
    }
}

pub struct App {
    accounts: BTreeMap<String, OpenAccount>,
    /// The accounts being removed, by label, until the erasure answers — D-147. Out of
    /// `accounts`, so nothing lists, syncs or triages one, and still here, so a refused removal
    /// puts it back and a job that had its adapter has somewhere to return it.
    leaving: BTreeMap<String, OpenAccount>,
    /// Where a pair granted for one of those goes — #437.
    grants: released::Grants,
    /// NFR-23's single place, which the shell holds and never reaches into.
    ///
    /// The shell asks it to begin a flow and to complete one; it never reads a token, and
    /// there is no path from here to the credential store that does not go through it.
    pub broker: sift_credentials::oauth::Broker<Credentials>,
    /// Authorizations begun but not yet returned from, by account name, with the kind and the
    /// client each was begun for — the callback is redeemable only against those.
    pub pending_authorization: BTreeMap<String, (sift_registry::ProviderKind, String)>,
    /// D-99: a set keyed on identity with an anchor, cleared by a scope change.
    /// D-28's capability tokens, and the answers behind them.
    ///
    /// **It outlives any one render.** The body view asks for a document's resources after
    /// the HTML has been handed over, so a broker created per render would answer nothing.
    ///
    /// Named for what it brokers rather than called `broker`, because the field above is the
    /// credential broker and two things called the same word in one struct is how the wrong
    /// one gets passed.
    pub resources: sift_broker::broker::Broker,
    pub selection: Vec<LocalId>,
    /// Whether [`App::selection`] was made in a list of search results rather than a folder's
    /// — the shell's fact, written with the selection. FR-17 withholds permanent delete from
    /// several hits on it (#311).
    pub selection_from_search: bool,
    pub open_message: Option<LocalId>,
    pub has_window: bool,
    /// D-71 — every URI scheme the shell's bundle claims.
    ///
    /// A bundle is what registers a scheme and the layer is not one, so the *fact* is the
    /// shell's. The **conclusion** is not, and that distinction was bought: the macOS shell
    /// used to pass a constant `true` beside a comment asserting its Info.plist registered the
    /// scheme, and when a configuration shipped without it the layer was told the opposite of
    /// the truth, D-71's refusal could not fire, and a user granted consent and came back to
    /// nothing. Across the ABI a shell now reports the schemes it claims and the layer decides
    /// — per client, through [`App::scheme_is_registered`], because two providers' clients
    /// can require two different schemes.
    ///
    /// It gates the *start* of an authorization rather than the end, which is the whole point:
    /// discovering it afterwards means the browser page is the first anyone hears of it.
    pub registered_schemes: Vec<String>,
    /// The OAuth client configured for each provider kind, by the kind's opaque string.
    ///
    /// **One per kind, because a client belongs to one provider.** An identifier issued by one
    /// identity platform means nothing to another, so a single installation-wide client could
    /// only ever sign in to one provider — and the refresh that reconnected an account used it
    /// against whichever provider happened to be first.
    ///
    /// Per-installation configuration rather than a secret: a public client's identifier
    /// appears in every authorization URL it generates, which is why PKCE exists. The layer
    /// holds them because three things need them and none of them should hold their own copy
    /// — the scheme derivation, the authorization it begins, and the refresh that reconnects
    /// an account the last run left behind. A kind absent here is a kind this installation
    /// cannot add.
    pub oauth_clients: BTreeMap<String, String>,
    pub root: Option<PathBuf>,
    /// The installation container, where one has been opened.
    ///
    /// `None` is the scratch mode the harness and the tests run in: a temporary root, no
    /// registry, and nothing that survives the process. It is **not** a fallback a shell can
    /// end up in by accident — a shell calls [`App::open_container`] and fails if it cannot.
    pub container: Option<container::Container>,
    /// The credential store the container is opened under, an account's key is minted in, a
    /// password is written to, and an account is erased from.
    ///
    /// The platform's, always, outside this crate's own unit tests: private so no shell or
    /// harness can put anything else here, and replaceable there because a unit test cannot
    /// write to the developer's keychain — and could not otherwise reach the paths that
    /// undo an account the store refused (#190).
    credentials: Credentials,
    /// How a token refresh reaches its endpoint — [`token_transport`], outside this crate's
    /// unit tests.
    token_transport: TokenTransport,
    /// What a message's images are resolved and dialled with — the platform's, outside this
    /// crate's unit tests.
    image_network: document::proxied::Network,
    /// Which way a message's images leave, shared with the fetches granted and not yet made.
    current_image_route: document::proxied::CurrentRoute,
    /// How a token account's adapter is built — [`bearer_connect`], outside this crate's unit
    /// tests.
    bearer: BearerConnect,
    /// How a server account's adapter is built — the register's constructor, outside tests.
    server_connect: signin::ServerConnect,
    next_intent: u128,
    next_ordinal: u16,
    /// D-25's wheel. **One, for the whole application**, which is what makes an additional
    /// account cost nothing at idle: its deadlines join fires that already exist rather than
    /// adding their own. `cargo xtask invariants` forbids a per-account sleep loop everywhere
    /// but in the scheduler crate, and this is the field that makes obeying it possible.
    wheel: sift_scheduler::wheel::Wheel,
    /// Boxed so a test can drive time by hand. A wheel whose only clock is the system's is
    /// a wheel whose wiring can only be tested by waiting a minute, which is the kind of test
    /// that gets marked ignored and then gets deleted.
    clock: Box<dyn sift_scheduler::clock::Clock>,
    /// What `arm_periodic` armed last time, so it can take it back rather than adding to it.
    armed: Vec<sift_scheduler::wheel::TimerId>,
    /// #176's change streams: which accounts hold one, when each was last opened, and which
    /// servers have none to offer. A ring arms a sync on `wheel`; nothing here is a timer.
    streams: push::Streams,
    /// D-93's governor. **One serialized owner of "the current tier"**, so a critical signal
    /// arriving mid-L2 supersedes rather than interleaving.
    governor: sift_governor::Governor,
    /// When the last pressure signal was seen, so the hysteresis dwell is measured rather
    /// than assumed. L-19 releases a tier only after pressure has been clear for that long.
    ///
    /// **On the same clock as the wheel**, deliberately. Reading `Instant::now()` here would
    /// put a second clock in a struct that already has one — the dwell would then be
    /// unmeasurable by any test that drives time, and the wheel that re-ticks the governor
    /// would advance while the dwell it feeds did not.
    last_pressure_at: Option<sift_scheduler::clock::Monotonic>,
    /// The last level the platform reported.
    ///
    /// **Remembered because the signal is edge-triggered.** A platform pressure source fires
    /// when the state *changes*, so after pressure clears there are no further signals — and
    /// `Governor::tick` releases one tier per call. Without a remembered level and a clock to
    /// re-tick against, the tier would descend one step and stall there for the life of the
    /// process, with every cache below it still shed.
    last_pressure: sift_governor::Pressure,
    /// FR-8's *load once* — **the one message in front of the user**.
    ///
    /// Keyed on the message rather than on a token because accepting re-renders, and a
    /// re-render mints a new token and revokes the old one: an allowance held against the
    /// token died with the click that granted it.
    ///
    /// One rather than a set, and that is the contract rather than a size optimisation.
    /// `pipeline.md` says show-once *"applies to the message in front of the user and is not
    /// written down anywhere"*, so opening a different message ends it — a set would have made
    /// "once" mean "for the rest of the session, every time this message is opened", in every
    /// window at once, which is a durable allowance nobody asked for. It is also bounded by
    /// construction, in a process specified to run for weeks.
    allowed_once_message: Option<LocalId>,
    /// Which account each live document's token belongs to, so its fetches stop while that
    /// account is paused — D-95. The broker knows no accounts.
    ///
    /// Bounded by the broker's live documents: every refresh drops the tokens the broker no
    /// longer holds, whether navigation, a shed, or a render revoked them.
    document_owners: BTreeMap<String, String>,
    /// The structure each live document was rendered from, by token, with its message — what
    /// FR-10's list under an open body is read from rather than asked for again (#258).
    ///
    /// **Not a cache**: bounded by the live documents as `document_owners` is, and gone with
    /// the token that names it.
    structures: BTreeMap<String, (LocalId, Vec<sift_mime::select::PartDescriptor>)>,
    /// Each live document drawn before something that decides what it withholds was known, by
    /// token, with how many positions it was drawn withholding: its message's FR-28 verdict,
    /// where the body came from the cache (#269), or the filter engine, where it was still
    /// being built (#120). What each is compared against when it arrives.
    ///
    /// **Not a cache**: bounded by the live documents as `structures` is, and gone with the
    /// token that names it.
    unverified: BTreeMap<String, usize>,
    /// The document each armed end of D-134's delay lets go — one per document at most, and
    /// cancelled with it.
    image_releases: BTreeMap<sift_scheduler::wheel::TimerId, String>,
    /// Bodies, sources and attachment lists asked for and not yet handed over (#258).
    bodies: body::Bodies,
    /// D-73's messages to fetch before anybody opens them (#492).
    ahead: ahead::Ahead,
    /// D-52's mark-read dwell, per message a reader has in front of it — #261.
    attention: attention::Attention,
    /// NFR-14's body cache — its hit, miss and eviction counts. The entries themselves are in
    /// each account's store; see [`body_cache`].
    body_cache: body_cache::Counters,
    /// How many times the governor has released the accounts' page cache — its report's
    /// evictions. The cache itself is the engine's, inside each account's connections.
    database_cache_releases: u64,
    /// D-10's authority — the filter engine built from the bundled lists, or its absence.
    ///
    /// **Held only while a window is open and the governor is at L0**, which is NFR-42's
    /// eviction policy: loaded when a window opens, released when the last one closes, and
    /// dropped at the first tier that is not steady state. An absent authority denies, so
    /// every state in which this is `Absent` is one in which nothing remote is fetched.
    ///
    /// Private, and loaded only by [`App::finish_filter_build`], so that no caller can load
    /// forty megabytes in response to a pressure signal.
    filter: sift_block::engine::Authority,
    /// Whether a build of the engine is out — claimed by [`App::start_filter_build`], and let
    /// go of when its result arrives, installed or not.
    filter_building: bool,
    /// D-58's network-derived policy tier, as the shell last reported it.
    ///
    /// **Conservative until told otherwise**, which is NFR-30's rule for an unknown metered
    /// state: never Unrestricted on a guess. The per-account half of the tier — the user's
    /// pause, D-95 — is the account's own setting and is read beside this rather than folded
    /// into it. FR-21's server-side search is the first thing that asks.
    network: sift_net::tier::Tier,
    /// What the shell last reported about the network — D-14's facts, before any tier.
    ///
    /// Kept so FR-35's override can be re-applied when the user changes it, without waiting
    /// for the path to change.
    observed: Option<sift_net::condition::Conditions>,
    /// FR-35's per-network overrides, read from the container when it opens and written back
    /// through it on every change — NFR-35's persistence by network identity.
    overrides: sift_net::tier::Overrides,
    /// NFR-55's diagnostic log, once [`App::open_diagnostic_log`] has opened it.
    ///
    /// `None` until then, and for as long as it could not be opened: a log Sift cannot write is
    /// never a reason to stop, so every call site records into this and ignores the answer.
    /// Before `scratch`, so a scratch root's log closes before its directory is removed.
    diagnostics: Option<sift_observe::log::Log>,
    /// NFR-52's budget as a test sets it, past L-20's floor — which the setting cannot go
    /// under, and which no replayed corpus reaches (#290).
    #[cfg(test)]
    envelope_budget_for_test: Option<u64>,
    /// D-134's delay on, and drawing this.
    #[cfg(test)]
    image_delay_for_test: Option<core::time::Duration>,
    /// The temporary root this `App` made for itself, where it made one — #137.
    ///
    /// **Last, deliberately.** Fields drop in declaration order, so every store above that
    /// holds a file open in the directory has closed it before the directory goes. A scratch
    /// root that nothing removed was the whole defect: every test run added directories to
    /// the temporary directory and none took them away, until the disk filled.
    ///
    /// A root the shell named — [`App::open_container`] — is never owned, and is never
    /// removed.
    scratch: Option<Scratch>,
}

/// A temporary directory that is removed when its owner is dropped, on success and on panic
/// alike — the same shape `sift-store` and `sift-sync` use in their own tests.
struct Scratch(PathBuf);

impl Scratch {
    /// Make a fresh directory under the system's temporary directory.
    ///
    /// Process identifier, the clock **and** a counter. A pid alone is not unique for long:
    /// the operating system reuses one within seconds, and a session that landed on a reused
    /// directory would open a previous session's account files and fail to insert its own
    /// account row — which is a flaky test that looks like a bug in the store.
    ///
    /// The counter is the other half. `as_nanos` reports at whatever resolution the platform
    /// has, and two `App`s constructed in one process read the same value often enough to
    /// matter — which gave two of them one directory, and it surfaced as `database is locked`
    /// from a test that had nothing to do with the one that took the directory.
    fn create(prefix: &str) -> std::io::Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("{prefix}-{}-{unique}-{n}", std::process::id()));
        // `create_dir` rather than `create_dir_all`: the name is fresh by construction, and a
        // directory already there is somebody else's, which this must neither adopt nor — on
        // drop — delete.
        std::fs::create_dir(&d)?;
        Ok(Self(d))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("accounts", &self.accounts.len())
            .finish_non_exhaustive()
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    #[must_use]
    pub fn new() -> Self {
        Self::with_clock(Box::new(sift_scheduler::clock::SystemClock))
    }

    /// The same, with the clock the scheduler reads supplied.
    ///
    /// The only caller that passes anything but the system clock is a test that needs a
    /// minute to pass without one elapsing.
    #[must_use]
    pub fn with_clock(clock: Box<dyn sift_scheduler::clock::Clock>) -> Self {
        Self {
            accounts: BTreeMap::new(),
            leaving: BTreeMap::new(),
            grants: released::Grants::default(),
            // On a platform with no backend this refuses every write, which is D-71 doing
            // its job: a security absence refuses, and the only fallback available here is a
            // file — exactly what the constraint forbids by name.
            broker: sift_credentials::oauth::Broker::new(Credentials(std::sync::Arc::new(
                sift_credentials::store::Platform,
            ))),
            pending_authorization: BTreeMap::new(),
            // Under the tier below from the first request, not the broker's own default.
            resources: {
                let mut broker = sift_broker::broker::Broker::new();
                let tier = sift_net::tier::Tier::Conservative;
                broker.tier_permits_fetch = document::fetches_on_demand(tier);
                broker.tier_permits_prefetch = tier.prefetch();
                broker
            },
            selection: Vec::new(),
            selection_from_search: false,
            open_message: None,
            has_window: false,
            registered_schemes: Vec::new(),
            oauth_clients: BTreeMap::new(),
            root: None,
            container: None,
            credentials: Credentials(std::sync::Arc::new(sift_credentials::store::Platform)),
            token_transport: token_transport(),
            image_network: document::proxied::Network::default(),
            current_image_route: document::proxied::CurrentRoute::default(),
            bearer: bearer_connect(),
            server_connect: signin::server_connect(),
            next_intent: 0,
            next_ordinal: 0,
            // L-31 is the coalescing window, and it is the same number the platform timer is
            // given as its leeway — one value, so the structure and the hint cannot disagree.
            wheel: sift_scheduler::wheel::Wheel::new(sift_foundation::limits::L31_WHEEL_SLACK),
            clock,
            armed: Vec::new(),
            streams: push::Streams::default(),
            governor: sift_governor::Governor::new(),
            last_pressure_at: None,
            last_pressure: sift_governor::Pressure::Normal,
            allowed_once_message: None,
            document_owners: BTreeMap::new(),
            structures: BTreeMap::new(),
            unverified: BTreeMap::new(),
            image_releases: BTreeMap::new(),
            bodies: body::Bodies::default(),
            ahead: ahead::Ahead::default(),
            attention: attention::Attention::default(),
            body_cache: body_cache::Counters::default(),
            database_cache_releases: 0,
            // Absent until a window opens: no window means no body view and so no caller.
            filter: sift_block::engine::Authority::Absent,
            filter_building: false,
            network: sift_net::tier::Tier::Conservative,
            observed: None,
            overrides: sift_net::tier::Overrides::default(),
            diagnostics: None,
            #[cfg(test)]
            envelope_budget_for_test: None,
            #[cfg(test)]
            image_delay_for_test: None,
            scratch: None,
        }
    }
}

#[cfg(test)]
mod tests;
