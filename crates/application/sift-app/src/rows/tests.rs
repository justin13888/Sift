use super::*;
use crate::App;

#[test]
fn a_folder_lists_only_what_the_store_records_in_it() {
    let mut app = App::new();
    app.add_account("mail", "rich").expect("add");
    let account = app.account("mail").expect("open");
    account
        .store
        .store
        .execute(
            "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (2, 'work', NULL, 'Work', 1)",
            [],
        )
        .expect("folder");
    let inbox = LocalId::from_u128(1);
    let work = LocalId::from_u128(2);
    crate::insert_message(account, inbox, "in the inbox", 100).expect("insert");
    crate::insert_message(account, work, "filed under work", 200).expect("insert");
    account
        .store
        .store
        .execute(
            "UPDATE message_location SET folder_id = 2 WHERE message_id = ?1",
            rusqlite::params![work.to_bytes().to_vec()],
        )
        .expect("move");

    let account = app.account("mail").expect("open");
    let subjects = |folder| -> Vec<String> {
        folder_rows(account, folder, 50)
            .expect("rows")
            .into_iter()
            .map(|r| r.subject)
            .collect()
    };
    assert_eq!(subjects(1), ["in the inbox"]);
    assert_eq!(subjects(2), ["filed under work"]);
    assert!(subjects(99).is_empty(), "a folder nobody has holds nothing");
    // The account's own list is still every message, newest first.
    assert_eq!(message_rows(account, 50).expect("rows").len(), 2);
}

#[test]
fn what_a_message_already_holds_is_read_through_what_is_pending() {
    use sift_mutations::intent::Intent;
    let mut app = App::new();
    app.add_account("mail", "rich").expect("add");
    let account = app.account("mail").expect("open");
    let id = LocalId::from_u128(1);
    crate::insert_message(account, id, "a message", 100).expect("insert");
    let mut pending = Pending::default();
    let tag = |name: &str| Intent::AddTag {
        name: name.to_owned(),
    };
    let untag = |name: &str| Intent::RemoveTag {
        name: name.to_owned(),
    };
    let mut holds = |account: &OpenAccount, intent: &Intent| {
        already_holds(account, &mut pending, None, id, intent).shown
    };

    // The store's word, where nothing is pending: unread, unflagged and untagged.
    assert_eq!(holds(account, &Intent::MarkRead), Some(false));
    assert_eq!(holds(account, &Intent::MarkUnread), Some(true));
    assert_eq!(holds(account, &Intent::Flag), Some(false));
    assert_eq!(holds(account, &Intent::Unflag), Some(true));
    assert_eq!(holds(account, &tag("work")), Some(false));
    assert_eq!(holds(account, &untag("work")), Some(true));

    // What is pending over it, by the last that says, and one tag says nothing of another.
    for (n, intent) in (1..).zip([Intent::Flag, tag("work"), untag("home"), Intent::Archive]) {
        account.queue.enqueue(n, id, intent, 0);
    }
    assert_eq!(holds(account, &Intent::Flag), Some(true));
    assert_eq!(holds(account, &Intent::MarkRead), Some(false));
    assert_eq!(holds(account, &tag("work")), Some(true));
    assert_eq!(holds(account, &untag("work")), Some(false));
    assert_eq!(holds(account, &untag("home")), Some(true));

    // One that has expired has stopped being so (L-17), and asking again asks again.
    assert_eq!(account.queue.expire(u64::MAX).len(), 4);
    assert_eq!(holds(account, &Intent::Flag), Some(false));

    // Not a state, and not a message.
    assert_eq!(holds(account, &Intent::Archive), None);
    assert_eq!(holds(account, &Intent::ReportJunk), None);
    let nobody = LocalId::from_u128(2);
    assert_eq!(
        already_holds(
            account,
            &mut Pending::default(),
            None,
            nobody,
            &Intent::Flag
        ),
        AsAsked::default()
    );
}

#[test]
fn a_tag_in_another_case_is_held_only_as_the_account_says() {
    // #476. A server whose tags are case-insensitive may return `work` for what was typed as
    // `Work`, and either may be in the store or pending.
    use sift_mutations::intent::Intent;
    use sift_provider::capability::TagIdentity::{CaseInsensitive, Exact, Undeclared};
    let tag = |name: &str| Intent::AddTag { name: name.into() };
    let untag = |name: &str| Intent::RemoveTag { name: name.into() };
    let id = LocalId::from_u128(1);
    for (stored, typed) in [("work", "Work"), ("Work", "work")] {
        let mut app = App::new();
        app.add_account("mail", "rich").expect("add");
        let account = app.account("mail").expect("open");
        crate::insert_message(account, id, "a message", 100).expect("insert");
        synced_tag(account, id, stored);
        let held = |account: &OpenAccount, intent: &Intent| {
            already_holds(account, &mut Pending::default(), None, id, intent).shown
        };
        let listed = |account: &OpenAccount| tag_rows(account, stored, 50).expect("rows").len();

        for (identity, add, remove) in [
            (CaseInsensitive, Some(true), Some(false)),
            (Exact, Some(false), Some(true)),
            (Undeclared, None, None),
        ] {
            account.capabilities.tag_identity = identity;
            assert_eq!(held(account, &tag(typed)), add, "{identity:?}, {typed}");
            assert_eq!(
                held(account, &untag(typed)),
                remove,
                "{identity:?}, {typed}"
            );
            assert_eq!(held(account, &tag(stored)), Some(true));
            assert_eq!(held(account, &tag("works")), Some(false));
        }

        // The same of what is pending, which the list of the tag reads by the same rule.
        account.queue.enqueue(1, id, untag(typed), 0);
        for (identity, add, rows) in [
            (CaseInsensitive, Some(false), 0),
            (Exact, Some(true), 1),
            (Undeclared, None, 1),
        ] {
            account.capabilities.tag_identity = identity;
            assert_eq!(held(account, &tag(stored)), add, "{identity:?}, {typed}");
            assert_eq!(listed(account), rows, "{identity:?}, {typed}");
        }

        // One that may be another tag leaves what is so whichever it is.
        account.queue.enqueue(2, id, tag(stored), 0);
        account.queue.enqueue(3, id, tag(typed), 0);
        account.capabilities.tag_identity = Undeclared;
        assert_eq!(held(account, &tag(stored)), Some(true));
    }
}

#[test]
fn a_tag_typed_in_another_normalization_form_is_the_one_stored() {
    use sift_mutations::intent::Intent;
    let mut app = App::new();
    app.add_account("mail", "rich").expect("add");
    let account = app.account("mail").expect("open");
    let (composed, decomposed) = ("caf\u{e9}", "cafe\u{301}");
    let add = |name: &str| Intent::AddTag { name: name.into() };
    let (pending, synced) = (LocalId::from_u128(1), LocalId::from_u128(2));
    for id in [pending, synced] {
        crate::insert_message(account, id, "a message", 100).expect("insert");
    }
    account.queue.enqueue(1, pending, add(decomposed), 0);
    synced_tag(account, synced, decomposed);
    for id in [pending, synced] {
        let holds = already_holds(account, &mut Pending::default(), None, id, &add(composed));
        assert_eq!(holds.shown, Some(true));
    }
}

/// Have the store say `message` carries `name`, as a sync would.
fn synced_tag(account: &OpenAccount, message: LocalId, name: &str) {
    let store = &account.store.store;
    let name = sift_foundation::normalize::for_display(name);
    store
        .execute("INSERT INTO tag (name) VALUES (?1)", [name.as_str()])
        .expect("tag");
    store
        .execute(
            "INSERT INTO message_tag (message_id, tag_id)
             SELECT ?1, id FROM tag WHERE name = ?2",
            rusqlite::params![message.to_bytes().to_vec(), name.as_str()],
        )
        .expect("tagged");
}

#[test]
fn a_junk_report_being_undone_shows_the_row_again_in_the_list() {
    use sift_mutations::intent::Intent;
    let mut app = App::new();
    app.add_account("mail", "rich").expect("add");
    let account = app.account("mail").expect("open");
    let id = LocalId::from_u128(1);
    crate::insert_message(account, id, "reported", 100).expect("insert");
    let listed = |account: &OpenAccount| -> Vec<LocalId> {
        message_rows(account, 50)
            .expect("rows")
            .into_iter()
            .map(|r| r.id)
            .collect()
    };

    account.queue.enqueue(1, id, Intent::ReportJunk, 0);
    assert!(listed(account).is_empty(), "a junk report hides the row");
    // FR-15's compensation, queued behind the report: the last intent decides (#214).
    account.queue.enqueue(2, id, Intent::ReportNotJunk, 1);
    assert_eq!(listed(account), [id]);
}

/// Three messages, two of them one conversation, and the store said so.
fn threaded(app: &mut App) -> (LocalId, LocalId, LocalId) {
    app.add_account("mail", "rich").expect("add");
    let account = app.account("mail").expect("open");
    let (first, reply, alone) = (
        LocalId::from_u128(1),
        LocalId::from_u128(2),
        LocalId::from_u128(3),
    );
    crate::insert_message(account, first, "lunch?", 100).expect("insert");
    crate::insert_message(account, reply, "re: lunch?", 300).expect("insert");
    crate::insert_message(account, alone, "invoice", 200).expect("insert");
    let thread = LocalId::from_u128(99).to_bytes().to_vec();
    account
        .store
        .store
        .execute(
            "INSERT INTO thread (id, last_activity_millis, message_count)
                 VALUES (?1, 300, 2)",
            [&thread],
        )
        .expect("thread");
    for member in [first, reply] {
        account
            .store
            .store
            .execute(
                "UPDATE message SET thread_id = ?1 WHERE id = ?2",
                rusqlite::params![&thread, member.to_bytes().to_vec()],
            )
            .expect("join");
    }
    (first, reply, alone)
}

#[test]
fn a_thread_lists_its_members_oldest_first_from_any_of_them() {
    // D-54's rows: the conversation in the order it was written, whichever member the
    // person expanded it from.
    let mut app = App::new();
    let (first, reply, alone) = threaded(&mut app);
    let account = app.account("mail").expect("open");
    for from in [first, reply] {
        let ids: Vec<LocalId> = thread_rows(account, from, 50)
            .expect("rows")
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, [first, reply]);
    }
    // A message that belongs to no other is its own thread of one, not an empty one.
    let ids: Vec<LocalId> = thread_rows(account, alone, 50)
        .expect("rows")
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, [alone]);
    // And the bound is honoured.
    assert_eq!(thread_rows(account, first, 1).expect("rows").len(), 1);
    // A message nobody holds has no thread to list.
    assert!(
        thread_rows(account, LocalId::from_u128(42), 50)
            .expect("rows")
            .is_empty()
    );
}

#[test]
fn only_a_message_with_company_is_a_thread() {
    let mut app = App::new();
    let (first, reply, alone) = threaded(&mut app);
    let account = app.account("mail").expect("open");
    assert!(is_thread(account, first).expect("read"));
    assert!(is_thread(account, reply).expect("read"));
    assert!(!is_thread(account, alone).expect("read"), "a thread of one");
    assert!(!is_thread(account, LocalId::from_u128(42)).expect("read"));
}

#[test]
fn a_member_being_archived_stays_and_one_being_binned_goes() {
    // D-51 with the thread's rule: an archived member is still a member once it settles,
    // so it is not hidden while it is queued; one going to the Trash leaves at once.
    use sift_mutations::intent::Intent;
    let mut app = App::new();
    let (first, reply, _) = threaded(&mut app);
    let account = app.account("mail").expect("open");
    account.queue.enqueue(1, first, Intent::Archive, 0);
    let rows = thread_rows(account, reply, 50).expect("rows");
    assert_eq!(
        rows.iter().map(|r| r.id).collect::<Vec<_>>(),
        [first, reply]
    );
    assert_eq!(rows[0].pending, ["archive"], "listed, and marked pending");
    account.queue.enqueue(2, first, Intent::DeleteToTrash, 1);
    let ids: Vec<LocalId> = thread_rows(account, reply, 50)
        .expect("rows")
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, [reply]);
}

#[test]
fn a_member_in_the_bin_is_not_part_of_the_conversation() {
    let mut app = App::new();
    let (first, reply, _) = threaded(&mut app);
    let account = app.account("mail").expect("open");
    account
        .store
        .store
        .execute(
            "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (3, 'bin', 'Trash', 'Trash', 1)",
            [],
        )
        .expect("folder");
    account
        .store
        .store
        .execute(
            "UPDATE message_location SET folder_id = 3 WHERE message_id = ?1",
            rusqlite::params![first.to_bytes().to_vec()],
        )
        .expect("bin");
    let ids = |from| -> Vec<LocalId> {
        thread_rows(account, from, 50)
            .expect("rows")
            .into_iter()
            .map(|r| r.id)
            .collect()
    };
    assert_eq!(ids(reply), [reply], "the binned message is left out");
    assert_eq!(
        ids(first),
        [first, reply],
        "except where it was expanded from"
    );
    assert!(
        !is_thread(account, reply).expect("read"),
        "no thread whose only company is in the bin"
    );
    assert!(is_thread(account, first).expect("read"));
}

/// `threaded`, with `first` recorded in a bin folder of `special_use`.
fn binned(app: &mut App, special_use: &str) -> (LocalId, LocalId) {
    let (first, reply, _) = threaded(app);
    let account = app.account("mail").expect("open");
    account
        .store
        .store
        .execute(
            "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (3, 'bin', ?1, 'Bin', 1)",
            [special_use],
        )
        .expect("folder");
    account
        .store
        .store
        .execute(
            "UPDATE message_location SET folder_id = 3 WHERE message_id = ?1",
            rusqlite::params![first.to_bytes().to_vec()],
        )
        .expect("bin");
    (first, reply)
}

#[test]
fn a_member_being_taken_out_of_the_bin_is_listed_while_it_is_queued() {
    // #212: the converse of an archived member staying. A member in the Trash being moved
    // back is a member once that settles, so it is listed now, marked pending — and
    // `is_thread` agrees that it is company.
    use sift_mutations::intent::Intent;
    let mut app = App::new();
    let (first, reply) = binned(&mut app, "Trash");
    let account = app.account("mail").expect("open");
    assert!(!is_thread(account, reply).expect("read"));
    account
        .queue
        .enqueue(1, first, Intent::MoveTo { folder: 1 }, 0);
    let rows = thread_rows(account, reply, 50).expect("rows");
    assert_eq!(
        rows.iter().map(|r| r.id).collect::<Vec<_>>(),
        [first, reply]
    );
    assert_eq!(rows[0].pending, ["move-to"], "listed, and marked pending");
    assert!(is_thread(account, reply).expect("read"));
    // The last intent decides: sent back to the Trash, it is out again, in both.
    account.queue.enqueue(2, first, Intent::DeleteToTrash, 1);
    let ids: Vec<LocalId> = thread_rows(account, reply, 50)
        .expect("rows")
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, [reply]);
    assert!(!is_thread(account, reply).expect("read"));
}

#[test]
fn a_member_reported_not_junk_is_listed_and_one_moved_within_the_bin_is_not() {
    use sift_mutations::intent::Intent;
    let mut app = App::new();
    let (first, reply) = binned(&mut app, "Spam");
    let account = app.account("mail").expect("open");
    // A move from Spam to Spam is not out of the bin.
    account
        .queue
        .enqueue(1, first, Intent::MoveTo { folder: 3 }, 0);
    assert_eq!(thread_rows(account, reply, 50).expect("rows").len(), 1);
    assert!(!is_thread(account, reply).expect("read"));
    // Not junk takes it out of Spam, and is the last word over the move before it.
    account.queue.enqueue(2, first, Intent::ReportNotJunk, 1);
    let ids: Vec<LocalId> = thread_rows(account, reply, 50)
        .expect("rows")
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, [first, reply]);
    assert!(is_thread(account, reply).expect("read"));
    // A rescued member still counts against the bound, before the rows it displaces.
    assert_eq!(
        thread_rows(account, reply, 1)
            .expect("rows")
            .into_iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [first]
    );
}

#[test]
fn an_intent_that_leaves_a_member_in_the_bin_does_not_list_it() {
    // An archive that only removes the inbox, and not junk on a Trash member, leave the
    // member in the bin once they settle — so it is not listed while they are queued.
    use sift_mutations::intent::Intent;
    for (bin, intent) in [
        ("Trash", Intent::Archive),
        ("Spam", Intent::Archive),
        ("Trash", Intent::ReportNotJunk),
    ] {
        let mut app = App::new();
        let (first, reply) = binned(&mut app, bin);
        let account = app.account("mail").expect("open");
        account.queue.enqueue(1, first, intent.clone(), 0);
        let ids: Vec<LocalId> = thread_rows(account, reply, 50)
            .expect("rows")
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, [reply], "{intent:?} from {bin}");
        assert!(!is_thread(account, reply).expect("read"), "{intent:?}");
    }
}

#[test]
fn an_archive_that_is_a_move_takes_a_member_out_of_the_bin() {
    use sift_mutations::intent::Intent;
    let mut app = App::new();
    let (first, reply) = binned(&mut app, "Trash");
    let account = app.account("mail").expect("open");
    account.capabilities.archive = ArchiveSemantics::MoveToSpecialUse;
    account.queue.enqueue(1, first, Intent::Archive, 0);
    let rows = thread_rows(account, reply, 50).expect("rows");
    assert_eq!(
        rows.iter().map(|r| r.id).collect::<Vec<_>>(),
        [first, reply]
    );
    assert_eq!(rows[0].pending, ["archive"]);
    assert!(is_thread(account, reply).expect("read"));
}

#[test]
fn a_tag_lists_what_carries_it_outside_the_bin_through_the_overlay() {
    // #341: a tag spans folders, leaves out the bin, and follows the person's own gestures.
    use sift_mutations::intent::Intent;
    let mut app = App::new();
    let (first, reply) = binned(&mut app, "Trash");
    let alone = LocalId::from_u128(3);
    let account = app.account("mail").expect("open");
    for name in ["Work", "Work/Clients"] {
        account
            .store
            .store
            .execute(
                "INSERT INTO tag (name) VALUES (?1)",
                [sift_foundation::normalize::for_display(name).as_str()],
            )
            .expect("tag");
    }
    for (message, name) in [
        (first, "Work"),
        (reply, "Work"),
        (alone, "Work"),
        (alone, "Work/Clients"),
    ] {
        account
            .store
            .store
            .execute(
                "INSERT INTO message_tag (message_id, tag_id) SELECT ?1, id FROM tag WHERE name = ?2",
                rusqlite::params![
                    message.to_bytes().to_vec(),
                    sift_foundation::normalize::for_display(name).as_str()
                ],
            )
            .expect("message tag");
    }
    let listed = |account: &OpenAccount, tag: &str| -> Vec<LocalId> {
        tag_rows(account, tag, 50)
            .expect("rows")
            .into_iter()
            .map(|r| r.id)
            .collect()
    };
    // Newest first, and the message in the Trash is not listed.
    assert_eq!(listed(account, "Work"), [reply, alone]);
    // A tag is its whole name: the parent does not list its child's messages, nor the reverse.
    assert_eq!(listed(account, "Work/Clients"), [alone]);
    assert!(listed(account, "Nobody").is_empty());

    account.queue.enqueue(
        1,
        alone,
        Intent::RemoveTag {
            name: "Work".into(),
        },
        0,
    );
    assert_eq!(
        listed(account, "Work"),
        [reply],
        "a removal hides the row at once"
    );
    assert_eq!(
        listed(account, "Work/Clients"),
        [alone],
        "and only from that tag"
    );
    account.queue.enqueue(
        2,
        alone,
        Intent::AddTag {
            name: "Work".into(),
        },
        1,
    );
    assert_eq!(
        listed(account, "Work"),
        [reply, alone],
        "the last tag intent decides"
    );
    account.queue.enqueue(3, reply, Intent::Archive, 2);
    assert_eq!(
        listed(account, "Work"),
        [reply, alone],
        "an archived message keeps its tag"
    );
    account.queue.enqueue(4, reply, Intent::DeleteToTrash, 3);
    assert_eq!(
        listed(account, "Work"),
        [alone],
        "one going to the Trash leaves at once"
    );
}

/// A mailbox where the lists a walk is worst at are all present: a folder of old mail, one
/// that is dense, one that is empty, a rare tag and a common one, received times that tie, and
/// changes pending on some of it.
fn varied() -> App {
    use sift_mutations::intent::Intent;
    let mut app = App::new();
    app.add_account("mail", "rich").expect("add");
    let account = app.account("mail").expect("open");
    account
        .store
        .store
        .execute_batch(
            "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (2, 'old', NULL, 'Old', 1), (3, 'busy', NULL, 'Busy', 1),
                        (4, 'none', NULL, 'None', 1), (5, 'bin', 'Trash', 'Bin', 1);",
        )
        .expect("folders");
    for n in 0..120_u32 {
        let id = LocalId::from_u128(u128::from(n * 7 % 120) + 1);
        crate::insert_message(account, id, "m", u64::from(n / 3)).expect("insert");
        let folder = match n {
            0..9 => 2,
            _ if n % 2 == 0 => 3,
            _ if n % 11 == 0 => 5,
            _ => 1,
        };
        let key = id.to_bytes().to_vec();
        let store = &account.store.store;
        store
            .execute(
                "UPDATE message_location SET folder_id = ?2 WHERE message_id = ?1",
                rusqlite::params![key, folder],
            )
            .expect("moved");
        for (tag, carries) in [("common", n % 3 == 0), ("rare", n % 40 == 5)] {
            let name = sift_foundation::normalize::for_display(tag);
            store
                .execute(
                    "INSERT OR IGNORE INTO tag (name) VALUES (?1)",
                    [name.as_str()],
                )
                .expect("tag");
            if carries {
                store
                    .execute(
                        "INSERT INTO message_tag (message_id, tag_id)
                         SELECT ?1, id FROM tag WHERE name = ?2",
                        rusqlite::params![key, name.as_str()],
                    )
                    .expect("tagged");
            }
        }
    }
    for (sequence, n) in (1..=120_u128).step_by(13).enumerate() {
        let intent = if sequence % 2 == 0 {
            Intent::Archive
        } else {
            Intent::MarkRead
        };
        account.queue.enqueue(n, LocalId::from_u128(n), intent, 0);
    }
    app
}

#[test]
fn a_list_read_in_steps_is_the_list_one_statement_reads() {
    // D-152: the walk passes over a sparse folder a step at a time and takes a small one from
    // its own index. Whichever it did, and wherever the steps fell, the list is the same.
    let mut app = varied();
    let account = app.account("mail").expect("open");
    let one_statement = |predicate: &str, view: View, limit: u32| {
        read_as(
            account,
            &account.queue.overlay(),
            &format!(
                "{COLUMNS} WHERE {predicate}
                 ORDER BY m.received_at_millis DESC, m.id DESC LIMIT {limit}"
            ),
            [],
            view,
        )
        .expect("one statement")
    };
    let in_folder = |folder: i64| {
        format!(
            "EXISTS (SELECT 1 FROM message_location l
                     WHERE l.message_id = m.id AND l.folder_id = {folder})"
        )
    };
    let tagged = |tag: &str| {
        format!(
            "NOT {IN_THE_BIN} AND EXISTS (
                 SELECT 1 FROM message_tag mt JOIN tag t ON t.id = mt.tag_id
                 WHERE mt.message_id = m.id AND t.name = '{}')",
            sift_foundation::normalize::for_display(tag).as_str()
        )
    };
    let lists = [
        (Listed::All, "1".to_owned(), View::List),
        (Listed::Folder(2), in_folder(2), View::List),
        (Listed::Folder(3), in_folder(3), View::List),
        (Listed::Folder(4), in_folder(4), View::List),
        (Listed::Folder(99), in_folder(99), View::List),
        (Listed::Tag("common".into()), tagged("common"), View::Thread),
        (Listed::Tag("rare".into()), tagged("rare"), View::Thread),
        (Listed::Tag("nobody".into()), tagged("nobody"), View::Thread),
    ];
    for (listed, predicate, view) in lists {
        for limit in [0, 1, 7, 50, 500] {
            let whole = one_statement(&predicate, view, limit);
            for step in [1, 2, 8, 60, 1_000] {
                let places = Walk::new(listed.clone(), limit)
                    .finish(account, step)
                    .expect("walked");
                assert!(places.is_sorted_by(|a, b| a > b), "{listed:?} out of order");
                let ids: Vec<LocalId> = places.iter().map(|p| p.id).collect();
                let mut rows =
                    rows_of(account, &mut Pending::default(), &listed, &ids).expect("rows");
                rows.sort_by(newest_first);
                assert_eq!(rows, whole, "{listed:?}, {limit} in steps of {step}");
            }
        }
    }
}

#[test]
fn a_walk_passes_no_more_than_its_step() {
    // The bound itself: a folder of the oldest mail is not found by one step that passed
    // everything newer.
    let mut app = varied();
    let account = app.account("mail").expect("open");
    let mut walk = Walk::new(Listed::Folder(2), 50);
    let mut steps = 0;
    while !walk.is_done() {
        walk.step(account, 5).expect("step");
        steps += 1;
    }
    // 120 messages, five at a time, and one more to find the end.
    assert_eq!(steps, 25);
    assert_eq!(walk.into_places().len(), 9);
}

#[test]
fn passing_a_message_reads_the_order_index_and_not_the_message() {
    // What makes a step cheap. A message row is wide enough to be a page of its own, and a
    // sparse folder passes most of a mailbox.
    let mut app = varied();
    let store = &app.account("mail").expect("open").store.store;
    let plan: Vec<String> = store
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT m.id, m.at, EXISTS (SELECT 1 FROM message_location l
                                        WHERE l.message_id = m.id AND l.folder_id = 2)
             FROM (SELECT id, received_at_millis AS at FROM message
                   WHERE (received_at_millis, id) < (5, X'00')
                   ORDER BY received_at_millis DESC, id DESC LIMIT 5) m",
        )
        .expect("plan")
        .query_map([], |r| r.get::<_, String>(3))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("steps");
    assert!(
        plan.iter()
            .any(|step| step.contains("SEARCH message USING COVERING INDEX message_order")),
        "{plan:?}"
    );
    assert!(
        !plan.iter().any(|step| step.contains("TEMP B-TREE")),
        "{plan:?}"
    );
}
