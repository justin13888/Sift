//! Where an undone move puts a message back, and what moves nothing (#482, FR-15, D-51).

use super::*;
use sift_provider::capability::{ArchiveSemantics, LocationCardinality};

const MOVE: &str = "message.move-to-folder";
const DELETE: &str = "message.delete-to-trash";

const INBOX: i64 = 1;
const WORK: i64 = 2;
const TRASH: i64 = 3;
const ARCHIVED: i64 = 4;
const SENT: i64 = 5;
const SPAM: i64 = 6;
const KEPT: i64 = 8;

/// One account that keeps every message in some folder, whose folders are all watched and have
/// been read to their end, with `located` messages selected, each in the folders given for it.
fn filed(located: &[&[i64]]) -> (Session, Vec<LocalId>) {
    let mut app = App::new();
    app.add_account("alpha", "rich").expect("add");
    let account = app.account("alpha").expect("open");
    account
        .store
        .store
        .execute_batch(
            "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
             VALUES (2, 'work', NULL, 'Work', 0), (3, 'bin', 'Trash', 'Bin', 0),
                    (4, 'old', 'Archive', 'Old', 0), (5, 'sent', 'Sent', 'Sent', 0),
                    (6, 'junk', 'Spam', 'Junk', 0), (8, 'kept', NULL, 'Kept', 0);
             UPDATE folder SET watched = 1;
             INSERT INTO folder_sync_state (folder_id, state) SELECT id, 'Live' FROM folder WHERE 1
             ON CONFLICT(folder_id) DO UPDATE SET state = 'Live'",
        )
        .expect("folders");
    let ids: Vec<LocalId> = located.iter().map(|_| account.ids.next()).collect();
    for id in &ids {
        sift_app::insert_message(account, *id, "a message", 100).expect("insert");
    }
    app.selection.clone_from(&ids);
    let mut session = Session::new(app);
    for (id, folders) in ids.iter().zip(located) {
        locate(&mut session, *id, folders);
    }
    (session, ids)
}

/// The same where locations are labels: archiving only removes the inbox, and no folder is an
/// archive.
fn labelled(located: &[&[i64]]) -> (Session, Vec<LocalId>) {
    let (mut session, ids) = filed(located);
    let store = &session
        .app_mut()
        .account("alpha")
        .expect("open")
        .store
        .store;
    store
        .execute("DELETE FROM folder WHERE id = 4", [])
        .expect("no archive");
    (session, ids)
}

/// Have the store say `message` is in `folders` and nowhere else, as a sync would.
fn locate(session: &mut Session, message: LocalId, folders: &[i64]) {
    let store = &session
        .app_mut()
        .account("alpha")
        .expect("open")
        .store
        .store;
    let id = message.to_bytes().to_vec();
    store
        .execute("DELETE FROM message_location WHERE message_id = ?1", [&id])
        .expect("nowhere");
    for folder in folders {
        store
            .execute(
                "INSERT INTO message_location (message_id, folder_id) VALUES (?1, ?2)",
                rusqlite::params![id, folder],
            )
            .expect("located");
    }
}

/// What is queued for each message, in order.
fn intents(session: &mut Session) -> Vec<(LocalId, Intent)> {
    let queue = &session.app_mut().account("alpha").expect("open").queue;
    let entries = queue.entries().iter();
    entries.map(|q| (q.message, q.intent.clone())).collect()
}

fn to(folder: i64) -> Intent {
    Intent::MoveTo { folder }
}

/// Make a move to `folder`, or another gesture where there is none.
fn put(session: &mut Session, action: &str, folder: Option<i64>, stepped: bool) -> Gesture {
    let folder = folder.map(|f| f.to_string());
    made(
        session,
        Some(action),
        folder.as_deref().unwrap_or_default(),
        stepped,
    )
}

#[test]
fn an_undone_move_returns_to_where_the_move_before_it_put_the_message() {
    // The store has it in the inbox until a sync says otherwise, whether the first move is still
    // to be sent or has been applied.
    for applied in [false, true] {
        for stepped in [false, true] {
            let (mut session, ids) = filed(&[&[INBOX]]);
            put(&mut session, MOVE, Some(WORK), stepped);
            if applied {
                apply_all(&mut session, "alpha");
            }
            put(&mut session, MOVE, Some(KEPT), stepped);
            made(&mut session, None, "", stepped);
            assert_eq!(
                intents(&mut session),
                [(ids[0], to(WORK))],
                "applied: {applied}, stepped: {stepped}"
            );
        }
    }
}

#[test]
fn the_origin_is_where_each_kind_of_pending_change_left_the_message() {
    // Each is applied and not yet synced, then the message is moved to `Kept` and that undone.
    for (action, archive, back) in [
        (ARCHIVE, ArchiveSemantics::RemoveFromInbox, ARCHIVED),
        (ARCHIVE, ArchiveSemantics::MoveToSpecialUse, ARCHIVED),
        (DELETE, ArchiveSemantics::RemoveFromInbox, TRASH),
        (
            "message.report-junk",
            ArchiveSemantics::RemoveFromInbox,
            SPAM,
        ),
        // Which leaves it where it was.
        ("message.flag", ArchiveSemantics::RemoveFromInbox, INBOX),
    ] {
        let (mut session, ids) = filed(&[&[INBOX]]);
        let account = session.app_mut().account("alpha").expect("open");
        account.capabilities.archive = archive;
        put(&mut session, action, None, false);
        apply_all(&mut session, "alpha");
        put(&mut session, MOVE, Some(KEPT), false);
        session.undo_last(2_000).expect("undone");
        assert_eq!(intents(&mut session), [(ids[0], to(back))], "{action}");
    }

    // One reported and taken back is in the inbox again.
    let (mut session, ids) = filed(&[&[SPAM]]);
    put(&mut session, "message.report-not-junk", None, false);
    apply_all(&mut session, "alpha");
    put(&mut session, ARCHIVE, None, false);
    session.undo_last(2_000).expect("undone");
    assert_eq!(intents(&mut session), [(ids[0], to(INBOX))]);
}

#[test]
fn a_message_already_where_it_would_go_is_left_there_and_by_the_undo() {
    // The first is there and the second is not, so one gesture does both.
    for (action, folder, there, elsewhere, back) in [
        (
            ARCHIVE,
            None,
            &[ARCHIVED, KEPT][..],
            &[INBOX, KEPT][..],
            INBOX,
        ),
        (ARCHIVE, None, &[ARCHIVED], &[KEPT], KEPT),
        (DELETE, None, &[TRASH], &[TRASH, WORK], WORK),
        (MOVE, Some(WORK), &[WORK], &[WORK, KEPT], KEPT),
        (MOVE, Some(INBOX), &[INBOX], &[SENT], SENT),
    ] {
        for stepped in [false, true] {
            let what = format!("{action} from {elsewhere:?}, stepped: {stepped}");
            let (mut session, ids) = filed(&[there, elsewhere]);
            let gesture = put(&mut session, action, folder, stepped);
            assert_eq!(gesture.unchanged, [ids[0]], "{what}");
            assert_eq!(gesture.enqueued, [ids[1]], "{what}");
            assert_eq!(session.undoable().expect("one").messages, 1, "{what}");
            apply_all(&mut session, "alpha");
            let undone = made(&mut session, None, "", stepped);
            assert_eq!(undone.enqueued, [ids[1]], "{what}");
            assert_eq!(intents(&mut session), [(ids[1], to(back))], "{what}");
        }
    }
}

#[test]
fn repeating_an_archive_changes_nothing_and_leaves_the_undo_of_the_first() {
    for applied in [false, true] {
        let (mut session, ids) = filed(&[&[INBOX, KEPT]]);
        put(&mut session, ARCHIVE, None, false);
        if applied {
            apply_all(&mut session, "alpha");
        }
        let again = put(&mut session, ARCHIVE, None, false);
        assert_eq!(again.unchanged, ids);
        assert!(again.enqueued.is_empty() && again.skipped.is_empty());
        session.undo_last(2_000).expect("the first");
        assert_eq!(intents(&mut session), [(ids[0], to(INBOX))]);
    }
}

#[test]
fn an_undone_move_into_the_inbox_never_takes_a_message_out_of_it() {
    let (mut session, _) = filed(&[&[INBOX, KEPT]]);
    let gesture = put(&mut session, MOVE, Some(INBOX), false);
    assert_eq!(gesture.enqueued.len(), 1, "it leaves the other folder");
    apply_all(&mut session, "alpha");
    let undone = session.undo_last(2_000).expect("done");
    assert!(undone.enqueued.is_empty(), "{undone:?}");
    assert!(intents(&mut session).is_empty());
}

#[test]
fn a_label_that_says_something_else_of_a_message_does_not_make_it_elsewhere() {
    // A sent message in the inbox is in the inbox, and one in the bin is in the bin. To take it
    // for one in `Sent` would have the undo take it out of where it was.
    for (action, folder, at) in [
        (MOVE, Some(INBOX), &[INBOX, SENT][..]),
        (MOVE, Some(INBOX), &[INBOX, WORK]),
        (DELETE, None, &[TRASH, SENT]),
        (ARCHIVE, None, &[SENT]),
        (ARCHIVE, None, &[]),
    ] {
        let (mut session, ids) = labelled(&[at]);
        let gesture = put(&mut session, action, folder, false);
        assert_eq!(gesture.unchanged, ids, "{action} at {at:?}");
        assert!(session.undoable().is_none(), "{action} at {at:?}");
    }

    // Deleted, and then moved out of the bin: that is where the undo puts it.
    let (mut session, ids) = labelled(&[&[INBOX, SENT]]);
    put(&mut session, DELETE, None, false);
    apply_all(&mut session, "alpha");
    put(&mut session, MOVE, Some(INBOX), false);
    session.undo_last(2_000).expect("undone");
    assert_eq!(intents(&mut session), [(ids[0], to(TRASH))]);
}

#[test]
fn a_message_archived_out_of_every_label_has_no_origin_while_that_is_pending_too() {
    // It was put back in the inbox, where the person had not had it since they archived it. No
    // folder stands for the archive here, so the undo says that it could not.
    let (mut session, ids) = labelled(&[&[INBOX]]);
    put(&mut session, ARCHIVE, None, false);
    apply_all(&mut session, "alpha");
    put(&mut session, DELETE, None, false);
    let refused = session.undo_last(2_000).expect_err("nowhere");
    assert!(refused.contains("has no compensation"), "{refused}");
    assert_eq!(intents(&mut session), [(ids[0], Intent::DeleteToTrash)]);
}

#[test]
fn a_message_that_may_be_in_the_inbox_too_is_archived_until_the_inbox_has_been_read() {
    // A sync records the folder it walked. Until the inbox has been walked to its end, or where
    // it is not watched, a sent message may be in it with the store saying nothing of it. To
    // leave it alone would have it turn up in the inbox after the person archived it.
    for unread in [
        "UPDATE folder_sync_state SET state = 'Backfilling' WHERE folder_id = 1",
        // The storage budget stopped its history short (#357).
        "UPDATE folder_sync_state SET backfill_position = x'00' WHERE folder_id = 1",
        "DELETE FROM folder_sync_state WHERE folder_id = 1",
        "UPDATE folder SET watched = 0 WHERE id = 1",
    ] {
        for (at, action) in [(SENT, ARCHIVE), (TRASH, DELETE)] {
            let (mut session, ids) = labelled(&[&[at]]);
            let account = session.app_mut().account("alpha").expect("open");
            account.store.store.execute(unread, []).expect("unread");
            let gesture = put(&mut session, action, None, false);
            assert_eq!(gesture.enqueued, ids, "{action}: {unread}");
            // Whatever it was in, it has now been taken out of the inbox.
            let again = put(&mut session, action, None, false);
            assert_eq!(again.unchanged, ids, "{action}: {unread}");
        }
        // One that can be in a single folder is in the one it is stored in.
        let (mut session, ids) = filed(&[&[ARCHIVED]]);
        let account = session.app_mut().account("alpha").expect("open");
        account.capabilities.location_cardinality = LocationCardinality::ExactlyOne;
        account.store.store.execute(unread, []).expect("unread");
        assert_eq!(put(&mut session, ARCHIVE, None, false).unchanged, ids);
    }
}

/// Have the store take `change` as something other than a gesture leaves it.
fn stored(session: &mut Session, change: &str) {
    let account = session.app_mut().account("alpha").expect("open");
    account.store.store.execute(change, []).expect("stored");
}

/// Have a whole sync end, so that nothing applied is waiting to be seen any more.
fn synced(session: &mut Session) {
    let account = session.app_mut().account("alpha").expect("open");
    account.queue.retire_confirmed();
}

#[test]
fn an_undo_takes_a_message_a_search_found_back_to_a_folder_no_sync_reads() {
    // A server search writes where it found a message, and no sync takes that away again. So the
    // store has the message in `Work` still, whatever was done with it since.
    for unread in [
        "UPDATE folder SET watched = 0 WHERE id = 2",
        "UPDATE folder_sync_state SET state = 'Recovering' WHERE folder_id = 2",
        "DELETE FROM folder_sync_state WHERE folder_id = 2",
    ] {
        for (action, folder, into) in [
            (DELETE, None, TRASH),
            (MOVE, Some(KEPT), KEPT),
            (ARCHIVE, None, ARCHIVED),
        ] {
            // Whether or not the folder it went to is one a sync reads.
            for after in [&[WORK][..], &[WORK, into]] {
                for stepped in [false, true] {
                    let what = format!("{action}, then in {after:?}, stepped: {stepped}: {unread}");
                    let (mut session, ids) = filed(&[&[WORK]]);
                    stored(&mut session, unread);
                    put(&mut session, action, folder, stepped);
                    apply_all(&mut session, "alpha");
                    synced(&mut session);
                    locate(&mut session, ids[0], after);
                    let undone = made(&mut session, None, "", stepped);
                    assert_eq!(undone.enqueued, ids, "{what}");
                    assert_eq!(intents(&mut session), [(ids[0], to(WORK))], "{what}");
                }
            }
        }
    }
}

#[test]
fn a_message_is_already_somewhere_only_where_a_sync_reads_that_folder() {
    // It was moved out of `Work` on another device, which nothing here would have heard of. One
    // folder for each message, or labels, makes no difference to that.
    let unread = "UPDATE folder SET watched = 0 WHERE id = 2";
    for cardinality in [
        LocationCardinality::OneOrMore,
        LocationCardinality::ExactlyOne,
    ] {
        for labels in [false, true] {
            let what = format!("{cardinality:?}, labels: {labels}");
            let account = if labels { labelled } else { filed };
            let (mut session, ids) = account(&[&[WORK]]);
            let declared = &mut session.app_mut().account("alpha").expect("open");
            declared.capabilities.location_cardinality = cardinality;
            let known = put(&mut session, MOVE, Some(WORK), false);
            assert_eq!(known.unchanged, ids, "{what}");
            stored(&mut session, unread);
            let gesture = put(&mut session, MOVE, Some(WORK), false);
            assert_eq!(gesture.enqueued, ids, "{what}");
            // This one Sift put there itself.
            let again = put(&mut session, MOVE, Some(WORK), false);
            assert_eq!(again.unchanged, ids, "{what}");
        }
    }
}

#[test]
fn a_message_that_may_be_in_the_bin_too_is_moved_until_the_bin_has_been_read() {
    // A label on a message in the bin does not bring it back. Moving it to that label does.
    for (folder, name) in [(TRASH, "the bin"), (SPAM, "spam")] {
        let (mut session, ids) = labelled(&[&[WORK]]);
        let unread = format!("UPDATE folder SET watched = 0 WHERE id = {folder}");
        stored(&mut session, &unread);
        // An archive takes a message out of neither.
        let archived = put(&mut session, ARCHIVE, None, false);
        assert_eq!(archived.unchanged, ids, "{name}");
        let moved = put(&mut session, MOVE, Some(WORK), false);
        assert_eq!(moved.enqueued, ids, "{name}");
    }
}

#[test]
fn a_move_after_a_restart_is_made_until_the_first_whole_sync() {
    // Moved from the archive to the inbox just before Sift quit: applied, and no sync has said
    // so. The store has it in the archive, and nothing remembers the move.
    for (labels, action, folder, at) in [
        (false, ARCHIVE, None, ARCHIVED),
        (false, MOVE, Some(WORK), WORK),
        (false, DELETE, None, TRASH),
        (true, ARCHIVE, None, SENT),
        (true, MOVE, Some(WORK), WORK),
        (true, DELETE, None, TRASH),
    ] {
        let what = format!("{action} at {at}, labels: {labels}");
        let account = if labels { labelled } else { filed };
        let (mut session, ids) = account(&[&[at]]);
        let queue = &mut session.app_mut().account("alpha").expect("open").queue;
        queue.restore([]);
        let gesture = put(&mut session, action, folder, false);
        assert_eq!(gesture.enqueued, ids, "{what}");
        // What was done since the restart is known.
        let again = put(&mut session, action, folder, false);
        assert_eq!(again.unchanged, ids, "{what}");
        apply_all(&mut session, "alpha");
        synced(&mut session);
        let after = put(&mut session, action, folder, false);
        assert_eq!(after.unchanged, ids, "{what}");
    }
}

#[test]
fn a_move_whose_effect_cannot_be_said_is_made() {
    // The account no longer shows a bin, so where a deleted message lands is not known.
    let (mut session, ids) = labelled(&[&[INBOX]]);
    let account = session.app_mut().account("alpha").expect("open");
    let store = &account.store.store;
    store
        .execute("UPDATE folder SET retired = 1 WHERE id = 3", [])
        .expect("retired");
    assert_eq!(put(&mut session, DELETE, None, false).enqueued, ids);
    session.undo_last(2_000).expect("undone");
    assert_eq!(
        intents(&mut session),
        [(ids[0], Intent::DeleteToTrash), (ids[0], to(INBOX))]
    );
}
