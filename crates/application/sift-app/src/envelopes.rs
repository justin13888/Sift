//! NFR-52 — each account's envelopes and their index, reported and held at their budget (#290).
//!
//! # The budget
//!
//! `index.envelope-budget-bytes`, defaulting to L-20, **per account**: D-53 makes it the sole
//! bound on an account's first sync, and an account's store is its own database. The store
//! measures itself ([`sift_sync::budget`]); this is where the setting is read, the figure
//! reported, and the pass run.
//!
//! # Where it binds
//!
//! **A sync's backfill stops at it**, through the budget [`crate::sync`]'s hold hands the
//! driver. **Everything else that adds mail — a delivery, a recovery, a server-search hit
//! taken in — is evicted oldest-first** by the pass after that account's sync's store step,
//! beside D-102's body-cache pass, so it rides the wheel's fire that reached the account and
//! never a loop of its own. Whatever the queue still names, and the message open in a reader,
//! is spared, and what that leaves over the budget is reported rather than hidden.
//!
//! An evicted message is an ordinary server-search hit afterwards (FR-21), and taken in again
//! it is *discovered*, which FR-23 never announces (D-102).

use crate::App;
use sift_foundation::identity::{AccountId, LocalId};
use sift_observe::cache::Report;
use sift_subsystem::Subsystem;
use sift_sync::budget::{self, Evicted};
use std::collections::BTreeSet;

/// What the budget answers to in a report.
pub const NAME: &str = "envelope-index";

impl App {
    /// One account's envelopes and index, in the report every declared cache gives: live
    /// bytes, messages held, the configured budget, and how many messages NFR-52 has evicted
    /// from it since the process started. A disk figure, like the body cache's.
    ///
    /// `None` where there is no such account.
    #[must_use]
    pub fn envelope_report(&self, name: &str) -> Option<Report> {
        let account = self.accounts.get(name)?;
        let store = &account.store.store;
        Some(Report {
            name: NAME,
            owner: Subsystem::Index,
            live_bytes: budget::envelope_bytes(store).unwrap_or(0),
            entries: budget::messages_held(store).unwrap_or(0),
            capacity_bytes: self.envelope_budget(),
            hits: 0,
            misses: 0,
            evictions: account.envelope_evictions,
        })
    }

    /// NFR-52's budget, per account, as configured. Never under L-20's floor: a value stored
    /// under it — by a build that did not refuse one, or past the settings surface — is read
    /// as the floor rather than evicting nearly everything ([`crate::settings::admit`]).
    pub(crate) fn envelope_budget(&self) -> u64 {
        let configured = match self.setting(crate::settings::ENVELOPE_BUDGET) {
            Ok(crate::settings::Value::Number(n)) => n.max(0).unsigned_abs(),
            _ => sift_foundation::limits::L20_ENVELOPE_INDEX_BUDGET,
        };
        configured.max(sift_foundation::limits::L20_ENVELOPE_INDEX_BUDGET_FLOOR)
    }

    /// NFR-52's pass over one account, as its sync's store step runs it.
    pub(crate) fn tend_envelopes(&mut self, id: AccountId) -> Evicted {
        let budget = self.envelope_budget();
        self.tend_envelopes_under(id, budget)
    }

    /// [`Self::tend_envelopes`] against a given budget.
    ///
    /// A pass the store refuses evicts nothing — the deletes are one transaction — and the
    /// next sync's pass tries again.
    pub(crate) fn tend_envelopes_under(&mut self, id: AccountId, budget: u64) -> Evicted {
        let open = self.open_message;
        let Some(account) = self.by_id(id) else {
            return Evicted::default();
        };
        let spared: BTreeSet<LocalId> = account
            .queue
            .entries()
            .iter()
            .filter(|q| q.state != sift_mutations::intent::State::Settled)
            .map(|q| q.message)
            .chain(open)
            .collect();
        let evicted =
            budget::evict_oldest(&mut account.store.store, budget, &spared).unwrap_or_default();
        account.envelope_evictions += evicted.messages as u64;
        evicted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(app: &mut App, sql: &str) -> i64 {
        app.account("mail")
            .expect("open")
            .store
            .store
            .query_row(sql, [], |r| r.get(0))
            .expect("count")
    }

    #[test]
    fn an_account_reports_its_envelopes_against_l20() {
        let mut app = App::new();
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        let held = count(&mut app, "SELECT count(*) FROM message");
        assert!(held > 0, "the corpus synced nothing");

        let report = app.envelope_report("mail").expect("a report");
        assert_eq!(report.name, NAME);
        assert_eq!(
            report.capacity_bytes,
            sift_foundation::limits::L20_ENVELOPE_INDEX_BUDGET
        );
        assert_eq!(report.entries, held.unsigned_abs());
        assert!(report.live_bytes > 0, "the live size is reported");
        assert!(report.is_bounded() && report.within_budget());
        assert_eq!(report.evictions, 0, "the sync's own pass had nothing to do");
        assert!(app.envelope_report("nobody").is_none());
    }

    #[test]
    fn a_budget_under_the_floor_is_refused_and_the_floor_is_kept() {
        use sift_foundation::limits::{L20_ENVELOPE_INDEX_BUDGET, L20_ENVELOPE_INDEX_BUDGET_FLOOR};
        // A setting lives in a container.
        let scratch = std::env::temp_dir().join(format!(
            "sift-envelope-floor-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&scratch);
        let mut app = App::new();
        app.credentials = crate::Credentials(std::sync::Arc::new(crate::tests::Keys::default()));
        app.open_container(&scratch).expect("container");

        let key = crate::settings::ENVELOPE_BUDGET;
        for mistaken in ["0", "-5", "512"] {
            assert!(app.set_setting(key, mistaken).is_err(), "{mistaken} stored");
            assert_eq!(app.envelope_budget(), L20_ENVELOPE_INDEX_BUDGET);
        }
        let floor = L20_ENVELOPE_INDEX_BUDGET_FLOOR.to_string();
        app.set_setting(key, &floor).expect("the floor is a budget");
        assert_eq!(app.envelope_budget(), L20_ENVELOPE_INDEX_BUDGET_FLOOR);
        drop(app);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn over_its_budget_an_account_evicts_its_oldest_and_spares_the_open_message() {
        let mut app = App::new();
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        let held = count(&mut app, "SELECT count(*) FROM message");
        let oldest: Vec<u8> = app
            .account("mail")
            .expect("open")
            .store
            .store
            .query_row(
                "SELECT id FROM message ORDER BY received_at_millis, id LIMIT 1",
                [],
                |r| r.get(0),
            )
            .expect("oldest");
        app.open_message = Some(LocalId::from_bytes(oldest.try_into().expect("16 bytes")));
        let id = app.account("mail").expect("open").id;

        // A budget of one byte: everything goes but what is spared.
        let evicted = app.tend_envelopes_under(id, 1);
        assert_eq!(evicted.messages as i64, held - 1, "{evicted:?}");
        assert!(evicted.over_budget_by > 0, "the overshoot is reported");
        assert_eq!(count(&mut app, "SELECT count(*) FROM message"), 1);
        assert_eq!(count(&mut app, "SELECT count(*) FROM message_text"), 1);
        assert_eq!(
            app.envelope_report("mail").expect("report").evictions,
            evicted.messages as u64
        );
    }
}
