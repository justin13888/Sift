//! NFR-52 (#290): the envelope-and-index budget stops D-53's backfill, and an over-budget
//! store evicts its oldest messages with their index entries.

use super::*;
use sift_foundation::identity::LocalId;
use sift_sync::budget;
use std::collections::BTreeSet;

/// A hold that carries a budget, as the application's does.
struct Bounded<'a> {
    account: &'a mut Account,
    ids: &'a LocalIdGenerator,
    budget: u64,
}

impl run::Hold for Bounded<'_> {
    fn with<R>(&mut self, step: impl FnOnce(&mut Account, &LocalIdGenerator) -> R) -> Option<R> {
        Some(step(self.account, self.ids))
    }

    fn envelope_budget(&self) -> Option<u64> {
        Some(self.budget)
    }
}

fn count(account: &Account, sql: &str) -> i64 {
    account.store.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn held(account: &Account, remote: &str) -> bool {
    count(
        account,
        &format!("SELECT count(*) FROM message WHERE remote_id = '{remote}'"),
    ) == 1
}

/// A subject long enough that a page of them fills database pages, so the measurement moves.
fn long(n: usize) -> String {
    format!(
        "{n} {}",
        "quarterly figures and the minutes of the meeting ".repeat(12)
    )
}

/// `n` messages named `{prefix}{i}`, received in the order they are numbered.
fn mail(prefix: &str, n: usize, from: u64) -> (Vec<Change>, Vec<Envelope>) {
    (0..n)
        .map(|i| {
            let id = format!("{prefix}{i}");
            (
                present(&id, Provenance::Discovered),
                envelope(&id, &long(i), from + i as u64),
            )
        })
        .unzip()
}

#[test]
fn the_backfill_stops_at_the_budget_and_a_delivery_still_arrives() {
    let s = Scratch::new("budget-backfill");
    let mut account = s.open();
    let (first, mut envelopes) = mail("new", 60, 10_000);
    let (second, older) = mail("old", 20, 1_000);
    envelopes.extend(older);
    envelopes.push(envelope("arrived", "just now", 20_000));
    let mut last = second.clone();
    last.push(present("arrived", Provenance::Delivered));
    let adapter = Scripted::new(vec![inbox()]).answering(
        vec![
            page(first, "c1", true),
            page(second, "c2", true),
            page(last, "c3", false),
        ],
        envelopes,
    );
    run::discover_folders(&adapter, &account).unwrap();
    let ids = ids();
    // One byte over what the empty store measures: the first page fits, and fills it.
    let budget = budget::envelope_bytes(&account.store).unwrap() + 1;
    let mut hold = Bounded {
        account: &mut account,
        ids: &ids,
        budget,
    };

    let report = run::sync_account_held(&adapter, &mut hold, 10).unwrap();
    assert_eq!(report.inserted, 61, "the first page and the delivery");
    assert_eq!(report.passed_over, 40, "both later pages of history");
    assert_eq!(report.delivered, 1);
    assert!(held(&account, "new0") && held(&account, "arrived"));
    assert!(
        !held(&account, "old0"),
        "history past the budget was written"
    );
    // Nothing past the budget was even asked for.
    assert!(
        !adapter
            .asked_for
            .borrow()
            .iter()
            .any(|id| id.0.starts_with("old")),
        "an envelope past the budget was fetched"
    );
    // The walk still ended, and went live keeping the latch: the history it passed over is
    // recorded, for a raised budget to resume (#357).
    assert_eq!(
        ingest::state_of(&account.store, 1).unwrap().as_deref(),
        Some("Live")
    );
    assert_eq!(latched(&account), 1);
}

fn latched(account: &Account) -> i64 {
    count(
        account,
        "SELECT count(*) FROM folder_sync_state WHERE backfill_position IS NOT NULL",
    )
}

fn provenance(account: &Account, remote: &str) -> String {
    account
        .store
        .query_row(
            "SELECT provenance FROM message WHERE remote_id = ?1",
            [remote],
            |r| r.get(0),
        )
        .unwrap()
}

/// Midway between an empty store and one holding a page of `mail("new", 60, _)`, measured on
/// another: that page fits, and leaves no room for another, nor for anything after eviction.
fn half_a_page(ids: &LocalIdGenerator) -> u64 {
    let s = Scratch::new("budget-measure");
    let mut other = s.open();
    let (first, envelopes) = mail("new", 60, 100_000);
    let adapter = Scripted::new(vec![inbox()]).answering(vec![page(first, "c1", false)], envelopes);
    run::discover_folders(&adapter, &other).unwrap();
    let empty = budget::envelope_bytes(&other.store).unwrap();
    run::sync_account(&adapter, &mut other, ids, 1).unwrap();
    empty + (budget::envelope_bytes(&other.store).unwrap() - empty) / 2
}

/// D-82, NFR-52: a live delta of more than one page on a folder its first walk latched is
/// never bound — not by the latch, and not by a store over its budget latching it afresh. A
/// message moved into the folder, which a delta reports discovered, is written from every
/// page, and the folder stays `Live` between them.
#[test]
fn a_live_delta_of_many_pages_on_a_latched_folder_is_not_held_back() {
    let s = Scratch::new("budget-live-pages");
    let mut account = s.open();
    let (first, mut envelopes) = mail("new", 60, 100_000);
    let (passed, older) = mail("old", 20, 10_000);
    envelopes.extend(older);
    let (moved, more) = mail("moved", 4, 200_000);
    envelopes.extend(more);
    let adapter = Scripted::new(vec![inbox()]).answering(
        vec![
            page(first, "c1", true),
            page(passed, "c2", false),
            // A live delta at the budget that latched it, then one far under the store.
            page(moved[..1].to_vec(), "d1", true),
            page(moved[1..2].to_vec(), "d2", false),
            page(moved[2..3].to_vec(), "e1", true),
            page(moved[3..].to_vec(), "e2", false),
        ],
        envelopes,
    );
    run::discover_folders(&adapter, &account).unwrap();
    let ids = ids();
    let small = half_a_page(&ids);
    let state = |account: &Account| ingest::state_of(&account.store, 1).unwrap();
    let sync = |account: &mut Account, budget: u64| {
        let mut hold = Bounded {
            account,
            ids: &ids,
            budget,
        };
        run::sync_account_held(&adapter, &mut hold, 1).unwrap()
    };

    sync(&mut account, small);
    sync(&mut account, small);
    assert_eq!(
        (state(&account).as_deref(), latched(&account)),
        (Some("Live"), 1)
    );
    let position = |account: &Account| -> Option<Vec<u8>> {
        account
            .store
            .query_row("SELECT backfill_position FROM folder_sync_state", [], |r| {
                r.get(0)
            })
            .unwrap()
    };
    let mut latch = position(&account);
    assert!(latch.is_some());

    for (budget, from) in [(small, "the latch"), (1, "a store over its budget")] {
        let first = sync(&mut account, budget);
        let between = state(&account);
        let second = sync(&mut account, budget);
        assert_eq!(
            (first.inserted + second.inserted, second.passed_over),
            (2, 0),
            "a later page of a live delta was bound by {from}"
        );
        assert_eq!(between.as_deref(), Some("Live"), "between pages");
        assert_eq!(position(&account), latch, "a live delta moved the latch");
        // The second delta unlatched, on a store far over its budget: only a first walk
        // latches afresh.
        account
            .store
            .execute("UPDATE folder_sync_state SET backfill_position = NULL", [])
            .unwrap();
        latch = None;
    }
    assert!((0..4).all(|i| held(&account, &format!("moved{i}"))));
}

/// #357: a resumed walk whose position the provider refuses restarts from the newest on the
/// next sync, leaving the folder's live cursor and state alone.
#[test]
fn a_resumed_walk_with_a_refused_cursor_restarts_from_the_newest() {
    let s = Scratch::new("budget-resume-refused");
    let mut account = s.open();
    let (first, mut envelopes) = mail("new", 60, 100_000);
    let (passed, older) = mail("old", 20, 10_000);
    envelopes.extend(older);
    let mut again = first.clone();
    again.extend(passed.clone());
    let adapter = Scripted::new(vec![inbox()]).answering(
        vec![
            page(first, "c1", true),
            page(passed, "c2", false),
            // Raised: the delta, then the resumed walk's position is refused.
            page(Vec::new(), "d1", false),
            Err("cursor"),
            // The next sync: the delta, then the walk from the newest, to the end.
            page(Vec::new(), "d2", false),
            page(again, "h1", false),
        ],
        envelopes,
    );
    run::discover_folders(&adapter, &account).unwrap();
    let ids = ids();
    let small = half_a_page(&ids);
    let sync = |account: &mut Account, budget: u64| {
        let mut hold = Bounded {
            account,
            ids: &ids,
            budget,
        };
        run::sync_account_held(&adapter, &mut hold, 10).unwrap()
    };
    sync(&mut account, small);
    assert_eq!(latched(&account), 1);

    assert_eq!(sync(&mut account, u64::MAX).inserted, 0);
    assert_eq!(
        adapter.cursors_seen.borrow()[3],
        Some(Cursor(b"c1".to_vec()))
    );
    assert_eq!(
        (
            ingest::state_of(&account.store, 1).unwrap().as_deref(),
            ingest::cursor_of(&account.store, 1).unwrap()
        ),
        (Some("Live"), Some(Cursor(b"d1".to_vec())))
    );
    assert_eq!(latched(&account), 1, "the refusal cleared the latch");

    let fetched = adapter.asked_for.borrow().len();
    let report = sync(&mut account, u64::MAX);
    assert_eq!(
        adapter.cursors_seen.borrow()[5],
        None,
        "not from the newest"
    );
    assert_eq!(
        report.inserted, 20,
        "the passed-over history, and nothing held"
    );
    assert_eq!(adapter.asked_for.borrow().len() - fetched, 20);
    assert_eq!(latched(&account), 0);
}

/// #357: a raised budget resumes the history walk the budget stopped, newest-first from where
/// it stopped, fetching only what is not held, all of it discovered; it stops again at the
/// budget it was raised to, and an unraised budget never resumes it, however much room an
/// eviction leaves.
#[test]
fn a_raised_budget_resumes_the_history_the_budget_passed_over() {
    let s = Scratch::new("budget-resume");
    let mut account = s.open();
    let (first, mut envelopes) = mail("new", 60, 100_000);
    let (passed, older) = mail("old", 20, 10_000);
    envelopes.extend(older);
    let (oldest_page, oldest) = mail("oldest", 20, 1_000);
    envelopes.extend(oldest);
    // The resumed walk re-lists one held message, and one page calls its history delivered.
    let mut resumed = passed.clone();
    resumed.push(present("new59", Provenance::Discovered));
    resumed[0] = present("old0", Provenance::Delivered);
    let adapter = Scripted::new(vec![inbox()]).answering(
        vec![
            // The first walk: one page fits, the second is passed over at cursor "c1".
            page(first, "c1", true),
            page(passed, "c2", false),
            // The budget unchanged: the live delta, and no resumed walk.
            page(Vec::new(), "d1", false),
            // Raised just past what is held: the delta, then one resumed page fills it.
            page(Vec::new(), "d2", false),
            page(resumed, "h1", true),
            // At that budget again: the delta alone.
            page(Vec::new(), "d3", false),
            // Raised without limit: the delta, then the rest of history from "h1".
            page(Vec::new(), "d4", false),
            page(oldest_page, "h2", false),
        ],
        envelopes,
    );
    run::discover_folders(&adapter, &account).unwrap();
    let ids = ids();
    let small = half_a_page(&ids);
    let sync = |account: &mut Account, budget: u64| {
        let mut hold = Bounded {
            account,
            ids: &ids,
            budget,
        };
        run::sync_account_held(&adapter, &mut hold, 10).unwrap()
    };

    let report = sync(&mut account, small);
    assert_eq!((report.inserted, report.passed_over), (60, 20));
    assert_eq!(latched(&account), 1);

    // The same budget again: the live delta alone.
    assert_eq!(sync(&mut account, small).inserted, 0);
    assert_eq!(adapter.cursors_seen.borrow().len(), 3, "a walk resumed");

    // Raised so that one page takes the store to the new budget's low-water mark.
    let raised =
        (budget::envelope_bytes(&account.store).unwrap() as f64 / budget::LOW_WATER) as u64 + 100;
    let fetched = adapter.asked_for.borrow().len();
    let report = sync(&mut account, raised);
    assert_eq!(
        report.inserted, 20,
        "the passed-over page, and nothing held"
    );
    assert_eq!((report.delivered, report.arrivals.len()), (0, 0));
    assert_eq!(provenance(&account, "old0"), "Discovered");
    assert_eq!(
        adapter.cursors_seen.borrow()[4],
        Some(Cursor(b"c1".to_vec())),
        "not resumed from where the budget stopped it"
    );
    assert!(
        !adapter.asked_for.borrow()[fetched..]
            .iter()
            .any(|id| id.0 == "new59"),
        "a held envelope was fetched again"
    );
    // The live cursor is the delta's, not the resumed walk's.
    assert_eq!(
        ingest::cursor_of(&account.store, 1).unwrap(),
        Some(Cursor(b"d2".to_vec()))
    );
    assert_eq!(latched(&account), 1);

    // Stopped again at that budget. An eviction under it leaves room, and resumes nothing:
    // it made that room by taking the oldest mail held, which is what the walk would fetch.
    let newest = LocalId::from_bytes(
        account
            .store
            .query_row(
                "SELECT id FROM message WHERE remote_id = 'new59'",
                [],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .unwrap()
            .try_into()
            .unwrap(),
    );
    // Everything but one, so the room is plain whatever one pass would have taken.
    let evicted = budget::evict_oldest(&mut account.store, 1, &BTreeSet::from([newest])).unwrap();
    assert_eq!(evicted.messages, 79);
    let mark = (raised as f64 * budget::LOW_WATER) as u64;
    assert!(budget::envelope_bytes(&account.store).unwrap() < mark);
    assert_eq!(sync(&mut account, raised).inserted, 0);
    assert_eq!(adapter.cursors_seen.borrow().len(), 6, "a walk resumed");

    // Raised again: the rest of history, from where it stopped, and the latch is done.
    let report = sync(&mut account, u64::MAX);
    assert_eq!((report.inserted, report.delivered), (20, 0));
    assert_eq!(
        adapter.cursors_seen.borrow()[7],
        Some(Cursor(b"h1".to_vec()))
    );
    assert!(held(&account, "oldest0"));
    assert_eq!(latched(&account), 0);
    assert_eq!(
        ingest::state_of(&account.store, 1).unwrap().as_deref(),
        Some("Live")
    );
}

#[test]
fn a_backfill_under_its_budget_and_a_recovery_are_not_held_back() {
    let s = Scratch::new("budget-unbound");
    let mut account = s.open();
    let (first, envelopes) = mail("m", 10, 1_000);
    let (again, _) = mail("m", 10, 1_000);
    let adapter = Scripted::new(vec![inbox()]).answering(
        vec![page(first, "c1", false), page(again, "c2", true)],
        envelopes,
    );
    run::discover_folders(&adapter, &account).unwrap();
    let ids = ids();
    let mut hold = Bounded {
        account: &mut account,
        ids: &ids,
        budget: u64::MAX,
    };
    let report = run::sync_account_held(&adapter, &mut hold, 1).unwrap();
    assert_eq!((report.inserted, report.passed_over), (10, 0));

    // D-84's recovery over a store far past its budget: it walks everything, latches
    // nothing, and stays `Recovering` until the walk is done.
    account
        .store
        .execute("DELETE FROM message WHERE remote_id = 'm3'", [])
        .unwrap();
    run::clear_cursor(&account, 1).unwrap();
    let mut hold = Bounded {
        account: &mut account,
        ids: &ids,
        budget: 1,
    };
    let report = run::sync_account_held(&adapter, &mut hold, 1).unwrap();
    assert_eq!((report.inserted, report.passed_over), (1, 0));
    assert_eq!(
        ingest::state_of(&account.store, 1).unwrap().as_deref(),
        Some("Recovering")
    );
}

#[test]
fn eviction_takes_the_oldest_with_their_index_entries_and_spares_a_queued_one() {
    let s = Scratch::new("budget-evict");
    let mut account = s.open();
    let (changes, envelopes) = mail("m", 80, 1_000);
    let adapter =
        Scripted::new(vec![inbox()]).answering(vec![page(changes, "c1", false)], envelopes.clone());
    run::discover_folders(&adapter, &account).unwrap();
    let ids = ids();
    run::sync_account(&adapter, &mut account, &ids, 1).unwrap();

    let oldest = LocalId::from_bytes(
        account
            .store
            .query_row("SELECT id FROM message WHERE remote_id = 'm0'", [], |r| {
                r.get::<_, Vec<u8>>(0)
            })
            .unwrap()
            .try_into()
            .unwrap(),
    );
    let spared = BTreeSet::from([oldest]);
    let before = budget::envelope_bytes(&account.store).unwrap();
    let limit = before / 2;

    let evicted = budget::evict_oldest(&mut account.store, limit, &spared).unwrap();
    assert!(evicted.messages > 0, "{evicted:?}");
    let left = count(&account, "SELECT count(*) FROM message");
    assert_eq!(left as usize, 80 - evicted.messages);
    // The index entry went with every row, and nothing else refers to a row that is gone.
    assert_eq!(count(&account, "SELECT count(*) FROM message_text"), left);
    assert_eq!(
        count(&account, "SELECT count(*) FROM message_text_key"),
        left
    );
    assert_eq!(
        count(
            &account,
            "SELECT count(*) FROM thread t
             WHERE NOT EXISTS (SELECT 1 FROM message m WHERE m.thread_id = t.id)"
        ),
        0,
        "a thread left holding nothing was kept"
    );
    assert_eq!(
        evicted.threads, evicted.messages,
        "one thread per message here"
    );
    // Oldest first, sparing what the queue names.
    assert!(held(&account, "m0"), "the queued message was evicted");
    assert!(!held(&account, "m1"));
    assert!(held(&account, "m79"));
    assert!(budget::envelope_bytes(&account.store).unwrap() < before);

    // Under the budget, a pass does nothing.
    let again = budget::evict_oldest(&mut account.store, u64::MAX, &spared).unwrap();
    assert_eq!(again, budget::Evicted::default());

    // Found again — FR-21's server half re-ingests through the same path — it comes back
    // discovered, which FR-23 never announces (D-102).
    let back = envelopes.iter().find(|e| e.id.0 == "m1").unwrap().clone();
    ingest::ingest_found(&mut account.store, &[back], &ids).unwrap();
    assert!(held(&account, "m1"));
    let provenance: String = account
        .store
        .query_row(
            "SELECT provenance FROM message WHERE remote_id = 'm1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(provenance, "Discovered");
    assert_eq!(
        count(&account, "SELECT count(*) FROM message_text"),
        left + 1
    );
}

#[test]
fn while_the_index_is_rebuilt_nothing_is_evicted_or_latched_for_its_second_copy() {
    let s = Scratch::new("budget-rebuild");
    let mut account = s.open();
    // More than one rebuild step, so the rebuild is left under way after its first.
    let n = sift_store::text::REBUILD_STEP + 10;
    let (changes, envelopes) = mail("m", n, 1_000);
    let adapter =
        Scripted::new(vec![inbox()]).answering(vec![page(changes, "c1", false)], envelopes);
    run::discover_folders(&adapter, &account).unwrap();
    run::sync_account(&adapter, &mut account, &ids(), 50).unwrap();
    let before = budget::envelope_bytes(&account.store).unwrap();

    // D-81's rebuild, one step in: the second index holds a step's worth beside the live one.
    account
        .store
        .execute("UPDATE text_index SET tokenizer_version = 0", [])
        .unwrap();
    assert!(matches!(
        sift_store::text::rebuild_step(&account.store).unwrap(),
        sift_store::text::Rebuild::Stepped { .. }
    ));
    assert!(sift_store::text::rebuilding(&account.store).unwrap());
    let doubled = budget::envelope_bytes(&account.store).unwrap();
    assert!(doubled > before, "the second index was not measured");

    // A budget the live store fits and the doubled one does not: nothing is evicted for it,
    // and a first walk is not latched by it.
    let limit = (before + doubled) / 2;
    let evicted = budget::evict_oldest(&mut account.store, limit, &BTreeSet::new()).unwrap();
    assert_eq!(evicted, budget::Evicted::default());
    assert_eq!(count(&account, "SELECT count(*) FROM message") as usize, n);
    let fresh: i64 = 99;
    account
        .store
        .execute(
            "INSERT INTO folder (id, remote_id, display_name) VALUES (?1, 'fresh', 'Fresh')",
            [fresh],
        )
        .unwrap();
    assert!(!budget::backfill_bound(&account.store, fresh, None, 1).unwrap());
    // Nor is history resumed into room the second copy is about to give back (#357): a live
    // folder latched by no budget at all, and any budget above the store, still wait for it.
    let live: i64 = 98;
    account
        .store
        .execute_batch(
            "INSERT INTO folder (id, remote_id, display_name) VALUES (98, 'live', 'Live');
             INSERT INTO folder_sync_state (folder_id, state, backfill_position)
             VALUES (98, 'Live', zeroblob(8));",
        )
        .unwrap();
    assert_eq!(
        budget::history_to_resume(&account.store, live, u64::MAX).unwrap(),
        None
    );

    // Once the replaced index is discarded the second copy is gone, and the budget binds again
    // as it always did.
    while let sift_store::text::Rebuild::Stepped { .. } =
        sift_store::text::rebuild_step(&account.store).unwrap()
    {}
    assert_eq!(
        budget::history_to_resume(&account.store, live, u64::MAX).unwrap(),
        Some(None),
        "resumed from the start of history"
    );
    assert!(budget::backfill_bound(&account.store, fresh, None, 1).unwrap());
    let evicted = budget::evict_oldest(&mut account.store, before / 2, &BTreeSet::new()).unwrap();
    assert!(evicted.messages > 0, "{evicted:?}");
}

/// #169: a tier that defers what nobody asked for does not resume history either; the latch
/// stands, so the walk is owed rather than forgotten.
#[test]
fn a_hold_that_defers_history_does_not_resume_it() {
    struct Deferring<'a>(Bounded<'a>);
    impl run::Hold for Deferring<'_> {
        fn with<R>(
            &mut self,
            step: impl FnOnce(&mut Account, &LocalIdGenerator) -> R,
        ) -> Option<R> {
            self.0.with(step)
        }
        fn envelope_budget(&self) -> Option<u64> {
            self.0.envelope_budget()
        }
        fn resumes_history(&self) -> bool {
            false
        }
    }

    let s = Scratch::new("budget-resume-deferred");
    let mut account = s.open();
    let (first, envelopes) = mail("new", 60, 100_000);
    let (passed, _) = mail("old", 20, 10_000);
    let adapter = Scripted::new(vec![inbox()]).answering(
        vec![
            page(first, "c1", true),
            page(passed, "c2", false),
            // The budget is raised, and the delta is all that is asked for.
            page(Vec::new(), "d1", false),
        ],
        envelopes,
    );
    run::discover_folders(&adapter, &account).unwrap();
    let ids = ids();
    let small = half_a_page(&ids);
    for budget in [small, u64::MAX] {
        let mut hold = Deferring(Bounded {
            account: &mut account,
            ids: &ids,
            budget,
        });
        run::sync_account_held(&adapter, &mut hold, 10).unwrap();
        assert_eq!(latched(&account), 1);
    }
    assert_eq!(adapter.walked.borrow().len(), 3);
}
