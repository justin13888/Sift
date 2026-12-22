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
    // The walk still ended, and went live with the latch cleared.
    assert_eq!(
        ingest::state_of(&account.store, 1).unwrap().as_deref(),
        Some("Live")
    );
    assert_eq!(
        count(
            &account,
            "SELECT count(*) FROM folder_sync_state WHERE backfill_position IS NOT NULL"
        ),
        0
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

    // Swapped in, the second copy is gone and the budget binds again as it always did.
    while let sift_store::text::Rebuild::Stepped { .. } =
        sift_store::text::rebuild_step(&account.store).unwrap()
    {}
    assert!(budget::backfill_bound(&account.store, fresh, None, 1).unwrap());
    let evicted = budget::evict_oldest(&mut account.store, before / 2, &BTreeSet::new()).unwrap();
    assert!(evicted.messages > 0, "{evicted:?}");
}
