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

pub use released::{Completion, Exchanged, Forgetting, PasswordChange};

use sift_credentials::store::CredentialStore as _;
use sift_foundation::condition::AccountCondition;
use sift_foundation::identity::{AccountId, AccountOrdinal, LocalId, LocalIdGenerator};
use sift_mutations::queue::Queue;
use sift_provider::capability::{
    ArchiveSemantics, AuthenticationVerdict, Capabilities, DeltaMechanism, IdStability,
    JunkReporting, LocationCardinality, Magnitude, PushMechanism, ServerSearch, SnippetSource,
    TagSupport, ThreadOperations, TrashSemantics,
};
use sift_provider::erased::ErasedAdapter;
use sift_store::account::{Account, AccountPaths};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// What one sync came to, as D-49's *server unreachable* reads it.
#[derive(Debug, Clone, Copy)]
enum Reached {
    /// The server answered — with the mail, or with a refusal of its own, which is the
    /// account-level refusal D-49's *access refused* reads where it is one.
    Answered {
        synced: bool,
        refused: Option<AccessRefusal>,
    },
    /// It could not be reached, and how.
    Not(OutOfReach),
    /// The sync ended for a reason that says nothing about the server.
    Unknown,
}

/// What an account registered as a real mailbox was recorded as **before its kind was**.
///
/// No longer written: a real account now records the register's opaque kind, because that is
/// what the next run refreshes its token against. Still read, and resolved by the register to
/// the only kind there was when it was written — see
/// [`sift_registry::LEGACY_PROVIDER_KIND`].
pub const PROVIDER_KIND: &str = sift_registry::LEGACY_PROVIDER_KIND;

/// The same for D-65's recorded corpus, which reconnects to no network and no credential.
pub const REPLAYED_KIND: &str = "replayed";

/// The adapter an account is reached through.
///
/// Its error is erased, which is what lets this crate hold one at all: a
/// `Box<dyn Adapter<Error = E>>` would force this layer to name `E`, and naming `E` names the
/// provider D-12 forbids it from knowing.
pub type Live = Box<dyn ErasedAdapter>;

/// A sync's loan of one account: whose, its adapter, and whether its address is still unknown.
type SyncLoan = (AccountId, Live, bool);

/// Insert an ingested message, and put it in the inbox.
///
/// Locations are a relation rather than a column, because D-12 makes cardinality a declared
/// capability: a message may be in one folder or several.
pub fn insert_message(
    account: &OpenAccount,
    id: LocalId,
    subject: &str,
    received_millis: u64,
) -> Result<(), String> {
    let key = id.to_bytes().to_vec();
    account
        .store
        .store
        .execute(
            "INSERT INTO message (id, fallback_digest, digest_rule_version,
                                  received_at_millis, sender, recipients, subject, provenance)
             VALUES (?1, ?2, 1, ?3, 'someone@example.test', '', ?4, 'Delivered')",
            rusqlite::params![
                key,
                vec![0u8; 32],
                i64::try_from(received_millis).unwrap_or(0),
                subject
            ],
        )
        .map_err(|e| e.to_string())?;
    account
        .store
        .store
        .execute(
            "INSERT INTO message_location (message_id, folder_id) VALUES (?1, 1)",
            rusqlite::params![id.to_bytes().to_vec()],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Read the list back out of the store, in D-55's order.
///
/// **Received time, tiebroken on local identity** — and the same comparator has to serve
/// this query and the in-memory unified-inbox merge, because D-4 assembles that merge from
/// streams this produces.
pub fn list_messages(account: &OpenAccount) -> Result<Vec<(LocalId, String)>, String> {
    let mut stmt = account
        .store
        .store
        .prepare(
            "SELECT id, subject FROM message
             ORDER BY received_at_millis DESC, id DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            let key: Vec<u8> = r.get(0)?;
            let subject: Option<String> = r.get(1)?;
            Ok((key, subject.unwrap_or_default()))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let (key, subject) = row.map_err(|e| e.to_string())?;
        let bytes: [u8; 16] = key.try_into().map_err(|_| "identity is not 16 bytes")?;
        out.push((LocalId::from_bytes(bytes), subject));
    }
    Ok(out)
}

/// A message's and a folder's provider identifiers, read out of the store.
///
/// The mutation queue cannot reach the store — they sit side by side in the application
/// layer and D-59 gives neither an edge to the other — so the lookup crosses as a trait the
/// shell implements. That is the same reason the durable `Issued` marker crosses as a
/// callback rather than being something the flush does for itself.
pub struct Remote<'a>(pub &'a rusqlite::Connection);

impl std::fmt::Debug for Remote<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A connection has no useful debug form and printing one is how a path or a
        // statement ends up in a log NFR-23 says nothing may reach.
        f.write_str("Remote(..)")
    }
}

impl sift_mutations::flush::Resolve for Remote<'_> {
    fn message(&self, local: LocalId) -> Option<sift_provider::adapter::RemoteMessageId> {
        self.0
            .query_row(
                "SELECT remote_id FROM message WHERE id = ?1",
                rusqlite::params![local.to_bytes().to_vec()],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
            .map(sift_provider::adapter::RemoteMessageId)
    }

    fn folder(&self, local: i64) -> Option<sift_provider::adapter::RemoteFolderId> {
        self.0
            .query_row(
                "SELECT remote_id FROM folder WHERE id = ?1",
                rusqlite::params![local],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
            .map(sift_provider::adapter::RemoteFolderId)
    }
}

/// Which transport failure kept an account's server out of reach — D-49's *server
/// unreachable*, with its reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutOfReach {
    /// The host name did not resolve.
    NameUnresolved,
    /// The name resolved, and no address it named accepted a connection.
    NoAddressAnswered,
    /// A connection was made and closed, reset or timed out before an answer came back.
    NoAnswer,
}

impl OutOfReach {
    /// The transport failure a provider reason names, where it names one. Every other reason
    /// is an answer from the server — a refusal is one — or not about reaching it at all.
    #[must_use]
    pub const fn of(reason: sift_provider::adapter::Reason) -> Option<Self> {
        use sift_provider::adapter::Reason;
        match reason {
            Reason::NameUnresolved => Some(Self::NameUnresolved),
            Reason::Unreachable => Some(Self::NoAddressAnswered),
            Reason::NoAnswer => Some(Self::NoAnswer),
            _ => None,
        }
    }
}

/// Why an account's server, having answered, refused it access for a reason that holds for
/// the whole account — D-49's *access refused*, or for a grant that does not cover mail, its
/// *needs authentication*.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessRefusal {
    /// The grant does not cover mail: a permission was declined at the consent screen.
    /// *Needs authentication*, because signing in again and granting it is the remedy.
    NotGranted,
    /// The provider's API is turned off for the application Sift signs in as.
    ServiceDisabled,
    /// Refused for some other stated reason — a policy, an account the provider has closed
    /// to this kind of access.
    Other,
}

impl AccessRefusal {
    /// The account-level refusal a failed sync states, where it states one.
    ///
    /// **Only a settled refusal with the provider's own machine reason** — the adapter's
    /// [`Denial`](sift_provider::adapter::Denial), matched from a closed table. A bare status
    /// says nothing about whether the refusal is of the account or of one request, and a
    /// stated rate limit passes on its own; neither is a standing condition.
    #[must_use]
    pub const fn of(
        failure: sift_provider::adapter::Failure,
        reason: sift_provider::adapter::Reason,
    ) -> Option<Self> {
        use sift_provider::adapter::{Denial, Failure, Reason};
        if !matches!(failure, Failure::Permanent | Failure::CredentialRefused) {
            return None;
        }
        match reason {
            Reason::Denied {
                denial: Denial::ScopeInsufficient,
                ..
            } => Some(Self::NotGranted),
            Reason::Denied {
                denial: Denial::ServiceDisabled,
                ..
            } => Some(Self::ServiceDisabled),
            Reason::Denied {
                status: 401 | 403,
                denial: Denial::Other,
            } => Some(Self::Other),
            _ => None,
        }
    }
}

/// One account, as the harness holds it.
pub struct OpenAccount {
    pub id: AccountId,
    /// What this account was registered as, and what a later run reconnects it by.
    ///
    /// `"provider"` reaches a real mailbox through the credential store; `"replayed"` is
    /// D-65's recorded corpus; anything else is a capability shape with no provider at all.
    /// It is persisted in the container registry, because the alternative is a restored
    /// account that opens, shows the mail the last run left, and can never fetch another.
    pub kind: String,
    /// FR-2's re-authentication, latched.
    ///
    /// **Set only on a well-formed provider denial** — D-88's rule, and the whole of NFR-34's
    /// cascade defence: a captive portal answering a refresh with a login page produces an
    /// unparseable response, and treating that as authoritative would put every account into
    /// this state at once and tell a person Sift had lost their credentials when they were on
    /// a hotel network.
    ///
    /// Latched rather than recomputed, because the failure happens inside a refresh nothing
    /// else observes, and the condition has to outlive the call that discovered it.
    pub needs_authentication: bool,
    /// D-49's *degraded*, for an account this build cannot reach at all: no OAuth client for
    /// its kind, no adapter for its kind, or no server recorded.
    ///
    /// Set where a sync could not begin for one of those reasons, and cleared by the next
    /// reconnect that succeeds. Before it, such an account read as healthy while nothing ever
    /// synced it.
    pub unreachable: bool,
    /// D-49's *server unreachable* — which transport failure the server's last
    /// [`L37_UNREACHABLE_AFTER`](sift_foundation::limits::L37_UNREACHABLE_AFTER) syncs ended in,
    /// once that many in a row have, while the network path was up. Cleared by any exchange
    /// the server answers.
    pub server_unreachable: Option<OutOfReach>,
    /// Consecutive syncs that failed in transport while the network path was up — what
    /// `server_unreachable` counts towards. Reset by any exchange the server answers.
    pub transport_failures: u64,
    /// D-49's *access refused* — or, for [`AccessRefusal::NotGranted`], *needs
    /// authentication* — from the last sync that the server refused for an account-level
    /// reason. Cleared by the next sync that succeeds. Not persisted: the first sync of a launch
    /// asks again.
    pub access_refused: Option<AccessRefusal>,
    /// When the last sync that succeeded ended, by the wall clock — what a shell says as
    /// *synced N minutes ago*. Not persisted: a launch has not synced yet.
    pub last_synced: Option<std::time::SystemTime>,
    /// D-49's *storage unavailable*, for an account whose credential store refused to answer —
    /// locked, or before first unlock. Cleared by the next reconnect that reads it.
    pub credentials_unavailable: bool,
    pub capabilities: Capabilities,
    pub store: Account,
    pub queue: Queue,
    pub ids: LocalIdGenerator,
    /// The adapter, where this account has one.
    ///
    /// `None` is the capability-shape account: a store and a queue with no provider behind
    /// them, which is what the planner tests are driven against. **Nothing below the
    /// `account` command knows which provider a live one is** — that question is asked once,
    /// when the user adds it, and after that every command plans against what the account
    /// declares.
    pub adapter: Option<Live>,
    /// The adapter is out, lent to the one job having a conversation with the provider —
    /// D-122.
    ///
    /// **Not the same as having no adapter**, and the difference is what this field is for:
    /// an account with none is reconnected, and one whose adapter is lent must not be — that
    /// would be a second conversation with the provider, and a token refresh on the thread
    /// that asked, for an account that is reachable and busy. A second sync or flush of a
    /// lent account is refused as busy instead.
    pub lent: bool,
    /// Whether Sift may issue this account's mutations to the provider — the read-only
    /// posture.
    ///
    /// **A new account starts `false`.** Triage still works in every respect a person can
    /// see: intents are built, checked against declared capabilities, given their D-85 undo
    /// group, written durably to the journal and applied optimistically to the view. What
    /// does not happen is the one thing that cannot be taken back — the request leaving the
    /// process.
    ///
    /// The point is that a mailbox can be connected, synced, read and triaged *before*
    /// anything is authorized to change it, and the person can look at what Sift intends to
    /// do before it does any of it. It is not a D-49 condition: the conditions table has
    /// *paused by the user*, which means sync stopped, and this is not that — consuming the
    /// account's one condition slot with a posture the user chose would hide a real fault
    /// behind it.
    pub writes_enabled: bool,
    /// The address the provider said this mailbox answers to when it was signed in to — D-89.
    ///
    /// **Corroboration, never identity** (D-44): it raises the "appears to be already
    /// configured" warning and lets FR-4's revocation tell a second mailbox of one provider
    /// from the same one, and nothing is keyed on it. `None` is unknown — a capability shape,
    /// the recorded corpus, an adapter that cannot say, or an account added before this was
    /// read — and both readers treat unknown as "might be the same mailbox".
    pub address: Option<String>,
    /// FR-1's server and user name, for an account of a kind added by server address and
    /// password — what a later run reconnects it to. `None` for every other kind.
    pub server: Option<container::Server>,
    /// A password entered while the adapter was lent to a job, presented to it when the job
    /// gives it back — so the conversation in flight is not the one that learns it.
    pub fresh_password: Option<String>,
    /// The subject of each ingested message, so the harness can print something a person
    /// recognises. A shell would read this from the store; keeping it here keeps the
    /// harness's own printing out of the store's query paths.
    pub subjects: BTreeMap<LocalId, String>,
}

impl OpenAccount {
    /// D-127: plan against what this account's adapter declares, and keep it for the next launch —
    /// #275.
    ///
    /// Called wherever an adapter is handed to the account: a reconnect, and the end of every
    /// job it was lent to. **Only a change is written**, so the cost of calling it on every
    /// return is one comparison. An account with no adapter — a capability shape, or one not
    /// yet reconnected — keeps what it has.
    ///
    /// A write that fails leaves the declaration in force for this run and the stored set as
    /// it was. The next reconnect tries again, and nothing here is worth failing the job
    /// that has just ended for.
    pub(crate) fn adopt_declared(&mut self) {
        let Some(adapter) = self.adapter.as_ref() else {
            return;
        };
        let declared = adapter.capabilities();
        if *declared == self.capabilities {
            return;
        }
        self.capabilities = declared.clone();
        let _ = self.store.store.execute(
            "UPDATE account SET capabilities = ?1",
            rusqlite::params![self.capabilities.encode().into_bytes()],
        );
    }
}

impl std::fmt::Debug for OpenAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAccount")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// How a job that reaches a provider reaches the application — D-122.
///
/// Each call is one short, held step. The work that reaches the provider — a sync, a flush,
/// a fire — is written against this rather than against `&mut App`, so that a caller keeping
/// the application behind a lock the shell's loop also takes can let go of it for every round
/// trip. A caller that owns the application outright passes it: [`App`] is its own hold.
pub trait Locked {
    /// Run `step` against the application, or answer `None` where it can no longer be reached
    /// — a lock poisoned by a panic in another step.
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R>;

    /// A body request was answered (#258) and is waiting to be handed over. A caller with a
    /// shell to tell posts the hop that tells it; the default — the application held outright,
    /// as a test holds it — has nobody to tell, and the answer waits to be taken.
    fn answered(&mut self) {}

    /// Whether a job through this hold may serve waiting body requests between its round
    /// trips (#258). A job running on the shell's own loop — FR-34's deliberate flush — must
    /// not: a request served there would be a round trip on the loop the queue exists to keep
    /// them off.
    fn serves_bodies(&self) -> bool {
        true
    }
}

impl Locked for App {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        Some(step(self))
    }
}

/// What a job says when the application it was working against can no longer be reached.
const UNREACHABLE: &str = "the application could not be reached";

/// One account's store, reached by identity through a [`Locked`] for each of the driver's
/// held steps.
///
/// **By identity rather than by name**, because an account removed between two steps and
/// another added under the same label is a different account, and a page fetched for the
/// first must not be written into the second.
struct AccountHold<'l, 'a, L: ?Sized> {
    lock: &'l mut L,
    id: AccountId,
    /// The adapter the walk has lent, so a body request waiting for this account is served
    /// between two of its pages through the conversation already open (#258).
    adapter: &'a dyn ErasedAdapter,
}

impl<L: Locked + ?Sized> sift_sync::run::Hold for AccountHold<'_, '_, L> {
    fn with<R>(&mut self, step: impl FnOnce(&mut Account, &LocalIdGenerator) -> R) -> Option<R> {
        let id = self.id;
        let (result, waiting) = self.lock.with(|app| {
            // Asked in the same hold as the step, so a walk with nothing waiting pays nothing.
            let waiting = app.bodies_pending();
            (app.by_id(id).map(|a| step(&mut a.store, &a.ids)), waiting)
        })?;
        // **Between two held steps**, which is between two round trips: a request waits for
        // the page in flight and not for the walk (#258).
        if waiting && self.lock.serves_bodies() {
            App::serve_bodies_held(self.lock, Some((id, self.adapter)));
        }
        result
    }
}

/// Why an account could not be lent an adapter: the sentence its caller is given, and the
/// class NFR-55's log and D-49's condition are decided from.
#[derive(Debug)]
pub(crate) struct Unreached {
    pub(crate) skip: diagnostics::Skip,
    pub(crate) why: String,
}

impl From<Unreached> for String {
    fn from(unreached: Unreached) -> Self {
        unreached.why
    }
}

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

    /// The network-derived policy tier, as detection or the user's per-network override
    /// resolved it — D-14, FR-35. Recorded rather than detected here: the platform monitor is
    /// the shell's, and the layer only plans against its answer.
    pub fn set_network_tier(&mut self, tier: sift_net::tier::Tier) {
        self.network = tier;
        self.resources_under_tier();
    }

    /// The tier last recorded by [`App::set_network_tier`].
    #[must_use]
    pub const fn network_tier(&self) -> sift_net::tier::Tier {
        self.network
    }

    /// Record what the platform's path monitor observed, and plan against the tier D-58's
    /// table resolves from it — or the user's override for this network, which wins (FR-35).
    pub fn observe_network(&mut self, conditions: sift_net::condition::Conditions) {
        self.observed = Some(conditions);
        self.resolve_network();
    }

    /// Whether the network last reported has an identity FR-35's override can be keyed on.
    ///
    /// Where it has none there is nothing to remember an answer against, so a shell offers
    /// no override rather than one that would be forgotten at the next path change.
    #[must_use]
    pub fn network_identified(&self) -> bool {
        self.network_identity().is_some()
    }

    /// The user's override for the network last reported, if they gave one.
    #[must_use]
    pub fn network_override(&self) -> Option<sift_net::tier::Tier> {
        self.network_identity()
            .and_then(|identity| self.overrides.get(identity))
    }

    /// FR-35 — give the network last reported a tier of the user's choosing, or hand it back
    /// to detection where `tier` is `None`.
    ///
    /// **Persisted before it is applied** (NFR-35): an answer the registry refused is not
    /// planned against, because one the next launch forgets is an override that silently
    /// stops winning.
    ///
    /// # Errors
    /// The network has no identity, the tier is not one a network can be given, or the
    /// registry refused.
    pub fn set_network_override(
        &mut self,
        tier: Option<sift_net::tier::Tier>,
    ) -> Result<(), String> {
        let identity = self
            .network_identity()
            .ok_or("this network has no identity to remember an answer by")?
            .to_owned();
        if let Some(tier) = tier
            && !tier.is_overridable()
        {
            return Err(format!("{tier:?} is not a tier a network can be given"));
        }
        if let Some(container) = self.container.as_mut() {
            container.set_network_override(&identity, tier)?;
        }
        match tier {
            Some(tier) => {
                let _ = self.overrides.set(&identity, tier);
            }
            None => self.overrides.clear(&identity),
        }
        self.resolve_network();
        Ok(())
    }

    fn network_identity(&self) -> Option<&str> {
        self.observed
            .as_ref()
            .and_then(|c| c.network_identity.as_deref())
    }

    /// The tier from the last report and the overrides. Pause and FR-36's cap are not read
    /// here: D-95 makes both the account's, consulted where each applies.
    fn resolve_network(&mut self) {
        let Some(observed) = self.observed.as_ref() else {
            return;
        };
        let detected = sift_net::tier::Tier::resolve(observed, false, false);
        let tier = self.overrides.apply(observed, detected);
        self.set_network_tier(tier);
    }

    /// Open the installation container, and everything the last run left in it.
    ///
    /// # What happens here that did not happen before
    ///
    /// Each account's files are opened **sealed**, under a key derived from that account's own
    /// key by D-106's role separation, and **its queue is rebuilt from its journal**. The
    /// second one is the reason this is one call rather than two commits: until it existed,
    /// `Queue::new()` started empty and nothing in the product ever read an intent back — which
    /// was harmless only while nothing persisted. The first restart of a durable container
    /// would have silently discarded every gesture a user watched succeed and that had not yet
    /// been issued, which is precisely what D-74 makes the journal undiscardable to prevent.
    ///
    /// # Errors
    /// The container cannot be made or read, the credential store is unavailable — D-71 makes
    /// that a refusal, because the only fallback is a key in a file — or an account's files do
    /// not authenticate, which D-73 makes a refusal rather than a repair.
    ///
    /// # Panics
    /// In a debug build, on the shell's loop (#271): it reads every account's key from the
    /// credential store and opens every account's files, so a launch makes it on the layer's
    /// worker.
    pub fn open_container(&mut self, root: &std::path::Path) -> Result<usize, String> {
        sift_foundation::shell_loop::assert_off("opening the container");
        let store = &self.credentials;
        let container = container::Container::open(root, store)?;
        let registered = container.accounts()?;
        // FR-35's answers, read with the accounts so an unreadable table refuses the open
        // before anything is half-loaded, rather than starting with every override forgotten.
        let overrides = container.network_overrides()?;

        for row in &registered {
            // Before the files open: D-22's retirement counts what is on disk.
            let keys = container::account_keys(store, root, row.id)?;
            let paths = AccountPaths::under(root, row.id);
            let account = Account::open_sealed_rotating(
                &paths,
                row.id,
                &keys.current,
                keys.retiring.as_ref(),
            )
            .map_err(|e| e.to_string())?;

            let mut queue = Queue::new();
            queue.restore(read_intents(&account.journal)?);

            // What the account declared when it was last connected, or — for one added before
            // that was stored — the undeclared set, until its first reconnect replaces it.
            // Never a test shape: an account with a provider behind it is not one (#275).
            let capabilities = stored_capabilities(&account, &row.kind);
            // **Made unique rather than allowed to collide.** A container written before the
            // refusal above could hold two rows with one display name, and inserting both
            // under it would drop the first — the same silent loss, arriving at every launch
            // instead of once. The ordinal is what already distinguishes them and never
            // repeats, so it is what the label borrows.
            let mut label = row.display_name.clone();
            if self.accounts.contains_key(&label) {
                label = format!("{} ({})", row.display_name, row.ordinal.get());
            }
            self.accounts.insert(
                label,
                OpenAccount {
                    id: row.id,
                    kind: row.kind.clone(),
                    capabilities,
                    store: account,
                    queue,
                    ids: LocalIdGenerator::new(row.ordinal),
                    adapter: None,
                    lent: false,
                    // Not latched across a restart: the grant may have been repaired in the
                    // provider's own console since, and a stale prompt asking a person to sign
                    // in to an account that works is a prompt they learn to dismiss.
                    needs_authentication: false,
                    unreachable: false,
                    credentials_unavailable: false,
                    server_unreachable: None,
                    transport_failures: 0,
                    access_refused: None,
                    last_synced: None,
                    writes_enabled: row.writes_enabled,
                    address: row.address.clone(),
                    server: row.server.clone(),
                    fresh_password: None,
                    subjects: BTreeMap::new(),
                },
            );
            self.next_ordinal = self.next_ordinal.max(row.ordinal.get().saturating_add(1));
        }

        // Reported rather than removed silently: dead bytes in the container are NFR-14's
        // budget being spent on nothing, and a sweep that ran without saying so would be a
        // deletion nobody asked for.
        let orphans = container.orphans().unwrap_or_default();
        // A network report that arrived before the container opened is re-resolved under
        // FR-35's answers.
        self.overrides = overrides;
        self.root = Some(root.to_path_buf());
        self.container = Some(container);
        let _ = orphans;
        self.resolve_network();
        // FR-8's durable allowances, read back from every account's store — #219. Refused
        // rather than skipped, like the overrides above: an allowance list that read as empty
        // would hand every allowed sender's images back to blocked without saying so.
        self.restore_sender_allowances()?;
        Ok(registered.len())
    }

    /// Set the broker's durable allowances to every open account's `sender_allowlist` — FR-8.
    ///
    /// **Stored per account, applied per account.** The table lives in each account's store,
    /// so FR-4's erasure takes an account's allowances with it, and each row is handed to the
    /// broker under its account's name, which is the scope every document of that account is
    /// placed in — so an attested sender allowed while reading one account loads there and
    /// nowhere else, as the data model's account-policy scope requires.
    ///
    /// Called when the container opens and again when an account is forgotten, so an erased
    /// account's allowances stop applying at once rather than at the next launch.
    ///
    /// # Errors
    /// An account's store could not be read.
    pub fn restore_sender_allowances(&mut self) -> Result<(), String> {
        let mut keys = Vec::new();
        for (name, account) in &self.accounts {
            let mut statement = account
                .store
                .store
                .prepare("SELECT attested_origin FROM sender_allowlist ORDER BY allowed_at_millis")
                .map_err(|e| e.to_string())?;
            let rows = statement
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for row in rows {
                keys.push((name.clone(), row.map_err(|e| e.to_string())?));
            }
        }
        self.resources.replace_allowances(keys);
        Ok(())
    }

    /// Add an account with a provider behind it.
    ///
    /// Its capability set comes from the adapter rather than from a name, which is the
    /// difference between this and [`Self::add_account`]: a shape is something a test picks,
    /// and this is what an account actually declares.
    ///
    /// **The kind is recorded**, because it is what the next run refreshes the account's token
    /// against. It is the register's opaque string, persisted and handed back, never branched
    /// on here.
    ///
    /// **The mailbox's address is read here, once** — this is the sign-in, and the adapter
    /// has just been handed its first token. D-89's warning and FR-4's revocation read it
    /// later; see [`OpenAccount::address`]. A provider that cannot say, or a request that
    /// fails, leaves it unknown rather than failing a sign-in that has already succeeded.
    ///
    /// # Errors
    /// The account could not be created.
    pub fn add_provider_account(
        &mut self,
        name: &str,
        kind: sift_registry::ProviderKind,
        adapter: Live,
    ) -> Result<AccountId, String> {
        self.add_provider_account_as(None, name, kind, adapter)
    }

    /// [`Self::add_provider_account`] under an identity drawn beforehand, or a new one.
    fn add_provider_account_as(
        &mut self,
        identity: Option<AccountId>,
        name: &str,
        kind: sift_registry::ProviderKind,
        adapter: Live,
    ) -> Result<AccountId, String> {
        let address = adapter.mailbox_address().ok().flatten();
        let id = self.add_account_of_kind_as(identity, name, adapter, kind.as_str())?;
        self.record_address(name, id, address);
        Ok(id)
    }

    /// FR-1 — add an account of a kind reached at a server the person names, as a user name
    /// with a password, **once the server has accepted them** (#248).
    ///
    /// The three steps of [`signin`] in one call, for a caller that may wait on the network —
    /// the harness and the tests. A shell's loop may not (D-48), so the boundary runs the
    /// check on the layer's worker with the application released between the steps.
    ///
    /// # Errors
    /// What [`Self::prepare_password_account`] refuses; the server check's class, by name; or
    /// what [`Self::add_checked_password_account`] could not store.
    pub fn add_password_account(
        &mut self,
        name: &str,
        kind: sift_registry::ProviderKind,
        server: &str,
        username: &str,
        password: &str,
    ) -> Result<AccountId, String> {
        let sign_in = self.prepare_password_account(name, kind, server, username, password)?;
        let checked = sign_in.check().map_err(|check| check.to_string())?;
        self.add_checked_password_account(checked)
    }

    /// FR-1's first step: read what was typed and refuse what cannot be used. **Nothing is
    /// sent and nothing is stored.**
    ///
    /// The address is normalised by the register into the one form the account records, and a
    /// plain `http` address is refused rather than upgraded. A label already in use is refused
    /// here, before the server is asked, as well as again when the account is created.
    ///
    /// # Errors
    /// The kind is not one this build has or is not added by password; the address, user name
    /// or password is unusable; or the label is taken.
    pub fn prepare_password_account(
        &self,
        name: &str,
        kind: sift_registry::ProviderKind,
        server: &str,
        username: &str,
        password: &str,
    ) -> Result<signin::PasswordSignIn, String> {
        let descriptor = sift_registry::by_id(kind.as_str())
            .filter(|d| d.authentication == sift_registry::Authentication::Password)
            .ok_or_else(|| format!("{kind} is not added with a password"))?;
        let username = username.trim();
        if username.is_empty() {
            return Err("a user name is needed".to_owned());
        }
        // Basic authentication separates the two with a colon, so a name holding one would be
        // read by the server as a different name and a different password.
        if username.contains(':') {
            return Err("a user name may not contain a colon".to_owned());
        }
        if password.is_empty() {
            return Err("a password is needed".to_owned());
        }
        if self.accounts.contains_key(name) {
            return Err(format!("an account named `{name}` already exists"));
        }
        let address = descriptor.server_address(server)?;
        Ok(signin::PasswordSignIn {
            name: name.to_owned(),
            descriptor,
            server: container::Server {
                address,
                username: username.to_owned(),
            },
            password: password.to_owned(),
            connect: self.server_connect.clone(),
        })
    }

    /// FR-1's last step: add the account the server accepted.
    ///
    /// Where a container is open the server and user name go to the registry and the password
    /// to the credential store, and nowhere else (NFR-23) — and **only now**, after the server
    /// has accepted them, so no password is stored for an account that was never created
    /// (D-88). An account whose password could not be stored is removed again, because the
    /// next launch could not reach it. The account starts read-only, like every other (D-110),
    /// and keeps the adapter that asked, whose session is already discovered.
    ///
    /// The mailbox's address the session stated is recorded for D-89's warning; a session that
    /// states none leaves it unknown, and the first sync that succeeds tries again.
    ///
    /// # Errors
    /// The label was taken meanwhile, or the account or its credential could not be stored.
    pub fn add_checked_password_account(
        &mut self,
        checked: signin::Checked,
    ) -> Result<AccountId, String> {
        let signin::Checked {
            sign_in,
            adapter,
            address,
        } = checked;
        let name = sign_in.name.as_str();
        let id = self.add_account_of_kind(name, adapter, sign_in.descriptor.kind.as_str())?;
        if let Some(container) = self.container.as_mut() {
            let stored = container.set_server(id, &sign_in.server).and_then(|()| {
                self.credentials
                    .write(
                        id,
                        sift_credentials::store::Item::Password,
                        &sign_in.password,
                    )
                    .map_err(|e| e.to_string())
            });
            if let Err(why) = stored {
                let _ = self.forget_account(name);
                return Err(why);
            }
        }
        self.account(name)?.server = Some(sign_in.server.clone());
        if address.is_some() {
            self.record_address(name, id, address);
        }
        Ok(id)
    }

    /// Build server accounts' adapters with `connect` rather than the register's constructor.
    ///
    /// **For a test**, which cannot reach a server and puts a replay or a fake behind the
    /// sign-in instead. Nothing a shell calls reaches this.
    #[doc(hidden)]
    pub fn connect_servers_with(&mut self, connect: signin::ServerConnect) {
        self.server_connect = connect;
    }

    /// FR-2 for a password account — a new password, for one whose password was refused or
    /// changed on the server.
    ///
    /// It replaces the stored one, ends *needs authentication*, and reaches the adapter: now
    /// where it is held, or when the job it is lent to gives it back. Nothing is sent here;
    /// the next sync is what learns whether the server accepts it.
    ///
    /// # Errors
    /// There is no such account, it is not added by password, the password is empty, or the
    /// credential store refused.
    pub fn set_password(&mut self, name: &str, password: &str) -> Result<(), String> {
        Self::set_password_held(self, name, password)
    }

    /// A password account's password was refused by its server: FR-2's *needs
    /// authentication*, latched.
    ///
    /// **Only for a password account, and only on the adapter's own classification of an
    /// explicit refusal** — a transport failure or an answer that does not parse never reaches
    /// here (D-88). A token account is not latched by this: a refused token is the one the
    /// next refresh replaces, and its own refusal latches in [`Self::reconnect`].
    ///
    /// A password entered while the refused request was out is not overruled by it: the
    /// refusal was of the one it replaces.
    fn password_refused(&mut self, id: AccountId) {
        if let Some(account) = self.by_id(id)
            && takes_password(&account.kind)
            && account.fresh_password.is_none()
        {
            account.needs_authentication = true;
        }
    }

    /// Hold the address with the account, and persist it where there is a registry.
    ///
    /// A refused registry write is not a refused account: the next run reads the address as
    /// unknown, which is the conservative answer.
    fn record_address(&mut self, name: &str, id: AccountId, address: Option<String>) {
        if let Some(container) = self.container.as_mut() {
            let _ = container.set_address(id, address.as_deref());
        }
        if let Some(account) = self.accounts.get_mut(name) {
            account.address = address;
        }
    }

    /// D-89 — the other accounts that appear to be the same mailbox as this one.
    ///
    /// **"Appear to be"**: an address match is corroboration, not proof (D-44), so this raises
    /// a warning and never a refusal. Compared case-insensitively, because the domain is and a
    /// provider that reports the local part in another case still means the same mailbox. An
    /// account whose address is unknown matches nothing here: a warning on no evidence is one
    /// a person learns to dismiss.
    ///
    /// **Across provider kinds, deliberately** — unlike `App::revocation_for`, which looks
    /// only within one kind. An address names one mailbox whichever protocol reaches it, so a
    /// mailbox added once through one kind and again through another is the duplicate D-89
    /// warns about. Revocation is narrower because what it protects is a *grant*, and a grant
    /// belongs to one provider's client: another kind's account holds a different one.
    #[must_use]
    pub fn same_mailbox(&self, name: &str) -> Vec<String> {
        let Some(mine) = self.accounts.get(name).and_then(|a| a.address.as_deref()) else {
            return Vec::new();
        };
        self.accounts
            .iter()
            .filter(|(other, a)| {
                other.as_str() != name
                    && a.address
                        .as_deref()
                        .is_some_and(|theirs| theirs.eq_ignore_ascii_case(mine))
            })
            .map(|(other, _)| other.clone())
            .collect()
    }

    /// Configure the OAuth clients from the shell's statement of them: one `kind=client` per
    /// line.
    ///
    /// A line naming a kind this build does not have is ignored rather than refused — a
    /// bundle configured by a newer build is still a bundle that can sign in to the kinds this
    /// one knows. An empty client is the same as none.
    pub fn configure_oauth_clients(&mut self, stated: &str) {
        self.oauth_clients = stated
            .lines()
            .filter_map(|line| {
                let (kind, client) = line.split_once('=')?;
                let (kind, client) = (kind.trim(), client.trim());
                (authorize::kind(kind).is_some() && !client.is_empty())
                    .then(|| (kind.to_owned(), client.to_owned()))
            })
            .collect();
    }

    /// The client configured for a kind, if there is one.
    #[must_use]
    pub fn oauth_client(&self, kind: &str) -> Option<&str> {
        self.oauth_clients.get(kind).map(String::as_str)
    }

    /// D-71 — whether this client's callback scheme is one the shell's bundle claims.
    #[must_use]
    pub fn scheme_is_registered(&self, client_id: &str) -> bool {
        let required = sift_foundation::identifiers::callback_scheme_for(client_id);
        !client_id.is_empty()
            && self
                .registered_schemes
                .iter()
                .any(|claimed| claimed.trim() == required)
    }

    /// The same, saying what a later run should reconnect it as.
    ///
    /// The distinction is not cosmetic: a restored account with no adapter can fetch nothing,
    /// and the two kinds are reconnected by different means — one through the credential store
    /// and the network, one through the recorded corpus and neither.
    ///
    /// # Errors
    /// The account could not be created.
    pub fn add_account_of_kind(
        &mut self,
        name: &str,
        adapter: Live,
        kind: &str,
    ) -> Result<AccountId, String> {
        self.add_account_of_kind_as(None, name, adapter, kind)
    }

    /// [`Self::add_account_of_kind`] under an identity drawn beforehand, or a new one.
    fn add_account_of_kind_as(
        &mut self,
        identity: Option<AccountId>,
        name: &str,
        adapter: Live,
        kind: &str,
    ) -> Result<AccountId, String> {
        // **The label is the handle, so two accounts cannot share one.** Every account-taking
        // call names an account by it, and the map is keyed on it — so a second account under
        // an existing label used to replace the first in memory while leaving its row in the
        // registry, dropping a sealed store handle and a queue rebuilt from a journal, with
        // nothing said and nothing to say it to. D-89 warns rather than refuses about the same
        // *mailbox* being added twice; this is about the name, which is a different thing.
        if self.accounts.contains_key(name) {
            return Err(format!("an account named `{name}` already exists"));
        }
        let capabilities = adapter.capabilities().clone();
        let id = self.create_account(name, capabilities, kind, identity)?;
        self.accounts
            .get_mut(name)
            .ok_or("the account vanished")?
            .adapter = Some(adapter);
        Ok(id)
    }

    /// The identity the next account will be given, drawn so a sign-in's token pair can be
    /// stored under it before the account's files exist.
    ///
    /// D-89: Sift's own, independent of address and provider — and **re-adding is a new
    /// account**, which is what makes FR-4's erasure provable by enumeration. Where a container
    /// is open that is the registry's 128 random bits, and the account is then registered
    /// *under this one* ([`Self::create_account`] is handed it) rather than under a second draw.
    ///
    /// This used to return the scratch mode's sequential identity whatever was open,
    /// while the registry drew its own. The pair went into the credential store under one and
    /// the account was recorded under the other; the session that signed in synced on the
    /// adapter it already held, and every later launch found no pair for the account.
    fn draw_identity(&self) -> AccountId {
        if self.container.is_some() {
            container::new_identity()
        } else {
            AccountId::from_u128(u128::from(self.next_ordinal) + 1)
        }
    }

    /// D-88's sign-in, finished: redeem the code the callback carries, store the pair, and
    /// add the account — **under one identity**.
    ///
    /// `kind` and `client_id` are the ones the flow was begun with: the code is redeemable only
    /// at the token endpoint of the provider that issued it, by the client it was issued to.
    ///
    /// The identity is drawn first, the pair is stored under it, and the account is created
    /// under it, so the pair a later launch reads is the pair this sign-in wrote. An
    /// account that cannot then be created leaves no pair behind: nothing would ever read it,
    /// and FR-4's erasure enumerates accounts that exist.
    ///
    /// # Errors
    /// The kind does not authorize, the label is taken, the token endpoint could not be
    /// reached or did not grant, the credential store refused, or the account could not be
    /// created.
    pub fn complete_authorization(
        &mut self,
        name: &str,
        kind: sift_registry::ProviderKind,
        client_id: &str,
        callback: &str,
        now_millis: u64,
    ) -> Result<AccountId, String> {
        Self::complete_authorization_held(self, name, kind, client_id, callback, now_millis)
    }

    fn root(&mut self) -> PathBuf {
        if let Some(root) = &self.root {
            return root.clone();
        }
        self.open_scratch("sift-harness")
            .expect("scratch root")
            .to_path_buf()
    }

    /// Root this `App` in a temporary directory of its own, which it removes when dropped.
    ///
    /// The scratch mode the harness and the tests run in: no container, no registry, and
    /// nothing that outlives the `App` — **including the directory itself**, which is #137.
    /// A root already set is kept, and nothing new is made.
    ///
    /// # Errors
    /// The directory could not be created.
    pub fn open_scratch(&mut self, prefix: &str) -> Result<&std::path::Path, String> {
        if self.root.is_none() {
            let scratch = Scratch::create(prefix).map_err(|e| e.to_string())?;
            self.root = Some(scratch.0.clone());
            self.scratch = Some(scratch);
        }
        Ok(self
            .root
            .as_deref()
            .unwrap_or_else(|| unreachable!("set above")))
    }

    /// Add an account. Its capability set is chosen by name so that a test can exercise the
    /// planner against a shape rather than against a provider.
    pub fn add_account(&mut self, name: &str, shape: &str) -> Result<(), String> {
        let capabilities = shape_named(shape)?;
        self.create_account(name, capabilities, shape, None)?;
        Ok(())
    }

    fn create_account(
        &mut self,
        name: &str,
        capabilities: Capabilities,
        shape: &str,
        identity: Option<AccountId>,
    ) -> Result<AccountId, String> {
        if self.accounts.contains_key(name) {
            return Err(format!("account `{name}` already exists"));
        }
        // D-89: the identity is Sift's own, assigned when the account is added, and
        // independent of address and provider. Re-adding is a new account.
        //
        // Where a container is open the registry assigns it — 128 random bits, with an ordinal
        // that is monotonic and never reclaimed — and the files are **sealed**. Without one,
        // this is the scratch mode the harness runs in: a sequential identity in a temporary
        // directory that nothing outlives.
        let (id, ordinal, root, store) = match self.container.as_mut() {
            Some(container) => {
                let registered = match identity {
                    Some(id) => container.register_as(id, shape, name)?,
                    None => container.register(shape, name)?,
                };
                let root = container.root().to_path_buf();
                let owner = container::account_secret(&self.credentials, registered.id)?;
                let paths = AccountPaths::under(&root, registered.id);
                let store = Account::open_sealed(&paths, registered.id, &owner)
                    .map_err(|e| e.to_string())?;
                (registered.id, registered.ordinal, root, store)
            }
            None => {
                let id = identity
                    .unwrap_or_else(|| AccountId::from_u128(u128::from(self.next_ordinal) + 1));
                let ordinal = AccountOrdinal::new(self.next_ordinal);
                let root = self.root();
                let paths = AccountPaths::under(&root, id);
                let store = Account::open(&paths, id).map_err(|e| e.to_string())?;
                (id, ordinal, root, store)
            }
        };
        self.next_ordinal = self.next_ordinal.max(ordinal.get().saturating_add(1));
        let _ = root;

        // A real account row and a real inbox, so that ingest writes through the same schema
        // a shell would read. A harness that kept its messages in a map would be a mock, and
        // would prove nothing about the store.
        store
            .store
            .execute(
                "INSERT INTO account (id, ordinal, display_name, capabilities)
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![
                    id.as_u128().to_be_bytes().to_vec(),
                    i64::from(ordinal.get()),
                    name,
                    capabilities.encode().into_bytes()
                ],
            )
            .map_err(|e| e.to_string())?;
        // A shape account has no provider to enumerate folders, so it is given the one it
        // needs. **An account with an adapter is not**: D-83 assigns local identity on first
        // discovery, and pre-seeding a folder here would give the enumeration a row it did
        // not create and a remote identifier it did not choose.
        //
        // The test is whether this is a *shape*, not whether it is the literal `"provider"`.
        // It was the latter, and the recorded corpus getting a kind of its own immediately
        // put a phantom inbox in front of an adapter that enumerates four folders — which the
        // harness's own session test caught. A second provider's kind would have done the same.
        if shape_named(shape).is_ok() {
            store
                .store
                .execute(
                    "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                     VALUES (1, 'INBOX', 'Inbox', 'Inbox', 1)",
                    [],
                )
                .map_err(|e| e.to_string())?;
        }

        self.accounts.insert(
            name.to_owned(),
            OpenAccount {
                id,
                kind: shape.to_owned(),
                capabilities,
                store,
                queue: Queue::new(),
                ids: LocalIdGenerator::new(ordinal),
                adapter: None,
                lent: false,
                needs_authentication: false,
                unreachable: false,
                credentials_unavailable: false,
                server_unreachable: None,
                transport_failures: 0,
                access_refused: None,
                last_synced: None,
                // Read-only until somebody says otherwise. The safe state is the default,
                // and it is the default at construction rather than at a call site that
                // could be forgotten.
                writes_enabled: false,
                address: None,
                server: None,
                fresh_password: None,
                subjects: BTreeMap::new(),
            },
        );

        // FR-23: the per-folder rule is *inherited from the installation default at account
        // creation* — recorded now, so that changing the default later changes what new
        // accounts start with and leaves this one as it was added. Without a container there
        // is nowhere to record it, and the account reads the default live instead.
        //
        // A refused write is not a refused account: an account with no recorded rule reads the
        // default, which at this moment is the same rule.
        let inherited = self.default_notification_rule().as_text();
        if let Some(container) = self.container.as_mut() {
            let _ = container.set_account_setting(id, settings::FOLDER_RULES, &inherited);
        }
        Ok(id)
    }

    pub fn account(&mut self, name: &str) -> Result<&mut OpenAccount, String> {
        self.accounts
            .get_mut(name)
            .ok_or_else(|| format!("no account `{name}`"))
    }

    #[must_use]
    pub fn account_names(&self) -> Vec<&str> {
        self.accounts.keys().map(String::as_str).collect()
    }

    pub fn accounts(&self) -> impl Iterator<Item = (&String, &OpenAccount)> {
        self.accounts.iter()
    }

    /// The account whose **store** holds a message, by local identity.
    ///
    /// Distinct from [`Self::owner_of`], which answers from the harness's own map of what it
    /// ingested by hand. A synced message was never in that map, and asking the store is the
    /// only way to find it — which is also the only way a real shell could.
    #[must_use]
    pub fn owner_of_stored(&self, message: LocalId) -> Option<String> {
        self.accounts.iter().find_map(|(name, account)| {
            account
                .store
                .store
                .query_row(
                    "SELECT 1 FROM message WHERE id = ?1",
                    rusqlite::params![message.to_bytes().to_vec()],
                    |_| Ok(()),
                )
                .ok()
                .map(|()| name.clone())
        })
    }

    /// One message's list row, by identity alone — FR-23's activation, which may arrive on a
    /// process that has no window and therefore no list to find the row in.
    ///
    /// # Errors
    /// The owning store could not be read. A message no account holds, or one the overlay
    /// hides, is `Ok(None)`.
    pub fn message_row(&self, message: LocalId) -> Result<Option<rows::MessageRow>, String> {
        let Some(owner) = self.owner_of_stored(message) else {
            return Ok(None);
        };
        let Some(account) = self.accounts.get(&owner) else {
            return Ok(None);
        };
        rows::message_row(account, message)
    }

    /// The messages of the thread `message` belongs to, oldest first — D-54's native rows
    /// (#199), by identity alone like [`App::message_row`].
    ///
    /// # Errors
    /// The owning store could not be read. A message no account holds lists nothing.
    pub fn thread_rows(
        &self,
        message: LocalId,
        limit: u32,
    ) -> Result<Vec<rows::MessageRow>, String> {
        let Some(account) = self
            .owner_of_stored(message)
            .and_then(|owner| self.accounts.get(&owner))
        else {
            return Ok(Vec::new());
        };
        rows::thread_rows(account, message, limit)
    }

    /// Whether the selection is one message that stands for a conversation — what scopes
    /// `read.expand-thread` and `read.collapse-thread`.
    ///
    /// **Exactly one.** Expanding is something done to the row the caret is on; a selection of
    /// several has no one place for a thread's members to appear. A store that cannot be read
    /// answers no, which hides the two gestures rather than offering one that would fail.
    #[must_use]
    pub fn selection_is_thread(&self) -> bool {
        let [message] = self.selection[..] else {
            return false;
        };
        self.owner_of_stored(message)
            .and_then(|owner| self.accounts.get(&owner))
            .is_some_and(|account| rows::is_thread(account, message).unwrap_or(false))
    }

    /// The account a message belongs to, by local identity.
    #[must_use]
    pub fn owner_of(&self, message: LocalId) -> Option<&String> {
        self.accounts
            .iter()
            .find(|(_, a)| a.subjects.contains_key(&message))
            .map(|(n, _)| n)
    }

    pub fn next_intent_id(&mut self) -> u128 {
        self.next_intent += 1;
        self.next_intent
    }

    /// Put one intent on `owner`'s queue and in its journal, under `undo_group` — FR-13.
    ///
    /// Queue then journal, D-74's order for the store: the journal row is what survives a
    /// restart, so an intent the journal refused is reported rather than left to vanish. The
    /// write-permission gate is not consulted here and must not be: it holds at the flush
    /// ([`App::may_issue`]), so an intent queued while writes are off waits rather than being
    /// lost.
    ///
    /// # Errors
    /// No such account, or the journal refused the row.
    pub fn enqueue_intent(
        &mut self,
        owner: &str,
        message: LocalId,
        intent: &sift_mutations::intent::Intent,
        undo_group: u128,
        now: u64,
    ) -> Result<(), String> {
        let intent_id = self.next_intent_id();
        let account = self.account(owner)?;
        let sequence = account
            .queue
            .enqueue(intent_id, message, intent.clone(), now);
        account
            .store
            .journal
            .execute(
                "INSERT INTO intent (id, undo_group, message_id, operation, parameter,
                                     intent_version, state, created_millis,
                                     per_message_seq, expires_millis)
                 VALUES (?1, ?2, ?3, ?4, ?8, 1, 'Pending', ?5, ?6, ?7)",
                rusqlite::params![
                    intent_id.to_be_bytes().to_vec(),
                    undo_group.to_be_bytes().to_vec(),
                    message.to_bytes().to_vec(),
                    intent.name(),
                    i64::try_from(now).unwrap_or(i64::MAX),
                    i64::try_from(sequence).unwrap_or(i64::MAX),
                    i64::try_from(now.saturating_add(
                        sift_foundation::limits::L17_INTENT_EXPIRY.as_millis() as u64
                    ))
                    .unwrap_or(i64::MAX),
                    // The destination or the tag. Without it a restart rebuilds a move with
                    // nowhere to go, which NFR-48 can only quarantine.
                    intent.parameter(),
                ],
            )
            .map_err(|e| format!("the journal refused `{}`: {e}", intent.name()))?;
        Ok(())
    }

    /// D-99: affordances over a selection spanning accounts resolve to the **intersection**
    /// of those accounts' capabilities, not the union.
    ///
    /// The recorded cost is that the intersection silently shrinks available actions as a
    /// selection widens, with nothing saying why.
    #[must_use]
    pub fn selection_capabilities(&self) -> Option<Capabilities> {
        let mut owners: Vec<&OpenAccount> = Vec::new();
        for m in &self.selection {
            // The store rather than the harness's own map of what it ingested by hand: a
            // synced message was never in that map, and a selection over one would resolve
            // to no capabilities at all — every mutation absent, for a reason nothing said.
            let owner = self.accounts.values().find(|a| {
                a.subjects.contains_key(m)
                    || a.store
                        .store
                        .query_row(
                            "SELECT 1 FROM message WHERE id = ?1",
                            rusqlite::params![m.to_bytes().to_vec()],
                            |_| Ok(()),
                        )
                        .is_ok()
            })?;
            if !owners.iter().any(|o| o.id == owner.id) {
                owners.push(owner);
            }
        }
        let mut it = owners.into_iter();
        let first = it.next()?;
        let mut caps = first.capabilities.clone();
        for other in it {
            caps = intersect(&caps, &other.capabilities);
        }
        Some(caps)
    }
}

/// The capability intersection D-99 requires.
///
/// Every row narrows to the weaker of the two, because an affordance the union would offer
/// is one that fails on half the selection.
fn intersect(a: &Capabilities, b: &Capabilities) -> Capabilities {
    Capabilities {
        location_cardinality: if a.location_cardinality == b.location_cardinality {
            a.location_cardinality
        } else {
            LocationCardinality::ExactlyOne
        },
        tag_support: match (a.tag_support, b.tag_support) {
            (TagSupport::ReadWrite, TagSupport::ReadWrite) => TagSupport::ReadWrite,
            (TagSupport::None, _) | (_, TagSupport::None) => TagSupport::None,
            _ => TagSupport::ReadOnly,
        },
        archive: a.archive,
        trash: a.trash,
        permanent_delete: a.permanent_delete && b.permanent_delete,
        thread_operations: if a.thread_operations == b.thread_operations {
            a.thread_operations
        } else {
            ThreadOperations::ClientFanOut
        },
        junk_reporting: match (a.junk_reporting, b.junk_reporting) {
            (JunkReporting::NativeReport, JunkReporting::NativeReport) => {
                JunkReporting::NativeReport
            }
            (JunkReporting::None, _) | (_, JunkReporting::None) => JunkReporting::None,
            _ => JunkReporting::FolderMoveOnly,
        },
        delta: a.delta,
        push: a.push,
        id_stability: a.id_stability,
        server_search: a.server_search.intersection(b.server_search),
        // The smaller batch, because the larger would be refused by half the selection.
        max_batch_size: match (a.max_batch_size, b.max_batch_size) {
            (Magnitude::Known { value: x, source }, Magnitude::Known { value: y, .. }) => {
                Magnitude::Known {
                    value: x.min(y),
                    source,
                }
            }
            _ => Magnitude::Unknown,
        },
        request_budget: Magnitude::Unknown,
        snippet_source: a.snippet_source,
        authentication_verdict: a.authentication_verdict,
        unrecognised: Vec::new(),
    }
}

/// Whether an account of this recorded kind signs in with a password — FR-1's server-address
/// kinds. Asked of the register, never answered from the kind's text.
#[must_use]
pub fn takes_password(kind: &str) -> bool {
    sift_registry::by_persisted(kind)
        .is_some_and(|d| d.authentication == sift_registry::Authentication::Password)
}

impl OpenAccount {
    /// Refuse a conversation with the provider while this account's password stands refused.
    ///
    /// A refused password is refused again on every try, and a server that counts failed
    /// sign-ins locks the account out for them. So nothing is sent — no sync, no flush, no
    /// message opened, no attachment listed or saved — until a new one is entered
    /// ([`App::set_password`]). Every path that reaches the adapter, lent or held, asks this
    /// first.
    ///
    /// # Errors
    /// The account signs in with a password and that password was refused.
    pub fn may_send(&self, name: &str) -> Result<(), String> {
        if self.needs_authentication && takes_password(&self.kind) {
            return Err(format!(
                "`{name}`'s password was refused, so nothing is sent until a new one is entered"
            ));
        }
        Ok(())
    }
}

/// Capability shapes, named by what they *are* rather than by who has them.
///
/// D-12: everything above the adapter layer plans against capabilities, never provider
/// names — so the harness names shapes too. `cargo xtask invariants` would fail this file
/// otherwise, which is the rule doing its job.
fn shape_named(shape: &str) -> Result<Capabilities, String> {
    let base = Capabilities {
        location_cardinality: LocationCardinality::OneOrMore,
        tag_support: TagSupport::ReadWrite,
        archive: ArchiveSemantics::RemoveFromInbox,
        trash: TrashSemantics::MoveToTrash,
        permanent_delete: true,
        thread_operations: ThreadOperations::Native,
        junk_reporting: JunkReporting::NativeReport,
        delta: DeltaMechanism::ChangesQuery,
        push: PushMechanism::EventStream,
        id_stability: IdStability::StableGlobally,
        server_search: ServerSearch::ALL,
        max_batch_size: Magnitude::Unknown,
        request_budget: Magnitude::Unknown,
        snippet_source: SnippetSource::ProviderSupplied,
        authentication_verdict: AuthenticationVerdict::PerMessage,
        unrecognised: Vec::new(),
    };
    Ok(match shape {
        // Everything declared, everything native.
        "rich" => base,
        // One location, no tags, no junk reporting, no efficient delta — the pessimistic end
        // of what a probed account can turn out to be.
        "minimal" => Capabilities {
            location_cardinality: LocationCardinality::ExactlyOne,
            tag_support: TagSupport::None,
            archive: ArchiveSemantics::MoveToSpecialUse,
            trash: TrashSemantics::FlagAndExpunge,
            thread_operations: ThreadOperations::ClientFanOut,
            junk_reporting: JunkReporting::None,
            delta: DeltaMechanism::FullScan,
            push: PushMechanism::PollOnly,
            id_stability: IdStability::StablePerFolder,
            snippet_source: SnippetSource::ClientDerived,
            authentication_verdict: AuthenticationVerdict::None,
            ..base
        },
        // Identifiers that do not survive a move, which forces D-44's corroborated join.
        "unstable-ids" => Capabilities {
            location_cardinality: LocationCardinality::ExactlyOne,
            id_stability: IdStability::UnstableOnMove,
            delta: DeltaMechanism::DeltaLink,
            push: PushMechanism::PollOnly,
            ..base
        },
        other => {
            return Err(format!(
                "unknown shape `{other}` — try rich, minimal, or unstable-ids"
            ));
        }
    })
}

/// Adding an account with a provider behind it, and walking it.
///
/// These sit here rather than in a shell because **both shells need the same ones**, and a
/// capability that exists for one shell and not the other is a defect in the boundary rather
/// than a feature of that shell.
impl App {
    /// D-65's fixture account: a real adapter over the recorded corpus rather than a socket.
    ///
    /// Not a convenience and not a mock. `docs/build/verification.md` puts the fixture harness
    /// in P0 **before the adapters it tests**, because it is what makes a provider's behaviour
    /// assertable "against servers nobody has" — and it is what lets a shell be driven, and
    /// looked at, with no account and no network at all.
    ///
    /// # Errors
    /// The account could not be created.
    pub fn add_replayed_account(&mut self, name: &str) -> Result<AccountId, String> {
        let descriptor = sift_registry::KINDS
            .first()
            .ok_or("this build has no provider adapters")?;
        self.add_account_of_kind(name, descriptor.replayed(), REPLAYED_KIND)
    }

    /// Give an account restored from the container a provider to reach again.
    ///
    /// # What each kind needs
    ///
    /// D-65's recorded corpus needs nothing: no credential, no network, and the same adapter
    /// this process would have built to add it.
    ///
    /// A real mailbox needs its access token, and the stored one is very likely spent — the
    /// provider's are good for an hour and a resident application is restarted after longer
    /// than that far more often than not. So this refreshes rather than presenting what it
    /// holds and hoping: the cost is one round trip per account per launch, and the failure it
    /// avoids is a whole sync rejected with nothing retrying it. D-88's rules all apply, and
    /// the ones that matter here are that the write precedes the use and the previous pair is
    /// retained, so a refresh interrupted between receiving a pair and using it does not
    /// strand the account.
    ///
    /// # Errors
    /// There is no such account, the build has no adapter for it, no client identifier is
    /// configured, or the credential store or the provider refused.
    pub fn reconnect(&mut self, name: &str) -> Result<(), String> {
        self.reconnect_classified(name).map_err(String::from)
    }

    /// [`Self::reconnect`], saying *why* where it could not.
    ///
    /// The reason is what the sync that asked writes to NFR-55's log, and what D-49's
    /// condition is set from here, in one place, so no way of failing to reach an account can
    /// leave it reading healthy:
    ///
    /// - no stored token pair or password: *needs authentication* — a person signing in again
    ///   is the only thing that ends it;
    /// - the credential store refused: *storage unavailable*, until a read succeeds;
    /// - no client, no adapter, or no server for it in this build: *degraded*, until a
    ///   reconnect succeeds.
    ///
    /// A refresh the provider refused latches as it always has — only a well-formed denial
    /// (D-88) — and anything transient changes no condition.
    fn reconnect_classified(&mut self, name: &str) -> Result<(), Unreached> {
        // Rebuilt, not kept: this is the call that asks for a fresh adapter. A lent one is left
        // with its job, and the reconnect answers busy.
        if let Ok(account) = self.account(name)
            && !account.lent
        {
            account.adapter = None;
        }
        Self::reconnect_held(self, name).map_err(|why| Unreached {
            skip: diagnostics::Skip::NotAProvider,
            why: why.to_owned(),
        })?
    }

    /// Discover folders and walk the delta, in that order.
    ///
    /// Folders first, because a delta needs somewhere to put what it finds and D-83 assigns
    /// local identity on discovery rather than on first use.
    ///
    /// # Errors
    /// The account has no provider behind it, or the walk failed. The adapter is returned to
    /// the account either way — a failed sync must not leave an account unreachable.
    pub fn sync(&mut self, name: &str, pages: usize) -> Result<SyncReport, String> {
        Self::sync_held(self, name, pages)
    }

    /// [`App::sync`] through a [`Locked`], holding it only across store work — D-122.
    ///
    /// The adapter is lent to this call for the walk and the application is let go of for
    /// every round trip, so a gesture on the shell's loop waits for a store write rather than
    /// for a provider.
    ///
    /// **A password account's address is read here** (D-89), after a walk that succeeded and
    /// while it is still unknown, and recorded as [`App::add_provider_account`] records one.
    ///
    /// # Errors
    /// As [`App::sync`]; and the account was removed mid-walk, or is already talking to its
    /// provider, or the application could not be reached.
    pub fn sync_held<L: Locked + ?Sized>(
        lock: &mut L,
        name: &str,
        pages: usize,
    ) -> Result<SyncReport, String> {
        // D-95's pause, honoured where the work is rather than only where the badge is. It was
        // a flag that produced a condition and nothing else read it, so "Pause Syncing"
        // painted the annunciator and the next gesture that reached this function synced
        // anyway.
        // An account the last run left behind has no adapter yet. Its reconnect reads the
        // credential store and may refresh a token, so it is made between two held steps with
        // the application let go of (#271), and then the loan is asked for again — once.
        let mut reconnected = false;
        let (id, adapter, address_unknown) = loop {
            let begun = lock
                .with(|app| -> Result<Option<Option<SyncLoan>>, String> {
                    if app.is_paused(name) {
                        app.diagnose_not_begun(name, diagnostics::Skip::Paused);
                        return Ok(None);
                    }
                    if !reconnected && app.needs_reconnect(name) {
                        return Ok(Some(None));
                    }
                    // A sync that cannot begin says why, in the log and — where it will not
                    // pass on its own — in the account's condition. Before, a restored
                    // account whose reconnect failed here returned an error the wheel's
                    // fire discarded, and the account read healthy while nothing ever
                    // synced it.
                    let (id, adapter) = app.lend(name).map_err(|unreached| {
                        app.diagnose_not_begun(name, unreached.skip);
                        unreached.why
                    })?;
                    // D-89 for a password account: its add made no request, so its first
                    // successful sync is its sign-in, and the address is read there.
                    let unknown = app
                        .by_id(id)
                        .is_some_and(|a| a.address.is_none() && takes_password(&a.kind));
                    Ok(Some(Some((id, adapter, unknown))))
                })
                .ok_or(UNREACHABLE)??;
            match begun {
                None => return Ok(SyncReport::default()),
                Some(Some(lent)) => break lent,
                Some(None) => {
                    reconnected = true;
                    if let Err(unreached) = Self::reconnect_held(lock, name)? {
                        lock.with(|app| app.diagnose_not_begun(name, unreached.skip));
                        return Err(unreached.why);
                    }
                }
            }
        };

        let started = std::time::Instant::now();
        let mut hold = AccountHold {
            lock,
            id,
            adapter: adapter.as_ref(),
        };
        let walk = |hold: &mut AccountHold<'_, '_, L>| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                sift_sync::run::discover_folders_held(adapter.as_ref(), hold).and_then(|folders| {
                    sift_sync::run::sync_account_held(adapter.as_ref(), hold, pages).map(|page| {
                        SyncReport {
                            discovered: folders.discovered.len(),
                            inserted: page.inserted,
                            updated: page.updated,
                            removed: page.removed,
                            delivered: page.delivered,
                            newest: page.newest.map(|a| a.id),
                            arrivals: page.arrivals,
                        }
                    })
                })
            }))
        };
        let mut outcome = walk(&mut hold);

        // #240 — the access token expired while the application ran. A token account's
        // refused credential is the one a refresh replaces, so D-88's refresh runs here, off
        // the hold but for its store work, and the walk is tried again **once**: a second
        // refusal after a fresh credential is not about the credential. Only the refresh can
        // conclude the grant is gone, and it latches FR-2's *needs authentication* itself.
        let mut refreshed = false;
        let mut not_renewed = None;
        if matches!(
            &outcome,
            Ok(Err(sift_sync::run::RunError::Provider {
                failure: sift_provider::adapter::Failure::CredentialRefused,
                ..
            }))
        ) {
            match Self::refresh_held(hold.lock, id) {
                Ok(Some(access)) => {
                    adapter.present_credential(&access);
                    refreshed = true;
                    outcome = walk(&mut hold);
                }
                Ok(None) => {}
                Err(why) => not_renewed = Some(why),
            }
        }

        // The adapter goes back before the result is examined — and before a panic travels
        // on, which is why the walk is caught at all. An account whose sync failed is an
        // account in a condition, not one that can never be reached again, and one left lent
        // to a job that has ended would be refused as busy for the life of the process.
        //
        // A refused password is latched in the same step, before the adapter is back, so a new
        // password entered while this walk was out is what decides — see `password_refused`.
        let refused = matches!(
            &outcome,
            Ok(Err(sift_sync::run::RunError::Provider {
                failure: sift_provider::adapter::Failure::CredentialRefused,
                ..
            }))
        );
        // NFR-55: the outcome by class, in the same hold. A panic is recorded before it
        // travels on, because a sync that panicked is the one a person most needs a trace of.
        let ended = match &outcome {
            Ok(result) => diagnostics::sync_ended(result),
            Err(_) => Some(diagnostics::Ended::Local(diagnostics::Local::Panicked)),
        };
        let elapsed = started.elapsed();
        // Read off the lock, and only after a walk that succeeded: discovery has just answered,
        // so the adapter states it from what it already holds rather than asking again, and a
        // walk that failed would make this a second request to a server that just refused or
        // could not be reached. A failed read leaves it unknown, and the next sync asks again.
        let address = (address_unknown && matches!(&outcome, Ok(Ok(_))))
            .then(|| adapter.mailbox_address().ok().flatten())
            .flatten();
        // D-73, while the adapter is still lent: the newest unread inbox bodies, where the
        // tier, the governor and the cache allow it. After a walk that succeeded only.
        if matches!(&outcome, Ok(Ok(_))) {
            let _ = prefetch::after_sync(hold.lock, id, adapter.as_ref());
        }
        let reached = match &outcome {
            Ok(Ok(_)) => Reached::Answered {
                synced: true,
                refused: None,
            },
            Ok(Err(sift_sync::run::RunError::Provider {
                reason, failure, ..
            })) => OutOfReach::of(*reason).map_or(
                Reached::Answered {
                    synced: false,
                    refused: AccessRefusal::of(*failure, *reason),
                },
                Reached::Not,
            ),
            // A store refusal or a panic says nothing about the server.
            Ok(Err(_)) | Err(_) => Reached::Unknown,
        };
        hold.lock.with(|app| {
            if refused {
                app.password_refused(id);
            }
            app.reached(id, reached);
            if let Some(address) = address
                && let Some(name) = app
                    .accounts
                    .iter()
                    .find_map(|(name, a)| (a.id == id).then(|| name.clone()))
            {
                app.record_address(&name, id, Some(address));
            }
            app.give_back(id, adapter);
            if let Some(ended) = ended {
                app.diagnose(&diagnostics::sync_event(id.as_u128(), ended, elapsed));
            }
            // D-88's fourth point: the new pair completed a request, so the one it superseded
            // can go — not before, because a crash in between would leave a rotating provider's
            // account holding a token the provider has already spent.
            if refreshed && matches!(&outcome, Ok(Ok(_))) && app.by_id(id).is_some() {
                let _ = app.broker.confirm(id);
            }
            // D-102, after the store step: the walk may have moved mail into Archive or Trash
            // or out of every folder, so the retired marks are recomputed and the body cache
            // is brought back under NFR-14's budget in one batch. Whatever the walk's outcome,
            // because a walk that failed part-way has still written what it wrote.
            app.tend_body_cache();
        });
        match outcome {
            Ok(outcome) => outcome.map_err(|e| match not_renewed {
                Some(why) => format!(
                    "the provider refused the access token, and it could not be renewed: {why}"
                ),
                None => e.to_string(),
            }),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    /// D-88's refresh for an account whose access token was refused mid-run (#240), holding
    /// the application only across its store work — D-122.
    ///
    /// Three steps, as a flush is: take the broker's single-flight slot and read the refresh
    /// token (held); present it to the token endpoint (not held); store what was granted and
    /// give the slot back (held). `None` where the account has nothing a refresh could renew:
    /// a password account, a kind this build cannot refresh, one already latched as needing a
    /// person — a denied grant is denied again on every try — or one removed meanwhile.
    ///
    /// # Errors
    /// The refresh could not be made, or the provider did not grant it. A well-formed denial
    /// has latched FR-2's *needs authentication* by the time this returns; nothing else does.
    fn refresh_held<L: Locked + ?Sized>(
        lock: &mut L,
        id: AccountId,
    ) -> Result<Option<String>, String> {
        let Some((refreshing, mut transport)) = lock
            .with(|app| app.begin_token_refresh(id))
            .ok_or(UNREACHABLE)??
        else {
            return Ok(None);
        };
        let answer = refreshing.exchange(&mut *transport);
        lock.with(|app| app.finish_token_refresh(id, refreshing, answer))
            .ok_or(UNREACHABLE)?
            .map(Some)
    }

    /// The first held step of [`Self::refresh_held`].
    #[allow(clippy::type_complexity)]
    fn begin_token_refresh(
        &mut self,
        id: AccountId,
    ) -> Result<
        Option<(
            sift_credentials::oauth::Refreshing,
            Box<dyn sift_provider::transport::Transport + Send>,
        )>,
        String,
    > {
        let Some(account) = self.by_id(id) else {
            return Ok(None);
        };
        if account.needs_authentication {
            return Ok(None);
        }
        let Some(descriptor) = sift_registry::by_persisted(&account.kind) else {
            return Ok(None);
        };
        if descriptor.authentication == sift_registry::Authentication::Password {
            return Ok(None);
        }
        // The account's own kind's client, never the first one registered — as `reconnect`.
        let client = self
            .oauth_client(descriptor.kind.as_str())
            .ok_or(
                "this build has no OAuth client configured for this account's provider, so \
                 its access token cannot be renewed",
            )?
            .to_owned();
        let registration = authorize::registration(descriptor.kind, &client)?;
        let refreshing = match self.broker.begin_refresh(&registration, id) {
            Ok(refreshing) => refreshing,
            Err(error) => {
                self.diagnose(&diagnostics::refresh_event(id.as_u128(), &error));
                return Err(error.to_string());
            }
        };
        match (self.token_transport)(refreshing.host()) {
            Ok(transport) => Ok(Some((refreshing, transport))),
            Err(why) => {
                // The slot goes back with nothing sent and nothing stored.
                let _ = self.broker.finish_refresh(
                    refreshing,
                    Err(sift_credentials::oauth::AuthError::Failed(
                        sift_credentials::refresh::FailureKind::Transport,
                    )),
                );
                Err(why)
            }
        }
    }

    /// The last held step of [`Self::refresh_held`]: store what was granted — or, for an
    /// account removed while the request was out, nothing — and latch a denial.
    fn finish_token_refresh(
        &mut self,
        id: AccountId,
        refreshing: sift_credentials::oauth::Refreshing,
        answer: Result<sift_provider::oauth::TokenAnswer, sift_credentials::oauth::AuthError>,
    ) -> Result<String, String> {
        use sift_credentials::oauth::AuthError;
        // FR-4 erased this account's credentials when it was removed. A pair granted after
        // that must not put them back, so the answer is discarded and the slot given back.
        if self.by_id(id).is_none() {
            let _ = self
                .broker
                .finish_refresh(refreshing, Err(AuthError::NoSuchFlow));
            return Err("the account was removed while its token was being renewed".to_owned());
        }
        match self.broker.finish_refresh(refreshing, answer) {
            Ok(pair) => {
                self.diagnose(&diagnostics::refresh_renewed_event(id.as_u128()));
                Ok(pair.access)
            }
            Err(error) => {
                self.diagnose(&diagnostics::refresh_event(id.as_u128(), &error));
                // **Only a well-formed denial latches**, as at `reconnect`: NFR-34's cascade is
                // what every other outcome being transient defends.
                if matches!(&error, AuthError::Failed(kind) if kind.is_non_transient())
                    && let Some(account) = self.by_id(id)
                {
                    account.needs_authentication = true;
                }
                Err(error.to_string())
            }
        }
    }

    /// The account by identity, which is how every held step after the first finds it.
    fn by_id(&mut self, id: AccountId) -> Option<&mut OpenAccount> {
        self.accounts.values_mut().find(|a| a.id == id)
    }

    /// Lend this account's adapter to the caller for one conversation with its provider —
    /// D-122.
    ///
    /// An account the last run left behind opens with no adapter: the store is sealed on disk
    /// and its queue is rebuilt from the journal, but nothing reaches the provider. It is
    /// reconnected by the job about to make the first network call rather than at
    /// `open_container` — a launch that waits on the network is the opposite of what a resident
    /// mail client should do — and **not here**: this is a held step, and the reconnect reads
    /// the credential store and may refresh a token, which [`App::reconnect_held`] does with
    /// the application let go of (#271). A caller reconnects first, then lends.
    ///
    /// # Errors
    /// There is no such account, it has no adapter, or **its adapter is already lent**. That
    /// last is refused rather than waited for or reconnected around: one conversation per
    /// account at a time.
    fn lend(&mut self, name: &str) -> Result<(AccountId, Live), Unreached> {
        use diagnostics::Skip;
        let gone = |why: String| Unreached {
            skip: Skip::NotAProvider,
            why,
        };
        if self.account(name).map_err(gone)?.lent {
            return Err(Unreached {
                skip: Skip::Busy,
                why: format!("`{name}` is already talking to its provider"),
            });
        }
        // Not once a minute with a password the server has already refused.
        self.account(name)
            .map_err(gone)?
            .may_send(name)
            .map_err(|why| Unreached {
                skip: Skip::PasswordRefused,
                why,
            })?;
        let account = self.account(name).map_err(gone)?;
        let adapter = account.adapter.take().ok_or_else(|| Unreached {
            skip: Skip::NotAProvider,
            why: "this account has no provider behind it".to_owned(),
        })?;
        account.lent = true;
        Ok((account.id, adapter))
    }

    /// Return a lent adapter. An account removed while it was out has nothing to return it to,
    /// and the adapter is dropped.
    /// D-49's *server unreachable*, from what one sync came to — L-37.
    ///
    /// **Counted only while the network path is up.** With no path every account fails at
    /// once, and that is offline's, which is the network's and not an account's: such a failure
    /// neither counts nor clears. Any answer from the server — a refusal is one — clears it.
    fn reached(&mut self, id: AccountId, reached: Reached) {
        let up = self.network_up();
        let Some(account) = self.by_id(id) else {
            return;
        };
        match reached {
            Reached::Answered { synced, refused } => {
                account.transport_failures = 0;
                account.server_unreachable = None;
                if synced {
                    account.last_synced = Some(std::time::SystemTime::now());
                    account.access_refused = None;
                }
                // D-49's *access refused*: a settled refusal of the whole account. Any other
                // failure leaves it as it was — a server error says nothing about whether the
                // refusal has been lifted, and only a sync that succeeds does.
                if refused.is_some() {
                    account.access_refused = refused;
                }
            }
            Reached::Not(why) if up => {
                account.transport_failures = account.transport_failures.saturating_add(1);
                if account.transport_failures >= sift_foundation::limits::L37_UNREACHABLE_AFTER {
                    account.server_unreachable = Some(why);
                }
            }
            Reached::Not(_) | Reached::Unknown => {}
        }
    }

    /// Whether the network path was last reported up — online, rather than offline, limited
    /// or behind a portal. Unreported is not up: nothing is concluded about a server from a
    /// path nobody has described.
    #[must_use]
    pub fn network_up(&self) -> bool {
        self.observed
            .as_ref()
            .is_some_and(|c| c.reachability == sift_net::condition::Reachability::Online)
    }

    /// Whether the network path was last reported as no path at all — what a shell draws as
    /// *offline*, beside every account at once.
    #[must_use]
    pub fn network_offline(&self) -> bool {
        self.observed
            .as_ref()
            .is_some_and(|c| c.reachability == sift_net::condition::Reachability::Offline)
    }

    fn give_back(&mut self, id: AccountId, adapter: Live) {
        if let Some(account) = self.by_id(id) {
            if let Some(password) = account.fresh_password.take() {
                adapter.present_credential(&password);
            }
            account.adapter = Some(adapter);
            account.lent = false;
            // An adapter may refine what it declares once it has spoken to its server — a
            // batch size the server publishes in its session, say — and the job that just
            // ended is where that happens.
            account.adopt_declared();
        }
    }

    /// Whether any account's adapter is out to a job — D-122. Nothing on the shell's loop
    /// waits for this to clear: a call there that needs a lent account is refused as busy.
    #[must_use]
    pub fn any_lent(&self) -> bool {
        self.accounts.values().any(|a| a.lent)
    }
}

/// The read-only posture: what it gates, and what it does not.
impl App {
    /// Whether this account's mutations may leave the process.
    ///
    /// **The gate is here and nowhere else.** Not inside `flush_once`, which is a pure
    /// application function that should stay ignorant of policy, and not inside an adapter,
    /// where refusing would be per-provider policy D-12 forbids. An intent that reaches the
    /// flush has passed this, and that is the invariant worth testing.
    #[must_use]
    pub fn may_issue(&self, name: &str) -> bool {
        self.accounts.get(name).is_some_and(|a| a.writes_enabled)
    }

    /// Authorize, or withdraw authorization for, writes to one account.
    ///
    /// Withdrawing takes effect immediately for anything not yet issued. Intents already on
    /// the wire are not recalled — they settle or move to *Reconciling* like any other,
    /// because a request that has left cannot be unsent and pretending otherwise would be
    /// the one lie a mutation queue must not tell.
    ///
    /// # Errors
    /// No such account.
    pub fn set_writes_enabled(&mut self, name: &str, enabled: bool) -> Result<(), String> {
        let account = self
            .accounts
            .get_mut(name)
            .ok_or_else(|| format!("no account named `{name}`"))?;
        account.writes_enabled = enabled;
        let id = account.id;
        // Durable, and in the registry rather than in the account's own store. An
        // authorisation that only lived in memory would be withdrawn by a restart, which
        // sounds safe until a user turns it on, closes the window, and finds their triage
        // silently held again with nothing saying why.
        if let Some(container) = self.container.as_mut() {
            container.set_writes_enabled(id, enabled)?;
        }
        Ok(())
    }

    /// What a setting currently holds — the recorded value, or D-101's default.
    ///
    /// # Errors
    /// The key is not one this build has.
    pub fn setting(&self, key: &str) -> Result<settings::Value, String> {
        let setting = settings::by_key(key)
            .ok_or_else(|| format!("`{key}` is not a setting this build has"))?;
        let recorded = self
            .container
            .as_ref()
            .and_then(|c| c.setting(key).ok().flatten());
        Ok(recorded
            .and_then(|text| setting.default.parse_like(&text))
            .unwrap_or_else(|| setting.default.clone()))
    }

    /// Record a setting.
    ///
    /// # Errors
    /// The key is unknown, the value is not one it can hold, it is security state, or there is
    /// no container to record it in — which is the scratch mode, and saying so is better than
    /// accepting a value that will not survive the process.
    pub fn set_setting(&mut self, key: &str, value: &str) -> Result<(), String> {
        let container = self
            .container
            .as_mut()
            .ok_or("this session has no container, so a setting would not survive it")?;
        container.set_setting(key, value)
    }

    /// What an account setting currently holds — the recorded value, or D-101's default.
    ///
    /// # Errors
    /// There is no such account, or the key is not one this build has.
    pub fn account_setting(&self, name: &str, key: &str) -> Result<settings::Value, String> {
        let setting = settings::by_key(key)
            .ok_or_else(|| format!("`{key}` is not a setting this build has"))?;
        let id = self
            .accounts
            .get(name)
            .ok_or_else(|| format!("no account named `{name}`"))?
            .id;
        let recorded = self
            .container
            .as_ref()
            .and_then(|c| c.account_setting(id, key).ok().flatten());
        Ok(recorded
            .and_then(|text| setting.default.parse_like(&text))
            .unwrap_or_else(|| setting.default.clone()))
    }

    /// Record an account setting.
    ///
    /// # Errors
    /// There is no such account, the key is unknown or is not account-scoped, the value is not
    /// one it can hold, it is security state, or there is no container to record it in.
    pub fn set_account_setting(
        &mut self,
        name: &str,
        key: &str,
        value: &str,
    ) -> Result<(), String> {
        let id = self
            .accounts
            .get(name)
            .ok_or_else(|| format!("no account named `{name}`"))?
            .id;
        // FR-23's rule is text with a grammar, and a rule that cannot be read is refused here
        // rather than stored and quietly read back as the default.
        if key == settings::FOLDER_RULES {
            settings::FolderRule::parse(value)?;
        }
        let container = self
            .container
            .as_mut()
            .ok_or("this session has no container, so a setting would not survive it")?;
        container.set_account_setting(id, key, value)
    }

    /// FR-4 — erase an account: its files, its registry row, and every credential item.
    ///
    /// Provable by enumeration, which is what the registry is for: what it does not list does
    /// not exist. The ordinal is not freed, because D-78 never reuses local identity.
    ///
    /// # Teardown comes first, and in this order
    ///
    /// 1. **The grant is read out**, where it may be revoked afterwards — see
    ///    [`Revocation`]. Only while the credential store still holds it: after step 3 there
    ///    is nothing to read.
    /// 2. **The account is closed.** The files cannot be removed from underneath an open
    ///    connection on every platform, and a half-removed account is the state this is
    ///    preventing. Its queue goes with it: what had not been flushed is *discarded*, and
    ///    the count comes back so the caller can say so — D-32 notes a queued mutation is the
    ///    one thing a resync cannot restore, which is why the confirmation states it first.
    /// 3. **The container erases it** — credentials, both files and their siblings, and the
    ///    registry and setting rows in one transaction.
    /// 4. **The wheel is re-armed without it**, so no deadline names an identity that no
    ///    longer exists. A fire already taken off the wheel resolves by identity and skips it.
    /// 5. **Nothing in front of the user still names it** — the selection, the open message
    ///    and FR-8's show-once allowance are dropped where they belonged to it.
    ///
    /// Work already running for this account is not something this has to wait for. A sync
    /// or flush holds the application only across its store work (D-122), so this can run
    /// while one is inside a round trip: its next held step finds no account with that
    /// identity, writes nothing, and drops the adapter it was lent.
    ///
    /// # Errors
    /// There is no such account, or the registry refused.
    pub fn forget_account(&mut self, name: &str) -> Result<Forgotten, String> {
        Self::forget_account_held(self, name)
    }

    /// Whether removing this account should also revoke its grant at the provider, and as
    /// what — FR-4's best effort, decided **before** the credential store is emptied.
    ///
    /// `None` wherever revoking is either impossible or unsafe:
    ///
    /// - the account has no provider behind it, or its provider declares no revocation
    ///   endpoint, or this build has no client for it — nothing to send, or nothing to send
    ///   it as;
    /// - there is no container, which is the scratch mode, where nothing was ever stored;
    /// - **another open account of the same kind may be the same mailbox.** A grant belongs
    ///   to a client and a person, not to a Sift account, and a provider that revokes a token
    ///   revokes the grant it came from — so revoking here would sign out the *other* account
    ///   whenever the two are one mailbox, which is precisely the replace-after-re-
    ///   authentication case. Each sign-in reads the mailbox's address (D-89), so a second
    ///   mailbox of one provider is told apart from the same one; where either address is
    ///   unknown, the rule is the conservative one: a grant left standing is revocable from
    ///   the provider's own console, and an account signed out behind the user's back is not
    ///   recoverable at all.
    fn revocation_plan(
        &self,
        id: AccountId,
        kind: &str,
    ) -> Option<(sift_registry::ProviderKind, String)> {
        self.container.as_ref()?;
        let descriptor = sift_registry::by_persisted(kind)?;
        let mine = self
            .accounts
            .values()
            .find(|a| a.id == id)
            .and_then(|a| a.address.as_deref());
        // Compared as resolved kinds rather than as the recorded strings, because a row written
        // before kinds were recorded names the same provider by a different string.
        if self.accounts.values().any(|other| {
            other.id != id
                && sift_registry::by_persisted(&other.kind).map(|d| d.kind) == Some(descriptor.kind)
                && may_be_one_mailbox(mine, other.address.as_deref())
        }) {
            return None;
        }
        descriptor.profile()?.revoke.as_ref()?;
        let client_id = self.oauth_client(descriptor.kind.as_str())?.to_owned();
        // The token is read with the application let go of, before the erasure (#271).
        Some((descriptor.kind, client_id))
    }

    /// Send what is queued for one account, once.
    ///
    /// **The read-only posture is checked before anything is issued**, and before the adapter
    /// is even taken. Everything up to here has already happened: the intents were built,
    /// checked against declared capabilities, written durably and applied optimistically. This
    /// is the one step that cannot be taken back, and it is the one step an account that is
    /// only being watched does not take.
    ///
    /// It lives here rather than in a shell because both shells need it and D-17 makes a
    /// capability that exists in one of them a defect. The harness keeps two branches of its
    /// own on top of this — an account with no provider behind it, and stopping after the
    /// issue so the crash path can be driven — and both are test affordances rather than
    /// things a person does.
    ///
    /// # Errors
    /// There is no such account, it has no provider behind it, or the journal refused the
    /// durable marker D-85 requires before a request goes out.
    pub fn flush(&mut self, name: &str) -> Result<Flushed, String> {
        Self::flush_held(self, name)
    }

    /// [`App::flush`] through a [`Locked`], holding it only across the queue work — D-122.
    ///
    /// Three steps, and only the middle one is not held: choose the batch and make it durable
    /// as `Issued` (held — D-85's marker still precedes the request); send it (not held); and
    /// record the answer (held). A person may triage between the first and the last, which
    /// [`sift_mutations::flush::settle`] is written to tolerate.
    ///
    /// # Errors
    /// As [`App::flush`]; and the account was removed while its batch was out, or is already
    /// talking to its provider, or the application could not be reached.
    pub fn flush_held<L: Locked + ?Sized>(lock: &mut L, name: &str) -> Result<Flushed, String> {
        let started = std::time::Instant::now();
        let mut reconnected = false;
        let (id, adapter, issued) = loop {
            match lock
                .with(|app| app.begin_flush(name, reconnected))
                .ok_or(UNREACHABLE)??
            {
                // An account the last run left behind is reconnected with the application let
                // go of (#271), and the flush begun again — once.
                Begun::Reconnect => {
                    reconnected = true;
                    if let Err(unreached) = Self::reconnect_held(lock, name)? {
                        return Err(unreached.why);
                    }
                }
                Begun::Done(flushed) => return Ok(flushed),
                Begun::Out {
                    id,
                    adapter,
                    issued,
                } => break (id, adapter, issued),
            }
        };
        let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sift_mutations::flush::send(adapter.as_ref(), &issued)
        }));
        let answer = match answer {
            Ok(answer) => answer,
            Err(panic) => {
                // Returned before the panic travels on, for the reason a sync returns it. The
                // batch stays `Issued`, which is exactly what a crash in the same place leaves
                // and what D-85's recovery already answers.
                let count = issued.report().issued;
                lock.with(|app| {
                    app.give_back(id, adapter);
                    app.diagnose(&diagnostics::flush_event(
                        id.as_u128(),
                        diagnostics::Ended::Local(diagnostics::Local::Panicked),
                        count,
                        started.elapsed(),
                    ));
                });
                std::panic::resume_unwind(panic)
            }
        };
        // A body request waiting for this account is answered through the conversation already
        // open, before the adapter goes back (#258).
        if lock.serves_bodies() && lock.with(|app| app.bodies_pending()).unwrap_or(false) {
            App::serve_bodies_held(lock, Some((id, adapter.as_ref())));
        }
        lock.with(|app| app.end_flush(id, adapter, issued, answer, started))
            .ok_or(UNREACHABLE)?
    }

    /// Whether lending this account would first need a reconnect — it is there, nobody has it,
    /// and it has no adapter (#271). The reconnect is the caller's, between two held steps.
    pub(crate) fn needs_reconnect(&mut self, name: &str) -> bool {
        self.account(name)
            .is_ok_and(|a| !a.lent && a.adapter.is_none())
    }

    /// The first held step of a flush: the gates, the loan, and the durable `Issued` marker —
    /// or, where the loan needs a reconnect not yet tried, [`Begun::Reconnect`].
    fn begin_flush(&mut self, name: &str, reconnected: bool) -> Result<Begun, String> {
        let started = std::time::Instant::now();
        // A paused account holds its queue for the same reason a watched one does: the user
        // asked it to stop. D-58 makes pause a policy tier everything resolves to, and the
        // tier that still flushes is the network's rather than the user's.
        if self.is_paused(name) {
            return Ok(Begun::Done(Flushed {
                authorized: false,
                held: self.account(name)?.queue.len(),
                report: sift_mutations::flush::FlushReport::default(),
                queued: self.account(name)?.queue.len(),
                error: None,
            }));
        }
        if !self.may_issue(name) {
            return Ok(Begun::Done(Flushed {
                authorized: false,
                held: self.held(name),
                report: sift_mutations::flush::FlushReport::default(),
                queued: self.account(name)?.queue.len(),
                error: None,
            }));
        }
        // Reconnect for the same reason `sync` does: an account the last run left behind
        // opens with no adapter, and someone who triaged before the first sync of a session
        // would be told Sift cannot reach an account it can reach. This is already the one
        // call that goes to the provider, so the round trip costs nothing that was not
        // already being paid.
        if !reconnected && self.needs_reconnect(name) {
            return Ok(Begun::Reconnect);
        }
        let (id, adapter) = self.lend(name).map_err(String::from)?;
        let account = self.account(name)?;

        // The durable half of D-85's marker. It is a callback because the journal is the
        // store's and the queue cannot reach it — the two sit side by side in this layer and
        // D-59 gives neither an edge to the other.
        let journal = &account.store.journal;
        let mut mark_issued = |ids: &[u128]| -> Result<(), String> {
            let transaction = journal.unchecked_transaction().map_err(|e| e.to_string())?;
            for id in ids {
                transaction
                    .execute(
                        "UPDATE intent SET state = 'Issued' WHERE id = ?1",
                        rusqlite::params![id.to_be_bytes().to_vec()],
                    )
                    .map_err(|e| e.to_string())?;
            }
            transaction.commit().map_err(|e| e.to_string())
        };

        let resolve = Remote(&account.store.store);
        let issued = sift_mutations::flush::issue(
            adapter.capabilities(),
            &mut account.queue,
            &resolve,
            &mut mark_issued,
        );
        let mut ended = None;
        let (report, error) = match issued {
            Ok(issued) if !issued.is_empty() => {
                return Ok(Begun::Out {
                    id,
                    adapter,
                    issued,
                });
            }
            Ok(issued) => (issued.report().clone(), None),
            Err(failure) => {
                ended = Some(diagnostics::flush_ended(&failure.error));
                (failure.report, Some(failure.error.to_string()))
            }
        };
        // Nothing to send, or the marker could not be written: returned at once, because a
        // failed flush must not leave an account unreachable, for the same reason a failed
        // sync must not.
        account.adapter = Some(adapter);
        account.lent = false;
        let queued = account.queue.len();
        // NFR-55 — only the failure. An empty queue on every fire would be a line a minute
        // saying nothing happened.
        if let Some(ended) = ended {
            let event =
                diagnostics::flush_event(id.as_u128(), ended, report.issued, started.elapsed());
            self.diagnose(&event);
        }
        Ok(Begun::Done(Flushed {
            authorized: true,
            held: 0,
            report,
            queued,
            error,
        }))
    }

    /// The last held step of a flush: the answer recorded, and the adapter returned.
    fn end_flush(
        &mut self,
        id: AccountId,
        adapter: Live,
        issued: sift_mutations::flush::Issued,
        answer: Result<
            Vec<sift_provider::adapter::MutationOutcome>,
            sift_mutations::flush::FlushError,
        >,
        started: std::time::Instant,
    ) -> Result<Flushed, String> {
        // Removed while the batch was out: its queue went with it under FR-4, so the answer
        // has nothing to settle, and the adapter nothing to go back to.
        let account = self
            .by_id(id)
            .ok_or("the account was removed while its queue was being sent")?;
        let outcome = sift_mutations::flush::settle(&mut account.queue, issued, answer);
        account.adapter = Some(adapter);
        account.lent = false;
        let queued = account.queue.len();
        let (report, error, ended) = match outcome {
            Ok(report) => (
                report,
                None,
                diagnostics::Ended::Class(sift_observe::log::Outcome::Ok),
            ),
            Err(failure) => {
                let ended = diagnostics::flush_ended(&failure.error);
                (failure.report, Some(failure.error.to_string()), ended)
            }
        };
        // NFR-55 — a batch went out, so its outcome is recorded whichever way it ended.
        let event = diagnostics::flush_event(id.as_u128(), ended, report.issued, started.elapsed());
        self.diagnose(&event);
        Ok(Flushed {
            authorized: true,
            held: 0,
            report,
            queued,
            error,
        })
    }

    /// Arm every account's periodic obligations on the one wheel.
    ///
    /// **Aligned, and both kinds on the same instant.** The poll and the flush for one
    /// account land in one bucket, and every account's land on the same wall-clock multiple,
    /// so five accounts at idle cost the fires of one. That is D-94's arithmetic made real:
    /// an additional account is free as long as its work joins a fire that already exists.
    ///
    /// Idempotent by construction — it clears what it armed before re-arming, so a caller
    /// that runs it after every account change cannot accumulate duplicate timers, which
    /// would be a per-account sleep loop wearing the wheel's clothes.
    pub fn arm_periodic(&mut self) {
        use sift_scheduler::wheel::Work;

        for id in std::mem::take(&mut self.armed) {
            self.wheel.cancel(id);
        }

        let deadline = sift_scheduler::clock::next_aligned(
            self.clock.as_ref(),
            sift_foundation::limits::L30_SYNC_POLL,
        );
        let accounts: Vec<AccountId> = self.accounts.values().map(|a| a.id).collect();
        for account in accounts {
            self.armed
                .push(self.wheel.arm(deadline, Some(account), Work::Sync));
            self.armed.push(
                self.wheel
                    .arm(deadline, Some(account), Work::FlushMutations),
            );
        }

        // **A held tier arms the wheel even with no accounts.** The governor's hysteresis is
        // clocked by these fires, and arming only per account meant a fresh install with
        // nothing added went to L3 under pressure and stayed there for the life of the
        // process — every window destroyed, nothing to poll, and so nothing to bring it back.
        // This work belongs to the installation rather than to an account, which is what
        // `Maintenance` is for.
        if self.governor.tier() > sift_governor::Tier::L0 {
            self.armed
                .push(self.wheel.arm(deadline, None, Work::Maintenance));
        }
    }

    /// How long until the wheel's next fire, if anything is armed.
    ///
    /// The shell arms one platform timer for this and hands L-31 alongside it as the leeway,
    /// which is the "this may fire late, batch it" hint D-25 exists to express. `None` means
    /// nothing is scheduled and no timer should be armed at all — a resident process with
    /// nothing to do takes no wakeups, which is the requirement rather than an optimisation.
    #[must_use]
    pub fn next_wake(&self) -> Option<core::time::Duration> {
        let next = self.wheel.next_fire()?;
        let now = self.clock.monotonic();
        Some(next.since(now))
    }

    /// Fire everything due, do its work, and re-arm.
    ///
    /// A failure is recorded rather than propagated: one account that cannot reach its
    /// provider must not stop the fire that four other accounts are sharing.
    ///
    /// This is [`App::begin_fire`] followed by [`App::perform`] for each item, in one call.
    /// A caller that holds the application behind a lock — the boundary does — calls the two
    /// halves itself, through [`App::perform_held`], so that the lock is held across store
    /// work only and never across a provider round trip the fire makes (D-122).
    pub fn tick(&mut self) -> TickReport {
        let mut report = TickReport::default();
        for due in self.begin_fire() {
            self.perform(&due, &mut report);
        }
        report
    }

    /// The cheap half of a fire: take what is due off the wheel, re-tick the governor, and
    /// re-arm. **No provider is reached from here**, so it is safe under a lock a main loop
    /// also takes.
    ///
    /// Re-armed before the work rather than after it, which changes nothing observable: the
    /// next aligned deadline is computed from the fire, not from when the work finished, and
    /// the work does not change which accounts are armed.
    pub fn begin_fire(&mut self) -> Vec<Due> {
        use sift_scheduler::wheel::Work;

        let fired = self.wheel.fire_due(self.clock.monotonic());
        // D-52's dwells first, and here rather than as a `Due`: marking read is a queued intent
        // and a journal row, which is store work and nothing a provider is asked for, so it
        // belongs in the cheap half of the fire. The flush that issues it is the account's own.
        for entry in fired.iter().filter(|e| e.kind == Work::ReadDwell) {
            self.dwell_elapsed(entry.id);
        }
        let due: Vec<Due> = fired
            .into_iter()
            .filter_map(|entry| {
                let account = entry.account?;
                match entry.kind {
                    Work::Sync => Some(Due::Sync(account)),
                    Work::FlushMutations => Some(Due::Flush(account)),
                    // The remaining kinds are armed by the paths that own them — a retry by
                    // the backoff curve, a watch renewal by the provider that holds the
                    // watch. Firing them from here would be this function deciding policy it
                    // does not own.
                    _ => None,
                }
            })
            .collect();
        // **The wheel is the governor's clock.** The platform's pressure source is
        // edge-triggered, so once the machine is calm nothing signals again — and the
        // hysteresis releases one tier per call. Re-ticking here against the last level the
        // platform reported is what lets L3 walk back to L0 one step at a time, as D-93
        // requires, instead of stopping at the first step. Re-ticking against the *last*
        // level rather than assuming calm is what keeps a still-critical system at L3.
        if self.governor.tier() > sift_governor::Tier::L0 {
            let pressure = self.last_pressure;
            // Discarded deliberately, and this is the reason: on a wheel fire the tier is
            // already at least what `last_pressure` demands — the entry point raised it when
            // the signal arrived — so this call can only release, never deepen. There is no
            // L3 to issue from here, and a branch pretending otherwise would be dead code
            // carrying a host callback.
            let _ = self.memory_pressure(pressure);
        }
        // L-34 on a fire that happens anyway, so a log nothing writes to still ages out
        // without a timer of its own.
        self.prune_diagnostic_log();

        self.arm_periodic();
        due
    }

    /// The expensive half of a fire: one account's sync or flush, which reaches the provider.
    ///
    /// The account is resolved here rather than when the fire began, because the two can be
    /// apart: an account removed in between has nothing left to do, and is skipped rather than
    /// reported as a failure it did not have.
    pub fn perform(&mut self, due: &Due, report: &mut TickReport) {
        Self::perform_held(self, due, report);
    }

    /// [`App::perform`] through a [`Locked`], holding it only across store work — D-122.
    ///
    /// What [`App::tick`]'s documentation says a caller behind a lock does, one step further:
    /// the lock was already let go of between accounts, and is now let go of between round
    /// trips within one.
    pub fn perform_held<L: Locked + ?Sized>(lock: &mut L, due: &Due, report: &mut TickReport) {
        let (Due::Sync(id) | Due::Flush(id)) = *due;
        let Some(Some((name, paused))) = lock.with(|app| {
            app.name_of(id).map(|name| {
                let paused = app.is_paused(&name);
                (name, paused)
            })
        }) else {
            return;
        };
        match due {
            // A paused account is armed like any other — disarming it would mean resuming had
            // to re-arm from somewhere — but it is not *reported* as having polled. `sync`
            // returns an empty report for it, so recording the name here would make FR-34's
            // panel show a paused account polling every minute.
            Due::Sync(_) if paused => {
                lock.with(|app| app.diagnose_not_begun(&name, diagnostics::Skip::Paused));
                report.paused.push(name);
            }
            Due::Sync(_) => match Self::sync_held(lock, &name, 1) {
                Ok(outcome) => {
                    report.inserted += outcome.inserted;
                    if outcome.delivered > 0 {
                        // One held step straight after the write, so that what is announced is
                        // the row as near as possible to how it arrived — and so that quiet
                        // mode, the account's rule and the fire's earlier announcements are
                        // read together rather than across a gap something could change in.
                        let announced = &mut report.announced;
                        if let Some(new) = lock
                            .with(|app| app.announcement(id, &name, &outcome.arrivals, announced))
                            .flatten()
                        {
                            report.new_mail.push(new);
                        }
                    }
                    report.synced.push(name);
                }
                Err(why) => report.failures.push((name, why)),
            },
            Due::Flush(_) if paused => {}
            Due::Flush(_) => match Self::flush_held(lock, &name) {
                Ok(f) if f.report.issued > 0 => report.flushed.push(name),
                Ok(_) => {}
                Err(why) => report.failures.push((name, why)),
            },
        }
    }

    /// The label an identity is open under, if it is open at all.
    fn name_of(&self, id: AccountId) -> Option<String> {
        self.accounts
            .iter()
            .find(|(_, a)| a.id == id)
            .map(|(name, _)| name.clone())
    }

    /// FR-23's per-folder rule for an account: its own, or — where it has none, or holds text
    /// that is not a rule — the installation default.
    ///
    /// Unreadable text falls back to the default rather than to silence or to everything: the
    /// default is what the user was last told an account without a rule does, and a stored
    /// value this build cannot read is closer to "no rule" than to either extreme.
    #[must_use]
    pub fn notification_rule(&self, name: &str) -> settings::FolderRule {
        let own = match self.account_setting(name, settings::FOLDER_RULES) {
            Ok(settings::Value::Text(text)) => settings::FolderRule::parse(&text).ok().flatten(),
            _ => None,
        };
        own.unwrap_or_else(|| self.default_notification_rule())
    }

    /// The rule a new account inherits — D-101's *notification defaults for new accounts*.
    fn default_notification_rule(&self) -> settings::FolderRule {
        let inbox = !matches!(
            self.setting("notify.new-mail-in-inbox"),
            Ok(settings::Value::Flag(false))
        );
        settings::FolderRule::installation_default(inbox)
    }

    /// What FR-23 announces of one account's arrivals in one wheel fire, if anything.
    ///
    /// Three filters, in the order that makes the later ones cheapest:
    ///
    /// 1. **Quiet mode** announces nothing, and reads nothing else.
    /// 2. **The account's per-folder rule** drops what arrived in a folder it leaves out. The
    ///    count was summed across every watched folder, so without this a watched archive's
    ///    arrivals were announced as though they were the inbox's.
    /// 3. **Across accounts, the same message is announced once.** An arrival whose D-44
    ///    fallback digest another account already announced in this fire is dropped. The
    ///    comparison is the list's FR-7 marker's — the whole digest under its rule version,
    ///    and never the all-zero digest an envelope-less row carries — and it is legal for
    ///    the same reason: nothing durable is written and no candidate crosses an account
    ///    boundary. Only an arrival this account *announces* is recorded, so an account whose
    ///    rule leaves a folder out does not silence another whose rule includes it.
    ///
    /// What survives is counted, and the newest of it is read through the overlay as the list
    /// reads it. `None` where nothing survives.
    fn announcement(
        &self,
        id: AccountId,
        name: &str,
        arrivals: &[sift_sync::ingest::Arrival],
        announced: &mut BTreeMap<(u32, Vec<u8>), AccountId>,
    ) -> Option<NewMail> {
        let quiet = matches!(
            self.setting("notify.quiet-mode"),
            Ok(settings::Value::Flag(true))
        );
        if quiet {
            return None;
        }
        let rule = self.notification_rule(name);
        self.announcement_under(&rule, id, name, arrivals, announced)
    }

    /// [`Self::announcement`]'s second and third filters, under a rule already resolved.
    fn announcement_under(
        &self,
        rule: &settings::FolderRule,
        id: AccountId,
        name: &str,
        arrivals: &[sift_sync::ingest::Arrival],
        announced: &mut BTreeMap<(u32, Vec<u8>), AccountId>,
    ) -> Option<NewMail> {
        let store = &self.accounts.get(name)?.store.store;

        let mut kept: Vec<sift_sync::ingest::Arrival> = Vec::with_capacity(arrivals.len());
        for arrival in arrivals {
            let special_use: Option<String> = store
                .query_row(
                    "SELECT special_use FROM folder WHERE id = ?1",
                    [arrival.folder],
                    |r| r.get(0),
                )
                .ok()
                .flatten();
            if !rule.admits(arrival.folder, special_use.as_deref()) {
                continue;
            }
            let digest: Option<(u32, Vec<u8>)> = store
                .query_row(
                    "SELECT digest_rule_version, fallback_digest FROM message WHERE id = ?1",
                    [arrival.id.to_bytes().to_vec()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .ok()
                .filter(|(_, bytes): &(u32, Vec<u8>)| bytes.iter().any(|b| *b != 0));
            if let Some(digest) = digest {
                match announced.get(&digest) {
                    Some(first) if *first != id => continue,
                    Some(_) => {}
                    None => {
                        announced.insert(digest, id);
                    }
                }
            }
            kept.push(*arrival);
        }

        let newest = kept
            .iter()
            .max_by_key(|a| (a.received_millis, a.id.as_u128()))?;
        Some(NewMail {
            account: id,
            delivered: kept.len(),
            newest: self.message_row(newest.id).ok().flatten(),
        })
    }

    /// FR-8 — the user accepted this message's withheld content for this session.
    ///
    /// Recorded against the message rather than the open document, because accepting
    /// re-renders and a re-render replaces the token. It is deliberately not persisted:
    /// "once" that outlived the process would be a durable allowance nobody asked for.
    pub fn allow_remote_content_once(&mut self, id: LocalId) {
        self.allowed_once_message = Some(id);
    }

    /// The operating system says memory is under pressure — D-93.
    ///
    /// **Subscribed to, never polled.** Polling free memory is both a wakeup counted against
    /// NFR-11 and a worse signal than the one the system already computes, so this is only
    /// ever called from a platform pressure source.
    ///
    /// Returns the transition where one happened, so the boundary can issue its sheds. A shed
    /// is *issued* and never awaited: at L3 destroying windows is a host callback on the
    /// shell's main loop, and waiting on it from here would be a deadlock rather than a delay.
    pub fn memory_pressure(
        &mut self,
        pressure: sift_governor::Pressure,
    ) -> Option<sift_governor::Transition> {
        let now = self.clock.monotonic();
        let elapsed = self
            .last_pressure_at
            .map_or(core::time::Duration::ZERO, |then| now.since(then));
        self.last_pressure_at = Some(now);
        self.last_pressure = pressure;
        let transition = self.governor.tick(pressure, elapsed);
        if let Some(t) = &transition {
            self.shed(t);
            // NFR-55 — every change of tier, the releases a wheel fire makes included.
            self.diagnose_pressure(t.to);
        }
        // After the shed rather than inside it: a transition *down* to L0 is how the engine
        // comes back, and only once L-19 of clear signal has passed — the governor's
        // hysteresis is what makes this a return rather than the reload-on-demand D-10 bans.
        self.reconcile_filter_engine();
        // The wheel is the governor's clock, and a tier entered with nothing armed would never
        // be released. Armed here rather than only at the boundary so that any caller which
        // can raise a tier also gives it a way down.
        self.arm_periodic();
        transition
    }

    /// The tier the governor is holding.
    #[must_use]
    pub fn tier(&self) -> sift_governor::Tier {
        self.governor.tier()
    }

    /// Release what a tier says to release, for the caches this layer owns.
    ///
    /// The window destruction L3 also requires is not here and cannot be: only a shell owns a
    /// window. The boundary issues that one as a host callback.
    fn shed(&mut self, transition: &sift_governor::Transition) {
        // **Tokens are revoked only where the views holding them are actually destroyed**,
        // which today is L3 and only L3. D-67's callback set is closed and contains nothing
        // that can destroy a body view, so at L2 the window and the reader stay on
        // screen — and revoking there would leave a live document whose every resource
        // request answers `Revoked`, whose "Load images" button fails, and whose reason the
        // shell has no way to state. FR-33 requires the reason be given; a dead view that
        // says nothing is worse than a cache that was not released.
        //
        // L2's own targets — the body view, parsed-MIME, database memory, the search index —
        // are not held by this layer yet, so L2 transitions and releases nothing. That is
        // stated rather than hidden: the tier is real and the release is outstanding.
        if transition.to == sift_governor::Tier::L3 {
            self.resources.shed();
        }
        // NFR-42's forty megabytes go at the first tier that is not steady state. The window
        // may well stay open, and that is D-10's stated case: the authority is absent, so
        // every remote fetch is refused and the reason names the shed.
        if transition.to.releases_filter_engine() {
            self.filter = sift_block::engine::Authority::Absent;
        }
    }

    /// Tell the layer whether a window exists — FR-25, and NFR-42's eviction policy.
    ///
    /// A method rather than only the field, because a window opening is when the filter
    /// engine is loaded and the last one closing is when it is released: a shell that only
    /// wrote the flag would leave forty megabytes resident with no body view to use them.
    pub fn set_window_present(&mut self, present: bool) {
        self.has_window = present;
        self.reconcile_filter_engine();
    }

    /// Whether D-10's authority is loaded — FR-34 shows it, and a test asserts the lifecycle.
    #[must_use]
    pub const fn filter_engine_loaded(&self) -> bool {
        self.filter.is_loaded()
    }

    /// Bring the filter engine into line with the governor and the window.
    ///
    /// **One predicate decides both directions**, `Governor::filter_engine_may_return`: held
    /// while a window is open at L0, absent otherwise. Loading is therefore never a response
    /// to a pressure signal — at any tier above L0 this only ever releases.
    ///
    /// Called where the answer can change (a window opening or closing, a governor
    /// transition) and again before a body renders or a resource is answered. The second
    /// pair is what makes "the engine MUST be loaded before the first body renders" hold
    /// even for a caller that wrote `has_window` directly, and it is cheap when nothing
    /// changes: a comparison and no allocation.
    fn reconcile_filter_engine(&mut self) {
        use sift_block::engine::{Authority, Blocker};
        let may_hold = self.governor.filter_engine_may_return(self.has_window);
        match (&self.filter, may_hold) {
            (Authority::Loaded(_), false) => self.filter = Authority::Absent,
            (Authority::Absent, true) => {
                self.filter = Authority::Loaded(Box::new(Blocker::bundled()));
            }
            _ => {}
        }
    }

    /// Whether the user has paused this account — D-95, per account.
    #[must_use]
    pub fn is_paused(&self, name: &str) -> bool {
        self.account_setting(name, "sync.paused")
            .is_ok_and(|v| v == settings::Value::Flag(true))
    }

    /// How many intents are being held because writes are not authorized.
    ///
    /// Surfaced rather than silent: a queue that grows while nothing leaves is a state the
    /// user chose, and one they have to be able to see they chose.
    #[must_use]
    pub fn held(&self, name: &str) -> usize {
        self.accounts
            .get(name)
            .filter(|a| !a.writes_enabled)
            .map_or(0, |a| a.queue.len())
    }
}

/// What one turn of the flush did, including the turn an unauthorized account does not take.
///
/// **`authorized` is not an error case.** An account that is only being watched has a queue
/// that grows and sends nothing, and that is the state the user chose — so it is reported as a
/// result with a count in it rather than as a failure, which is what lets a surface say
/// "nothing has been sent, and nothing will be until you say so" instead of showing a fault.
#[derive(Debug, Clone)]
pub struct Flushed {
    pub authorized: bool,
    /// Intents held because writes are not authorized. Zero once they are.
    pub held: usize,
    pub report: sift_mutations::flush::FlushReport,
    /// What is still queued afterwards.
    pub queued: usize,
    /// The provider or the journal refused, in the layer's own words.
    pub error: Option<String>,
}

/// Where a flush stands after its first held step.
enum Begun {
    /// The account must be reconnected before it can be lent — a released step (#271).
    Reconnect,
    /// Nothing leaves: held, paused, empty, or refused before anything was sent.
    Done(Flushed),
    /// A batch is durable as `Issued` and the adapter is lent to send it.
    Out {
        id: AccountId,
        adapter: Live,
        issued: sift_mutations::flush::Issued,
    },
}

/// What removing an account came to — FR-4.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forgotten {
    /// The identity that no longer exists. D-89 never gives it to another account.
    pub id: AccountId,
    /// Intents that had not been flushed and were discarded with the account. The
    /// confirmation says this before removal, from the same count; this is what it came to.
    pub discarded: usize,
    /// The grant to revoke at the provider, where that is both possible and safe. Carried out
    /// rather than performed here, because it is a network round trip and removal is not:
    /// the caller runs it wherever provider calls run, after the erasure has already happened.
    pub revocation: Option<Revocation>,
}

/// FR-4's best-effort revocation of a removed account's grant.
///
/// **It holds a refresh token**, read out of the credential store before the erasure because
/// afterwards there is nothing to read. It lives in memory only, for as long as it takes to
/// send it once, and its `Debug` does not print it — a type that carries a credential and
/// derives `Debug` is one `{:?}` away from putting it in a log.
#[derive(Clone, PartialEq, Eq)]
pub struct Revocation {
    kind: sift_registry::ProviderKind,
    client_id: String,
    token: String,
}

impl std::fmt::Debug for Revocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Revocation")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Revocation {
    /// Send it, once.
    ///
    /// **Never retried and never in the way.** The account is already gone when this runs,
    /// FR-4's erasure is local and provable without it, and a provider that is unreachable or
    /// refuses leaves a grant the person can still revoke from the provider's own console.
    ///
    /// # Errors
    /// The provider could not be reached or refused, in the credential layer's words.
    pub fn send(self) -> Result<sift_credentials::oauth::Revoked, String> {
        let registration = authorize::registration(self.kind, &self.client_id)?;
        let Some(endpoint) = registration.profile.revoke.as_ref() else {
            return Ok(sift_credentials::oauth::Revoked::NoEndpoint);
        };
        let mut transport = sift_http::Https::to(&endpoint.host)
            .map_err(|why| format!("the trust store could not be consulted: {why}"))?;
        sift_credentials::oauth::revoke(&mut transport, &registration.profile, &self.token)
            .map_err(|e| e.to_string())
    }
}

/// What one turn of the sync loop did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncReport {
    pub discovered: usize,
    pub inserted: usize,
    pub updated: usize,
    pub removed: usize,
    /// FR-23's new mail: delivered-and-unread at this moment, and not reconstructable later.
    pub delivered: usize,
    /// The most recently received of those — what FR-23's notification names and opens.
    /// `None` exactly when `delivered` is zero.
    pub newest: Option<LocalId>,
    /// Each of those arrivals, with the folder it arrived in — what FR-23's per-folder rules
    /// and its cross-account duplicate comparison are applied to.
    pub arrivals: Vec<sift_sync::ingest::Arrival>,
}

/// D-49's annunciator, resolved per account.
///
/// One badge shows the **single highest-precedence** condition rather than a list, and
/// `AccountCondition`'s `Ord` is that precedence — so resolving is a `min` over what applies.
/// `Healthy` renders nothing at all: a badge that is always present is a badge nobody reads.
impl App {
    /// What is currently true of one account.
    ///
    /// # Errors
    /// There is no such account.
    pub fn condition_of(&mut self, name: &str) -> Result<AccountCondition, String> {
        let mut applicable = Vec::new();
        let account = self.account(name)?;

        // The store answering at all is the test for this one, and it is a real query rather
        // than a flag: a flag says what was true when somebody last set it, and a full disk
        // does not set flags.
        if account
            .store
            .store
            .query_row("SELECT 1 FROM message LIMIT 1", [], |_| Ok(()))
            .is_err()
            && account
                .store
                .store
                .query_row("SELECT count(*) FROM message", [], |r| r.get::<_, i64>(0))
                .is_err()
        {
            applicable.push(AccountCondition::StorageUnavailable);
        }

        // D-95 puts the pause on the account rather than on the installation, and D-49 makes
        // it a condition of its own rather than a flag — the three pauses are three
        // conditions, because "you stopped this" and "the data cap stopped this" are answered
        // by the user differently.
        let paused = self.is_paused(name);
        let account = self.account(name)?;
        if paused {
            applicable.push(AccountCondition::PausedByUser);
        }
        // FR-2's one condition that must reach the user with no window open, and the highest
        // in D-49's precedence — an account Sift cannot reach is not usefully described by
        // anything else that is also true of it.
        if account.needs_authentication {
            applicable.push(AccountCondition::NeedsAuthentication);
        }
        // A sync that could not begin, for a reason that will not pass on its own. The
        // credential store refusing is D-49's *storage unavailable*, which the failure model
        // already names for it; a build that cannot reach the account at all is *degraded*.
        if account.credentials_unavailable {
            applicable.push(AccountCondition::StorageUnavailable);
        }
        if account.unreachable {
            applicable.push(AccountCondition::Degraded);
        }
        if account.server_unreachable.is_some() {
            applicable.push(AccountCondition::ServerUnreachable);
        }
        // A server that answered and refused the account. A grant that does not cover mail is
        // FR-2's *needs authentication*, because signing in again is what fixes it; any other
        // account-level refusal is fixed outside Sift, and is *access refused*.
        match account.access_refused {
            Some(AccessRefusal::NotGranted) => {
                applicable.push(AccountCondition::NeedsAuthentication);
            }
            Some(AccessRefusal::ServiceDisabled | AccessRefusal::Other) => {
                applicable.push(AccountCondition::AccessRefused);
            }
            None => {}
        }

        let quarantined = account
            .queue
            .entries()
            .iter()
            .any(|e| e.state.needs_attention());
        if quarantined {
            applicable.push(AccountCondition::Attention);
        }

        // A watched account with a queue that cannot drain. The intents are safe and the user
        // has something to do about them, which is exactly what `Attention` means — and saying
        // nothing would leave a person watching triage pile up with no indication why.
        if !account.writes_enabled && !account.queue.is_empty() {
            applicable.push(AccountCondition::Attention);
        }

        Ok(AccountCondition::resolve(&applicable))
    }

    /// The one condition the annunciator draws, across every account, and how many accounts
    /// are in it.
    pub fn annunciator(&mut self) -> (AccountCondition, usize) {
        let names: Vec<String> = self
            .account_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let conditions: Vec<AccountCondition> = names
            .iter()
            .filter_map(|n| self.condition_of(n).ok())
            .collect();
        let worst = AccountCondition::resolve(&conditions);
        let affected = conditions.iter().filter(|c| **c == worst).count();
        (worst, affected)
    }
}

/// Read a journal's intents back, for [`Queue::restore`].
///
/// **The only place in the product that reads an intent back from disk.** Before this the two
/// `SELECT … FROM intent` statements in the workspace were both inside a `#[cfg(test)]` block,
/// which is why nothing failed: the queue was never rebuilt, and no test asked it to be.
fn read_intents(
    journal: &rusqlite::Connection,
) -> Result<Vec<sift_mutations::queue::Restored>, String> {
    let mut statement = journal
        .prepare(
            "SELECT id, undo_group, message_id, operation, parameter, state,
                    attempt_count, created_millis, per_message_seq
             FROM intent WHERE state != 'Settled' ORDER BY message_id, per_message_seq",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |r| {
            let id: Vec<u8> = r.get(0)?;
            let undo_group: Option<Vec<u8>> = r.get(1)?;
            let message: Vec<u8> = r.get(2)?;
            let operation: String = r.get(3)?;
            let parameter: Option<String> = r.get(4)?;
            let state: String = r.get(5)?;
            Ok((
                id,
                undo_group,
                message,
                operation,
                parameter,
                state,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for row in rows {
        let (id, undo_group, message, operation, parameter, state, attempts, created, sequence) =
            row.map_err(|e| e.to_string())?;
        let bytes: [u8; 16] = message
            .as_slice()
            .try_into()
            .map_err(|_| "a message identity is not 16 bytes".to_owned())?;

        // NFR-48: an operation this build does not recognise is **quarantined** — held, shown,
        // and executable by a later build. Dropping it would lose a gesture; guessing at it
        // would perform one the user did not ask for.
        let (intent, state) =
            match sift_mutations::intent::Intent::from_parts(&operation, parameter.as_deref()) {
                Some(intent) => (intent, sift_mutations::intent::State::from_name(&state)),
                None => (
                    sift_mutations::intent::Intent::Archive,
                    sift_mutations::intent::State::Quarantined,
                ),
            };

        out.push(sift_mutations::queue::Restored {
            id: be_u128(&id),
            undo_group: undo_group.as_deref().map(be_u128),
            message: LocalId::from_bytes(bytes),
            intent,
            state,
            attempts: u32::try_from(attempts).unwrap_or(u32::MAX),
            created_millis: u64::try_from(created).unwrap_or(0),
            sequence: u64::try_from(sequence).unwrap_or(0),
        });
    }
    Ok(out)
}

/// What an account declared, as its own store recorded it — D-127, #275.
///
/// - A stored set is read under the provider model's growth rules: an absent row declines,
///   an unrecognised one is kept.
/// - A capability shape written before sets were stored held its own name here, and is read
///   as that shape — it has no adapter to declare anything else.
/// - **Anything else is the undeclared set**, never a test shape. Builds 0.1.0 to 0.1.2 wrote
///   an account's kind here rather than its set, and read it back as the shape `rich` — so
///   every account restored at launch offered what that shape declares, not what its provider
///   does. The undeclared set offers nothing a declaration would have to grant, and the
///   account's first reconnect replaces it with its adapter's own and stores that, which is
///   the repair: nothing is re-added.
fn stored_capabilities(account: &Account, kind: &str) -> Capabilities {
    let stored: Option<Vec<u8>> = account
        .store
        .query_row("SELECT capabilities FROM account LIMIT 1", [], |r| r.get(0))
        .ok();
    let text = stored
        .as_deref()
        .and_then(|bytes| std::str::from_utf8(bytes).ok());
    if let Some(declared) = text.and_then(Capabilities::decode) {
        return declared;
    }
    match text {
        Some(text) if text == kind => {
            shape_named(kind).unwrap_or_else(|_| Capabilities::undeclared())
        }
        _ => Capabilities::undeclared(),
    }
}

/// Whether two accounts of one provider might be the same mailbox, and so share a grant —
/// FR-4's revocation question.
///
/// Only two *known, different* addresses say no. Unknown on either side is "might be", because
/// the cost of guessing wrong is an account signed out behind the user's back.
fn may_be_one_mailbox(mine: Option<&str>, theirs: Option<&str>) -> bool {
    match (mine, theirs) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => true,
    }
}

fn be_u128(bytes: &[u8]) -> u128 {
    let mut out = [0u8; 16];
    let n = bytes.len().min(16);
    out[16 - n..].copy_from_slice(&bytes[..n]);
    u128::from_be_bytes(out)
}

/// One account's work that a wheel fire found due — [`App::begin_fire`]'s output.
///
/// By identity rather than by label, because the work may run after the account it names was
/// renamed or removed, and an identity is the one thing that cannot come to mean a different
/// account in the meantime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    Sync(AccountId),
    Flush(AccountId),
}

/// What one wheel fire did.
///
/// Reported rather than logged, because FR-34's runtime panel is what makes "an account Sift
/// is only watching has sent nothing" a thing a user can see rather than infer.
#[derive(Debug, Default, Clone)]
pub struct TickReport {
    pub synced: Vec<String>,
    /// Envelopes the fire actually brought in. **The number that says mail arrived**, as
    /// opposed to `synced`, which says only that the wheel reached the account.
    pub inserted: usize,
    pub flushed: Vec<String>,
    /// Accounts the wheel reached and did not poll, because the user paused them.
    pub paused: Vec<String>,
    pub failures: Vec<(String, String)>,
    /// FR-23's new mail, **one entry per account** — coalesced on the tick rather than posted
    /// per message, which costs no wakeup beyond the fire already being taken.
    ///
    /// Carried out of the fire rather than recomputed later, because it cannot be: "delivered
    /// and unread at that moment" is a fact about this turn, and a fire whose announcement is
    /// dropped has nothing afterwards to recover it from.
    ///
    /// Already filtered: quiet mode, each account's per-folder rule, and one entry per message
    /// however many accounts it arrived in.
    pub new_mail: Vec<NewMail>,
    /// The D-44 digests `new_mail` has announced in this fire, and which account announced
    /// each — FR-23's cross-account comparison. Held for one fire and no longer, so it is
    /// bounded by what one fire brings in and writes nothing durable.
    announced: BTreeMap<(u32, Vec<u8>), AccountId>,
}

/// One account's new mail from one wheel fire — FR-23.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMail {
    pub account: AccountId,
    /// Delivered-and-unread arrivals in this fire. Never zero: an account that received
    /// nothing has no entry.
    pub delivered: usize,
    /// The most recently received of them, read through the overlay as the list reads it.
    /// `None` where it is no longer visible — archived by a rule, or by a gesture, between
    /// the arrival and this read — and then there is nothing a notification could open.
    pub newest: Option<rows::MessageRow>,
}

#[cfg(test)]
mod tests {
    use super::*;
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
