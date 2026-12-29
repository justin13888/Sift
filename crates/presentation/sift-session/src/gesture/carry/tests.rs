//! What a gesture leaves where an account's journal refuses its share, and what it costs the
//! journal where none does.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use sift_app::App;
use sift_app::pending::Pending;
use sift_foundation::identity::LocalId;
use sift_mutations::intent::Intent;

use super::{Carried, Gesture};
use crate::Session;
use crate::gesture::Stepped;

mod moves;
mod pairs;
mod unsynced;

const ARCHIVE: &str = "message.archive";

/// Two accounts, `alpha` and `beta`, holding `each` messages apiece in their inboxes, and all
/// of them selected: one of the first, one of the second, and so on.
fn two_accounts(each: usize) -> (Session, Vec<LocalId>) {
    let mut app = App::new();
    let mut held = Vec::new();
    for name in ["alpha", "beta"] {
        app.add_account(name, "rich").expect("add");
        let account = app.account(name).expect("open");
        crate::gesture::keep_current(account);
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

/// Put `message` in the state `action` asks for, or in the opposite one, as a sync would have
/// left it.
fn arrives(session: &mut Session, account: &str, message: LocalId, action: &str, holding: bool) {
    // The store's flag word: one for read, two for flagged.
    let word = |read: bool, flagged: bool| i64::from(read) | i64::from(flagged) << 1;
    let store = &session
        .app_mut()
        .account(account)
        .expect("open")
        .store
        .store;
    let id = message.to_bytes().to_vec();
    let flags = match action {
        "message.mark-read" => word(holding, false),
        "message.mark-unread" => word(!holding, false),
        "message.flag" => word(false, holding),
        "message.unflag" => word(false, !holding),
        _ => 0,
    };
    store
        .execute(
            "UPDATE message SET flags = ?1 WHERE id = ?2",
            rusqlite::params![flags, id],
        )
        .expect("flags");
    let tagged = match action {
        "message.add-tag" => holding,
        "message.remove-tag" => !holding,
        _ => false,
    };
    synced_tag(session, account, message, tagged.then_some("work"));
}

/// Have the store say `message` carries `tag` and no other, as a sync would.
fn synced_tag(session: &mut Session, account: &str, message: LocalId, tag: Option<&str>) {
    let store = &session
        .app_mut()
        .account(account)
        .expect("open")
        .store
        .store;
    let id = message.to_bytes().to_vec();
    store
        .execute("DELETE FROM message_tag WHERE message_id = ?1", [&id])
        .expect("untagged");
    let Some(tag) = tag else { return };
    let name = sift_foundation::normalize::for_display(tag);
    store
        .execute(
            "INSERT OR IGNORE INTO tag (name) VALUES (?1)",
            [name.as_str()],
        )
        .expect("tag");
    store
        .execute(
            "INSERT INTO message_tag (message_id, tag_id) SELECT ?1, id FROM tag WHERE name = ?2",
            rusqlite::params![id, name.as_str()],
        )
        .expect("tagged");
}

/// Carry a tag gesture out over the selection, or the undo of the last where `action` is `None`:
/// in one call, or in steps.
fn made(session: &mut Session, action: Option<&str>, tag: &str, stepped: bool) -> Gesture {
    if !stepped {
        return match action {
            Some(action) => session.invoke(action, Some(tag), false, 1_000),
            None => session.undo_last(2_000),
        }
        .expect("made");
    }
    match action {
        Some(action) => session.begin_invoke(action, Some(tag), false),
        None => session.begin_undo(),
    }
    .expect("begun");
    loop {
        if let Stepped::Ended(ended) = session.step_gesture(1, 1_000) {
            return ended.outcome.expect("made");
        }
    }
}

/// Have the provider apply all that `account` has queued, before any sync has said so.
fn apply_all(session: &mut Session, account: &str) {
    let queue = &mut session.app_mut().account(account).expect("open").queue;
    let ids: Vec<u128> = queue.entries().iter().map(|q| q.id).collect();
    for id in ids {
        assert!(queue.confirm(id));
    }
}

/// What `account`'s queue holds, and against which message.
fn held(session: &mut Session, account: &str) -> Vec<(LocalId, &'static str)> {
    let queue = &session.app_mut().account(account).expect("open").queue;
    let entries = queue.entries().iter();
    entries.map(|q| (q.message, q.intent.name())).collect()
}

#[test]
fn an_undo_reverses_only_the_messages_the_gesture_changed() {
    // #476, FR-15: over ten messages of which four are unread, undoing a mark-read made all ten
    // unread, at the server too.
    for (action, parameter, reversal) in [
        ("message.mark-read", None, "mark-unread"),
        ("message.mark-unread", None, "mark-read"),
        ("message.flag", None, "unflag"),
        ("message.unflag", None, "flag"),
        ("message.add-tag", Some("work"), "remove-tag"),
        ("message.remove-tag", Some("work"), "add-tag"),
    ] {
        // The first of each account already has it, and the second does not.
        let (mut session, selected) = two_accounts(2);
        for (at, message) in selected.iter().enumerate() {
            let account = ["alpha", "beta"][at % 2];
            arrives(&mut session, account, *message, action, at < 2);
        }

        let gesture = session
            .invoke(action, parameter, false, 1_000)
            .expect("made");
        assert_eq!(gesture.enqueued, selected[2..], "{action}");
        assert_eq!(gesture.unchanged, selected[..2], "{action}");
        assert!(gesture.skipped.is_empty(), "{action}");
        assert_eq!(session.undoable().expect("one").messages, 2, "{action}");

        for account in ["alpha", "beta"] {
            apply_all(&mut session, account);
        }
        let undone = session.undo_last(2_000).expect("undone");
        assert_eq!(undone.enqueued, selected[2..], "{action}");
        assert!(undone.unchanged.is_empty(), "{action}");
        assert_eq!(held(&mut session, "alpha"), [(selected[2], reversal)]);
        assert_eq!(held(&mut session, "beta"), [(selected[3], reversal)]);
        assert!(session.undoable().is_none(), "{action}");
    }
}

#[test]
fn a_tag_the_server_returns_in_another_case_is_undone_and_only_where_it_was_changed() {
    // #476. A server whose tags are case-insensitive keeps `Work` as `work`. Compared by
    // spelling, a synced change looked as if it had never happened and its undo sent nothing, and
    // a message that had the tag all along was changed and lost it to the undo.
    for (server, typed) in [("work", "Work"), ("Work", "work")] {
        for (action, adds, reversal) in [
            ("message.add-tag", true, "remove-tag"),
            ("message.remove-tag", false, "add-tag"),
        ] {
            for stepped in [false, true] {
                let what = format!("{action} {typed}, stepped: {stepped}");
                let (mut session, selected) = two_accounts(2);
                // The first of each account is already as asked.
                for (at, message) in selected.iter().enumerate() {
                    let carries = (at < 2) == adds;
                    let account = ["alpha", "beta"][at % 2];
                    synced_tag(&mut session, account, *message, carries.then_some(server));
                }

                let gesture = made(&mut session, Some(action), typed, stepped);
                assert_eq!(gesture.enqueued, selected[2..], "{what}");
                assert_eq!(gesture.unchanged, selected[..2], "{what}");

                // The provider applies it, and a sync brings back what the provider has.
                for (account, message) in [("alpha", selected[2]), ("beta", selected[3])] {
                    apply_all(&mut session, account);
                    synced_tag(&mut session, account, message, adds.then_some(server));
                    let queue = &mut session.app_mut().account(account).expect("open").queue;
                    assert_eq!(queue.retire_confirmed(), 1);
                }

                let undone = made(&mut session, None, typed, stepped);
                assert_eq!(undone.enqueued, selected[2..], "{what}");
                assert_eq!(held(&mut session, "alpha"), [(selected[2], reversal)]);
                assert_eq!(held(&mut session, "beta"), [(selected[3], reversal)]);
                assert!(session.undoable().is_none(), "{what}");
            }
        }
    }
}

#[test]
fn a_tag_in_another_case_is_changed_and_undone_until_the_account_has_said() {
    // #476. Until a set stored before the row is replaced, a difference in case is not known to
    // be one tag or two. Each message is asked of its own account: `beta` has said.
    use sift_provider::capability::TagIdentity;
    let (mut session, selected) = two_accounts(1);
    let alpha = session.app_mut().account("alpha").expect("open");
    alpha.capabilities.tag_identity = TagIdentity::Undeclared;
    for (account, message) in [("alpha", selected[0]), ("beta", selected[1])] {
        synced_tag(&mut session, account, message, Some("work"));
    }
    let gesture = made(&mut session, Some("message.add-tag"), "Work", false);
    assert_eq!(gesture.enqueued, [selected[0]]);
    assert_eq!(gesture.unchanged, [selected[1]]);
    apply_all(&mut session, "alpha");
    let queue = &mut session.app_mut().account("alpha").expect("open").queue;
    queue.retire_confirmed();
    assert_eq!(
        made(&mut session, None, "Work", false).enqueued,
        [selected[0]]
    );
}

#[test]
fn a_change_still_on_its_way_counts_as_the_state_even_of_a_hidden_message() {
    // D-51: the store says neither message is flagged, and one is about to be. It is archived
    // too, so the list no longer has a row to ask.
    let (mut session, selected) = two_accounts(1);
    session.app_mut().selection = vec![selected[0]];
    for action in ["message.flag", ARCHIVE] {
        session.invoke(action, None, false, 1_000).expect("made");
    }
    session.app_mut().selection.clone_from(&selected);

    let gesture = session
        .invoke("message.flag", None, false, 2_000)
        .expect("made");

    assert_eq!(gesture.unchanged, [selected[0]]);
    assert_eq!(gesture.enqueued, [selected[1]]);
    session.undo_last(3_000).expect("undone");
    assert_eq!(queued(&mut session, "alpha"), agreed(&["archive", "flag"]));
    assert_eq!(queued(&mut session, "beta"), agreed(&[]));
}

#[test]
fn marking_a_read_message_read_does_not_swallow_the_mark_unread_after_it() {
    // #476. The two cancelled out before either was sent, which is right only where the first
    // changed something: the message was read all along, and stayed read.
    let (mut session, selected) = two_accounts(1);
    arrives(
        &mut session,
        "alpha",
        selected[0],
        "message.mark-read",
        true,
    );
    session.app_mut().selection = vec![selected[0]];
    for action in ["message.mark-read", "message.mark-unread"] {
        session.invoke(action, None, false, 1_000).expect("made");
    }
    assert_eq!(queued(&mut session, "alpha"), agreed(&["mark-unread"]));
}

#[test]
fn a_gesture_that_changes_nothing_writes_nothing_and_leaves_the_undo_before_it() {
    let (mut session, selected) = two_accounts(1);
    session
        .invoke("message.flag", None, false, 1_000)
        .expect("flag");
    let again = session
        .invoke("message.flag", None, false, 2_000)
        .expect("no failure");
    assert!(again.enqueued.is_empty() && again.skipped.is_empty());
    assert_eq!(again.unchanged, selected);
    for account in ["alpha", "beta"] {
        assert_eq!(queued(&mut session, account), agreed(&["flag"]));
    }
    let record = session.undoable().expect("the first one's");
    assert_eq!((record.messages, record.at_millis), (2, 1_000));
}

#[test]
fn an_undo_with_nothing_left_to_reverse_is_done() {
    let (mut session, selected) = two_accounts(1);
    session
        .invoke("message.mark-read", None, false, 1_000)
        .expect("read");
    // Each is unread again before the undo is asked for, by something other than it.
    for (account, message) in [("alpha", selected[0]), ("beta", selected[1])] {
        session
            .app_mut()
            .enqueue_intent(account, message, &Intent::MarkUnread, 99, 2_000)
            .expect("unread");
    }
    let undone = session.undo_last(3_000).expect("no failure");
    assert!(undone.enqueued.is_empty() && undone.skipped.is_empty());
    assert_eq!(undone.unchanged, selected);
    assert!(session.undoable().is_none());
    assert!(held(&mut session, "alpha").is_empty());
}

#[test]
fn an_undo_that_reversed_nothing_and_left_something_stands() {
    let (mut session, selected) = two_accounts(1);
    session
        .invoke("message.mark-read", None, false, 1_000)
        .expect("read");
    session
        .app_mut()
        .enqueue_intent("alpha", selected[0], &Intent::MarkUnread, 99, 2_000)
        .expect("unread");
    refuse_after_the_first(&mut session, "beta", "DELETE");
    let journal = &session
        .app_mut()
        .account("beta")
        .expect("open")
        .store
        .journal;
    journal
        .execute_batch("INSERT INTO temp.taken VALUES (1)")
        .expect("refusing from the first");

    assert!(session.undo_last(3_000).is_err());
    assert_eq!(session.undoable().expect("whole").messages, 2);

    stop_refusing(&mut session, "beta");
    let undone = session.undo_last(4_000).expect("the rest");
    assert_eq!(undone.enqueued, [selected[1]]);
    assert_eq!(undone.unchanged, [selected[0]]);
    assert!(session.undoable().is_none());
}

#[test]
fn what_is_pending_is_gone_through_once_for_each_account() {
    // The overlay is made from the whole queue, so making it for every message would cost the
    // square of a long gesture. The selection takes turns between the two accounts.
    let (mut session, selected) = two_accounts(20);
    session
        .invoke("message.mark-read", None, false, 1_000)
        .expect("read");
    let mut carried = Carried::new(1);
    for (at, message) in selected.iter().enumerate() {
        session
            .look_up(&mut carried, at, *message, &Intent::MarkRead)
            .expect("read");
    }
    for at in 0..selected.len() {
        session.look_up_undone(&mut carried, at);
    }
    let made: Vec<usize> = carried.pending.values().map(Pending::made).collect();
    assert_eq!(made, [1, 1]);
}
