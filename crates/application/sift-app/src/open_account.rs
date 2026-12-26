//! One open account, the adapter it is reached through, and the hold a job reaches the
//! application through — D-122.

use crate::{App, container, diagnostics, takes_password};
use sift_credentials::{oauth::AuthError, refresh::FailureKind, store::StoreError};
use sift_foundation::identity::{AccountId, LocalId, LocalIdGenerator};
use sift_mutations::queue::Queue;
use sift_provider::capability::Capabilities;
use sift_provider::erased::ErasedAdapter;
use sift_store::account::Account;
use std::collections::{BTreeMap, BTreeSet};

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
    fn message(&self, local: LocalId) -> sift_mutations::flush::Located {
        use sift_mutations::flush::Located;
        match self.0.query_row(
            "SELECT remote_id FROM message WHERE id = ?1",
            rusqlite::params![local.to_bytes().to_vec()],
            |r| r.get::<_, Option<String>>(0),
        ) {
            Ok(Some(remote)) => Located::Known(sift_provider::adapter::RemoteMessageId(remote)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Located::Gone,
            Ok(None) | Err(_) => Located::Unidentified,
        }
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
    /// The certificate the server presented did not pass the platform's trust store, so nothing
    /// was sent. Which check it failed is not known here: an expired one, one for another name
    /// and a private one all arrive as this.
    CertificateUntrusted,
    /// A connection was made and closed, reset or timed out before an answer came back, at
    /// the stage it carries — the cause the account's status names (#284).
    NoAnswer(sift_provider::transport::Stage),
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
            Reason::CertificateUntrusted => Some(Self::CertificateUntrusted),
            Reason::NoAnswer(stage) => Some(Self::NoAnswer(stage)),
            _ => None,
        }
    }
}

/// What one sync came to, as D-49's *server unreachable* reads it.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Reached {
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

/// What the token endpoint did for a sync that stopped at it (#413).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignIn {
    /// It was never asked.
    Unasked,
    /// The refresh failed, and how.
    Failed(FailureKind),
    /// It granted a pair, and what stopped the sync came after: the credential store would not
    /// hold the pair, or no adapter could be built with it.
    Granted,
}

impl Reached {
    /// The same for a sync that stopped at the token endpoint, from what that did (#413).
    ///
    /// Counted only where the transport names a cause. An endpoint that answered — a grant, a
    /// server error, a throttle, a page that does not parse, a denial — was reached, though
    /// nothing synced. One that was never asked, a refresh already out included, says nothing.
    pub(crate) const fn by_refresh(sign_in: SignIn) -> Self {
        match sign_in {
            SignIn::Failed(FailureKind::Transport(reason)) if unanswered(reason) => {
                match OutOfReach::of(reason) {
                    Some(why) => Self::Not(why),
                    None => Self::Unknown,
                }
            }
            SignIn::Unasked | SignIn::Failed(FailureKind::AlreadyRunning) => Self::Unknown,
            SignIn::Failed(_) | SignIn::Granted => Self::Answered {
                synced: false,
                refused: None,
            },
        }
    }
}

/// Whether a failed exchange ended with no answer from the server, which is what puts an
/// account's next poll off (D-137).
///
/// Wider than [`OutOfReach`]: a transport that could not be set up is not L-37's *server
/// unreachable*, and nothing answered there either.
pub(crate) const fn unanswered(reason: sift_provider::adapter::Reason) -> bool {
    use sift_provider::adapter::Reason;
    OutOfReach::of(reason).is_some()
        || matches!(
            reason,
            Reason::TransportRefused | Reason::AddressRefused | Reason::Retryable
        )
}

/// Whether a provider's failure outside a sync is an answer: it ends *server unreachable* and
/// the account's waits (D-137, L-37).
///
/// **A refused credential is not.** A sync renews an expired token and says what came of it
/// (#413). Nothing outside one does, so counted here it would clear, from every flush, the
/// condition an unreachable sign-in server has every sync set.
pub(crate) const fn answers(
    failure: sift_provider::adapter::Failure,
    reason: sift_provider::adapter::Reason,
) -> bool {
    !unanswered(reason) && !matches!(failure, sift_provider::adapter::Failure::CredentialRefused)
}

/// `result`, with `answered` set where the provider answered it. Never unset: once a server has
/// said anything, a later exchange it did not answer does not take that back.
pub(crate) fn noted<T>(
    answered: &mut bool,
    result: Result<T, sift_provider::erased::ProviderError>,
) -> Result<T, sift_provider::erased::ProviderError> {
    *answered |= result
        .as_ref()
        .map_or_else(|e| answers(e.failure, e.reason), |_| true);
    result
}

/// Why an access token refused mid-run was not renewed.
#[derive(Debug)]
pub(crate) struct NotRenewed {
    pub(crate) sign_in: SignIn,
    pub(crate) why: String,
}

impl NotRenewed {
    /// One that ended before the token endpoint was asked anything.
    pub(crate) fn unasked(why: impl Into<String>) -> Self {
        Self {
            sign_in: SignIn::Unasked,
            why: why.into(),
        }
    }

    /// One the credential store ended after the token endpoint had granted a pair.
    pub(crate) fn not_stored(error: &AuthError) -> Self {
        Self {
            sign_in: SignIn::Granted,
            why: said(error),
        }
    }

    /// Whether the token endpoint was asked, and neither granted nor denied.
    pub(crate) fn undecided(&self) -> bool {
        matches!(self.sign_in, SignIn::Failed(kind)
            if !kind.is_non_transient() && kind != FailureKind::AlreadyRunning)
    }
}

impl From<AuthError> for NotRenewed {
    fn from(error: AuthError) -> Self {
        Self {
            sign_in: match &error {
                AuthError::Failed(kind) => SignIn::Failed(*kind),
                _ => SignIn::Unasked,
            },
            why: said(&error),
        }
    }
}

/// `error` as a sentence, with nothing of the credential store's own words: it says what it
/// likes, and a caller may print this or keep it.
pub(crate) fn said(error: &AuthError) -> String {
    match error {
        AuthError::Store(StoreError::Unavailable(_)) => {
            "the credential store is unavailable".to_owned()
        }
        _ => error.to_string(),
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

/// The wait before an account's next poll, or its next flush by the wheel, after attempts in a
/// row that no server answered — D-137, L-24. Each has one of its own.
///
/// Kept apart from [`OpenAccount::transport_failures`], which is L-37's: that one counts only
/// while the path is up, counts a person's syncs, and outlives a path change, because it is
/// what the condition is decided from. This one decides only when to try again.
///
/// **Counted on the wall clock, in L-30 instants**, as [`OpenAccount::polled`] is: the monotonic
/// clock stops while the machine sleeps, and a wait that slept through its end is over.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AnswerWait {
    /// Attempts in a row that were not answered.
    failures: u32,
    /// The L-30 instant the last of them failed in, counted from the wall clock's epoch.
    from: u64,
    /// How many instants after `from` the next attempt is made.
    instants: u64,
}

impl AnswerWait {
    /// The L-30 instant at or before `wall_millis`.
    fn instant(wall_millis: u64) -> u64 {
        let period = sift_foundation::limits::L30_SYNC_POLL.as_millis().max(1);
        u64::try_from(u128::from(wall_millis) / period).unwrap_or(u64::MAX)
    }

    /// An attempt went unanswered at `wall_millis`.
    pub(crate) fn failed(&mut self, wall_millis: u64, jitter_source: u64) {
        self.failures = self.failures.saturating_add(1);
        self.from = Self::instant(wall_millis);
        self.instants = sift_scheduler::wheel::poll_wait(self.failures, jitter_source);
    }

    /// Whether the last attempt went unanswered.
    pub(crate) const fn unanswered(&self) -> bool {
        self.failures > 0
    }

    /// Whether the next attempt is held back past the ordinary one.
    pub(crate) const fn holds(&self) -> bool {
        self.instants > 1
    }

    /// How many L-30 instants past the next one the poll waits: none once the wait is over, or
    /// where the wall clock was set back to before it began.
    pub(crate) fn past_next(&self, wall_millis: u64) -> u64 {
        let now = Self::instant(wall_millis);
        if now < self.from {
            return 0;
        }
        (self.from.saturating_add(self.instants)).saturating_sub(now.saturating_add(1))
    }

    /// Whether an attempt at `wall_millis` is too early. Not where nothing is held back past
    /// the ordinary fire, whatever part of an instant that fire landed in; and not where the
    /// wall clock was set back to before the wait began.
    pub(crate) fn runs(&self, wall_millis: u64) -> bool {
        let now = Self::instant(wall_millis);
        self.holds() && now >= self.from && now < self.from.saturating_add(self.instants)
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
    /// the server answers. A sync that stopped at the account's sign-in server is counted by
    /// what became of that exchange (#413).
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
    /// D-49's *storage unavailable*, for an account whose credential store refused it — locked,
    /// or before first unlock: to read what a reconnect or a refresh needs, or to hold the pair
    /// one was granted (#445). Cleared once an attempt gets past the store, and by a completed
    /// sync.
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
    /// D-87's floor under this account's next mutation batch: the instant a throttle's stated
    /// delay runs out. No flush issues before it; the first wheel fire at or after it does.
    /// Not persisted — a launch is later than any delay worth honouring across it.
    pub(crate) flush_not_before: Option<sift_scheduler::clock::Monotonic>,
    /// When D-129's re-check of this account's messages in no location last began. Not
    /// persisted, so a launch's first sync runs it; the next waits L-41.
    pub(crate) rechecked: Option<sift_scheduler::clock::Monotonic>,
    /// The wall-clock milliseconds at which the wheel last polled this account, on a path that
    /// could be polled over. What L-46's interval is counted from: not persisted, so a launch
    /// polls at the wheel's next fire whatever the tier.
    pub(crate) polled: Option<u64>,
    /// How long the wheel's poll waits after consecutive failures (D-137). Not persisted: a
    /// launch polls at the wheel's next fire.
    pub(crate) poll_wait: AnswerWait,
    /// How long the wheel's flush waits after consecutive failures (D-137). A person's own
    /// flush is not held by it, and a change they make ends it. Not persisted, as `poll_wait`.
    pub(crate) flush_wait: AnswerWait,
    /// The poll the wheel holds for this account, so that a wait beginning or ending moves
    /// this account's poll and nothing else on the wheel.
    pub(crate) poll_timer: Option<sift_scheduler::wheel::TimerId>,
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
    /// D-38's corrected rows: the messages a provider refused one of Sift's own writes to, put
    /// back where the server has them and not yet looked at (#334).
    ///
    /// What [`MessageRow::corrected`](crate::rows::MessageRow::corrected) reads, so the list can
    /// mark such a row by a means reduced motion does not suppress. A mark goes when the reader
    /// has rendered the message ([`App::corrected_seen`]), or when an intent is enqueued for
    /// it ([`App::enqueue_intent`]). Not persisted: a launch shows the
    /// list as the server has it, with nothing to reconcile. Bounded by the messages the
    /// account's store holds: a refusal of the same message again adds nothing, and a sync
    /// walk drops the entry of a message it removed (`prune_corrected`), so one the server
    /// expunged before anyone looked at it does not stay for the session.
    pub corrected: BTreeSet<LocalId>,
    /// Messages NFR-52's budget has evicted from this account since the process started — the
    /// count its envelope report carries ([`crate::envelopes`]).
    pub(crate) envelope_evictions: u64,
}

impl OpenAccount {
    /// D-49's conditions from what a token refresh came to, at a reconnect or mid-run (#445).
    /// `None` is one the credential store let through: the pair was read, and a granted one held.
    ///
    /// **Called once a refresh is over, and not as its pair is read**: a store that hands over
    /// one pair and refuses to hold the next never stopped being unavailable.
    ///
    /// Only a well-formed denial asks a person to sign in. D-88 makes every other failure of
    /// the exchange transient, and NFR-34's cascade is what that defends: a captive portal's
    /// login page taken for a denial would ask it of every account at once.
    pub(crate) fn refresh_ended(&mut self, failed: Option<&AuthError>) {
        match failed {
            Some(AuthError::Store(StoreError::Unavailable(_))) => {
                self.credentials_unavailable = true;
            }
            // Nothing was asked of the store or of the token endpoint.
            Some(AuthError::Failed(FailureKind::AlreadyRunning)) => {}
            // Nothing stored to present, as at a launch.
            Some(AuthError::Store(StoreError::NotFound)) => {
                self.credentials_unavailable = false;
                self.needs_authentication = true;
            }
            Some(AuthError::Failed(kind)) => {
                self.credentials_unavailable = false;
                self.needs_authentication |= kind.is_non_transient();
            }
            None => self.credentials_unavailable = false,
            Some(_) => {}
        }
    }

    /// D-127: plan against what this account's adapter declares, and keep it for the next launch —
    /// #275.
    ///
    /// Called wherever an adapter is handed to the account: a reconnect, and the end of every
    /// job it was lent to. **Only a change is written**, so the cost of calling it on every
    /// return is one comparison. An account with no adapter — a capability shape, or one not
    /// yet reconnected — keeps what it has.
    ///
    /// **An adapter that has not yet refined its table keeps what the account has** (#354).
    /// A reconnect builds an adapter that has read nothing from its server, and its bare table
    /// would undo what an earlier one refined — archive back on an account with nowhere to
    /// archive to, until the first sync refined it away again. The end of that sync adopts.
    /// The undeclared set is the exception: there is no refinement in it to keep.
    ///
    /// A write that fails leaves the declaration in force for this run and the stored set as
    /// it was. The next reconnect tries again, and nothing here is worth failing the job
    /// that has just ended for.
    pub fn adopt_declared(&mut self) {
        let Some(adapter) = self.adapter.as_ref() else {
            return;
        };
        if *adapter.capabilities() == self.capabilities {
            return;
        }
        if !adapter.capabilities_refined() && self.capabilities != Capabilities::undeclared() {
            return;
        }
        let mut declared = adapter.capabilities().clone();
        // #288: ingest records attachment presence from now on, but not for what it already
        // holds, and sync never asks for a held envelope again — so it is owed, and until it
        // is paid `has:attachment` does not treat this account as covered. Where the debt
        // cannot be written, the row is not adopted either, so this run does not claim a
        // coverage nothing will pay for and the next reconnect sees the change again.
        if declared.records_attachments_at_ingest()
            && !self.capabilities.records_attachments_at_ingest()
            && sift_sync::ingest::owe_attachment_presence(&self.store.store).is_err()
        {
            declared.attachment_presence = self.capabilities.attachment_presence;
        }
        if declared == self.capabilities {
            return;
        }
        self.capabilities = declared;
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
pub(crate) const UNREACHABLE: &str = "the application could not be reached";

/// Why an account could not be lent an adapter: the sentence its caller is given, and the
/// class NFR-55's log and D-49's condition are decided from.
#[derive(Debug)]
pub(crate) struct Unreached {
    pub(crate) skip: diagnostics::Skip,
    pub(crate) why: String,
    /// Whether the token endpoint had granted this attempt a pair before it ended.
    pub(crate) granted: bool,
}

impl Unreached {
    /// One that ended with nothing granted.
    pub(crate) const fn new(skip: diagnostics::Skip, why: String) -> Self {
        Self {
            skip,
            why,
            granted: false,
        }
    }

    /// The same, after the token endpoint had granted a pair.
    pub(crate) const fn after_grant(skip: diagnostics::Skip, why: String) -> Self {
        Self {
            skip,
            why,
            granted: true,
        }
    }

    /// What the token endpoint did for this attempt.
    pub(crate) const fn sign_in(&self) -> SignIn {
        match self.skip {
            diagnostics::Skip::Refresh(kind) => SignIn::Failed(kind),
            _ if self.granted => SignIn::Granted,
            _ => SignIn::Unasked,
        }
    }
}

impl From<Unreached> for String {
    fn from(unreached: Unreached) -> Self {
        unreached.why
    }
}

impl OpenAccount {
    /// Whether an intent is queued that only a sync of every watched folder can free (#169).
    ///
    /// One left `Reconciling` goes out again once such a sync has read what the server did with
    /// it (D-85). One whose message is a departure D-44 holds has no identifier to go out
    /// under until such a sync settles where the message went. A store that cannot be read
    /// answers no: the ordinary poll says what is wrong with it.
    pub(crate) fn waits_on_whole_sync(&self) -> bool {
        use sift_mutations::intent::State;
        let holds = !self.capabilities.identifier_survives_a_move();
        self.queue.entries().iter().any(|q| match q.state {
            State::Reconciling => true,
            State::Pending => {
                holds
                    && matches!(
                        sift_sync::ingest::is_held_departure(&self.store.store, q.message),
                        Ok(true)
                    )
            }
            _ => false,
        })
    }

    /// Stop retrying every queued intent past L-17, and record it in the journal (D-85).
    ///
    /// The account's writes must not be held: see
    /// [`Queue::expire`](sift_mutations::queue::Queue::expire).
    ///
    /// # Errors
    /// The journal refused. The queue in memory is already right, and the next launch's first
    /// flush expires what the journal still holds as waiting.
    pub(crate) fn expire_queued(&mut self, now_millis: u64) -> Result<(), String> {
        let expired = self.queue.expire(now_millis);
        if expired.is_empty() {
            return Ok(());
        }
        crate::journal::record_settled(&self.store.journal, &expired, &self.queue)
            .map_err(|why| format!("the journal refused the expired intents: {why}"))
    }

    /// Start L-17 again for what is queued: this account's writes were held for the person, and
    /// are about to be let go (#374).
    ///
    /// Called before the hold is lifted, so a refusal here leaves the intents held rather than
    /// expiring a week's triage at the next fire.
    ///
    /// # Errors
    /// The journal refused, and nothing changed.
    pub(crate) fn restart_expiry(&mut self, now_millis: u64) -> Result<(), String> {
        let expires =
            i64::try_from(sift_mutations::intent::expiry_from(now_millis)).unwrap_or(i64::MAX);
        self.store
            .journal
            .execute(
                "UPDATE intent SET expires_millis = ?1
                 WHERE state IN ('Pending', 'Issued', 'Reconciling')",
                [expires],
            )
            .map_err(|e| format!("the journal refused to restart the queue's expiry: {e}"))?;
        self.queue.restart_expiry(now_millis);
        Ok(())
    }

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
