//! The one-transaction rule — D-82.

use super::*;

#[test]
fn a_page_and_its_cursor_land_together() {
    let s = Scratch::new("one-transaction");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();

    let report = ingest::apply_page(
        &mut account.store,
        folder,
        &page(
            vec![
                present("m1", Provenance::Delivered),
                present("m2", Provenance::Delivered),
            ],
            "c1",
            false,
        )
        .unwrap(),
        &[envelope("m1", "one", 100), envelope("m2", "two", 200)],
        &ids(),
    )
    .unwrap();

    assert_eq!(report.inserted, 2);
    assert_eq!(report.delivered, 2);
    // FR-23's rules are per folder, so each arrival says which folder it arrived in.
    assert_eq!(report.arrivals.len(), report.delivered);
    assert!(report.arrivals.iter().all(|a| a.folder == folder));
    assert_eq!(
        ingest::cursor_of(&account.store, folder).unwrap(),
        Some(Cursor(b"c1".to_vec()))
    );
}

#[test]
fn a_page_that_cannot_be_written_leaves_the_cursor_where_it_was() {
    // The property the transaction exists for. A cursor past unapplied change is silent
    // data loss, and silent in the worst way: the messages were never seen, so nothing
    // afterwards is inconsistent and no repair pass could find it.
    let s = Scratch::new("atomic");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    ingest::apply_page(
        &mut account.store,
        folder,
        &page(vec![], "c-first", false).unwrap(),
        &[],
        &ids(),
    )
    .unwrap();

    // A page naming a folder that does not exist. The message row is written *first* and
    // the location that references the folder fails after it — so if the transaction were
    // not doing its job, a message would be left behind with no cursor describing it.
    let outcome = ingest::apply_page(
        &mut account.store,
        99_999,
        &page(
            vec![present("m1", Provenance::Delivered)],
            "c-second",
            false,
        )
        .unwrap(),
        &[envelope("m1", "one", 100)],
        &ids(),
    );
    assert!(outcome.is_err());

    let held: i64 = account
        .store
        .query_row("SELECT count(*) FROM message", [], |r| r.get(0))
        .unwrap();
    assert_eq!(held, 0, "a row written before the failure survived it");
    assert_eq!(
        ingest::cursor_of(&account.store, folder).unwrap(),
        Some(Cursor(b"c-first".to_vec())),
        "the cursor advanced past change that was not applied"
    );
    assert_eq!(
        ingest::cursor_of(&account.store, 99_999).unwrap(),
        None,
        "a cursor was written for a page that did not apply"
    );
}

#[test]
fn a_flag_change_rewrites_a_held_messages_tags_from_its_refetched_envelope() {
    // FR-37 (#312): a label removed at the provider arrives as a flag change on a message the
    // store already holds. The refetched envelope is the provider's whole word on its tags.
    let s = Scratch::new("flag-tags");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let ids = ids();
    let mut tagged = envelope("m1", "one", 100);
    tagged.tags = vec!["Receipts".into(), "Travel".into()];
    ingest::apply_page(
        &mut account.store,
        folder,
        &page(vec![present("m1", Provenance::Discovered)], "c1", false).unwrap(),
        &[tagged],
        &ids,
    )
    .unwrap();
    let names = |account: &Account| -> Vec<String> {
        let mut stmt = account
            .store
            .prepare(
                "SELECT t.name FROM message_tag mt JOIN tag t ON t.id = mt.tag_id
                 JOIN message m ON m.id = mt.message_id
                 WHERE m.remote_id = 'm1' ORDER BY t.name",
            )
            .unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|n| n.unwrap().trim_matches(['\u{2068}', '\u{2069}']).to_owned())
            .collect()
    };
    assert_eq!(names(&account), ["Receipts", "Travel"]);

    let mut untagged = envelope("m1", "one", 100);
    untagged.tags = vec!["Travel".into()];
    let report = ingest::apply_page(
        &mut account.store,
        folder,
        &page(
            vec![Change::FlagsChanged {
                id: RemoteMessageId("m1".into()),
            }],
            "c2",
            false,
        )
        .unwrap(),
        &[untagged],
        &ids,
    )
    .unwrap();
    assert_eq!(report.updated, 1);
    assert_eq!(names(&account), ["Travel"]);
}

#[test]
fn a_state_read_back_writes_the_state_and_nothing_else_of_the_message() {
    // #498: it is no delta and no search, so an envelope that says more than the state is not
    // believed about the rest, and one for a message not held adds none.
    let s = Scratch::new("read-back");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox(), archive()]).unwrap();
    let mut found = envelope("m1", "one", 100);
    found.tags = vec!["Receipts".into()];
    ingest::ingest_found(&mut account.store, &[found], &ids()).unwrap();
    let rest = |account: &Account| -> (Vec<u8>, Option<Vec<u8>>, String, i64) {
        account
            .store
            .query_row(
                "SELECT m.id, m.thread_id, m.provenance, l.folder_id
                 FROM message m JOIN message_location l ON l.message_id = m.id",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap()
    };
    let before = rest(&account);

    let mut now = envelope("m1", "another subject", 900);
    now.read = true;
    now.flagged = true;
    now.folders = vec![RemoteFolderId("ARCH".into())];
    let written =
        ingest::write_states(&mut account.store, &[now, envelope("m2", "two", 1)]).unwrap();

    assert_eq!(written, 1);
    assert_eq!(rest(&account), before);
    let count = |sql: &str| -> i64 { account.store.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT count(*) FROM message"), 1);
    assert_eq!(count("SELECT count(*) FROM message_location"), 1);
    assert_eq!(count("SELECT count(*) FROM message_tag"), 0);
    let flags = sift_store::flags::word(true, true);
    assert_eq!(count("SELECT flags FROM message"), flags);
}

#[test]
fn reapplying_a_page_changes_nothing_the_second_time() {
    // D-82 leans on this and records it as its weak point: cursor-first makes early deltas
    // redundant rather than lost, which is only safe because reapplication is safe.
    let s = Scratch::new("idempotent");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let ids = ids();
    let delta = page(vec![present("m1", Provenance::Delivered)], "c1", false).unwrap();
    let envelopes = [envelope("m1", "one", 100)];

    ingest::apply_page(&mut account.store, folder, &delta, &envelopes, &ids).unwrap();
    let second = ingest::apply_page(&mut account.store, folder, &delta, &envelopes, &ids).unwrap();

    assert_eq!(second.inserted, 0);
    assert_eq!(second.updated, 1);
    let held: i64 = account
        .store
        .query_row("SELECT count(*) FROM message", [], |r| r.get(0))
        .unwrap();
    assert_eq!(held, 1, "reapplying a page duplicated a message");
}
