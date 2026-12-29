//! What each step of a long gesture leaves, and what is held off until the last of them.

use sift_app::App;
use sift_foundation::identity::LocalId;

use super::*;
use crate::gesture::Unavailable;

const ARCHIVE: &str = "message.archive";

/// `alpha` and `beta` with `each` messages apiece, all selected, one of each in turn.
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

fn queued(session: &mut Session, account: &str) -> usize {
    session
        .app_mut()
        .account(account)
        .expect("open")
        .queue
        .len()
}

/// Step until the first pass is over, or the gesture is. How long that takes is the clock's to
/// say, since a step ends early where reading is slow.
fn read_all(session: &mut Session) -> Option<Ended> {
    while session
        .running
        .as_ref()
        .is_some_and(|running| running.read < running.total)
    {
        if let Stepped::Ended(ended) = session.step_gesture(10, 1) {
            return Some(ended);
        }
    }
    None
}

/// Step to the end, `messages` at a time, with each step made a millisecond after the last.
fn finish(session: &mut Session, messages: u32, mut now: u64) -> (Ended, u64) {
    loop {
        match session.step_gesture(messages, now) {
            Stepped::Idle => panic!("no gesture was running"),
            Stepped::More(_) => now += 1,
            Stepped::Ended(ended) => return (ended, now),
        }
    }
}

#[test]
fn a_long_gesture_is_written_a_step_at_a_time_and_taken_back_as_one() {
    let (mut session, selected) = two_accounts(25);
    let begun = session.begin_invoke(ARCHIVE, None, false).expect("begun");
    assert_eq!((begun.done, begun.total, begun.undoing), (0, 50, false));

    // The first pass writes nothing.
    assert!(read_all(&mut session).is_none());
    assert_eq!(
        (queued(&mut session, "alpha"), queued(&mut session, "beta")),
        (0, 0)
    );

    // One account at a time, and never more than the step.
    let mut seen = Vec::new();
    let ended = loop {
        match session.step_gesture(10, 5_000) {
            Stepped::More(progress) => seen.push((
                progress.done,
                queued(&mut session, "alpha"),
                queued(&mut session, "beta"),
            )),
            Stepped::Ended(ended) => break ended,
            Stepped::Idle => panic!("it stopped"),
        }
    };
    assert_eq!(
        seen,
        [
            (10, 10, 0),
            (20, 20, 0),
            (25, 25, 0),
            (35, 25, 10),
            (45, 25, 20)
        ]
    );
    let gesture = ended.outcome.expect("all of it");
    assert_eq!(gesture.enqueued, selected, "in the order it was selected");
    assert_eq!(ended.progress.done, 50);

    // The countdown starts when the gesture ends.
    let record = session.undoable().expect("one undo");
    assert_eq!((record.messages, record.at_millis), (50, 5_000));

    let begun = session.begin_undo().expect("begun");
    assert!(begun.undoing);
    assert_eq!((begun.intent, begun.total), ("archive", 50));
    let (ended, _) = finish(&mut session, 10, 6_000);
    assert_eq!(ended.outcome.expect("all of it").enqueued, selected);
    assert!(session.undoable().is_none());
    let account = session.app_mut().account("beta").expect("open");
    let entries = account.queue.entries();
    assert!(entries.iter().all(|q| q.intent.name() == "move-to"));
}

#[test]
fn nothing_else_changes_mail_until_a_long_gesture_ends() {
    let (mut session, _) = two_accounts(3);
    session
        .invoke("message.flag", None, false, 1_000)
        .expect("flag");
    session.begin_invoke(ARCHIVE, None, false).expect("begun");
    let refused = |session: &mut Session| {
        assert!(!session.action_available("message.flag"));
        assert!(!session.action_available("undo.last-gesture"));
        assert_eq!(
            session.why_unavailable("message.flag"),
            Some(Unavailable::AnotherGestureRunning)
        );
        assert!(session.palette().iter().all(|a| a.mutates.is_none()));
        assert!(session.invoke("message.flag", None, false, 1).is_err());
        assert!(session.undoable().is_none());
        assert!(session.undo_last(1).is_err());
        assert!(session.begin_undo().is_err());
        assert!(session.begin_invoke(ARCHIVE, None, false).is_err());
        // What changes no mail is as it was.
        assert!(session.action_available("app.open-settings"));
    };
    refused(&mut session);
    read_all(&mut session);
    session.step_gesture(1, 1);
    refused(&mut session);

    let (ended, _) = finish(&mut session, 10, 2_000);
    assert_eq!(ended.outcome.expect("made").enqueued.len(), 6);
    assert!(session.action_available("message.flag"));
    assert!(session.action_available("undo.last-gesture"));
    assert_eq!(session.undoable().expect("the archive's").intent, "archive");
    assert!(session.gesture_progress().is_none());
    assert!(matches!(session.step_gesture(10, 1), Stepped::Idle));
}

#[test]
fn changing_the_selection_changes_nothing_under_way() {
    let (mut session, selected) = two_accounts(4);
    session.begin_invoke(ARCHIVE, None, false).expect("begun");
    session.app_mut().selection.clear();
    let (ended, _) = finish(&mut session, 3, 1_000);
    assert_eq!(ended.outcome.expect("made").enqueued, selected);
}

#[test]
fn an_account_that_refuses_a_step_keeps_the_steps_before_it() {
    let (mut session, selected) = two_accounts(6);
    session
        .app_mut()
        .account("alpha")
        .expect("open")
        .store
        .journal
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE INSERT ON main.intent
             WHEN (SELECT COUNT(*) FROM main.intent) >= 3
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .expect("trigger");
    session.begin_invoke(ARCHIVE, None, false).expect("begun");
    let (ended, _) = finish(&mut session, 2, 1_000);
    let gesture = ended.outcome.expect("most of it");

    // Its second step is refused at the row that would be the fourth, and the third goes too.
    assert_eq!(queued(&mut session, "alpha"), 2);
    assert_eq!(queued(&mut session, "beta"), 6);
    let skipped: Vec<LocalId> = gesture.skipped.iter().map(|(m, _)| *m).collect();
    let alpha: Vec<LocalId> = selected.iter().copied().step_by(2).collect();
    assert_eq!(skipped, alpha[2..]);
    assert_eq!(gesture.enqueued.len(), 8);
    assert_eq!(ended.progress.done, 12);
    assert_eq!(session.undoable().expect("what was done").messages, 8);
}

#[test]
fn a_long_undo_that_is_refused_part_way_leaves_the_rest_to_be_asked_for() {
    let (mut session, _) = two_accounts(6);
    session
        .invoke(ARCHIVE, None, false, 1_000)
        .expect("archive");
    session
        .app_mut()
        .account("beta")
        .expect("open")
        .store
        .journal
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE UPDATE ON main.intent
             WHEN (SELECT COUNT(*) FROM main.intent WHERE operation = 'move-to') >= 2
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .expect("trigger");
    session.begin_undo().expect("begun");
    let (ended, _) = finish(&mut session, 2, 2_000);
    let undone = ended.outcome.expect("most of it");
    assert_eq!((undone.enqueued.len(), undone.skipped.len()), (8, 4));
    assert_eq!(session.undoable().expect("the rest").messages, 4);

    let journal = &session
        .app_mut()
        .account("beta")
        .expect("open")
        .store
        .journal;
    journal
        .execute_batch("DROP TRIGGER temp.refuse")
        .expect("dropped");
    session.begin_undo().expect("begun");
    let (ended, _) = finish(&mut session, 2, 3_000);
    assert_eq!(ended.outcome.expect("the rest").enqueued.len(), 4);
    assert!(session.undoable().is_none());
}

#[test]
fn a_gesture_not_available_over_all_of_it_is_refused_before_anything_is_written() {
    // D-99: `minimal` carries no tags, so an add-tag is available over neither account's half.
    let (mut session, _) = two_accounts(3);
    session
        .app_mut()
        .add_account("plain", "minimal")
        .expect("add");
    let plain = session.app_mut().account("plain").expect("open");
    crate::gesture::keep_current(plain);
    let message = plain.ids.next();
    sift_app::insert_message(plain, message, "a message", 1).expect("insert");
    session
        .invoke("message.flag", None, false, 1_000)
        .expect("flag");
    session.app_mut().selection.push(message);

    session
        .begin_invoke("message.add-tag", Some("work"), false)
        .expect("begun");
    let ended = read_all(&mut session).expect("refused by the first pass");
    assert!(ended.outcome.is_err());
    assert_eq!(
        queued(&mut session, "alpha"),
        3,
        "the flags and nothing more"
    );
    assert_eq!(session.undoable().expect("the flag's").intent, "flag");
}

#[test]
fn an_account_a_gesture_changes_nothing_of_still_decides_whether_it_can_be_made() {
    // D-99 is over everything selected (#476). `plain` has no tags, so its message already lacks
    // the one being removed and no share of the gesture is its.
    let (mut session, _) = two_accounts(1);
    session
        .invoke("message.add-tag", Some("work"), false, 1_000)
        .expect("tagged");
    session
        .app_mut()
        .add_account("plain", "minimal")
        .expect("add");
    let plain = session.app_mut().account("plain").expect("open");
    crate::gesture::keep_current(plain);
    let message = plain.ids.next();
    sift_app::insert_message(plain, message, "a message", 1).expect("insert");
    session.app_mut().selection.push(message);

    session
        .begin_invoke("message.remove-tag", Some("work"), false)
        .expect("begun");
    let ended = read_all(&mut session).expect("refused by the first pass");
    assert!(ended.outcome.is_err());
    assert_eq!(session.undoable().expect("the tag's").intent, "add-tag");
}

#[test]
fn a_long_gesture_passes_over_what_is_already_so_and_still_gets_to_the_end() {
    let (mut session, selected) = two_accounts(6);
    session.app_mut().selection.truncate(4);
    session
        .invoke("message.mark-read", None, false, 1_000)
        .expect("read");
    session.app_mut().selection.clone_from(&selected);

    session
        .begin_invoke("message.mark-read", None, false)
        .expect("begun");
    let (ended, _) = finish(&mut session, 3, 2_000);
    assert_eq!((ended.progress.done, ended.progress.total), (12, 12));
    let gesture = ended.outcome.expect("made");
    assert_eq!(gesture.unchanged, selected[..4]);
    assert_eq!(gesture.enqueued, selected[4..]);
    assert_eq!(session.undoable().expect("one").messages, 8);

    // Again, over nothing but what is so: it ends, and the undo is still the last one's.
    session
        .begin_invoke("message.mark-read", None, false)
        .expect("begun");
    let (ended, _) = finish(&mut session, 3, 9_000);
    assert_eq!((ended.progress.done, ended.progress.total), (12, 12));
    let gesture = ended.outcome.expect("no failure");
    assert!(gesture.enqueued.is_empty() && gesture.skipped.is_empty());
    assert_eq!(session.undoable().expect("the last one's").messages, 8);

    session.begin_undo().expect("begun");
    let (ended, _) = finish(&mut session, 3, 10_000);
    assert_eq!(ended.outcome.expect("undone").enqueued, selected[4..]);
    assert_eq!(
        (queued(&mut session, "alpha"), queued(&mut session, "beta")),
        (2, 2),
        "the first gesture's, which it did not take back"
    );
}

#[test]
fn a_long_unflag_is_refused_where_nothing_is_flagged() {
    // #314, by the pass that reads the rows anyway.
    let (mut session, selected) = two_accounts(3);
    let begin = |session: &mut Session| {
        session
            .begin_invoke("message.unflag", None, false)
            .expect("begun");
    };
    begin(&mut session);
    assert!(read_all(&mut session).expect("refused").outcome.is_err());

    // The last one read is enough.
    let selection = core::mem::replace(
        &mut session.app_mut().selection,
        vec![selected[selected.len() - 1]],
    );
    session
        .invoke("message.flag", None, false, 1)
        .expect("flag");
    session.app_mut().selection = selection;
    begin(&mut session);
    assert!(read_all(&mut session).is_none());
}

#[test]
fn what_has_gone_since_a_gesture_began_is_skipped() {
    let (mut session, selected) = two_accounts(4);
    session.begin_invoke(ARCHIVE, None, false).expect("begun");
    // One message goes before it is read, and then a whole account before it is written.
    let alpha = session.app_mut().account("alpha").expect("open");
    let gone = selected[0].to_bytes();
    for table in ["message_location", "message"] {
        let column = if table == "message" {
            "id"
        } else {
            "message_id"
        };
        alpha
            .store
            .store
            .execute(&format!("DELETE FROM {table} WHERE {column} = ?1"), [gone])
            .expect("deleted");
    }
    // The harness's own map of what it ingested would still answer for it.
    alpha.subjects.remove(&selected[0]);
    assert!(read_all(&mut session).is_none());
    session.forget_account("beta").expect("removed");
    // Another account under the same label is not the one the gesture was over.
    session.app_mut().add_account("beta", "rich").expect("add");

    let (ended, _) = finish(&mut session, 2, 1_000);
    let gesture = ended.outcome.expect("what is left");
    assert_eq!(gesture.enqueued, [selected[2], selected[4], selected[6]]);
    assert_eq!(gesture.skipped.len(), 5);
    assert_eq!(queued(&mut session, "beta"), 0);
}
