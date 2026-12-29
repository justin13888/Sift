//! D-85 across a restart of a durable container (#335, #347).

use super::*;
use sift_mutations::intent::{Intent, State};

/// When a gesture made now is enqueued: a flush expires one enqueued L-17 ago (#374).
fn now() -> u64 {
    use sift_scheduler::clock::Clock;
    sift_scheduler::clock::SystemClock.wall_millis()
}

/// One launch of the product over `root`, with the keychain every launch of it shares.
fn launch(root: &std::path::Path, keys: &std::sync::Arc<Keys>) -> App {
    let mut app = App::new();
    app.credentials = Credentials(std::sync::Arc::new(RefusesPasswords {
        keys: keys.clone(),
        refusing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    }));
    app.open_container(root).expect("container");
    app
}

/// What the account's queue holds, by state and attempts.
fn queued(app: &mut App) -> Vec<(State, u32)> {
    let account = app.account("mail").expect("open");
    account
        .queue
        .entries()
        .iter()
        .map(|q| (q.state, q.attempts))
        .collect()
}

/// #347: a write the provider applied leaves the journal in the step that settles it, so the
/// next launch restores nothing for it. Before #335 the row stayed `Issued`, and every write
/// ever applied came back at each launch as a `Reconciling` overlay nothing resolved.
#[test]
fn an_applied_write_is_not_restored_by_the_next_launch() {
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-restart-applied-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());

    let mut app = launch(root, &keys);
    app.add_replayed_account("mail").expect("added");
    for _ in 0..3 {
        app.sync("mail", 10).expect("sync");
    }
    app.set_writes_enabled("mail", true).expect("authorized");
    let message = crate::list_messages(app.account("mail").expect("open"))
        .expect("list")
        .first()
        .expect("the corpus holds mail")
        .0;
    app.enqueue_intent("mail", message, &Intent::Flag, 1, now())
        .expect("enqueued");
    let flushed = app.flush("mail").expect("flushed");
    assert_eq!(flushed.report.applied, 1, "{flushed:?}");
    let rows: i64 = app
        .account("mail")
        .expect("open")
        .store
        .journal
        .query_row("SELECT COUNT(*) FROM intent", [], |r| r.get(0))
        .expect("counted");
    assert_eq!(rows, 0, "the applied write is still in the journal");
    drop(app);

    let mut app = launch(root, &keys);
    assert_eq!(
        queued(&mut app),
        vec![],
        "the next launch restored a write the provider had applied"
    );
}

/// A write whose request went out and whose answer the process never saw: the journal holds
/// it `Issued` when the run ends. The next launch restores it as `Reconciling` — held, with
/// nothing for its message overtaking it — and sends it again only once that run's first sync
/// has completed.
#[test]
fn a_write_in_flight_at_exit_is_reconciled_after_the_next_runs_first_sync() {
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-restart-reconcile-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());

    let mut app = launch(root, &keys);
    app.add_replayed_account("mail").expect("added");
    for _ in 0..3 {
        app.sync("mail", 10).expect("sync");
    }
    app.set_writes_enabled("mail", true).expect("authorized");
    let message = crate::list_messages(app.account("mail").expect("open"))
        .expect("list")
        .first()
        .expect("the corpus holds mail")
        .0;
    app.enqueue_intent("mail", message, &Intent::Flag, 1, now())
        .expect("enqueued");
    // What the marker leaves when the process ends before the answer arrives.
    let written = app
        .account("mail")
        .expect("open")
        .store
        .journal
        .execute(
            "UPDATE intent SET state = 'Issued', attempt_count = attempt_count + 1",
            [],
        )
        .expect("marked");
    assert_eq!(written, 1);
    drop(app);

    let mut app = launch(root, &keys);
    assert_eq!(
        queued(&mut app),
        vec![(State::Reconciling, 1)],
        "the open did not move the in-flight write to Reconciling"
    );
    let flushed = app.flush("mail").expect("flushed");
    assert_eq!(
        flushed.report.issued, 0,
        "re-sent before a sync established server state"
    );

    app.sync("mail", 10).expect("the run's first sync");
    assert_eq!(queued(&mut app), vec![(State::Pending, 1)]);
    let flushed = app.flush("mail").expect("flushed");
    assert_eq!(flushed.report.issued, 1, "{flushed:?}");
}

/// What a queue holds, in the order it applies: identifier, message, intent and sequence.
type Held = Vec<(u128, LocalId, Intent, u64)>;

fn held<'a>(entries: impl IntoIterator<Item = (u128, LocalId, &'a Intent, u64)>) -> Held {
    let mut out: Held = entries
        .into_iter()
        .map(|(id, message, intent, sequence)| (id, message, intent.clone(), sequence))
        .collect();
    out.sort_by_key(|(_, message, _, sequence)| (*message, *sequence));
    out
}

/// #349: a coalesce is journalled in the step that enqueues it. `Queue::restore` does not
/// coalesce again, so before this an annihilated pair came back from the next launch as two
/// intents, and a replaced move came back with the move the user replaced still ahead of it.
#[test]
fn a_coalesced_pair_comes_back_from_a_restart_as_the_queue_held_it() {
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-restart-coalesce-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());

    let mut app = launch(root, &keys);
    app.add_replayed_account("mail").expect("added");
    for _ in 0..3 {
        app.sync("mail", 10).expect("sync");
    }
    let messages: Vec<LocalId> = crate::list_messages(app.account("mail").expect("open"))
        .expect("list")
        .iter()
        .map(|m| m.0)
        .collect();
    let tag = || "x".to_owned();
    // Each pair is one gesture and its successor against one message, and each message's
    // pairs follow one another — the corpus holds three messages, and a pair coalesces only
    // against the last intent pending for its message.
    let pairs = [
        // Annihilated, every one: the message ends with nothing queued.
        vec![
            (Intent::MarkRead, Intent::MarkUnread),
            (Intent::Flag, Intent::Unflag),
            (
                Intent::AddTag { name: tag() },
                Intent::RemoveTag { name: tag() },
            ),
        ],
        // Replaced, every one: the archive's entry ends carrying the last move.
        vec![
            (Intent::Archive, Intent::MoveTo { folder: 1 }),
            (Intent::MoveTo { folder: 2 }, Intent::MoveTo { folder: 3 }),
        ],
        // A repeat replaced, then a report pair kept whole behind it.
        vec![
            (Intent::MarkRead, Intent::MarkRead),
            (Intent::ReportJunk, Intent::ReportNotJunk),
        ],
    ];
    assert!(
        messages.len() >= pairs.len(),
        "the corpus holds {}",
        messages.len()
    );
    let mut group = 0;
    for (message, pairs) in messages.iter().zip(&pairs) {
        for (earlier, later) in pairs {
            group += 1;
            app.enqueue_intent("mail", *message, earlier, group, 0)
                .expect("enqueued");
            app.enqueue_intent("mail", *message, later, group, 0)
                .expect("enqueued");
        }
    }

    let account = app.account("mail").expect("open");
    let queue = held(
        account
            .queue
            .entries()
            .iter()
            .map(|q| (q.id, q.message, &q.intent, q.sequence)),
    );
    let intents: Vec<(LocalId, Intent, u64)> = queue
        .iter()
        .map(|(_, message, intent, sequence)| (*message, intent.clone(), *sequence))
        .collect();
    let mut expected = vec![
        (messages[1], Intent::MoveTo { folder: 3 }, 0),
        (messages[2], Intent::MarkRead, 0),
        (messages[2], Intent::ReportJunk, 1),
        (messages[2], Intent::ReportNotJunk, 2),
    ];
    expected.sort_by_key(|(message, _, sequence)| (*message, *sequence));
    assert_eq!(intents, expected);
    let restored = crate::journal::read_intents(&account.store.journal).expect("read back");
    assert!(restored.iter().all(|r| r.state == State::Pending));
    assert_eq!(
        held(
            restored
                .iter()
                .map(|r| (r.id, r.message, &r.intent, r.sequence))
        ),
        queue,
        "the journal disagrees with the queue"
    );
    drop(app);

    let mut app = launch(root, &keys);
    let account = app.account("mail").expect("open");
    assert_eq!(
        held(
            account
                .queue
                .entries()
                .iter()
                .map(|q| (q.id, q.message, &q.intent, q.sequence))
        ),
        queue,
        "the next launch restored something other than what the queue held"
    );
}

/// #483, D-86: the later of two opposite changes is still sent after a restart between them. One
/// message was changed and not sent, and a sync then recorded that it was so. The other's change
/// was applied, and the run ended before a sync could say so: the store still has it as it was,
/// and nothing restored says otherwise.
#[test]
fn an_opposite_change_after_a_restart_is_sent_whatever_the_first_came_to() {
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-restart-opposite-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());

    let mut app = launch(root, &keys);
    app.add_replayed_account("mail").expect("added");
    for _ in 0..3 {
        app.sync("mail", 10).expect("sync");
    }
    let (applied, waiting) = {
        let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
        (listed[0].0, listed[1].0)
    };
    let store_flags = |app: &mut App, word: i64| {
        let store = &app.account("mail").expect("open").store.store;
        store
            .execute("UPDATE message SET flags = ?1", [word])
            .expect("flags");
    };
    store_flags(&mut app, 0);
    app.set_writes_enabled("mail", true).expect("authorized");
    app.enqueue_intent("mail", applied, &Intent::Flag, 1, now())
        .expect("enqueued");
    assert_eq!(app.flush("mail").expect("flushed").report.applied, 1);
    app.enqueue_intent("mail", waiting, &Intent::MarkRead, 2, now())
        .expect("enqueued");
    // Bit 0 is read: as the other device left it, and the flag still not known of.
    store_flags(&mut app, 1);
    drop(app);

    let mut app = launch(root, &keys);
    assert_eq!(queued(&mut app), vec![(State::Pending, 0)]);
    for (message, intent) in [
        (waiting, Intent::MarkUnread),
        (applied, Intent::Flag),
        (applied, Intent::Unflag),
    ] {
        app.enqueue_intent("mail", message, &intent, 3, now())
            .expect("enqueued");
    }
    let account = app.account("mail").expect("open");
    let mut left: Vec<(LocalId, Intent)> = crate::journal::read_intents(&account.store.journal)
        .expect("read back")
        .into_iter()
        .map(|r| (r.message, r.intent))
        .collect();
    left.sort_by_key(|(message, _)| *message);
    let mut expected = vec![(applied, Intent::Unflag), (waiting, Intent::MarkUnread)];
    expected.sort_by_key(|(message, _)| *message);
    assert_eq!(left, expected);
}

/// #482, #483: what the store has is grounds to send nothing only once a sync has read every
/// watched folder to its end. A launch leaves it behind, and so does a sync whose pages ran out.
#[test]
fn the_store_is_behind_until_a_sync_has_read_every_folder_to_its_end() {
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-restart-behind-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());
    let mut app = launch(root, &keys);
    app.add_replayed_account("mail").expect("added");
    let read = |app: &mut App| {
        for _ in 0..3 {
            app.sync("mail", 10).expect("sync");
        }
        !app.account("mail").expect("open").queue.is_behind()
    };
    assert!(read(&mut app));
    drop(app);

    let mut app = launch(root, &keys);
    assert!(app.account("mail").expect("open").queue.is_behind());
    assert!(read(&mut app));
    // No page at all, so every folder has more to read.
    app.sync("mail", 0).expect("sync");
    assert!(app.account("mail").expect("open").queue.is_behind());
    assert!(read(&mut app));
}

/// #351: identifiers drawn after a restart start past every one the journal holds — pending or
/// settled, intent or undo group. Before this every launch counted from one, so the first
/// intent of a relaunch took the identifier of a pending one restored from the last run: the
/// journal refused its row, and the queue held two entries under one identifier.
#[test]
fn a_relaunch_draws_identifiers_past_every_one_the_journal_holds() {
    let scratch =
        Scratch(std::env::temp_dir().join(format!("sift-app-restart-seed-{}", std::process::id())));
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());

    let mut app = launch(root, &keys);
    app.add_replayed_account("mail").expect("added");
    for _ in 0..3 {
        app.sync("mail", 10).expect("sync");
    }
    let messages: Vec<LocalId> = crate::list_messages(app.account("mail").expect("open"))
        .expect("list")
        .iter()
        .map(|m| m.0)
        .collect();
    assert!(messages.len() >= 3, "the corpus holds {}", messages.len());
    // Writes stay off, so both wait in the journal for the next launch. The second is settled
    // by hand: `read_intents` does not restore it, and its undo group is the highest held.
    app.enqueue_intent("mail", messages[0], &Intent::Flag, 5, 0)
        .expect("enqueued");
    app.enqueue_intent("mail", messages[1], &Intent::Flag, 9, 0)
        .expect("enqueued");
    let settled = app
        .account("mail")
        .expect("open")
        .store
        .journal
        .execute(
            "UPDATE intent SET state = 'Settled' WHERE id = ?1",
            [2u128.to_be_bytes().to_vec()],
        )
        .expect("settled");
    assert_eq!(settled, 1);
    drop(app);

    let mut app = launch(root, &keys);
    app.enqueue_intent("mail", messages[2], &Intent::Flag, 10, 0)
        .expect("the relaunch's first intent was refused by the journal");
    let account = app.account("mail").expect("open");
    let ids: Vec<u128> = account.queue.entries().iter().map(|q| q.id).collect();
    assert_eq!(ids.len(), 2, "{ids:?}");
    // One counter draws both, so the first drawn after the relaunch clears the settled row's
    // undo group as well as every intent identifier.
    assert!(
        ids[1] > 9,
        "the relaunch drew {}, which the journal can already hold",
        ids[1]
    );
}

/// #351, FR-14: a row the journal refuses leaves the queue as it was — for an intent kept on
/// its own, for one that would annihilate a pending intent, and for one that would replace it.
/// Before this the queue took the intent first, so a refusal left it applying and sending a
/// gesture reported refused that the next launch would not restore; the next launch then
/// agrees with this one only because nothing was queued without its row.
#[test]
fn a_refused_journal_row_leaves_the_queue_as_it_was() {
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-restart-refused-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());

    let mut app = launch(root, &keys);
    app.add_replayed_account("mail").expect("added");
    for _ in 0..3 {
        app.sync("mail", 10).expect("sync");
    }
    let messages: Vec<LocalId> = crate::list_messages(app.account("mail").expect("open"))
        .expect("list")
        .iter()
        .map(|m| m.0)
        .collect();
    assert!(messages.len() >= 2, "the corpus holds {}", messages.len());
    // A refusal the journal makes for its own reasons — a full disk, an I/O error — stood in
    // for by a trigger on the one statement each case writes.
    let refuse = |app: &mut App, statement: &str| {
        let journal = &app.account("mail").expect("open").store.journal;
        journal
            .execute_batch(&format!(
                "DROP TRIGGER IF EXISTS temp.refuse;
                 CREATE TEMP TRIGGER refuse BEFORE {statement} ON intent
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;"
            ))
            .expect("trigger");
    };
    let snapshot = |app: &mut App| {
        let account = app.account("mail").expect("open");
        held(
            account
                .queue
                .entries()
                .iter()
                .map(|q| (q.id, q.message, &q.intent, q.sequence)),
        )
    };

    // Kept: nothing was queued, and the sequence it would have taken is still free.
    refuse(&mut app, "INSERT");
    app.enqueue_intent("mail", messages[0], &Intent::MarkRead, 1, 0)
        .expect_err("the journal refused the row");
    assert_eq!(snapshot(&mut app), vec![], "a refused intent was queued");

    // Annihilated and replaced: the pending intent the refused one would have changed stays.
    refuse(&mut app, "UPDATE");
    app.enqueue_intent("mail", messages[0], &Intent::MarkRead, 2, 0)
        .expect("enqueued");
    app.enqueue_intent("mail", messages[1], &Intent::Archive, 3, 0)
        .expect("enqueued");
    let before = snapshot(&mut app);
    assert!(
        before.iter().all(|(_, _, _, sequence)| *sequence == 0),
        "a refused intent spent a sequence: {before:?}"
    );
    app.enqueue_intent("mail", messages[1], &Intent::MoveTo { folder: 1 }, 4, 0)
        .expect_err("the journal refused the replacement");
    assert_eq!(
        snapshot(&mut app),
        before,
        "a refused replacement changed the queue"
    );
    refuse(&mut app, "DELETE");
    app.enqueue_intent("mail", messages[0], &Intent::MarkUnread, 5, 0)
        .expect_err("the journal refused the annihilation");
    assert_eq!(
        snapshot(&mut app),
        before,
        "a refused annihilation changed the queue"
    );

    let account = app.account("mail").expect("open");
    let restored = crate::journal::read_intents(&account.store.journal).expect("read back");
    assert_eq!(
        held(
            restored
                .iter()
                .map(|r| (r.id, r.message, &r.intent, r.sequence))
        ),
        before,
        "the journal disagrees with the queue"
    );
}

/// #374: a pause holds the queue for the person, so nothing in it expires however long the
/// pause lasts; resuming starts L-17 again, and the next launch keeps that start.
#[test]
fn a_paused_accounts_queue_expires_l17_after_the_resume_across_a_restart() {
    use sift_foundation::limits::L17_INTENT_EXPIRY;
    use sift_scheduler::clock::Clock;

    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-restart-expiry-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());
    let hand = Hand::default();
    hand.advance(core::time::Duration::from_secs(1_000_000_000));
    let hour = core::time::Duration::from_secs(3_600);
    let relaunch = || {
        let mut app = launch(root, &keys);
        app.clock = Box::new(hand.clone());
        app
    };

    let mut app = relaunch();
    app.add_replayed_account("mail").expect("added");
    for _ in 0..3 {
        app.sync("mail", 10).expect("sync");
    }
    app.set_writes_enabled("mail", true).expect("authorized");
    let account = app.account("mail").expect("open");
    let message = crate::list_messages(account).expect("list")[0].0;
    // Unsendable for the whole test, as a departure D-44 holds is.
    let cleared = account
        .store
        .store
        .execute(
            "UPDATE message SET remote_id = NULL WHERE id = ?1",
            [message.to_bytes().to_vec()],
        )
        .expect("cleared");
    assert_eq!(cleared, 1);
    app.enqueue_intent("mail", message, &Intent::Flag, 1, hand.wall_millis())
        .expect("enqueued");
    app.set_account_setting("mail", "sync.paused", "true")
        .expect("paused");
    hand.advance(L17_INTENT_EXPIRY * 3);
    app.flush("mail").expect("held");
    assert_eq!(queued(&mut app), vec![(State::Pending, 0)]);
    app.set_account_setting("mail", "sync.paused", "false")
        .expect("resumed");
    drop(app);

    let mut app = relaunch();
    hand.advance(L17_INTENT_EXPIRY - hour);
    app.flush("mail").expect("flushed");
    assert_eq!(
        queued(&mut app),
        vec![(State::Pending, 0)],
        "expired on the clock from before the pause"
    );
    // Resuming what is not paused is not a second start.
    app.set_account_setting("mail", "sync.paused", "false")
        .expect("recorded");
    hand.advance(hour);
    app.flush("mail").expect("flushed");
    assert_eq!(queued(&mut app), vec![(State::Expired, 0)]);
    drop(app);

    // Terminal, and restored as what it is.
    let mut app = relaunch();
    assert_eq!(queued(&mut app), vec![(State::Expired, 0)]);
}

/// #406: what a launch restores of a stopped intent is what a person can act on. One whose
/// operation or state a later build wrote is held and never named, tried again or silently
/// settled, and its row stays as that build wrote it until the person lets it go.
#[test]
fn a_stopped_intent_is_retried_or_dismissed_as_the_next_launch_restored_it() {
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-restart-stopped-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());

    let mut app = launch(root, &keys);
    app.add_replayed_account("mail").expect("added");
    for _ in 0..3 {
        app.sync("mail", 10).expect("sync");
    }
    app.set_writes_enabled("mail", true).expect("authorized");
    let messages: Vec<_> = crate::list_messages(app.account("mail").expect("open"))
        .expect("list")
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    // The recorded provider cannot permanently delete, so the flush quarantines the first.
    let intents = [Intent::PermanentlyDelete, Intent::Flag, Intent::Flag];
    for (message, intent) in messages.iter().zip(&intents) {
        app.enqueue_intent("mail", *message, intent, 1, now())
            .expect("enqueued");
    }
    let account = app.account("mail").expect("open");
    let ids: Vec<u128> = account.queue.entries().iter().map(|q| q.id).collect();
    let by = |message| {
        let entries = account.queue.entries();
        entries
            .iter()
            .find(|q| q.message == message)
            .expect("it")
            .id
    };
    let [deletion, snooze, parked] = [by(messages[0]), by(messages[1]), by(messages[2])];
    assert_eq!(ids.len(), 3);
    for (id, change) in [
        (snooze, "operation = 'snooze'"),
        (parked, "state = 'Parked'"),
    ] {
        account
            .store
            .journal
            .execute(
                &format!("UPDATE intent SET {change} WHERE id = ?1"),
                [id.to_be_bytes().to_vec()],
            )
            .expect("written by a later build");
        account.queue.set_state(id, State::Quarantined);
    }
    let flushed = app.flush("mail").expect("flushed");
    assert_eq!(flushed.report.quarantined, 1, "{flushed:?}");
    drop(app);

    let mut app = launch(root, &keys);
    let stopped = |app: &mut App| {
        let account = app.account("mail").expect("open");
        let mut out: Vec<_> = account
            .queue
            .entries()
            .iter()
            .map(|q| (q.id, q.operation(), q.state))
            .collect();
        out.sort_unstable_by_key(|(id, ..)| *id);
        out
    };
    let mut expected = vec![
        (deletion, "permanently-delete", State::Quarantined),
        (snooze, "unrecognised", State::Quarantined),
        (parked, "unrecognised", State::Quarantined),
    ];
    expected.sort_unstable_by_key(|(id, ..)| *id);
    assert_eq!(stopped(&mut app), expected);
    for id in [deletion, snooze, parked] {
        app.retry_intent("mail", id, true)
            .expect_err("not one that can be tried again");
    }

    // Its message gone, an unrecognised change is still NFR-48's to hold.
    app.account("mail")
        .expect("open")
        .store
        .store
        .execute(
            "DELETE FROM message WHERE id = ?1",
            [messages[1].to_bytes().to_vec()],
        )
        .expect("deleted");
    app.sync("mail", 10).expect("sync");
    assert_eq!(stopped(&mut app), expected);

    // Its capability back, the deletion is tried again, and only once asked about (FR-14).
    app.account("mail")
        .expect("open")
        .capabilities
        .permanent_delete = true;
    app.retry_intent("mail", deletion, false)
        .expect_err("it was not confirmed");
    assert_eq!(stopped(&mut app), expected);
    app.retry_intent("mail", deletion, true).expect("retried");
    app.dismiss_intent("mail", snooze).expect("let go");
    app.dismiss_intent("mail", parked).expect("let go");
    drop(app);

    let mut app = launch(root, &keys);
    assert_eq!(
        stopped(&mut app),
        [(deletion, "permanently-delete", State::Pending)]
    );
}

/// #469: a gesture over two accounts whose second journal refuses one of its rows. The next
/// launch holds what the first account committed, to send, and nothing of the second's — not
/// even the row that was taken before the refusal.
#[test]
fn a_gesture_refused_by_one_account_is_restored_as_what_the_other_committed() {
    let scratch =
        Scratch(std::env::temp_dir().join(format!("sift-app-restart-part-{}", std::process::id())));
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());

    let mut app = launch(root, &keys);
    for name in ["mail", "work"] {
        app.add_replayed_account(name).expect("added");
        for _ in 0..3 {
            app.sync(name, 10).expect("sync");
        }
    }
    let refused = |app: &mut App, name: &str| {
        let messages = crate::list_messages(app.account(name).expect("open")).expect("list");
        assert!(messages.len() >= 2, "the corpus holds {}", messages.len());
        let batch: Vec<(LocalId, Intent)> =
            messages.iter().map(|m| (m.0, Intent::Archive)).collect();
        let expected = batch.len();
        let outcome = app.enqueue_intents(name, batch, 7, now());
        (outcome.is_err(), expected)
    };
    app.account("work")
        .expect("open")
        .store
        .journal
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE INSERT ON main.intent
             WHEN (SELECT COUNT(*) FROM main.intent) > 0
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .expect("trigger");
    let (failed, committed) = refused(&mut app, "mail");
    assert!(!failed);
    assert!(refused(&mut app, "work").0, "the trigger refused nothing");
    assert!(app.account("work").expect("open").queue.is_empty());
    drop(app);

    let mut app = launch(root, &keys);
    assert_eq!(queued(&mut app), vec![(State::Pending, 0); committed]);
    assert!(
        app.account("work").expect("open").queue.is_empty(),
        "part of a refused share came back"
    );
}
