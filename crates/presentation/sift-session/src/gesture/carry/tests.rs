//! What a gesture leaves where an account's journal refuses its share, and what it costs the
//! journal where none does.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use sift_app::App;
use sift_foundation::identity::LocalId;

use crate::Session;

const ARCHIVE: &str = "message.archive";

/// Two accounts, `alpha` and `beta`, holding `each` messages apiece in their inboxes, and all
/// of them selected: one of the first, one of the second, and so on.
fn two_accounts(each: usize) -> (Session, Vec<LocalId>) {
    let mut app = App::new();
    let mut held = Vec::new();
    for name in ["alpha", "beta"] {
        app.add_account(name, "rich").expect("add");
        let account = app.account(name).expect("open");
        let ids: Vec<LocalId> = (0..each).map(|_| account.ids.next()).collect();
        for (at, id) in ids.iter().enumerate() {
            sift_app::insert_message(account, *id, "a message", 100 + at as u64).expect("insert");
        }
        held.push(ids);
    }
    let selected: Vec<LocalId> = (0..each)
        .flat_map(|at| [held[0][at], held[1][at]])
        .collect();
    app.selection.clone_from(&selected);
    (Session::new(app), selected)
}

/// Every other one of `selected`, from the first (`alpha`'s) or the second (`beta`'s).
fn every_other(selected: &[LocalId], from: usize) -> Vec<LocalId> {
    selected.iter().copied().skip(from).step_by(2).collect()
}

/// Have `account`'s journal refuse a change — an `INSERT` or an `UPDATE` — to any row after the
/// first of one transaction, so that a share is refused part way through it.
fn refuse_after_the_first(session: &mut Session, account: &str, change: &str) {
    let journal = &session
        .app_mut()
        .account(account)
        .expect("open")
        .store
        .journal;
    journal
        .execute_batch(&format!(
            "CREATE TEMP TABLE IF NOT EXISTS taken (n);
             CREATE TEMP TRIGGER refuse BEFORE {change} ON main.intent
             WHEN (SELECT COUNT(*) FROM taken) > 0
             BEGIN SELECT RAISE(ABORT, 'refused'); END;
             CREATE TEMP TRIGGER take AFTER {change} ON main.intent
             BEGIN INSERT INTO taken VALUES (1); END;"
        ))
        .expect("trigger");
}

fn stop_refusing(session: &mut Session, account: &str) {
    let journal = &session
        .app_mut()
        .account(account)
        .expect("open")
        .store
        .journal;
    journal
        .execute_batch("DROP TRIGGER temp.refuse; DROP TRIGGER temp.take;")
        .expect("dropped");
}

/// What `account` has queued, as the journal holds it and as the queue does.
fn queued(session: &mut Session, account: &str) -> (Vec<String>, Vec<String>) {
    let account = session.app_mut().account(account).expect("open");
    let mut journaled: Vec<String> = account
        .store
        .journal
        .prepare("SELECT operation FROM intent ORDER BY rowid")
        .expect("prepare")
        .query_map([], |r| r.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    let mut held: Vec<String> = account
        .queue
        .entries()
        .iter()
        .map(|q| q.intent.name().to_owned())
        .collect();
    journaled.sort();
    held.sort();
    (journaled, held)
}

fn agreed(what: &[&str]) -> (Vec<String>, Vec<String>) {
    let what: Vec<String> = what.iter().map(|w| (*w).to_owned()).collect();
    (what.clone(), what)
}

#[test]
fn an_account_that_refuses_a_row_takes_none_and_the_other_takes_all() {
    // #469. The row refused is `beta`'s second, so its first had already been written: it goes
    // back too, and the undo covers what `alpha` took and nothing else.
    let (mut session, selected) = two_accounts(3);
    session.app_mut().open_scratch("sift-carry").expect("root");
    session.app_mut().open_diagnostic_log(true).expect("log");
    refuse_after_the_first(&mut session, "beta", "INSERT");

    let gesture = session.invoke(ARCHIVE, None, false, 1_000).expect("part");

    assert_eq!(gesture.enqueued, every_other(&selected, 0));
    let skipped: Vec<LocalId> = gesture.skipped.iter().map(|(m, _)| *m).collect();
    assert_eq!(skipped, every_other(&selected, 1));
    assert_eq!(
        queued(&mut session, "alpha"),
        agreed(&["archive", "archive", "archive"])
    );
    assert_eq!(queued(&mut session, "beta"), agreed(&[]));
    assert_eq!(session.undoable().expect("some of it").messages, 3);

    // NFR-55's line says whose, and how many, and never which.
    let beta = session.app_mut().account("beta").expect("open").id;
    let root = session.app().root.clone().expect("a root");
    let log = std::fs::read_to_string(
        root.join(sift_observe::log::DIRECTORY)
            .join(sift_observe::log::CURRENT),
    )
    .expect("the log");
    let expected = format!(
        " mutations gesture_refused account={:032x} messages=3 refused_by=journal",
        beta.as_u128()
    );
    assert!(log.lines().any(|l| l.ends_with(&expected)), "{log}");

    let undone = session.undo_last(2_000).expect("undo");
    assert_eq!(undone.enqueued, every_other(&selected, 0));
    assert!(undone.skipped.is_empty(), "{undone:?}");
    assert_eq!(
        queued(&mut session, "alpha"),
        agreed(&["move-to", "move-to", "move-to"])
    );
    assert!(session.undoable().is_none());
}

#[test]
fn a_gesture_no_journal_takes_changes_nothing_and_leaves_the_undo_before_it() {
    let (mut session, selected) = two_accounts(2);
    session
        .invoke("message.flag", None, false, 1_000)
        .expect("flag");
    for account in ["alpha", "beta"] {
        refuse_after_the_first(&mut session, account, "INSERT");
    }

    let refused = session.invoke(ARCHIVE, None, false, 2_000);

    assert!(refused.is_err(), "{refused:?}");
    for account in ["alpha", "beta"] {
        assert_eq!(queued(&mut session, account), agreed(&["flag", "flag"]));
    }
    let record = session.undoable().expect("the flag's");
    assert_eq!((record.intent, record.at_millis), ("flag", 1_000));
    let undone = session.undo_last(3_000).expect("undo");
    assert_eq!(undone.enqueued, selected);
}

#[test]
fn an_undo_refused_by_one_account_can_be_asked_again_for_the_rest() {
    // The undo of an archive nothing has sent yet rewrites its row, so here it is the update
    // that is refused.
    let (mut session, selected) = two_accounts(2);
    session
        .invoke(ARCHIVE, None, false, 1_000)
        .expect("archive");
    refuse_after_the_first(&mut session, "alpha", "UPDATE");

    let undone = session.undo_last(2_000).expect("part");

    assert_eq!(undone.enqueued, every_other(&selected, 1));
    assert_eq!(undone.skipped.len(), 2);
    assert_eq!(
        queued(&mut session, "alpha"),
        agreed(&["archive", "archive"])
    );
    assert_eq!(
        queued(&mut session, "beta"),
        agreed(&["move-to", "move-to"])
    );
    let record = session.undoable().expect("the rest");
    assert_eq!((record.messages, record.at_millis), (2, 1_000));

    // Refused whole, it stands.
    assert!(session.undo_last(3_000).is_err());
    assert_eq!(session.undoable().expect("the rest").messages, 2);

    stop_refusing(&mut session, "alpha");
    let undone = session.undo_last(4_000).expect("the rest");
    assert_eq!(undone.enqueued, every_other(&selected, 0));
    assert!(session.undoable().is_none());
    assert!(session.undo_last(5_000).is_err());
}

#[test]
fn a_message_selected_twice_is_acted_on_once() {
    let (mut session, selected) = two_accounts(1);
    session.app_mut().selection = vec![selected[1], selected[0], selected[1]];
    let gesture = session
        .invoke(ARCHIVE, None, false, 1_000)
        .expect("archive");
    assert_eq!(gesture.enqueued, [selected[1], selected[0]]);
    assert_eq!(session.undoable().expect("both").messages, 2);
    assert_eq!(queued(&mut session, "beta"), agreed(&["archive"]));
}

#[test]
fn a_gesture_and_its_undo_are_one_commit_for_each_account() {
    // The journal runs with a durable commit, so a commit for each message is what made a long
    // gesture take as long as the disk needed for that many.
    let (mut session, _) = two_accounts(40);
    let commits = Arc::new(AtomicUsize::new(0));
    for account in ["alpha", "beta"] {
        let counted = Arc::clone(&commits);
        session
            .app_mut()
            .account(account)
            .expect("open")
            .store
            .journal
            .commit_hook(Some(move || {
                counted.fetch_add(1, Ordering::Relaxed);
                false
            }))
            .expect("hook");
    }
    session
        .invoke(ARCHIVE, None, false, 1_000)
        .expect("archive");
    assert_eq!(commits.swap(0, Ordering::Relaxed), 2);
    session.undo_last(2_000).expect("undo");
    assert_eq!(commits.load(Ordering::Relaxed), 2);
}
