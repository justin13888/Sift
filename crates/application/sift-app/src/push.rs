//! Change streams: which accounts hold one, and what a ring arms — #176.
//!
//! # The shape
//!
//! An account whose provider declares an event stream ([`PushMechanism::EventStream`]) has
//! its stream held by **an adapter of its own**, built for the stream and nothing else: the
//! stream blocks for as long as the server withholds its answer (L-40), and the adapter a sync
//! is lent could not be lent while it did. The hold runs on a thread the boundary starts —
//! blocked in a socket read, it takes no wakeups — and its outcome comes back here.
//!
//! **A ring is not a sync.** It arms the account's ordinary sync on D-25's one wheel, now, and
//! the wheel's fire does the rest: the same delta, the same store steps, the same report as a
//! poll. There is no per-account loop: a stream is opened only from a wheel fire, and held
//! once — after it rings or ends, the next fire decides whether to hold it again.
//!
//! **The poll carries on.** A held stream adds latency, never mail: the L-30 poll is armed for
//! every account whether or not its stream is held, so a stream the network dropped silently,
//! one the server refused, or one never held at all costs the minute the poll takes and
//! nothing else.
//!
//! # What bounds it
//!
//! - **Threads and connections:** one stream per account at most, held from its opening until
//!   its thread reports back, and never more than L-23 leaves once every account's own
//!   conversation and one for on-demand work are counted.
//! - **Rate:** an account's stream is opened at most once per L-30. A server that rings at once
//!   on every hold rings at most once a minute, so a ring can at most double the poll.
//! - **Failure:** a stream that ended in under L-30 without a change is a failure, and each
//!   one in a row doubles the wait before the next opening, to L-24's cap — no retry storm,
//!   on wake or otherwise (NFR-38). A delay the provider stated is a floor under that wait,
//!   never shortened by it (D-87). One a server has settled it does not offer is not opened
//!   again this run.
//! - **The path:** nothing is opened with no path, or where the tier does not prefer push —
//!   cellular, a paused account, or a paused tier (the network-conditions table).

use crate::{App, Credentials, container, signin};
use sift_foundation::identity::AccountId;
use sift_foundation::limits::{L23_CONNECTIONS, L24_BACKOFF_CAP, L30_SYNC_POLL};
use sift_provider::adapter::{Failure, RemoteFolderId};
use sift_provider::capability::PushMechanism;
use sift_scheduler::clock::Monotonic;
use std::collections::{BTreeMap, BTreeSet};

/// The application's record of its change streams.
#[derive(Debug, Default)]
pub(crate) struct Streams {
    /// Accounts whose stream is out on a thread, from its opening until the thread reports
    /// back — whatever became of the account meanwhile. What bounds the threads.
    held: BTreeSet<AccountId>,
    /// When each account's stream was last opened, on the wheel's clock.
    opened: BTreeMap<AccountId, Monotonic>,
    /// Consecutive streams that ended early without a change, per account.
    failures: BTreeMap<AccountId, u32>,
    /// The earliest a throttled account's stream may be opened again: the delay the provider
    /// stated, which D-87 treats as a floor under the backoff, never as a replacement for it.
    throttled: BTreeMap<AccountId, Monotonic>,
    /// Accounts whose server settled that it offers them no stream. Not opened again this
    /// run; a relaunch asks again.
    settled: BTreeSet<AccountId>,
}

impl Streams {
    /// Forget every account not in `live` that has no stream out — so the record is bounded by
    /// the accounts, not by how many have come and gone.
    fn prune(&mut self, live: &BTreeSet<AccountId>) {
        let keep = |id: &AccountId| live.contains(id);
        self.opened.retain(|id, _| keep(id));
        self.failures.retain(|id, _| keep(id));
        self.throttled.retain(|id, _| keep(id));
        self.settled.retain(keep);
    }

    /// The earliest an account's stream may be opened again: L-30 after the last opening,
    /// doubled for each failure in a row, to L-24's cap — and never before a delay the
    /// provider stated (D-87), whichever is later.
    fn not_before(&self, id: AccountId) -> Option<Monotonic> {
        let opened = *self.opened.get(&id)?;
        let failures = self.failures.get(&id).copied().unwrap_or(0).min(16);
        let wait = L30_SYNC_POLL
            .saturating_mul(1 << failures)
            .min(L24_BACKOFF_CAP.max(L30_SYNC_POLL));
        let backoff = opened.after(wait);
        Some(
            self.throttled
                .get(&id)
                .map_or(backoff, |&floor| backoff.max(floor)),
        )
    }

    /// How many streams are out on threads.
    #[must_use]
    pub(crate) fn held(&self) -> usize {
        self.held.len()
    }
}

/// One stream to hold: everything the released step needs, and nothing of the application.
///
/// Built under the hold by [`App::streams_to_open`]; [`Opening::hold`] runs with the
/// application let go of, for as long as the stream is held.
pub struct Opening {
    id: AccountId,
    descriptor: &'static sift_registry::Descriptor,
    server: container::Server,
    store: Credentials,
    connect: signin::ServerConnect,
    folders: Vec<RemoteFolderId>,
}

impl core::fmt::Debug for Opening {
    // The server and user name are the person's; the identity is what a reader needs.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Opening")
            .field("account", &self.id)
            .finish_non_exhaustive()
    }
}

/// What one hold came to — handed back to [`App::stream_ended`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rang {
    account: AccountId,
    outcome: Result<(), Failure>,
}

impl Rang {
    /// A hold that never began: the thread to run it could not be started.
    #[must_use]
    pub const fn not_held(account: AccountId) -> Self {
        Self {
            account,
            outcome: Err(Failure::Transient),
        }
    }

    /// Whether the stream reported a change.
    #[must_use]
    pub const fn rang(&self) -> bool {
        self.outcome.is_ok()
    }
}

impl Opening {
    /// The account the stream belongs to.
    #[must_use]
    pub const fn account(&self) -> AccountId {
        self.id
    }

    /// The released step: read the password, build an adapter for the stream alone, and hold
    /// it once. **Blocks** until the server reports a change or the hold ends — up to L-40.
    ///
    /// The password is read from the credential store here, as a reconnect reads it, and held
    /// only by the adapter, for as long as the hold lasts.
    #[must_use]
    pub fn hold(self) -> Rang {
        use sift_credentials::store::CredentialStore as _;
        let outcome = self
            .store
            .read(self.id, sift_credentials::store::Item::Password)
            .map_err(|_| Failure::Transient)
            .and_then(|password| {
                (self.connect)(
                    self.descriptor,
                    &self.server.address,
                    &self.server.username,
                    &password,
                )
                .map_err(|_| Failure::Transient)
            })
            .and_then(|adapter| adapter.watch(&self.folders).map_err(|e| e.failure));
        Rang {
            account: self.id,
            outcome,
        }
    }
}

impl App {
    /// The streams to open now, each marked held — the held step a wheel fire takes after its
    /// work. The caller runs each [`Opening::hold`] with the application let go of, and hands
    /// what it came to back to [`App::stream_ended`] — **exactly once per opening**, or the
    /// account's stream is never opened again.
    ///
    /// Empty with no path, where the tier does not prefer push, and once L-23's budget is
    /// spent; and for each account that is paused, refused, poll-only, signed in by anything
    /// but a password, already holding one, or inside the wait the last one left.
    pub fn streams_to_open(&mut self) -> Vec<Opening> {
        let live: BTreeSet<AccountId> = self.accounts.values().map(|a| a.id).collect();
        self.streams.prune(&live);
        let link = self.observed.as_ref().map(|c| c.link);
        let preferred = link.is_some_and(|link| self.network.prefer_push(link));
        if !self.network_up() || !preferred {
            return Vec::new();
        }
        // Every account's own conversation, and one for on-demand work, come first.
        let budget = usize::try_from(L23_CONNECTIONS)
            .unwrap_or(usize::MAX)
            .saturating_sub(self.accounts.len() + 1);
        let now = self.clock.monotonic();
        let names: Vec<String> = self.accounts.keys().cloned().collect();
        let mut openings = Vec::new();
        for name in names {
            if self.streams.held() >= budget {
                break;
            }
            if self.is_paused(&name) {
                continue;
            }
            let Some(account) = self.accounts.get(&name) else {
                continue;
            };
            let id = account.id;
            if account.capabilities.push != PushMechanism::EventStream
                || account.may_send(&name).is_err()
                || self.streams.held.contains(&id)
                || self.streams.settled.contains(&id)
                || self.streams.not_before(id).is_some_and(|at| now < at)
            {
                continue;
            }
            let Some(server) = account.server.clone() else {
                continue;
            };
            let Some(descriptor) = sift_registry::by_persisted(&account.kind)
                .filter(|d| d.authentication == sift_registry::Authentication::Password)
            else {
                continue;
            };
            let folders = sift_sync::ingest::watched_folders(&account.store.store)
                .map(|f| f.into_iter().map(|(_, remote)| remote).collect())
                .unwrap_or_default();
            self.streams.held.insert(id);
            self.streams.opened.insert(id, now);
            openings.push(Opening {
                id,
                descriptor,
                server,
                store: self.credentials.clone(),
                connect: self.server_connect.clone(),
                folders,
            });
        }
        openings
    }

    /// A stream's hold came to `rang` — the held step its thread takes when it returns.
    ///
    /// **A change arms the account's sync on the wheel, now**, and answers `true`: the caller
    /// brings the platform timer forward to it, as a read dwell does. Nothing is armed for an
    /// account removed or paused meanwhile, and nothing for a stream that did not ring — the
    /// poll is still armed, and the next fire decides whether to hold the stream again.
    pub fn stream_ended(&mut self, rang: Rang) -> bool {
        use sift_scheduler::wheel::Work;
        let id = rang.account;
        self.streams.held.remove(&id);
        let now = self.clock.monotonic();
        // A stated delay is a floor under the next opening however the hold is counted below
        // (D-87); any other outcome clears one an earlier hold left.
        match rang.outcome {
            Err(Failure::Throttled { retry_after_millis }) => {
                // Saturating, not `after`: the delay is the server's number, and its nanoseconds
                // can exceed what `after` narrows to without wrapping into an earlier instant.
                let nanos =
                    u64::try_from(core::time::Duration::from_millis(retry_after_millis).as_nanos())
                        .unwrap_or(u64::MAX);
                self.streams
                    .throttled
                    .insert(id, Monotonic(now.0.saturating_add(nanos)));
            }
            _ => {
                self.streams.throttled.remove(&id);
            }
        }
        let lasted = self
            .streams
            .opened
            .get(&id)
            .map_or(core::time::Duration::ZERO, |at| now.since(*at));
        match rang.outcome {
            Ok(()) => {
                self.streams.failures.remove(&id);
            }
            // Settled by the server: it has no stream for this account.
            Err(Failure::Permanent) => {
                self.streams.settled.insert(id);
                return false;
            }
            // Held a good while and ended with nothing to say — the hold running out, or a
            // server closing an idle stream. Not a failure.
            Err(_) if lasted >= L30_SYNC_POLL => {
                self.streams.failures.remove(&id);
                return false;
            }
            Err(_) => {
                *self.streams.failures.entry(id).or_default() += 1;
                return false;
            }
        }
        let paused = self
            .accounts
            .iter()
            .find(|(_, a)| a.id == id)
            .map(|(name, _)| self.is_paused(name));
        if paused != Some(false) {
            return false;
        }
        self.wheel.arm(now, Some(id), Work::Sync);
        true
    }
}
