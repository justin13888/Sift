//! NFR-55 — where the application writes its diagnostic log, and what it may say there.
//!
//! The log itself is `sift_observe::log`: bounded by L-33, retained for L-34, and redacted by
//! construction, because nothing it accepts is text. This module is the other half — the call
//! sites NFR-55 permits, each through one of that module's typed constructors:
//!
//! - **the launch**, with D-35's core-dump readback as the shell measured it (Q-20);
//! - **D-49 condition transitions**, named by their own identifiers;
//! - **sync and flush outcomes, by class** — D-88's transient versus non-transient, D-87's
//!   throttle, D-82's cursor invalidation — never by the provider's own words, which quote
//!   addresses and folder names back;
//! - **D-93 tier changes**, by ordinal.
//!
//! **A log Sift cannot write is never a reason to stop.** Every call site records and drops
//! the answer: the work the line describes has already happened, and refusing it because the
//! disk is full would turn a missing diagnostic into a missing feature.

use crate::App;
use sift_foundation::condition::AccountCondition;
use sift_observe::log::{Event, Log, Outcome, Value, Word};
use sift_provider::adapter::Failure;
use sift_subsystem::Subsystem;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A provider failure, as the class the log records.
///
/// A refused credential and a settled refusal are both non-transient: retrying changes
/// nothing until a person acts, which is the line D-88 draws.
#[must_use]
pub const fn outcome_of(failure: Failure) -> Outcome {
    match failure {
        Failure::CursorInvalidated => Outcome::CursorInvalidated,
        Failure::Throttled { .. } => Outcome::Throttled,
        Failure::Transient => Outcome::Transient,
        Failure::Unknown => Outcome::Unknown,
        Failure::CredentialRefused | Failure::Permanent => Outcome::NonTransient,
    }
}

/// A D-49 condition's identifier as a log word.
///
/// The same identifiers [`AccountCondition::name`] gives, with `_` for `-`, because a word
/// holds no hyphen.
#[must_use]
pub const fn condition_word(condition: AccountCondition) -> Word {
    Word::new(match condition {
        AccountCondition::NeedsAuthentication => "needs_authentication",
        AccountCondition::StorageUnavailable => "storage_unavailable",
        AccountCondition::PausedByUser => "paused_by_user",
        AccountCondition::PausedByDataCap => "paused_by_data_cap",
        AccountCondition::Recovering => "recovering",
        AccountCondition::Degraded => "degraded",
        AccountCondition::Attention => "attention",
        AccountCondition::Healthy => "healthy",
    })
}

/// A sync or flush that ended outside every provider class: the store refused a write, or
/// the work panicked and was caught at D-47's boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Local {
    Store,
    Panicked,
}

impl Local {
    const fn word(self) -> Word {
        Word::new(match self {
            Self::Store => "store_failed",
            Self::Panicked => "panicked",
        })
    }
}

/// How a sync or flush ended, as the log records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    Class(Outcome),
    Local(Local),
}

impl Ended {
    const fn word(self) -> Word {
        match self {
            Self::Class(outcome) => outcome.word(),
            Self::Local(local) => local.word(),
        }
    }
}

pub(crate) fn sync_event(account: u128, ended: Ended, elapsed: Duration) -> Event {
    match ended {
        Ended::Class(outcome) => Event::sync(account, outcome, elapsed),
        // The same line `Event::sync` writes, with the one word it has no class for.
        Ended::Local(_) => Event::new(Subsystem::Sync, Word::new("sync"))
            .account(account)
            .field(Word::new("outcome"), Value::Word(ended.word()))
            .field(Word::new("elapsed"), Value::Millis(millis(elapsed))),
    }
}

pub(crate) fn flush_event(account: u128, ended: Ended, issued: usize, elapsed: Duration) -> Event {
    let issued = u64::try_from(issued).unwrap_or(u64::MAX);
    match ended {
        Ended::Class(outcome) => Event::flush(account, outcome, issued, elapsed),
        Ended::Local(_) => Event::new(Subsystem::Mutations, Word::new("flush"))
            .account(account)
            .field(Word::new("outcome"), Value::Word(ended.word()))
            .field(Word::new("issued"), Value::Count(issued))
            .field(Word::new("elapsed"), Value::Millis(millis(elapsed))),
    }
}

/// A sync's result, by class.
pub(crate) fn sync_ended<T>(result: &Result<T, sift_sync::run::RunError>) -> Option<Ended> {
    use sift_sync::run::RunError;
    match result {
        Ok(_) => Some(Ended::Class(Outcome::Ok)),
        Err(RunError::Provider { failure, .. }) => Some(Ended::Class(outcome_of(*failure))),
        Err(RunError::Store(_)) => Some(Ended::Local(Local::Store)),
        // The account was removed mid-walk: there is no account left to attribute a line to,
        // and the removal is not a failure of the sync.
        Err(RunError::Gone) => None,
    }
}

/// A flush's error, by class.
pub(crate) const fn flush_ended(error: &sift_mutations::flush::FlushError) -> Ended {
    use sift_mutations::flush::FlushError;
    match error {
        // Ordinary, and resolved by the sync that follows: a message enqueued before its
        // remote identifier arrived.
        FlushError::NotYetSynced(_) => Ended::Class(Outcome::Transient),
        FlushError::Provider { failure, .. } => Ended::Class(outcome_of(*failure)),
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// The tier as the ordinal the log records — the same one the boundary carries.
const fn tier_ordinal(tier: sift_governor::Tier) -> u8 {
    match tier {
        sift_governor::Tier::L0 => 0,
        sift_governor::Tier::L1 => 1,
        sift_governor::Tier::L2 => 2,
        sift_governor::Tier::L3 => 3,
    }
}

impl App {
    /// Open NFR-55's log in the root's `Diagnostics` directory, and record the launch with
    /// whether D-35's core dumps were disabled, as the shell measured it — Q-20's readback,
    /// in the log as well as the runtime panel.
    ///
    /// Opening applies L-34's retention to whatever the last run left.
    ///
    /// # Errors
    /// No root is open, or the directory or its current segment could not be opened. The
    /// caller reports that and carries on: the application runs without a log rather than
    /// refusing to start for want of one.
    pub fn open_diagnostic_log(&mut self, core_dumps_disabled: bool) -> Result<(), String> {
        let now = self.wall_now();
        let root = self.root.as_deref().ok_or("no container is open")?;
        let log = Log::open_default(&root.join(sift_observe::log::DIRECTORY), now)
            .map_err(|e| e.to_string())?;
        self.diagnostics = Some(log);
        self.diagnose(&Event::launch(core_dumps_disabled));
        Ok(())
    }

    /// Record one event, if the log is open. A write that fails is dropped.
    pub fn diagnose(&mut self, event: &Event) {
        let now = self.wall_now();
        if let Some(log) = self.diagnostics.as_mut() {
            let _ = log.record(now, event);
        }
    }

    /// D-49 — an account's condition changed, or was first computed (`from` is `None`).
    pub fn diagnose_condition(
        &mut self,
        account: u128,
        from: Option<AccountCondition>,
        to: AccountCondition,
    ) {
        let from = from.map_or(Word::new("none"), condition_word);
        self.diagnose(&Event::condition(account, from, condition_word(to)));
    }

    /// D-93 — the governor moved to `tier`.
    pub(crate) fn diagnose_pressure(&mut self, tier: sift_governor::Tier) {
        self.diagnose(&Event::pressure(tier_ordinal(tier)));
    }

    /// L-34 on a wheel fire that already happens, so the retention holds while nothing is
    /// being written — without a timer of the log's own, which the single scheduler forbids.
    pub(crate) fn prune_diagnostic_log(&mut self) {
        let now = self.wall_now();
        if let Some(log) = self.diagnostics.as_mut() {
            let _ = log.prune(now);
        }
    }

    /// The log, where it is open — its directory and live size, for a caller that shows them.
    #[must_use]
    pub const fn diagnostic_log(&self) -> Option<&Log> {
        self.diagnostics.as_ref()
    }

    /// Wall-clock time, from the clock the wheel reads, so a test that drives one drives both.
    fn wall_now(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(self.clock.wall_millis())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_failure_has_a_class() {
        assert_eq!(
            outcome_of(Failure::CredentialRefused),
            Outcome::NonTransient
        );
        assert_eq!(outcome_of(Failure::Permanent), Outcome::NonTransient);
        assert_eq!(
            outcome_of(Failure::Throttled {
                retry_after_millis: 5
            }),
            Outcome::Throttled
        );
        assert_eq!(outcome_of(Failure::Transient), Outcome::Transient);
        assert_eq!(outcome_of(Failure::Unknown), Outcome::Unknown);
        assert_eq!(
            outcome_of(Failure::CursorInvalidated),
            Outcome::CursorInvalidated
        );
    }

    #[test]
    fn every_condition_is_a_word_that_says_its_own_name() {
        for condition in [
            AccountCondition::NeedsAuthentication,
            AccountCondition::StorageUnavailable,
            AccountCondition::PausedByUser,
            AccountCondition::PausedByDataCap,
            AccountCondition::Recovering,
            AccountCondition::Degraded,
            AccountCondition::Attention,
            AccountCondition::Healthy,
        ] {
            assert_eq!(
                condition_word(condition).as_str(),
                condition.name().replace('-', "_")
            );
        }
    }

    #[test]
    fn a_local_ending_writes_a_line_the_log_permits() {
        for ended in [Ended::Local(Local::Store), Ended::Local(Local::Panicked)] {
            for event in [
                sync_event(7, ended, Duration::from_millis(3)),
                flush_event(7, ended, 2, Duration::from_millis(3)),
            ] {
                let mut line = String::new();
                event.format(1, &mut line);
                assert!(sift_observe::log::line_is_permitted(&line), "{line}");
            }
        }
    }
}
