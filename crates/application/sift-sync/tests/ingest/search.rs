//! What a server-side search found — FR-21.

use super::*;

#[test]
fn a_found_message_is_discovered_moves_no_cursor_and_keeps_an_identity_already_held() {
    let s = Scratch::new("found");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox(), archive()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let ids = ids();
    ingest::apply_page(
        &mut account.store,
        folder,
        &page(vec![present("m1", Provenance::Delivered)], "c1", false).unwrap(),
        &[envelope("m1", "held", 100)],
        &ids,
    )
    .unwrap();
    let held: Vec<u8> = account
        .store
        .query_row("SELECT id FROM message WHERE remote_id = 'm1'", [], |r| {
            r.get(0)
        })
        .unwrap();

    // One held, one in two folders, one in a folder nobody enumerated.
    let mut two = envelope("m2", "in two places", 200);
    two.folders = vec![
        RemoteFolderId("INBOX".into()),
        RemoteFolderId("ARCH".into()),
    ];
    let mut nowhere = envelope("m3", "nowhere known", 300);
    nowhere.folders = vec![RemoteFolderId("UNSEEN-FOLDER".into())];
    let found = ingest::ingest_found(
        &mut account.store,
        &[envelope("m1", "held", 100), two, nowhere],
        &ids,
    )
    .unwrap();

    assert_eq!(found.len(), 3);
    assert_eq!(
        found[0].1.to_bytes().to_vec(),
        held,
        "a message already held was given a second identity"
    );
    let count = |sql: &str| -> i64 { account.store.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT count(*) FROM message"), 3);
    assert_eq!(
        count(
            "SELECT count(*) FROM message_location l JOIN message m ON m.id = l.message_id
             WHERE m.remote_id = 'm2'"
        ),
        2
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM message_location l JOIN message m ON m.id = l.message_id
             WHERE m.remote_id = 'm3'"
        ),
        0,
        "a folder nobody enumerated was invented"
    );
    // FR-23: a search is never an arrival, and a held message keeps what it arrived with.
    assert_eq!(
        count("SELECT count(*) FROM message WHERE provenance = 'Discovered'"),
        2
    );
    assert_eq!(
        count("SELECT count(*) FROM message WHERE remote_id = 'm1' AND provenance = 'Delivered'"),
        1
    );
    // D-82: no folder's position moved, because a search is not a delta.
    let cursor: Vec<u8> = account
        .store
        .query_row(
            "SELECT cursor FROM folder_sync_state WHERE folder_id = ?1",
            [folder],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cursor, b"c1");
    assert_eq!(
        count("SELECT count(*) FROM folder_sync_state"),
        1,
        "a search wrote a folder's sync state"
    );
}

#[test]
fn a_hit_in_no_folder_the_provider_stops_answering_for_is_removed_with_its_index_entry() {
    // D-129 (#130): the re-check lists only rows in no location, keeps what the provider still
    // answers for, and deletes what it does not — from the store and from the full-text index.
    let s = Scratch::new("locationless");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox(), archive()]).unwrap();
    let ids = ids();
    let mut gone = envelope("m1", "vanishing quokka", 100);
    gone.folders = vec![];
    let mut kept = envelope("m2", "still archived", 200);
    kept.folders = vec![];
    ingest::ingest_found(
        &mut account.store,
        &[gone, kept.clone(), envelope("m3", "in the inbox", 300)],
        &ids,
    )
    .unwrap();

    let listed = ingest::locationless(&account.store).unwrap();
    assert_eq!(
        listed,
        vec![RemoteMessageId("m1".into()), RemoteMessageId("m2".into())],
        "a row with a location was listed, or one without was not"
    );

    // The provider answers for m2 — now in the archive — and no longer for m1.
    kept.folders = vec![RemoteFolderId("ARCH".into())];
    let removed =
        ingest::reconcile_locationless(&mut account.store, &listed, &[kept], &[], &ids).unwrap();
    assert_eq!(removed, 1);
    let count = |sql: &str| -> i64 { account.store.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(
        count("SELECT count(*) FROM message WHERE remote_id = 'm1'"),
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM message_text WHERE message_text MATCH 'quokka'"),
        0,
        "local search still finds a message the store no longer holds"
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM message_location l JOIN message m ON m.id = l.message_id
             WHERE m.remote_id = 'm2'"
        ),
        1,
        "an answered hit did not land in the folder it now names"
    );
    assert_eq!(count("SELECT count(*) FROM message"), 2);
    assert!(ingest::locationless(&account.store).unwrap().is_empty());
}

#[test]
fn a_reconcile_spares_a_row_a_delta_gave_a_location_meanwhile() {
    // The list is read before the round trip and settled after it, so a delta may have reached
    // a listed row in between. That row is the delta's, whatever the re-check heard.
    let s = Scratch::new("locationless-raced");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let ids = ids();
    let mut hit = envelope("m1", "found", 100);
    hit.folders = vec![];
    ingest::ingest_found(&mut account.store, &[hit], &ids).unwrap();
    let listed = ingest::locationless(&account.store).unwrap();
    ingest::ingest_found(&mut account.store, &[envelope("m1", "found", 100)], &ids).unwrap();

    let removed =
        ingest::reconcile_locationless(&mut account.store, &listed, &[], &[], &ids).unwrap();
    assert_eq!(removed, 0);
    let held: i64 = account
        .store
        .query_row("SELECT count(*) FROM message", [], |r| r.get(0))
        .unwrap();
    assert_eq!(held, 1);
}

#[test]
fn a_reconcile_spares_a_row_the_caller_names_as_spared() {
    // D-102's spared set — a queued intent's target, a message open in a reader — outlives the
    // provider's silence: deleting it would leave the intent nothing to resolve at any flush.
    let s = Scratch::new("locationless-spared");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let ids = ids();
    let mut queued = envelope("m1", "queued", 100);
    queued.folders = vec![];
    let mut idle = envelope("m2", "idle", 200);
    idle.folders = vec![];
    let found = ingest::ingest_found(&mut account.store, &[queued, idle], &ids).unwrap();
    let listed = ingest::locationless(&account.store).unwrap();

    let removed =
        ingest::reconcile_locationless(&mut account.store, &listed, &[], &[found[0].1], &ids)
            .unwrap();
    assert_eq!(
        removed, 1,
        "the unspared row was kept, or the spared one went"
    );
    let remaining: String = account
        .store
        .query_row("SELECT remote_id FROM message", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining, "m1");
}

#[test]
fn sparing_one_row_on_a_remote_id_does_not_shield_another_on_the_same_id() {
    // #336: the remote-id index is not unique, so one identifier can name two unplaced rows.
    // Whichever of the two is spared, the other still goes — a settle that looked at only the
    // first row the identifier names would keep both in one of these two orders.
    for spare in 0..2 {
        let s = Scratch::new(&format!("locationless-shared-{spare}"));
        let mut account = s.open();
        ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
        let ids = ids();
        let mut first = envelope("m1", "first", 100);
        first.folders = vec![];
        let mut second = envelope("m2", "second", 200);
        second.folders = vec![];
        let found = ingest::ingest_found(&mut account.store, &[first, second], &ids).unwrap();
        // Ingest keys on the remote id, so the second row on one id is made here directly.
        account
            .store
            .execute(
                "UPDATE message SET remote_id = 'm1' WHERE remote_id = 'm2'",
                [],
            )
            .unwrap();
        let listed = ingest::locationless(&account.store).unwrap();
        assert_eq!(listed, vec![RemoteMessageId("m1".into()); 2]);

        let spared = found[spare].1;
        let removed = ingest::reconcile_locationless(
            &mut account.store,
            &[RemoteMessageId("m1".into())],
            &[],
            &[spared],
            &ids,
        )
        .unwrap();
        assert_eq!(
            removed, 1,
            "sparing row {spare} shielded the other row on its remote id"
        );
        let remaining: Vec<u8> = account
            .store
            .query_row("SELECT id FROM message", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            remaining,
            spared.to_bytes().to_vec(),
            "the spared row went and the unspared one was kept"
        );
    }
}

#[test]
fn a_retired_folders_message_keeps_its_location_and_is_not_listed() {
    // D-83 leaves a retired folder's messages to NFR-52's budget, not to a special path; D-129
    // lists only rows with no location at all, so retirement puts nothing on its list.
    let s = Scratch::new("locationless-retired");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox(), archive()]).unwrap();
    let ids = ids();
    let mut archived = envelope("m1", "archived", 100);
    archived.folders = vec![RemoteFolderId("ARCH".into())];
    ingest::ingest_found(&mut account.store, &[archived], &ids).unwrap();

    let report = ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    assert_eq!(report.retired, vec!["ARCH".to_owned()]);
    assert!(
        ingest::locationless(&account.store).unwrap().is_empty(),
        "a retired folder's message was listed for the re-check"
    );
}
