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
//! beside D-102's body-cache pass, and after a server search's ingest — D-102's "after a write
//! over budget" — so it rides work that already reached the account and never a loop of its
//! own. Whatever the queue still names, the message open in a reader, and the hits a server
//! search is about to show are spared, and what that leaves over the budget is reported rather
//! than hidden.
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
        #[cfg(test)]
        if let Some(budget) = self.envelope_budget_for_test {
            return budget;
        }
        let configured = match self.setting(crate::settings::ENVELOPE_BUDGET) {
            Ok(crate::settings::Value::Number(n)) => n.max(0).unsigned_abs(),
            _ => sift_foundation::limits::L20_ENVELOPE_INDEX_BUDGET,
        };
        configured.max(sift_foundation::limits::L20_ENVELOPE_INDEX_BUDGET_FLOOR)
    }

    /// NFR-52's pass over one account, as its sync's store step runs it.
    pub(crate) fn tend_envelopes(&mut self, id: AccountId) -> Evicted {
        self.tend_envelopes_sparing(id, &[])
    }

    /// [`Self::tend_envelopes`], sparing `also` beside D-102's set — what a server search has
    /// just taken in and is about to show as its results, which are by their nature the
    /// account's oldest mail and so the first a pass would take.
    ///
    /// A pass the store refuses evicts nothing — the deletes are one transaction — and the
    /// next sync's pass tries again.
    pub(crate) fn tend_envelopes_sparing(&mut self, id: AccountId, also: &[LocalId]) -> Evicted {
        let budget = self.envelope_budget();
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
            .chain(also.iter().copied())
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

    /// The account's `n` oldest messages, oldest first.
    fn oldest(app: &mut App, n: usize) -> Vec<LocalId> {
        let account = app.account("mail").expect("open");
        let mut stmt = account
            .store
            .store
            .prepare("SELECT id FROM message ORDER BY received_at_millis, id LIMIT ?1")
            .expect("prepare");
        stmt.query_map([i64::try_from(n).expect("fits")], |r| {
            r.get::<_, Vec<u8>>(0)
        })
        .expect("query")
        .map(|id| LocalId::from_bytes(id.expect("row").try_into().expect("16 bytes")))
        .collect()
    }

    fn holds(app: &mut App, id: LocalId) -> bool {
        let sql = format!(
            "SELECT count(*) FROM message WHERE id = x'{}'",
            id.to_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        count(app, &sql) == 1
    }

    #[test]
    fn over_its_budget_an_account_evicts_its_oldest_and_spares_the_open_and_the_queued() {
        use sift_mutations::intent::{Intent, State};
        let mut app = App::new();
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        let held = count(&mut app, "SELECT count(*) FROM message");
        let [open, queued, settled] = oldest(&mut app, 3)[..] else {
            panic!("the corpus holds fewer than three messages");
        };
        app.open_message = Some(open);
        let account = app.account("mail").expect("open");
        account.queue.enqueue(1, queued, Intent::Archive, 0);
        account.queue.enqueue(2, settled, Intent::Archive, 0);
        assert!(account.queue.set_state(2, State::Settled));
        let id = account.id;

        // A budget of one byte: everything goes but what is spared.
        app.envelope_budget_for_test = Some(1);
        let evicted = app.tend_envelopes(id);
        assert_eq!(evicted.messages as i64, held - 2, "{evicted:?}");
        assert!(evicted.over_budget_by > 0, "the overshoot is reported");
        assert!(holds(&mut app, open), "the open message was evicted");
        assert!(
            holds(&mut app, queued),
            "a message a pending intent names was evicted"
        );
        assert!(
            !holds(&mut app, settled),
            "a settled intent spared its message"
        );
        assert_eq!(count(&mut app, "SELECT count(*) FROM message"), 2);
        assert_eq!(count(&mut app, "SELECT count(*) FROM message_text"), 2);
        assert_eq!(
            app.envelope_report("mail").expect("report").evictions,
            evicted.messages as u64
        );
    }

    #[test]
    fn a_sync_over_its_budget_runs_the_pass_and_reports_its_evictions() {
        let mut app = App::new();
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        let held = count(&mut app, "SELECT count(*) FROM message");
        assert_eq!(app.envelope_report("mail").expect("report").evictions, 0);

        // The store is now far over its budget; the next sync, with nothing new to walk,
        // brings it back under through its own pass.
        app.envelope_budget_for_test = Some(1);
        app.sync("mail", 5).expect("sync again");
        let report = app.envelope_report("mail").expect("report");
        assert_eq!(report.evictions, held.unsigned_abs(), "{report:?}");
        assert_eq!(count(&mut app, "SELECT count(*) FROM message"), 0);
        assert_eq!(count(&mut app, "SELECT count(*) FROM message_text"), 0);
    }
}
