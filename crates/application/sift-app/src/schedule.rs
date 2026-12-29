//! D-25's one wheel: arming every account's periodic work on it, and the cheap half of a fire.

use crate::{App, NewMail, OpenAccount, reach::AnswerWait};
use sift_foundation::identity::AccountId;
use sift_scheduler::clock::Monotonic;
use std::collections::BTreeMap;

impl App {
    /// Arm every account's periodic obligations on the one wheel.
    ///
    /// **Aligned, and both kinds on the same instant.** The poll and the flush for one
    /// account land in one bucket, and every account's land on the same wall-clock multiple,
    /// so five accounts at idle cost the fires of one. That is D-94's arithmetic made real:
    /// an additional account is free as long as its work joins a fire that already exists.
    ///
    /// **In Minimal the poll is every L-46 and the flush is not** (#169): a mutation still goes
    /// out at the next fire, and a fire with nothing queued reaches no network. An account not
    /// yet polled in the current L-46 interval is polled at the next fire, so a launch, a wake
    /// from sleep past an aligned instant, or a path that came back waits a minute rather than
    /// a quarter of an hour.
    ///
    /// **An account whose polls go unanswered is polled later** (D-137): never sooner than the
    /// tier's own poll, and on an instant the flush already fires at. Behind a captive portal it
    /// is not: L-28 has the account's own operation reattempted every minute there. A flush that
    /// goes unanswered waits too, but is armed as ever: its fire is what the rest joins, and
    /// expires the queue (L-17). [`App::flush_held`]'s first step is what sends nothing.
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
        let next_poll = self.next_minimal_poll(deadline);
        let wall = self.clock.wall_millis();
        let tier = self.network;
        for account in self.accounts.values_mut() {
            let poll = poll_deadline(account, tier, deadline, next_poll, wall);
            let timer = self.wheel.arm(poll, Some(account.id), Work::Sync);
            account.poll_timer = Some(timer);
            self.armed.push(timer);
            self.armed.push(
                self.wheel
                    .arm(deadline, Some(account.id), Work::FlushMutations),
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

    /// Move `id`'s poll to where its wait now puts it, leaving everything else on the wheel
    /// where it is — another account's work may be due already, and is not put off for this.
    ///
    /// Nothing where the wheel holds no periodic work: a sync outside it schedules nothing.
    fn rearm_poll(&mut self, id: AccountId) {
        use sift_scheduler::wheel::Work;
        if self.armed.is_empty() {
            return;
        }
        let deadline = sift_scheduler::clock::next_aligned(
            self.clock.as_ref(),
            sift_foundation::limits::L30_SYNC_POLL,
        );
        let next_poll = self.next_minimal_poll(deadline);
        let wall = self.clock.wall_millis();
        let tier = self.network;
        let Some(account) = self.accounts.values_mut().find(|a| a.id == id) else {
            return;
        };
        if let Some(timer) = account.poll_timer.take() {
            self.wheel.cancel(timer);
        }
        let poll = poll_deadline(account, tier, deadline, next_poll, wall);
        let timer = self.wheel.arm(poll, Some(id), Work::Sync);
        account.poll_timer = Some(timer);
        self.armed.push(timer);
    }

    /// The wheel's poll of `id` was not answered: put the next one off, by L-24's curve (D-137).
    pub(crate) fn poll_unanswered(&mut self, id: AccountId) {
        let wall = self.clock.wall_millis();
        let Some(account) = self.by_id(id) else {
            return;
        };
        account.poll_wait.failed(wall, jitter());
        if account.poll_wait.holds() {
            self.rearm_poll(id);
        }
    }

    /// The wheel's flush of `id` was not answered: put the next one off, by the same curve.
    pub(crate) fn flush_unanswered(&mut self, id: AccountId) {
        let wall = self.clock.wall_millis();
        if let Some(account) = self.by_id(id) {
            account.flush_wait.failed(wall, jitter());
        }
    }

    /// `id`'s server answered: its next poll and its next flush are the ordinary ones.
    pub(crate) fn end_waits(&mut self, id: AccountId) {
        let held = self.by_id(id).is_some_and(|a| {
            a.flush_wait = AnswerWait::default();
            a.went_unanswered = false;
            std::mem::take(&mut a.poll_wait).holds()
        });
        if held {
            self.rearm_poll(id);
        }
    }

    /// The network path changed, so how the servers behaved over the last one says nothing
    /// about this one: every account whose last poll went unanswered is polled at the wheel's
    /// next fire, and none's flush waits.
    ///
    /// In Minimal too, where that poll counted for its L-46 interval: it brought nothing back,
    /// so the interval's poll is still owed. An account whose last poll was answered keeps its
    /// interval, or moving between two metered networks would spend NFR-31's budget.
    pub(crate) fn end_all_waits(&mut self) {
        let minimal = self.network.polls_inbox_only();
        let mut moved = Vec::new();
        for account in self.accounts.values_mut() {
            account.flush_wait = AnswerWait::default();
            account.went_unanswered = false;
            let wait = std::mem::take(&mut account.poll_wait);
            if !wait.unanswered() {
                continue;
            }
            let owed = account.polled.take().is_some() && minimal;
            if owed || wait.holds() {
                moved.push(account.id);
            }
        }
        for id in moved {
            self.rearm_poll(id);
        }
    }

    /// When an account already polled in this interval is polled next: `deadline`, the wheel's
    /// ordinary aligned instant, or in Minimal the next multiple of L-46.
    ///
    /// Where the two are one instant, `deadline` itself: they were read from the clock a moment
    /// apart, and a poll that landed in the bucket beside its flush would be a second wakeup.
    fn next_minimal_poll(
        &self,
        deadline: sift_scheduler::clock::Monotonic,
    ) -> sift_scheduler::clock::Monotonic {
        use sift_foundation::limits::{L31_WHEEL_SLACK, L46_MINIMAL_POLL};
        if !self.network.polls_inbox_only() {
            return deadline;
        }
        let aligned = sift_scheduler::clock::next_aligned(self.clock.as_ref(), L46_MINIMAL_POLL);
        if aligned.since(deadline) < L31_WHEEL_SLACK {
            deadline
        } else {
            aligned
        }
    }

    /// Record that this fire polls the accounts `due` names, for L-46's interval.
    ///
    /// Not over a path with nothing behind it, and not for a paused account: neither is
    /// polled, and the interval is still owed when the path or the person comes back.
    fn mark_polled(&mut self, due: &[Due]) {
        use sift_net::tier::Tier;
        if matches!(self.network, Tier::OfflineNoPath | Tier::OfflinePortal) {
            return;
        }
        let wall = self.clock.wall_millis();
        let polled: Vec<String> = self
            .accounts
            .iter()
            .filter(|(name, a)| due.contains(&Due::Sync(a.id)) && !self.is_paused(name))
            .map(|(name, _)| name.clone())
            .collect();
        for name in polled {
            if let Some(account) = self.accounts.get_mut(&name) {
                account.polled = Some(wall);
            }
        }
    }

    /// Poll `id` at the wheel's next fire, whatever its L-46 interval says.
    ///
    /// Re-armed here because the fire asking has already armed the poll for the next interval.
    /// Nothing to do outside Minimal, where the next fire polls anyway, or for an account
    /// already owed one.
    pub(crate) fn owe_poll(&mut self, id: AccountId) {
        let owed = self.by_id(id).is_some_and(|a| a.polled.take().is_some());
        if owed && self.network.polls_inbox_only() && !self.armed.is_empty() {
            self.arm_periodic();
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
        // D-134's releases here too: letting go is a flag and a wake, and a document's images
        // must not wait behind an account's round trip as well.
        for entry in fired.iter().filter(|e| e.kind == Work::ImageRelease) {
            self.release_images(entry.id);
        }
        let due: Vec<Due> = fired
            .into_iter()
            .filter_map(|entry| {
                let account = entry.account?;
                match entry.kind {
                    Work::Sync => Some(Due::Sync(account)),
                    Work::FlushMutations => Some(Due::Flush(account)),
                    // The remaining kinds are armed by the paths that own them — a watch
                    // renewal by the provider that holds the watch. Firing them from here
                    // would be this function deciding policy it does not own.
                    _ => None,
                }
            })
            .collect();
        // A ring's sync (#176) landing in the same window as the poll is one sync, not two:
        // the second would walk a delta the first has just emptied.
        let mut due = due;
        let mut seen = std::collections::BTreeSet::new();
        due.retain(|d| seen.insert(*d));
        // D-80's rebuild rides the fire that reached the account rather than arming one of its
        // own, and goes ahead of the account's sync so search stops saying so sooner. Asked of
        // the store on each fire rather than latched at open, so a rebuild that failed is
        // owed again and one that finished is never repeated.
        let reindex: Vec<Due> = due
            .iter()
            .filter_map(|d| match d {
                Due::Sync(id) => self.index_owed(*id).then_some(Due::Reindex(*id)),
                _ => None,
            })
            .collect();
        due.splice(0..0, reindex);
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
        // L-47 the same way: a request expires what it finds, and this is for the bytes no
        // later request comes to find.
        self.resources.expire_shared(std::time::Instant::now());

        self.mark_polled(&due);
        self.arm_periodic();
        due
    }

    /// Whether `id`'s full-text index owes D-80's rebuild: built by a reading other than the
    /// running one, or declared another way (#380). A store that cannot say is not rebuilt on the
    /// strength of it.
    pub(crate) fn index_owed(&self, id: AccountId) -> bool {
        self.accounts
            .values()
            .find(|a| a.id == id)
            .is_some_and(|a| matches!(sift_store::text::owed(&a.store.store), Ok(true)))
    }

    /// Whether `id`'s full-text index was built by a reading other than the running one, so a
    /// search of its text may miss a match. One only declared another way misses none.
    pub(crate) fn index_stale(&self, id: AccountId) -> bool {
        self.accounts
            .values()
            .find(|a| a.id == id)
            .is_some_and(|a| matches!(sift_store::text::stale(&a.store.store), Ok(true)))
    }

    /// One L-44 step of D-80's rebuild of `id`'s index from its own stored text (#339). `None`
    /// where the account is no longer open.
    pub(crate) fn reindex(
        &mut self,
        id: AccountId,
    ) -> Option<Result<sift_store::text::Rebuild, String>> {
        let account = self.by_id(id)?;
        Some(sift_store::text::rebuild_step(&account.store.store).map_err(|e| e.to_string()))
    }
}

/// When `account` is polled next: at `deadline`, the wheel's next aligned instant; at
/// `next_poll`, where it has been polled in this L-46 interval already; and in either case not
/// before its wait is over (D-137) — except behind a captive portal, where no wait applies and
/// the ordinary instant is L-28's reattempt.
///
/// The wait is added to `deadline` in whole L-30 steps, so the poll lands on an instant the
/// flush fires at.
fn poll_deadline(
    account: &OpenAccount,
    tier: sift_net::tier::Tier,
    deadline: Monotonic,
    next_poll: Monotonic,
    wall_millis: u64,
) -> Monotonic {
    let interval = sift_foundation::limits::L46_MINIMAL_POLL.as_millis();
    let polled = account
        .polled
        .is_some_and(|at| u128::from(at) / interval == u128::from(wall_millis) / interval);
    let poll = if polled { next_poll } else { deadline };
    if tier == sift_net::tier::Tier::OfflinePortal {
        return poll;
    }
    let past = u32::try_from(account.poll_wait.past_next(wall_millis)).unwrap_or(u32::MAX);
    poll.max(deadline.after(sift_foundation::limits::L30_SYNC_POLL.saturating_mul(past)))
}

/// Where in L-24's spread one wait falls. Where the platform has no randomness to give, the
/// middle of it: the wait is what matters, and the spread only parts accounts that failed
/// together.
fn jitter() -> u64 {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_or(1000, |()| u64::from_ne_bytes(bytes))
}

/// One account's work that a wheel fire found due — [`App::begin_fire`]'s output.
///
/// By identity rather than by label, because the work may run after the account it names was
/// renamed or removed, and an identity is the one thing that cannot come to mean a different
/// account in the meantime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Due {
    Sync(AccountId),
    Flush(AccountId),
    /// The account's full-text index was built by another reading of text, and is rebuilt
    /// from its own stored text (D-80), one L-44 step per hold. Store work only: no provider
    /// is reached.
    Reindex(AccountId),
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
    /// Accounts whose full-text index this fire finished rebuilding under the running reading
    /// (D-80) — swapped in and the replaced one discarded, rather than only stepped.
    pub reindexed: Vec<String>,
    /// How many intents each mutation batch this fire's flushes issued carried, in the order
    /// they went out — the batches one fire drains back to back (#317). A batch that issued
    /// nothing is not one.
    pub batches: Vec<usize>,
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
    /// D-38's reconciliation notices from this fire's flushes: an intent the provider refused,
    /// and how many messages it did not take effect on. Carried out for the reason `new_mail`
    /// is — the refusal has settled, and nothing afterwards says it happened.
    pub notices: Vec<sift_foundation::state::State>,
    /// The D-44 digests `new_mail` has announced in this fire, and which account announced
    /// each — FR-23's cross-account comparison. Held for one fire and no longer, so it is
    /// bounded by what one fire brings in and writes nothing durable.
    pub(crate) announced: BTreeMap<(u32, Vec<u8>), AccountId>,
}
