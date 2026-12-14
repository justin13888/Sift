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

pub mod attachment;
pub mod attention;
pub mod authorize;
pub mod body;
pub mod body_cache;
pub mod container;
pub mod diagnostics;
pub mod document;
pub mod folder;
mod prefetch;
mod released;
pub mod relevance;
pub mod rows;
pub mod search;
pub mod settings;
pub mod signin;

// `App`'s behaviour, one concern to a module (#300). Private: each is re-exported below where
// an item of it is public, so every path a shell names is the one it named before.
mod accounts;
mod announce;
mod network;
mod open_account;
mod pressure;
mod schedule;
mod selection;
mod sync;
mod writes;

pub use announce::NewMail;
pub use open_account::{
    AccessRefusal, Live, Locked, OpenAccount, OutOfReach, PROVIDER_KIND, REPLAYED_KIND, Remote,
    insert_message, list_messages,
};
pub use released::{Completion, Exchanged, Forgetting, PasswordChange};
pub use schedule::{Due, TickReport};
pub use selection::takes_password;
pub use sync::SyncReport;
pub use writes::{Flushed, Forgotten, Revocation};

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
    /// Each live document drawn from the body cache before its message's FR-28 verdict was
    /// stored, by token, with how many positions it was drawn withholding — what a verdict
    /// read in the background is compared against (#269).
    ///
    /// **Not a cache**: bounded by the live documents as `structures` is, and gone with the
    /// token that names it.
    unverified: BTreeMap<String, usize>,
    /// Bodies, sources and attachment lists asked for and not yet handed over (#258).
    bodies: body::Bodies,
    /// D-52's mark-read dwell, per message a reader has in front of it — #261.
    attention: attention::Attention,
    /// NFR-14's body cache — its hit, miss and eviction counts. The entries themselves are in
    /// each account's store; see [`body_cache`].
    body_cache: body_cache::Counters,
    /// D-10's authority — the filter engine built from the bundled lists, or its absence.
    ///
    /// **Held only while a window is open and the governor is at L0**, which is NFR-42's
    /// eviction policy: loaded when a window opens, released when the last one closes, and
    /// dropped at the first tier that is not steady state. An absent authority denies, so
    /// every state in which this is `Absent` is one in which nothing remote is fetched.
    ///
    /// Private, and changed only by [`App::reconcile_filter_engine`] and the shed, so that
    /// no caller can load forty megabytes in response to a pressure signal.
    filter: sift_block::engine::Authority,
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
            open_message: None,
            has_window: false,
            registered_schemes: Vec::new(),
            oauth_clients: BTreeMap::new(),
            root: None,
            container: None,
            credentials: Credentials(std::sync::Arc::new(sift_credentials::store::Platform)),
            token_transport: token_transport(),
            bearer: bearer_connect(),
            server_connect: signin::server_connect(),
            next_intent: 0,
            next_ordinal: 0,
            // L-31 is the coalescing window, and it is the same number the platform timer is
            // given as its leeway — one value, so the structure and the hint cannot disagree.
            wheel: sift_scheduler::wheel::Wheel::new(sift_foundation::limits::L31_WHEEL_SLACK),
            clock,
            armed: Vec::new(),
            governor: sift_governor::Governor::new(),
            last_pressure_at: None,
            last_pressure: sift_governor::Pressure::Normal,
            allowed_once_message: None,
            document_owners: BTreeMap::new(),
            structures: BTreeMap::new(),
            unverified: BTreeMap::new(),
            bodies: body::Bodies::default(),
            attention: attention::Attention::default(),
            body_cache: body_cache::Counters::default(),
            // Absent until a window opens: no window means no body view and so no caller.
            filter: sift_block::engine::Authority::Absent,
            network: sift_net::tier::Tier::Conservative,
            observed: None,
            overrides: sift_net::tier::Overrides::default(),
            diagnostics: None,
            scratch: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_credentials::store::CredentialStore as _;
    use sift_foundation::condition::AccountCondition;
    use sift_provider::capability::Capabilities;
    use sift_sync::ingest::Arrival;

    #[test]
    fn only_two_known_different_addresses_let_a_grant_be_revoked() {
        // FR-4 narrowed by D-89: a second mailbox of one provider is told apart from the same
        // one, and unknown on either side is still "might be the same", which withholds.
        assert!(!may_be_one_mailbox(
            Some("a@example.test"),
            Some("b@example.test")
        ));
        assert!(may_be_one_mailbox(
            Some("a@example.test"),
            Some("A@Example.TEST")
        ));
        assert!(may_be_one_mailbox(Some("a@example.test"), None));
        assert!(may_be_one_mailbox(None, Some("a@example.test")));
        assert!(may_be_one_mailbox(None, None));
    }

    /// FR-23's filters, over two shape accounts that each hold an inbox (folder 1) and an
    /// archive (folder 2), with messages written as ingest would leave them.
    struct Notices {
        app: App,
        one: AccountId,
        two: AccountId,
    }

    impl Notices {
        fn new() -> Self {
            let mut app = App::new();
            app.add_account("one", "rich").expect("one");
            app.add_account("two", "rich").expect("two");
            for name in ["one", "two"] {
                app.account(name)
                    .expect("open")
                    .store
                    .store
                    .execute(
                        "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                         VALUES (2, 'ARCHIVE', 'Archive', 'Archive', 1)",
                        [],
                    )
                    .expect("archive");
            }
            let one = app.account("one").expect("one").id;
            let two = app.account("two").expect("two").id;
            Self { app, one, two }
        }

        /// A message arrived in `folder`, carrying D-44 digest `digest` (all zero for none).
        fn arrived(&mut self, name: &str, n: u128, folder: i64, digest: u8) -> Arrival {
            let id = LocalId::from_u128(n);
            let received = u64::try_from(n).expect("small") * 100;
            let account = self.app.account(name).expect("open");
            insert_message(account, id, &format!("message {n}"), received).expect("insert");
            account
                .store
                .store
                .execute(
                    "UPDATE message SET fallback_digest = ?2 WHERE id = ?1",
                    rusqlite::params![id.to_bytes().to_vec(), vec![digest; 32]],
                )
                .expect("digest");
            Arrival {
                id,
                received_millis: received,
                folder,
            }
        }

        fn announce(
            &self,
            rule: &settings::FolderRule,
            name: &str,
            arrivals: &[Arrival],
            announced: &mut BTreeMap<(u32, Vec<u8>), AccountId>,
        ) -> Option<(usize, Option<LocalId>)> {
            let id = if name == "one" { self.one } else { self.two };
            self.app
                .announcement_under(rule, id, name, arrivals, announced)
                .map(|n| {
                    assert_eq!(n.account, id);
                    (n.delivered, n.newest.map(|r| r.id))
                })
        }
    }

    #[test]
    fn the_default_rule_announces_the_inbox_and_not_a_watched_archive() {
        // #123: the count was summed across every watched folder, so an archive's arrival was
        // announced — and could be the one the banner named.
        let mut n = Notices::new();
        let inbox = n.arrived("one", 1, 1, 1);
        let archive = n.arrived("one", 2, 2, 2);
        let rule = n.app.notification_rule("one");
        assert_eq!(rule, settings::FolderRule::installation_default(true));

        let mut announced = BTreeMap::new();
        assert_eq!(
            n.announce(&rule, "one", &[inbox, archive], &mut announced),
            Some((1, Some(inbox.id))),
            "the archive's newer arrival was counted or named"
        );
        assert_eq!(
            n.announce(&rule, "one", &[archive], &mut announced),
            None,
            "an account whose only arrival its rule leaves out still has an entry"
        );
    }

    #[test]
    fn a_rule_of_all_or_none_or_one_folder_is_what_is_announced() {
        let mut n = Notices::new();
        let inbox = n.arrived("one", 1, 1, 1);
        let archive = n.arrived("one", 2, 2, 2);
        let both = [inbox, archive];
        let rules = [
            (settings::FolderRule::All, Some((2, Some(archive.id)))),
            (settings::FolderRule::None, None),
            (
                settings::FolderRule::Only(vec![settings::FolderSelector::Folder(2)]),
                Some((1, Some(archive.id))),
            ),
        ];
        for (rule, expected) in rules {
            assert_eq!(
                n.announce(&rule, "one", &both, &mut BTreeMap::new()),
                expected,
                "{rule:?}"
            );
        }
    }

    #[test]
    fn a_message_in_two_accounts_is_announced_once_in_one_fire() {
        // FR-23: across accounts, the same message is announced once, by D-44's digest.
        let mut n = Notices::new();
        let rule = settings::FolderRule::All;
        let first = n.arrived("one", 1, 1, 7);
        let same = n.arrived("two", 2, 1, 7);
        let other = n.arrived("two", 3, 1, 8);

        let mut announced = BTreeMap::new();
        assert_eq!(
            n.announce(&rule, "one", &[first], &mut announced),
            Some((1, Some(first.id)))
        );
        assert_eq!(
            n.announce(&rule, "two", &[same], &mut announced),
            None,
            "a duplicate of a message another account announced got a banner of its own"
        );
        assert_eq!(
            n.announce(&rule, "two", &[same, other], &mut announced),
            Some((1, Some(other.id))),
            "the duplicate was counted, or took the distinct message down with it"
        );
    }

    #[test]
    fn what_is_not_a_duplicate_is_announced_by_both_accounts() {
        let mut n = Notices::new();
        let all = settings::FolderRule::All;

        // The all-zero digest an envelope-less row carries stands for no message.
        let mut announced = BTreeMap::new();
        let a = n.arrived("one", 1, 1, 0);
        let b = n.arrived("two", 2, 1, 0);
        assert!(n.announce(&all, "one", &[a], &mut announced).is_some());
        assert!(
            n.announce(&all, "two", &[b], &mut announced).is_some(),
            "two rows with no digest were taken for one message"
        );

        // Equal bytes under different rule versions are not comparable — D-104.
        let mut announced = BTreeMap::new();
        let c = n.arrived("one", 3, 1, 9);
        let d = n.arrived("two", 4, 1, 9);
        n.app
            .account("two")
            .expect("open")
            .store
            .store
            .execute(
                "UPDATE message SET digest_rule_version = 2 WHERE id = ?1",
                [d.id.to_bytes().to_vec()],
            )
            .expect("version");
        assert!(n.announce(&all, "one", &[c], &mut announced).is_some());
        assert!(
            n.announce(&all, "two", &[d], &mut announced).is_some(),
            "digests under different rule versions were compared"
        );

        // An account whose rule leaves the message out does not silence one whose rule
        // includes it.
        let mut announced = BTreeMap::new();
        let e = n.arrived("one", 5, 2, 11);
        let f = n.arrived("two", 6, 1, 11);
        let inbox = settings::FolderRule::installation_default(true);
        assert_eq!(n.announce(&inbox, "one", &[e], &mut announced), None);
        assert_eq!(
            n.announce(&inbox, "two", &[f], &mut announced),
            Some((1, Some(f.id))),
            "a message nobody announced was dropped as a duplicate"
        );
    }

    #[test]
    fn a_rule_that_cannot_be_read_is_refused_rather_than_stored() {
        let mut app = App::new();
        app.add_account("one", "rich").expect("one");
        let refused = app
            .set_account_setting("one", settings::FOLDER_RULES, "Posteingang")
            .expect_err("accepted");
        assert!(refused.contains("Posteingang"), "{refused}");
    }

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

    #[test]
    fn an_account_reads_its_recorded_rule_or_else_the_installation_default() {
        // Declared first so it drops last, after the container that holds its registry open.
        let scratch = Scratch(
            std::env::temp_dir().join(format!("sift-app-notification-rule-{}", std::process::id())),
        );
        let root = &scratch.0;
        let _ = std::fs::remove_dir_all(root);
        let mut n = Notices::new();
        // The accounts were opened in scratch mode, because `create_account` reaches the
        // platform credential store when a container is open. The container is attached
        // after, and each open account takes the identity the registry issued it, which is
        // all the setting reads under test key on.
        let mut container = container::Container::open(root, &Keys::default()).expect("container");
        for name in ["one", "two"] {
            let registered = container.register("rich", name).expect("register");
            n.app.accounts.get_mut(name).expect("open").id = registered.id;
        }
        let one = n.app.accounts["one"].id;
        let two = n.app.accounts["two"].id;
        container
            .set_account_setting(one, settings::FOLDER_RULES, "archive")
            .expect("one's rule");
        // Written past `App::set_account_setting`'s grammar check, as a value recorded by a
        // build that knew a token this one does not would be.
        container
            .set_account_setting(two, settings::FOLDER_RULES, "starred")
            .expect("two's rule");
        n.app.container = Some(container);

        let archive =
            settings::FolderRule::Only(vec![settings::FolderSelector::SpecialUse("Archive")]);
        assert_eq!(
            n.app.notification_rule("one"),
            archive,
            "the recorded rule was not read"
        );
        assert_eq!(
            n.app.notification_rule("two"),
            settings::FolderRule::installation_default(true),
            "unreadable text did not fall back to the installation default"
        );

        // D-101's default turned off is `none`, not `all` — for an account with unreadable
        // text and for one with none recorded — and an account's own rule still wins.
        n.app
            .set_setting("notify.new-mail-in-inbox", "false")
            .expect("default off");
        assert_eq!(
            n.app.notification_rule("two"),
            settings::FolderRule::None,
            "the default turned off was not `none`"
        );
        n.app
            .container
            .as_mut()
            .expect("container")
            .set_account_setting(two, settings::FOLDER_RULES, "")
            .expect("cleared");
        assert_eq!(n.app.notification_rule("two"), settings::FolderRule::None);
        assert_eq!(n.app.notification_rule("one"), archive);
    }

    #[test]
    fn a_revocation_never_prints_the_token_it_carries() {
        // NFR-23: never in a log. A `{:?}` is how a credential gets into one.
        let kind = sift_registry::KINDS.first().expect("a provider").kind;
        let revocation = Revocation {
            kind,
            client_id: "client".to_owned(),
            token: "1//refresh-token-secret".to_owned(),
        };
        let printed = format!("{revocation:?}");
        assert!(!printed.contains("refresh-token-secret"), "{printed}");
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

    #[test]
    fn a_server_account_whose_password_the_store_refuses_is_not_left_behind() {
        // #190: the account is registered, its key minted and its files made before the
        // password is written, so a refusal there has to undo all three. Left behind, it would
        // be an account with no password that every launch reopens, under a name the person
        // can no longer add again.
        let scratch = Scratch(
            std::env::temp_dir().join(format!("sift-app-password-refused-{}", std::process::id())),
        );
        let root = &scratch.0;
        let _ = std::fs::remove_dir_all(root);
        let keys = std::sync::Arc::new(Keys::default());
        let refusing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut app = App::new();
        app.credentials = Credentials(std::sync::Arc::new(RefusesPasswords {
            keys: keys.clone(),
            refusing: refusing.clone(),
        }));
        app.open_container(root).expect("container");
        // FR-1's check is answered by the recorded server rather than the network.
        app.connect_servers_with(std::sync::Arc::new(|d, _, _, _| Ok(d.replayed())));
        let held = |keys: &Keys| -> Vec<(u128, &'static str)> {
            keys.0.lock().expect("keys").keys().copied().collect()
        };
        let before = held(&keys);
        let kind = crate::authorize::password_kinds()
            .next()
            .expect("the register has a kind added by password")
            .kind;

        let why = app
            .add_password_account("home", kind, "mail.example.test", "someone", "a-password")
            .expect_err("the store refused the password");
        assert!(why.contains("refused"), "{why}");
        assert!(app.account("home").is_err(), "the account is still open");
        let container = app.container.as_ref().expect("container");
        assert!(
            container.accounts().expect("registry").is_empty(),
            "the account is still registered"
        );
        assert!(
            container.orphans().expect("orphans").is_empty(),
            "the account's files were left on disk"
        );
        assert_eq!(
            held(&keys),
            before,
            "the account's key was left in the store"
        );

        // The name is free again: the same sign-in succeeds once the store takes the password.
        refusing.store(false, std::sync::atomic::Ordering::Relaxed);
        let id = app
            .add_password_account("home", kind, "mail.example.test", "someone", "a-password")
            .expect("added");
        assert_eq!(
            keys.read(id, sift_credentials::store::Item::Password)
                .as_deref(),
            Ok("a-password")
        );
        assert_eq!(
            app.container
                .as_ref()
                .expect("container")
                .accounts()
                .expect("registry")
                .len(),
            1
        );
    }

    #[test]
    fn a_server_account_with_no_stored_password_needs_authentication() {
        // #191, FR-2: reconnecting a password account whose password the store does not hold
        // latches *needs authentication* and asks for the password, rather than leaving an
        // account that could only be removed. A new password ends it.
        let scratch = Scratch(
            std::env::temp_dir().join(format!("sift-app-password-missing-{}", std::process::id())),
        );
        let root = &scratch.0;
        let _ = std::fs::remove_dir_all(root);
        let keys = std::sync::Arc::new(Keys::default());
        let mut app = App::new();
        app.credentials = Credentials(std::sync::Arc::new(RefusesPasswords {
            keys: keys.clone(),
            refusing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }));
        app.open_container(root).expect("container");
        // FR-1's check is answered by the recorded server rather than the network.
        app.connect_servers_with(std::sync::Arc::new(|d, _, _, _| Ok(d.replayed())));
        let kind = crate::authorize::password_kinds()
            .next()
            .expect("the register has a kind added by password")
            .kind;
        let id = app
            .add_password_account("home", kind, "mail.example.test", "someone", "a-password")
            .expect("added");
        keys.delete(id, sift_credentials::store::Item::Password)
            .expect("forgotten");
        assert!(!app.account("home").expect("open").needs_authentication);

        let why = app.reconnect("home").expect_err("no password is stored");
        assert!(why.ends_with("Enter its password again."), "{why}");
        assert!(
            app.account("home").expect("open").needs_authentication,
            "a missing password did not latch needs authentication"
        );

        app.set_password("home", "a-new-password")
            .expect("password");
        assert!(!app.account("home").expect("open").needs_authentication);
        app.reconnect("home")
            .expect("reconnected with the new password");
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

    /// An account with a provider behind it, added the way a person adds one.
    fn add_server_account(app: &mut App) -> sift_registry::ProviderKind {
        let kind = crate::authorize::password_kinds()
            .next()
            .expect("the register has a kind added by password")
            .kind;
        app.add_password_account("home", kind, "mail.example.test", "someone", "a-password")
            .expect("added");
        kind
    }

    /// What the account's adapter declares right now.
    fn declared_by_adapter(app: &mut App) -> Capabilities {
        app.account("home")
            .expect("open")
            .adapter
            .as_ref()
            .expect("connected")
            .capabilities()
            .clone()
    }

    #[test]
    fn a_restored_account_plans_against_what_its_adapter_declared_and_keeps_it() {
        // #275: the set an account was added with is stored, so a relaunch plans against it
        // before any reconnect, and a reconnect plans against what the adapter says then.
        let scratch =
            Scratch(std::env::temp_dir().join(format!("sift-app-declared-{}", std::process::id())));
        let root = &scratch.0;
        let _ = std::fs::remove_dir_all(root);
        let keys = std::sync::Arc::new(Keys::default());

        let mut app = launch(root, &keys);
        add_server_account(&mut app);
        let added = declared_by_adapter(&mut app);
        assert_ne!(
            added,
            Capabilities::undeclared(),
            "the fixture declares nothing"
        );
        assert_eq!(app.account("home").expect("open").capabilities, added);
        drop(app);

        let mut app = launch(root, &keys);
        let restored = app.account("home").expect("restored");
        assert!(restored.adapter.is_none(), "not a restart");
        assert_eq!(
            restored.capabilities, added,
            "a relaunch forgot what the account declared"
        );

        app.reconnect("home").expect("reconnected");
        let now = declared_by_adapter(&mut app);
        assert_eq!(app.account("home").expect("open").capabilities, now);
        drop(app);

        let mut app = launch(root, &keys);
        assert_eq!(
            app.account("home").expect("restored").capabilities,
            now,
            "what the reconnect declared was not kept"
        );
    }

    #[test]
    fn an_account_added_before_its_declaration_was_stored_is_repaired_by_its_first_reconnect() {
        // #275: 0.1.0 to 0.1.2 stored the account's kind where its set belongs, and every
        // launch read that back as the test shape `rich`. Such an account plans against the
        // undeclared set until it reconnects, then against its adapter's, from then on.
        let scratch = Scratch(
            std::env::temp_dir().join(format!("sift-app-legacy-declared-{}", std::process::id())),
        );
        let root = &scratch.0;
        let _ = std::fs::remove_dir_all(root);
        let keys = std::sync::Arc::new(Keys::default());

        let mut app = launch(root, &keys);
        let kind = add_server_account(&mut app);
        // Exactly what an earlier build left in the account's store.
        app.account("home")
            .expect("open")
            .store
            .store
            .execute(
                "UPDATE account SET capabilities = ?1",
                rusqlite::params![kind.as_str().as_bytes().to_vec()],
            )
            .expect("written as 0.1.2 wrote it");
        drop(app);

        let mut app = launch(root, &keys);
        let restored = app.account("home").expect("restored");
        assert_ne!(
            restored.capabilities,
            shape_named("rich").expect("a shape"),
            "a real account was planned against a test shape"
        );
        assert_eq!(restored.capabilities, Capabilities::undeclared());

        app.reconnect("home").expect("reconnected");
        let declared = declared_by_adapter(&mut app);
        assert_ne!(declared, Capabilities::undeclared());
        assert_eq!(
            app.account("home").expect("open").capabilities,
            declared,
            "the reconnect did not replace what the account was restored with"
        );
        drop(app);

        // Repaired for good: the next launch reads the adapter's set with no reconnect at all.
        let mut app = launch(root, &keys);
        let restored = app.account("home").expect("restored");
        assert!(restored.adapter.is_none());
        assert_eq!(restored.capabilities, declared);
    }

    #[test]
    fn a_capability_shape_written_before_sets_were_stored_is_still_that_shape() {
        // The other thing an earlier build left in the column: a shape account's own name.
        let mut app = App::new();
        app.add_account("planner", "unstable-ids").expect("added");
        let account = app.account("planner").expect("open");
        account
            .store
            .store
            .execute(
                "UPDATE account SET capabilities = ?1",
                rusqlite::params![b"unstable-ids".to_vec()],
            )
            .expect("written as before");
        assert_eq!(
            stored_capabilities(&account.store, "unstable-ids"),
            shape_named("unstable-ids").expect("a shape")
        );
        // And a kind that is not a shape is never read as one.
        assert_eq!(
            stored_capabilities(&account.store, "some-provider-kind"),
            Capabilities::undeclared()
        );
    }

    fn network(identity: Option<&str>) -> sift_net::condition::Conditions {
        use sift_net::condition::{Conditions, LinkClass, Metered, Reachability};
        Conditions {
            reachability: Reachability::Online,
            link: LinkClass::Wifi,
            metered: Metered::Unknown,
            constrained: false,
            network_identity: identity.map(str::to_owned),
        }
    }

    #[test]
    fn a_networks_override_wins_over_detection_and_outlives_the_run() {
        // FR-35, NFR-35: the user's answer for a network is planned against in place of
        // detection, every time that network is reported — including after a restart, and
        // including when the report reaches the layer before the container is open.
        use sift_net::tier::Tier;
        let scratch = Scratch(
            std::env::temp_dir().join(format!("sift-app-network-override-{}", std::process::id())),
        );
        let root = &scratch.0;
        let _ = std::fs::remove_dir_all(root);
        let keys = std::sync::Arc::new(Keys::default());
        let store = || {
            Credentials(std::sync::Arc::new(RefusesPasswords {
                keys: keys.clone(),
                refusing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            }))
        };

        let mut app = App::new();
        app.credentials = store();
        app.open_container(root).expect("container");
        app.observe_network(network(Some("home")));
        assert_eq!(
            app.network_tier(),
            Tier::Conservative,
            "NFR-30's unknown metered"
        );
        assert!(app.network_identified());
        assert_eq!(app.network_override(), None);

        app.set_network_override(Some(Tier::Unrestricted))
            .expect("overridden");
        assert_eq!(app.network_tier(), Tier::Unrestricted);
        assert_eq!(app.network_override(), Some(Tier::Unrestricted));
        assert!(
            app.set_network_override(Some(Tier::Paused)).is_err(),
            "pause is the account's, not a network's"
        );

        // Another network is detection's again, and coming back is the override's again.
        app.observe_network(network(Some("café")));
        assert_eq!(app.network_tier(), Tier::Conservative);
        app.observe_network(network(Some("home")));
        assert_eq!(app.network_tier(), Tier::Unrestricted);
        drop(app);

        let mut app = App::new();
        app.credentials = store();
        app.observe_network(network(Some("home")));
        assert_eq!(
            app.network_tier(),
            Tier::Conservative,
            "no container, no answers yet"
        );
        app.open_container(root).expect("reopened");
        assert_eq!(
            app.network_tier(),
            Tier::Unrestricted,
            "the override was forgotten across the restart"
        );

        app.set_network_override(None).expect("handed back");
        assert_eq!(app.network_tier(), Tier::Conservative);
        drop(app);
        let mut app = App::new();
        app.credentials = store();
        app.open_container(root).expect("reopened");
        app.observe_network(network(Some("home")));
        assert_eq!(
            app.network_tier(),
            Tier::Conservative,
            "forgetting the override did not persist"
        );
    }

    /// #219: FR-8's *always allow* is a durable choice. It was held only in the broker's
    /// memory, so a relaunch blocked the same sender's images again. Allow a sender, drop the
    /// application, reopen the container, and ask the broker about that sender's next document.
    #[test]
    fn a_senders_allowance_survives_a_restart_and_goes_with_its_account() {
        use sift_broker::broker::{Answer, Reason};
        let scratch = Scratch(
            std::env::temp_dir().join(format!("sift-app-sender-allowance-{}", std::process::id())),
        );
        let root = &scratch.0;
        let _ = std::fs::remove_dir_all(root);
        let keys = std::sync::Arc::new(Keys::default());
        let store = || {
            Credentials(std::sync::Arc::new(RefusesPasswords {
                keys: keys.clone(),
                refusing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            }))
        };
        let address = |token: &str| {
            format!(
                "{}://{token}/0",
                sift_foundation::identifiers::INTERNAL_SCHEME
            )
        };
        // The sender's next document, asked about its first image.
        let ask = |app: &mut App, id: LocalId| {
            let document = app.open_document(id, false, false).expect("opened");
            app.resolve_resource(&address(&document.token), None)
        };

        let mut app = App::new();
        app.credentials = store();
        app.open_container(root).expect("container");
        app.set_window_present(true);
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
        let id = listed
            .iter()
            .map(|(m, _)| *m)
            .find(|m| {
                app.open_document(*m, false, false)
                    .is_ok_and(|d| d.fetching_positions > 0)
            })
            .expect("the corpus has a message with remote content");
        app.account("mail")
            .expect("open")
            .store
            .store
            .execute(
                "INSERT OR REPLACE INTO authentication_result
                     (message_id, signing_domain, sender_policy_pass, alignment_pass)
                 VALUES (?1, 'Signer.TEST', 0, 0)",
                rusqlite::params![id.to_bytes().to_vec()],
            )
            .expect("recorded");
        assert_eq!(
            ask(&mut app, id),
            Answer::Blocked(Reason::NotAllowedBySender),
            "remote content is blocked by default"
        );

        let document = app.open_document(id, false, false).expect("opened");
        app.allow_sender_durably(id, &document.token)
            .expect("allowed");
        assert_ne!(
            ask(&mut app, id),
            Answer::Blocked(Reason::NotAllowedBySender)
        );
        drop(app);

        let mut app = App::new();
        app.credentials = store();
        app.open_container(root).expect("reopened");
        app.set_window_present(true);
        assert_eq!(
            app.resources.allowances(),
            [("mail".to_owned(), "signer.test".to_owned())]
        );
        // The corpus needs no network, so the body is fetched again as a restart would.
        app.reconnect("mail").expect("reconnected");
        assert_ne!(
            ask(&mut app, id),
            Answer::Blocked(Reason::NotAllowedBySender),
            "the sender's allowance was forgotten across the restart"
        );

        // FR-4: the allowance is the account's, and goes when the account does.
        app.forget_account("mail").expect("forgotten");
        assert!(
            app.resources.allowances().is_empty(),
            "an erased account's allowance kept applying"
        );
    }

    /// A sender with nothing attested cannot be allowed, and nothing is written for it.
    #[test]
    fn an_unattested_sender_is_neither_allowed_nor_recorded() {
        let mut app = App::new();
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 1).expect("sync");
        let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
        let id = listed.first().expect("a message").0;
        let document = app.open_document(id, false, false).expect("opened");
        assert!(app.allow_sender_durably(id, &document.token).is_err());
        assert!(app.resources.allowances().is_empty());
        let rows: i64 = app
            .account("mail")
            .expect("open")
            .store
            .store
            .query_row("SELECT count(*) FROM sender_allowlist", [], |r| r.get(0))
            .expect("counted");
        assert_eq!(rows, 0);
    }

    /// A message from an attested sender with remote content, in the account `name`.
    fn an_attested_message_with_remote_content(app: &mut App, name: &str) -> LocalId {
        app.add_replayed_account(name).expect("added");
        app.sync(name, 5).expect("sync");
        let listed = crate::list_messages(app.account(name).expect("open")).expect("list");
        let id = listed
            .iter()
            .map(|(m, _)| *m)
            .find(|m| {
                app.open_document(*m, false, false)
                    .is_ok_and(|d| d.fetching_positions > 0)
            })
            .expect("the corpus has a message with remote content");
        app.account(name)
            .expect("open")
            .store
            .store
            .execute(
                "INSERT OR REPLACE INTO authentication_result
                     (message_id, signing_domain, sender_policy_pass, alignment_pass)
                 VALUES (?1, 'signer.test', 0, 0)",
                rusqlite::params![id.to_bytes().to_vec()],
            )
            .expect("recorded");
        id
    }

    /// What the broker answers for the first image of a fresh document of `id`.
    fn first_image(app: &mut App, id: LocalId) -> sift_broker::broker::Answer {
        let document = app.open_document(id, false, false).expect("opened");
        app.resolve_resource(
            &format!(
                "{}://{}/0",
                sift_foundation::identifiers::INTERNAL_SCHEME,
                document.token
            ),
            None,
        )
    }

    /// Written before it is granted: a store that refuses the row grants nothing, so the
    /// allowance cannot hold for this run and silently end at the next (#219).
    #[test]
    fn a_refused_write_grants_no_allowance() {
        use sift_broker::broker::{Answer, Reason};
        let mut app = App::new();
        app.set_window_present(true);
        let id = an_attested_message_with_remote_content(&mut app, "mail");
        app.account("mail")
            .expect("open")
            .store
            .store
            .execute_batch("DROP TABLE sender_allowlist")
            .expect("dropped");
        let document = app.open_document(id, false, false).expect("opened");
        assert!(app.allow_sender_durably(id, &document.token).is_err());
        assert!(app.resources.allowances().is_empty());
        assert_eq!(
            first_image(&mut app, id),
            Answer::Blocked(Reason::NotAllowedBySender),
            "a refused write still granted the allowance"
        );
    }

    /// The allowlist is account policy: allowing a sender while reading one account does not
    /// load that sender's images in another.
    #[test]
    fn a_senders_allowance_applies_only_in_its_own_account() {
        use sift_broker::broker::{Answer, Reason};
        let mut app = App::new();
        app.set_window_present(true);
        let first = an_attested_message_with_remote_content(&mut app, "first");
        let second = an_attested_message_with_remote_content(&mut app, "second");
        let document = app.open_document(first, false, false).expect("opened");
        app.allow_sender_durably(first, &document.token)
            .expect("allowed");
        assert_ne!(
            first_image(&mut app, first),
            Answer::Blocked(Reason::NotAllowedBySender)
        );
        assert_eq!(
            first_image(&mut app, second),
            Answer::Blocked(Reason::NotAllowedBySender),
            "an allowance granted in one account applied in another"
        );
    }

    /// An allowlist that cannot be read refuses the container, like an unreadable override
    /// table: read as empty, it would put every allowed sender back to blocked unannounced.
    #[test]
    fn an_unreadable_allowlist_refuses_the_container() {
        let scratch = Scratch(std::env::temp_dir().join(format!(
            "sift-app-unreadable-allowlist-{}",
            std::process::id()
        )));
        let root = &scratch.0;
        let _ = std::fs::remove_dir_all(root);
        let keys = std::sync::Arc::new(Keys::default());
        let store = || {
            Credentials(std::sync::Arc::new(RefusesPasswords {
                keys: keys.clone(),
                refusing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            }))
        };
        let mut app = App::new();
        app.credentials = store();
        app.open_container(root).expect("container");
        app.add_replayed_account("mail").expect("added");
        app.account("mail")
            .expect("open")
            .store
            .store
            .execute_batch("DROP TABLE sender_allowlist")
            .expect("dropped");
        drop(app);

        let mut app = App::new();
        app.credentials = store();
        let refused = app
            .open_container(root)
            .expect_err("opened over an unreadable allowlist");
        assert!(refused.contains("sender_allowlist"), "{refused}");
    }

    #[test]
    fn a_network_with_no_identity_cannot_be_given_an_override() {
        use sift_net::tier::Tier;
        let mut app = App::new();
        app.observe_network(network(None));
        assert!(!app.network_identified());
        assert!(app.set_network_override(Some(Tier::Unrestricted)).is_err());
        assert_eq!(app.network_tier(), Tier::Conservative);
    }

    /// An adapter whose provider honours exactly one access token, the way a provider honours
    /// the one it issued last: any other is refused as expired.
    struct Bearer {
        capabilities: Capabilities,
        presented: std::sync::Mutex<String>,
        honoured: &'static str,
        asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    #[derive(Debug)]
    struct Expired;

    impl core::fmt::Display for Expired {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str("the access token has expired")
        }
    }

    impl Bearer {
        fn answer<T>(&self, then: T) -> Result<T, Expired> {
            self.asked
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if *self.presented.lock().expect("presented") == self.honoured {
                Ok(then)
            } else {
                Err(Expired)
            }
        }
    }

    impl sift_provider::adapter::Adapter for Bearer {
        type Error = Expired;
        fn capabilities(&self) -> &Capabilities {
            &self.capabilities
        }
        fn enumerate_folders(&self) -> Result<Vec<sift_provider::adapter::RemoteFolder>, Expired> {
            self.answer(Vec::new())
        }
        fn delta(
            &self,
            _: &sift_provider::adapter::RemoteFolderId,
            _: Option<&sift_provider::adapter::Cursor>,
        ) -> Result<sift_provider::adapter::Delta, Expired> {
            Err(Expired)
        }
        fn fetch_envelopes(
            &self,
            _: &[sift_provider::adapter::RemoteMessageId],
        ) -> Result<Vec<sift_provider::adapter::Envelope>, Expired> {
            Err(Expired)
        }
        fn structure(
            &self,
            _: &sift_provider::adapter::RemoteMessageId,
        ) -> Result<Vec<sift_provider::adapter::PartDescriptor>, Expired> {
            Err(Expired)
        }
        fn fetch_part(
            &self,
            _: &sift_provider::adapter::RemoteMessageId,
            _: &str,
        ) -> Result<Vec<u8>, Expired> {
            Err(Expired)
        }
        fn apply(
            &self,
            _: &[sift_provider::adapter::WireMutation],
        ) -> Result<Vec<sift_provider::adapter::MutationOutcome>, Expired> {
            Err(Expired)
        }
        fn watch(&self, _: &[sift_provider::adapter::RemoteFolderId]) -> Result<(), Expired> {
            Ok(())
        }
        fn search(
            &self,
            _: &[sift_provider::adapter::SearchTerm],
            _: usize,
        ) -> Result<Vec<sift_provider::adapter::RemoteMessageId>, Expired> {
            Err(Expired)
        }
        fn classify(&self, _: &Expired) -> sift_provider::adapter::Failure {
            sift_provider::adapter::Failure::CredentialRefused
        }
        fn reason(&self, _: &Expired) -> sift_provider::adapter::Reason {
            sift_provider::adapter::Reason::CredentialRejected
        }
        fn present_credential(&self, secret: &str) {
            secret.clone_into(&mut self.presented.lock().expect("presented"));
        }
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
        ) -> Result<sift_provider::transport::Response, sift_provider::transport::TransportError>
        {
            assert_eq!(request.exchange.verb, "POST");
            self.asked
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut response = sift_provider::transport::Response::ok(self.body.as_bytes());
            response.status = self.status;
            Ok(response)
        }
    }

    struct Expiry {
        app: App,
        polls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        refreshes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        id: AccountId,
    }

    /// A token account, signed in an hour ago: the keychain holds the pair it was given then,
    /// the adapter still presents that access token, and the provider no longer honours it.
    /// The token endpoint answers a refresh with `status` and `body`.
    fn an_hour_after_sign_in(status: u16, body: &'static str) -> Expiry {
        let kind = authorize::offered(|_| true)
            .next()
            .expect("the register has a kind added through a browser")
            .kind;
        let mut app = App::new();
        app.broker =
            sift_credentials::oauth::Broker::new(Credentials(std::sync::Arc::new(Keys::default())));
        app.configure_oauth_clients(&format!("{kind}=a-client"));
        let refreshes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = refreshes.clone();
        app.token_transport = std::sync::Arc::new(move |_| {
            Ok(Box::new(TokenEndpoint {
                status,
                body,
                asked: counted.clone(),
            })
                as Box<dyn sift_provider::transport::Transport + Send>)
        });
        let polls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let adapter = Bearer {
            capabilities: authorize::replayed().capabilities().clone(),
            presented: std::sync::Mutex::new("expired-at".to_owned()),
            honoured: "fresh-at",
            asked: polls.clone(),
        };
        let id = app
            .add_account_of_kind("work", Box::new(adapter), kind.as_str())
            .expect("added");
        app.broker
            .store_pair(
                id,
                &sift_credentials::refresh::Pair {
                    access: "expired-at".into(),
                    refresh: "the-refresh-token".into(),
                },
            )
            .expect("stored");
        Expiry {
            app,
            polls,
            refreshes,
            id,
        }
    }

    fn count(n: &std::sync::Arc<std::sync::atomic::AtomicUsize>) -> usize {
        n.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[test]
    fn a_poll_with_an_expired_token_refreshes_once_and_syncs() {
        // #240: the access token expires about an hour after sign-in, and the app used to
        // refresh only on reconnect — so every poll after that failed until a restart.
        let mut e = an_hour_after_sign_in(200, r#"{"access_token":"fresh-at"}"#);
        let mut report = TickReport::default();
        App::perform_held(&mut e.app, &Due::Sync(e.id), &mut report);

        assert_eq!(report.failures, Vec::new(), "the poll failed");
        assert_eq!(report.synced, vec!["work".to_owned()]);
        assert_eq!(count(&e.refreshes), 1, "not exactly one refresh");
        assert_eq!(count(&e.polls), 2, "the refused walk and exactly one retry");
        assert_eq!(
            e.app.condition_of("work").expect("open"),
            AccountCondition::Healthy
        );
        // D-88: the new pair is the keychain's, the refresh token kept where the provider
        // did not rotate it, and the superseded pair gone once the new one has worked.
        use sift_credentials::store::{CredentialStore as _, Item};
        let keys = e.app.broker.store();
        assert_eq!(keys.read(e.id, Item::Access).expect("access"), "fresh-at");
        assert_eq!(
            keys.read(e.id, Item::Refresh).expect("refresh"),
            "the-refresh-token"
        );
        assert!(keys.read(e.id, Item::SupersededAccess).is_err());

        // And the next poll presents the renewed token without asking again.
        App::perform_held(&mut e.app, &Due::Sync(e.id), &mut report);
        assert_eq!(
            count(&e.refreshes),
            1,
            "refreshed a token that was still good"
        );
        assert_eq!(count(&e.polls), 3);
    }

    #[test]
    fn a_refresh_the_provider_denies_needs_authentication_and_is_not_asked_again() {
        // FR-2: a grant the provider says is gone is a prompt, not a silent stall.
        let mut e = an_hour_after_sign_in(
            400,
            r#"{"error":"invalid_grant","error_description":"Token has been revoked."}"#,
        );
        let why = e
            .app
            .sync("work", 1)
            .expect_err("synced on a revoked grant");
        assert!(why.contains("could not be renewed"), "{why}");
        assert_eq!(count(&e.refreshes), 1);
        assert_eq!(count(&e.polls), 1, "retried without a new credential");
        assert_eq!(
            e.app.condition_of("work").expect("open"),
            AccountCondition::NeedsAuthentication
        );
        // A denied grant is denied again on every try; a minute later nothing is sent to the
        // token endpoint.
        let _ = e.app.sync("work", 1);
        assert_eq!(count(&e.refreshes), 1, "a denied grant was presented again");
    }

    #[test]
    fn a_refresh_that_fails_for_the_network_latches_nothing_and_is_tried_next_poll() {
        // D-88: a captive portal's page is not a denial, and NFR-34's cascade is what a
        // lenient reading of it would start.
        let mut e = an_hour_after_sign_in(200, "<html>Sign in to the hotel wifi</html>");
        assert!(e.app.sync("work", 1).is_err());
        assert_eq!(
            e.app.condition_of("work").expect("open"),
            AccountCondition::Healthy,
            "a transient refresh failure latched the account"
        );
        let _ = e.app.sync("work", 1);
        assert_eq!(count(&e.refreshes), 2, "the next poll did not try again");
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
    struct Hand(std::sync::Arc<std::sync::Mutex<(u64, u64)>>);

    impl sift_scheduler::clock::Clock for Hand {
        fn monotonic(&self) -> sift_scheduler::clock::Monotonic {
            sift_scheduler::clock::Monotonic(self.0.lock().expect("clock").0)
        }
        fn wall_millis(&self) -> u64 {
            self.0.lock().expect("clock").1
        }
    }

    impl Hand {
        fn advance(&self, by: core::time::Duration) {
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
                std::env::temp_dir()
                    .join(format!("sift-app-restored-{tag}-{}", std::process::id())),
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

    #[test]
    fn a_signed_in_account_is_polled_and_synced_on_every_launch_after_the_first() {
        // The session that signed in synced, and every launch after it wrote nothing at
        // all for the account. The pair was stored under a sequential identity and the account
        // registered under a random one, so no later launch could find it.
        let i = Installation::new("synced");
        let id = i.sign_in();
        use sift_credentials::store::{CredentialStore as _, Item};
        assert_eq!(
            i.keys
                .read(id, Item::Refresh)
                .expect("the pair is the account's"),
            "the-refresh-token"
        );

        // The sign-in's own code exchange went to the same endpoint.
        i.refreshes.store(0, std::sync::atomic::Ordering::Relaxed);
        let mut app = i.launch(&i.configured(), 200, r#"{"access_token":"fresh-at"}"#);
        let before = i.log().len();
        let report = i.poll(&mut app);

        assert_eq!(report.failures, Vec::new(), "the scheduled poll failed");
        assert_eq!(report.synced, vec!["Work".to_owned()]);
        assert_eq!(count(&i.refreshes), 1, "reconnecting did not refresh");
        assert_eq!(
            i.connected
                .lock()
                .expect("connected")
                .last()
                .map(String::as_str),
            Some("fresh-at"),
            "the adapter was not given the refreshed token"
        );
        let lines = i.sync_lines(id, before);
        assert!(
            lines.iter().any(|l| l.contains(" outcome=ok ")),
            "no sync line for the restored account: {lines:?}"
        );
        assert_eq!(
            app.condition_of("Work").expect("open"),
            AccountCondition::Healthy
        );
    }

    /// Every way a restored account's poll can stop before it walks anything writes a sync
    /// line with a fixed reason, and leaves the account in the condition that says so.
    #[test]
    fn a_poll_that_cannot_begin_says_why_and_what_the_account_needs() {
        struct Case {
            tag: &'static str,
            /// The bundle's clients, or `None` for the configured one.
            clients: Option<&'static str>,
            status: u16,
            body: &'static str,
            /// Applied to the launch and its keychain before the poll.
            before: fn(&Installation, &mut App, AccountId),
            line: &'static str,
            condition: AccountCondition,
        }
        fn nothing(_: &Installation, _: &mut App, _: AccountId) {}
        let granted = r#"{"access_token":"fresh-at"}"#;
        let cases = [
            Case {
                tag: "no-client",
                clients: Some(""),
                status: 200,
                body: granted,
                before: nothing,
                line: " outcome=non_transient reason=no_client ",
                condition: AccountCondition::Degraded,
            },
            Case {
                tag: "no-credentials",
                clients: None,
                status: 200,
                body: granted,
                before: |i, _, id| {
                    use sift_credentials::store::CredentialStore as _;
                    i.keys.erase(id).expect("erased");
                },
                line: " outcome=non_transient reason=no_credentials ",
                condition: AccountCondition::NeedsAuthentication,
            },
            Case {
                tag: "store-refused",
                clients: None,
                status: 200,
                body: granted,
                before: |i, _, _| {
                    i.keys
                        .refusing
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                },
                line: " outcome=transient reason=credential_store ",
                condition: AccountCondition::StorageUnavailable,
            },
            Case {
                tag: "refresh-denied",
                clients: None,
                status: 400,
                body: r#"{"error":"invalid_grant"}"#,
                before: nothing,
                line: " outcome=non_transient reason=refresh_failed ",
                condition: AccountCondition::NeedsAuthentication,
            },
            Case {
                tag: "refresh-transient",
                clients: None,
                status: 200,
                body: "<html>Sign in to the hotel wifi</html>",
                before: nothing,
                line: " outcome=transient reason=refresh_failed ",
                // D-88: nothing but a well-formed denial latches.
                condition: AccountCondition::Healthy,
            },
            Case {
                tag: "token-transport",
                clients: None,
                status: 200,
                body: granted,
                before: |_, app, _| {
                    app.token_transport = std::sync::Arc::new(|_| Err("no trust store".to_owned()));
                },
                line: " outcome=transient reason=token_transport ",
                condition: AccountCondition::Healthy,
            },
            Case {
                tag: "connect",
                clients: None,
                status: 200,
                body: granted,
                before: |_, app, _| {
                    app.bearer = std::sync::Arc::new(|_, _| Err("no trust store".to_owned()));
                },
                line: " outcome=transient reason=connect_failed ",
                condition: AccountCondition::Healthy,
            },
            Case {
                tag: "paused",
                clients: None,
                status: 200,
                body: granted,
                before: |_, app, _| {
                    app.set_account_setting("Work", "sync.paused", "true")
                        .expect("paused");
                },
                line: " outcome=skipped reason=paused ",
                condition: AccountCondition::PausedByUser,
            },
            Case {
                tag: "busy",
                clients: None,
                status: 200,
                body: granted,
                before: |_, app, _| app.account("Work").expect("open").lent = true,
                line: " outcome=skipped reason=busy ",
                condition: AccountCondition::Healthy,
            },
        ];
        for case in cases {
            let i = Installation::new(case.tag);
            let id = i.sign_in();
            let clients = case.clients.map_or_else(|| i.configured(), str::to_owned);
            let mut app = i.launch(&clients, case.status, case.body);
            (case.before)(&i, &mut app, id);
            let before = i.log().len();
            let report = i.poll(&mut app);

            assert!(report.synced.is_empty(), "{}: synced", case.tag);
            let lines = i.sync_lines(id, before);
            assert!(
                lines.iter().any(|l| l.contains(case.line)),
                "{}: expected `{}` in {lines:?}",
                case.tag,
                case.line
            );
            // NFR-55: a class and a name — never the sentence, which names the account.
            assert!(
                lines.iter().all(|l| !l.contains("Work")
                    && sift_observe::log::line_is_permitted(&format!("{l}\n"))),
                "{}: {lines:?}",
                case.tag
            );
            assert_eq!(
                app.condition_of("Work").expect("open"),
                case.condition,
                "{}",
                case.tag
            );
        }
    }

    #[test]
    fn an_account_this_build_has_no_adapter_for_is_degraded_and_says_so() {
        let i = Installation::new("unknown-kind");
        let id = {
            let mut app = i.launch(&i.configured(), 200, "");
            app.add_account_of_kind("Later", authorize::replayed(), "some-future-provider")
                .expect("added")
        };
        let mut app = i.launch(&i.configured(), 200, "");
        let before = i.log().len();
        let _ = i.poll(&mut app);
        let lines = i.sync_lines(id, before);
        assert!(
            lines
                .iter()
                .any(|l| l.contains(" outcome=non_transient reason=unknown_kind ")),
            "{lines:?}"
        );
        assert_eq!(
            app.condition_of("Later").expect("open"),
            AccountCondition::Degraded
        );
    }

    #[test]
    fn a_condition_set_by_a_poll_that_could_not_begin_clears_when_one_does() {
        let i = Installation::new("clears");
        let id = i.sign_in();
        i.keys
            .refusing
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let mut app = i.launch(&i.configured(), 200, r#"{"access_token":"fresh-at"}"#);
        let _ = i.poll(&mut app);
        assert_eq!(
            app.condition_of("Work").expect("open"),
            AccountCondition::StorageUnavailable
        );

        // The keychain unlocks; the next fire reaches the account and it is healthy again.
        i.keys
            .refusing
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let before = i.log().len();
        let report = i.poll(&mut app);
        assert_eq!(report.synced, vec!["Work".to_owned()]);
        assert!(
            i.sync_lines(id, before)
                .iter()
                .any(|l| l.contains(" outcome=ok "))
        );
        assert_eq!(
            app.condition_of("Work").expect("open"),
            AccountCondition::Healthy
        );
    }

    #[test]
    fn a_sign_in_whose_account_cannot_be_created_leaves_no_pair_behind() {
        let i = Installation::new("no-orphan");
        let mut app = i.launch(
            &i.configured(),
            200,
            r#"{"access_token":"at","refresh_token":"rt"}"#,
        );
        app.add_account_of_kind("Work", authorize::replayed(), REPLAYED_KIND)
            .expect("the label is taken");
        let held = i.keys.keys.0.lock().expect("keys").len();
        let url = authorize::begin(&mut app.broker, i.kind, CLIENT, true, 0).expect("began");
        let state = sift_provider::oauth::callback_parameter(&url, "state").expect("state");
        let callback = format!("{}?state={state}&code=c", authorize::redirect_uri(CLIENT));
        assert!(
            app.complete_authorization("Work", i.kind, CLIENT, &callback, 0)
                .is_err()
        );
        assert_eq!(
            i.keys.keys.0.lock().expect("keys").len(),
            held,
            "a pair was stored for an account that was never created"
        );
    }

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
        ) -> Result<sift_provider::transport::Response, sift_provider::transport::TransportError>
        {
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

    /// #262's guard, extended (#271): each of these waits on the credential store, the disk or
    /// a provider, and a debug build fails it on the thread that is the shell's loop.
    #[test]
    #[cfg(debug_assertions)]
    fn the_account_work_that_waits_fails_a_debug_build_on_the_shells_loop() {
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
        let tripped = |why: &str, what: &str| {
            assert!(why.contains("shell's loop"), "{what}: {why}");
        };

        // Opening the container.
        let scratch = Scratch(
            std::env::temp_dir().join(format!("sift-app-guard-open-{}", std::process::id())),
        );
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
}
