//! Memory pressure, the window, and the filter engine they gate — D-93, NFR-42 — and D-49's
//! annunciator, which reads what each account is.

use crate::{AccessRefusal, App, settings};
use sift_block::engine::{Authority, Blocker};
use sift_foundation::condition::{AccountCondition, AttentionReason};
use sift_foundation::identity::LocalId;
use sift_foundation::limits::{L42_ACCOUNT_PAGE_CACHE, L48_SHARED_IMAGE_BYTES};
use sift_observe::cache::{Registry, Report};
use sift_store::account::PageCache;
use sift_subsystem::Subsystem;

/// The name the account databases' page cache reports under.
const DATABASE_CACHE: &str = "page-cache";

/// The name D-133's window of shared remote fetches reports under.
const SHARED_IMAGES: &str = "shared-images";

/// NFR-5's declared cache: every open account's database page cache, the index's included.
impl App {
    /// The page cache every open account's databases hold, as a declared cache reports.
    ///
    /// `capacity_bytes` is L-42 for each open account, `entries` is the number of accounts,
    /// and the live size and the hit and miss counts are the engine's own. `evictions` counts
    /// the governor's releases, each of which gives back every page nothing is using.
    #[must_use]
    pub fn database_cache_report(&self) -> Report {
        let sum = self.accounts.values().map(|a| a.store.page_cache()).fold(
            PageCache::default(),
            |sum, c| PageCache {
                live_bytes: sum.live_bytes + c.live_bytes,
                hits: sum.hits + c.hits,
                misses: sum.misses + c.misses,
            },
        );
        let accounts = self.accounts.len() as u64;
        Report {
            name: DATABASE_CACHE,
            owner: Subsystem::Store,
            live_bytes: sum.live_bytes,
            entries: accounts,
            capacity_bytes: accounts * L42_ACCOUNT_PAGE_CACHE,
            hits: sum.hits,
            misses: sum.misses,
            evictions: self.database_cache_releases,
        }
    }

    /// D-133's window: the bytes allowed remote fetches share, held for L-47 within L-48.
    #[must_use]
    pub fn shared_images_report(&self) -> Report {
        let shared = self.resources.shared();
        Report {
            name: SHARED_IMAGES,
            owner: Subsystem::Broker,
            live_bytes: shared.live_bytes,
            entries: shared.entries,
            capacity_bytes: L48_SHARED_IMAGE_BYTES,
            hits: shared.hits,
            misses: shared.misses,
            evictions: shared.evictions,
        }
    }

    /// Every cache this layer holds **in memory**, declared — what FR-34's residual subtracts.
    ///
    /// NFR-14's body cache is not here: its entries are on disk, and a disk figure summed into
    /// a memory residual would hide bytes that were never in memory. With no account open the
    /// database cache does not exist and is not declared, rather than declared with no budget.
    #[must_use]
    pub fn declared_caches(&self) -> Registry {
        let mut registry = Registry::new();
        registry.declare(self.shared_images_report());
        if !self.accounts.is_empty() {
            registry.declare(self.database_cache_report());
        }
        registry
    }

    /// Memory pressure's *release database memory*, on every open account.
    ///
    /// An account whose engine refuses keeps its cache and the others still release: a shed
    /// is issued and never awaited, and one account cannot hold the rest back.
    fn release_database_memory(&mut self) {
        for account in self.accounts.values() {
            let _ = account.store.release_page_cache();
        }
        self.database_cache_releases += 1;
    }
}

impl App {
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
        // A transition *down* to L0 is how the engine comes back, and only once L-19 of clear
        // signal has passed — the governor's hysteresis is what makes this a return rather than
        // the reload-on-demand D-10 bans. The caller asks `start_filter_build` for it.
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
    /// The window destruction L3 requires and the body-view destruction L2 requires are not
    /// here and cannot be: only a shell owns a window or a body view. The boundary issues each
    /// as a host callback.
    fn shed(&mut self, transition: &sift_governor::Transition) {
        // **Tokens are revoked here only at L3**, where every view holding one is destroyed.
        // L2's body views go on the shell's next turn, through D-67's tenth callback (#359),
        // and each closes its own document as it goes — so the token dies with its view, and
        // a reader that keeps its envelope says why its body went. Revoking here instead would
        // leave, until that turn, a live document whose every resource request answers
        // `Revoked` and whose "Load images" button fails with no reason the shell can state.
        //
        // L2's *release database memory* and *shrink the search index cache* are one release:
        // the index's pages are in each account's page cache (L-42), so giving that back gives
        // back both. Keyed on the governor's own list, so only a climb releases — a step down
        // sheds nothing — and L3 arriving after L2 releases again, which is the cache's floor.
        //
        // L2's last target, parsed-MIME, is not held by this layer yet. That is stated rather
        // than hidden: the tier is real and that release is outstanding.
        if transition.sheds.contains(&Subsystem::Store) {
            self.release_database_memory();
        }
        // L1's *drop rendered-body caches*: the shared remote fetches (D-133). A document
        // still reading one keeps what it has not had yet, and nothing else is kept.
        if transition.sheds.contains(&Subsystem::Broker) {
            self.resources.release_shared();
        }
        // Both tiers destroy the views, so a document on its way to one is given up at its next
        // stage (D-92). A view opened afterwards asks again.
        if transition.sheds.contains(&Subsystem::Bodyview)
            || transition.sheds.contains(&Subsystem::Shell)
        {
            self.abandon_documents();
        }
        if transition.to == sift_governor::Tier::L3 {
            self.resources.shed();
        }
        // NFR-42's forty megabytes go at the first tier that is not steady state. The window
        // may well stay open, and that is D-10's stated case: the authority is absent, so
        // every remote fetch is refused and the reason names the shed.
        if transition.to.releases_filter_engine() {
            self.filter = Authority::Absent;
        }
    }

    /// Tell the layer whether a window exists — FR-25, and NFR-42's eviction policy.
    ///
    /// A method rather than only the field, because the last window closing is when the filter
    /// engine is released: a shell that only wrote the flag would leave forty megabytes
    /// resident with no body view to use them. A window opening is when it is built, which the
    /// caller does next through [`App::start_filter_build`].
    pub fn set_window_present(&mut self, present: bool) {
        self.has_window = present;
        if !present {
            // No body view is left to draw them, and the resident state holds no cache for a
            // window that is not there.
            self.resources.release_shared();
        }
        self.reconcile_filter_engine();
    }

    /// Whether D-10's authority is loaded — FR-34 shows it, and a test asserts the lifecycle.
    #[must_use]
    pub const fn filter_engine_loaded(&self) -> bool {
        self.filter.is_loaded()
    }

    /// Release the filter engine where it may no longer be held.
    ///
    /// **One predicate decides both directions**, `Governor::filter_engine_may_return`: held
    /// while a window is open at L0, absent otherwise. This is the half that only ever
    /// releases, so it costs a comparison and may be called anywhere; the half that loads is
    /// [`App::start_filter_build`], because loading is a list parse and is never done here.
    ///
    /// Called where the answer can change and again before a body renders or a resource is
    /// answered, so a caller that wrote `has_window` directly is still decided correctly.
    pub(crate) fn reconcile_filter_engine(&mut self) {
        if !self.governor.filter_engine_may_return(self.has_window) {
            self.filter = Authority::Absent;
        }
    }

    /// Whether the filter engine should be built now, and claim the build if so.
    ///
    /// **`true` obliges the caller to build [`Blocker::bundled`] with nothing of the
    /// application held, and to hand the result to [`App::finish_filter_build`]** — also where
    /// the build failed. It is D-19's blocking pool's work: with every list bundled it is a
    /// quarter of a second, and a window opening must not wait for it. Asked wherever a window
    /// opens or the governor may have returned to L0, under the hold that made the change, so
    /// there is no moment at which the engine is wanted and nobody is building it.
    ///
    /// **One at a time.** A window closed and opened again while a build is out is served by
    /// that build, because the lists are the binary's and every build of them is the same.
    pub fn start_filter_build(&mut self) -> bool {
        let wanted = self.governor.filter_engine_may_return(self.has_window)
            && !self.filter.is_loaded()
            && !self.filter_building;
        if wanted {
            self.filter_building = true;
        }
        wanted
    }

    /// Install what a build came to, where it is still wanted, and answer the readers waiting
    /// to hear whether their bodies change.
    ///
    /// **Decided by the same predicate as everything else, at the moment it arrives**: a build
    /// that comes back after the last window closed, or after pressure shed the engine, is
    /// discarded. `None` is a build that failed; the engine stays absent, which denies, and
    /// the next call to [`App::start_filter_build`] asks for another.
    ///
    /// Returns the engine that was not installed, for the caller to drop with nothing held.
    pub fn finish_filter_build(&mut self, built: Option<Box<Blocker>>) -> Option<Box<Blocker>> {
        self.filter_building = false;
        let wanted =
            self.governor.filter_engine_may_return(self.has_window) && !self.filter.is_loaded();
        let discarded = match built {
            Some(engine) if wanted => {
                self.filter = Authority::Loaded(engine);
                None
            }
            other => other,
        };
        self.answer_waiting_for_engine();
        discarded
    }

    /// Build the filter engine here and now, where it is wanted.
    ///
    /// For a caller with no shell's loop to keep free: the scripted harness, and the tests.
    pub fn build_filter_engine(&mut self) {
        if self.start_filter_build() {
            let _ = self.finish_filter_build(Some(Box::new(Blocker::bundled())));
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

        if attention(account).is_some() {
            applicable.push(AccountCondition::Attention);
        }

        Ok(AccountCondition::resolve(&applicable))
    }

    /// Why an account needs attention, whatever its condition: one that ranks higher hides
    /// *attention* and not what raised it. `None` where nothing did.
    ///
    /// # Errors
    /// There is no such account.
    pub fn attention_of(&mut self, name: &str) -> Result<Option<AttentionReason>, String> {
        Ok(attention(self.account(name)?))
    }

    /// The one condition the annunciator draws, across every account, with what the surface
    /// drawing it says and offers beside it.
    pub fn annunciator(&mut self) -> Annunciator {
        let names: Vec<String> = self
            .account_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let conditions: Vec<(&String, AccountCondition)> = names
            .iter()
            .filter_map(|n| Some((n, self.condition_of(n).ok()?)))
            .collect();
        let condition =
            AccountCondition::resolve(&conditions.iter().map(|(_, c)| *c).collect::<Vec<_>>());
        let affected: Vec<&String> = conditions
            .iter()
            .filter(|(_, c)| *c == condition)
            .map(|(n, _)| *n)
            .collect();
        let attention = if condition == AccountCondition::Attention {
            AttentionReason::across(
                affected
                    .iter()
                    .filter_map(|n| self.attention_of(n).ok().flatten()),
            )
        } else {
            None
        };
        let paused = names.iter().filter(|n| self.is_paused(n)).count();
        Annunciator {
            condition,
            accounts: affected.len(),
            attention,
            offers_pause: names.is_empty() || paused < names.len(),
            offers_resume: paused > 0,
        }
    }
}

/// D-49's one badge, and D-95's pause gesture beside it, across every account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Annunciator {
    /// The highest-precedence condition of any account.
    pub condition: AccountCondition,
    /// How many accounts are in it.
    pub accounts: usize,
    /// Every reason those accounts need attention, where that is the condition.
    pub attention: Option<AttentionReason>,
    /// Whether pausing everything would change something. Also true with no account, because
    /// FR-22's surface always holds one of the two.
    pub offers_pause: bool,
    /// Whether resuming everything would change something. Both are true where some accounts are
    /// paused and some are not, which is the state D-95 says must not be rounded to either.
    pub offers_resume: bool,
}

/// What raises *attention* on `account`.
///
/// Held counts the whole queue, as [`App::held`] does: a change that stopped cannot be sent by
/// trying it again either, until writes are allowed.
fn attention(account: &crate::OpenAccount) -> Option<AttentionReason> {
    let failed = account
        .queue
        .entries()
        .iter()
        .any(|e| e.state.needs_attention());
    AttentionReason::of(failed, !account.writes_enabled && !account.queue.is_empty())
}
