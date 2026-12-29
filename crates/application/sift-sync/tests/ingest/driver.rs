//! The driver.

use super::*;

#[test]
fn a_first_sync_asks_with_no_cursor_and_then_with_the_one_it_was_given() {
    let s = Scratch::new("driver-cursor");
    let mut account = s.open();
    let adapter = Scripted::new(vec![inbox()]).answering(
        vec![
            page(vec![present("m1", Provenance::Discovered)], "c1", true),
            page(vec![present("m2", Provenance::Discovered)], "c2", false),
        ],
        vec![envelope("m1", "one", 100), envelope("m2", "two", 200)],
    );
    run::discover_folders(&adapter, &account).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();

    let report = run::sync_folder(
        &adapter,
        &mut account,
        folder,
        &RemoteFolderId("INBOX".into()),
        &ids(),
        10,
    )
    .unwrap();
    assert_eq!(report.inserted, 2);

    let seen = adapter.cursors_seen.borrow();
    assert_eq!(seen[0], None, "the first turn presented a cursor");
    assert_eq!(seen[1], Some(Cursor(b"c1".to_vec())));
}

#[test]
fn only_messages_this_account_does_not_hold_are_asked_about() {
    // A resumed backfill that refetched every envelope would turn a resume into a full
    // refetch, which is what L-26's page size is meant to avoid.
    let s = Scratch::new("driver-fetch");
    let mut account = s.open();
    let adapter = Scripted::new(vec![inbox()]).answering(
        vec![
            page(vec![present("m1", Provenance::Discovered)], "c1", false),
            page(
                vec![
                    present("m1", Provenance::Discovered),
                    present("m2", Provenance::Discovered),
                ],
                "c2",
                false,
            ),
        ],
        vec![envelope("m1", "one", 100), envelope("m2", "two", 200)],
    );
    run::discover_folders(&adapter, &account).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let ids = ids();
    let remote = RemoteFolderId("INBOX".into());

    run::sync_folder(&adapter, &mut account, folder, &remote, &ids, 1).unwrap();
    run::sync_folder(&adapter, &mut account, folder, &remote, &ids, 1).unwrap();

    let asked: Vec<String> = adapter
        .asked_for
        .borrow()
        .iter()
        .map(|i| i.0.clone())
        .collect();
    assert_eq!(asked, vec!["m1".to_owned(), "m2".to_owned()]);
}

#[test]
fn envelopes_are_fetched_in_chunks_of_the_fetch_row_not_the_mutation_row() {
    // The two rows differ, and neither is the conservative default, so a sync that planned
    // against the mutation row, or the smaller of the two, would split the fetch otherwise.
    use sift_provider::capability::{Magnitude, MagnitudeSource};
    let known = |value| Magnitude::Known {
        value,
        source: MagnitudeSource::Published,
    };
    let s = Scratch::new("driver-fetch-row");
    let mut account = s.open();
    let names = ["m1", "m2", "m3", "m4", "m5", "m6", "m7"];
    let mut adapter = Scripted::new(vec![inbox()]).answering(
        vec![page(
            names
                .iter()
                .map(|n| present(n, Provenance::Discovered))
                .collect(),
            "c1",
            false,
        )],
        names.iter().map(|n| envelope(n, n, 100)).collect(),
    );
    adapter.capabilities.max_fetch_batch_size = known(3);
    adapter.capabilities.max_mutation_batch_size = known(2);
    run::discover_folders(&adapter, &account).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();

    let report = run::sync_folder(
        &adapter,
        &mut account,
        folder,
        &RemoteFolderId("INBOX".into()),
        &ids(),
        1,
    )
    .unwrap();
    assert_eq!(report.inserted, 7);
    assert_eq!(*adapter.fetch_sizes.borrow(), vec![3, 3, 1]);
}

#[test]
fn a_flag_change_is_asked_about_even_though_the_message_is_already_held() {
    let s = Scratch::new("driver-flags");
    let mut account = s.open();
    let mut read = envelope("m1", "one", 100);
    read.read = true;
    let adapter = Scripted::new(vec![inbox()]).answering(
        vec![
            page(vec![present("m1", Provenance::Discovered)], "c1", false),
            page(
                vec![Change::FlagsChanged {
                    id: RemoteMessageId("m1".into()),
                }],
                "c2",
                false,
            ),
        ],
        vec![read],
    );
    run::discover_folders(&adapter, &account).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let ids = ids();
    let remote = RemoteFolderId("INBOX".into());
    run::sync_folder(&adapter, &mut account, folder, &remote, &ids, 1).unwrap();
    run::sync_folder(&adapter, &mut account, folder, &remote, &ids, 1).unwrap();

    let flags: i64 = account
        .store
        .query_row(
            "SELECT flags FROM message WHERE remote_id = 'm1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(sift_store::flags::is_read(flags));
    assert_eq!(adapter.asked_for.borrow().len(), 2);
}

#[test]
fn a_presence_and_a_state_change_on_a_held_message_refresh_it_once_and_an_unheld_one_is_not_asked_about()
 {
    // #331: an adapter that cannot tell a move here from a state change here says both. The
    // held message is asked about once, its flags and tags replaced, and counted once; a
    // state change on a message not held has nothing to land on and is not fetched.
    let s = Scratch::new("driver-present-and-flags");
    let mut account = s.open();
    let mut refreshed = envelope("m1", "one", 100);
    refreshed.flagged = true;
    let adapter = Scripted::new(vec![inbox()]).answering(
        vec![page(
            vec![
                present("m1", Provenance::Discovered),
                Change::FlagsChanged {
                    id: RemoteMessageId("m1".into()),
                },
                Change::FlagsChanged {
                    id: RemoteMessageId("m9".into()),
                },
            ],
            "c2",
            false,
        )],
        vec![refreshed, envelope("m9", "nine", 900)],
    );
    run::discover_folders(&adapter, &account).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let ids = ids();
    let mut tagged = envelope("m1", "one", 100);
    tagged.tags = vec!["Newsletters".into()];
    ingest::apply_page(
        &mut account.store,
        folder,
        &Delta {
            changes: vec![present("m1", Provenance::Discovered)],
            next: Cursor(b"c1".to_vec()),
            more: false,
        },
        &[tagged],
        &ids,
    )
    .unwrap();

    let remote = RemoteFolderId("INBOX".into());
    let Turn::Applied { report, .. } =
        run::sync_one_page(&adapter, &mut account, folder, &remote, &ids).unwrap()
    else {
        panic!("the page was not applied");
    };
    assert_eq!((report.inserted, report.updated), (0, 1));
    assert_eq!(
        *adapter.asked_for.borrow(),
        vec![RemoteMessageId("m1".into())]
    );
    let (local, flags): (Vec<u8>, i64) = account
        .store
        .query_row(
            "SELECT id, flags FROM message WHERE remote_id = 'm1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(sift_store::flags::is_flagged(flags));
    let tags: i64 = account
        .store
        .query_row(
            "SELECT count(*) FROM message_tag WHERE message_id = ?1",
            [local],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tags, 0, "the tag removed elsewhere is still on the message");
}

#[test]
fn a_live_folder_left_with_more_to_read_says_so() {
    // #482. It stays live across the pages of a delta, so nothing in the store shows that the
    // turn's pages ran out before the delta did.
    let s = Scratch::new("driver-unfinished");
    let mut account = s.open();
    let adapter = Scripted::new(vec![inbox()]).answering(
        vec![
            page(vec![], "c1", false),
            page(vec![], "c2", true),
            page(vec![], "c3", true),
            page(vec![], "c4", false),
            Err("cursor"),
        ],
        vec![],
    );
    run::discover_folders(&adapter, &account).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    for (turn, unfinished) in [false, true, false, true].into_iter().enumerate() {
        let report = run::sync_account(&adapter, &mut account, &ids(), 2).unwrap();
        assert_eq!(report.unfinished, unfinished, "turn {turn}");
        let state = ingest::state_of(&account.store, folder).unwrap();
        let expected = if turn == 3 { "Recovering" } else { "Live" };
        assert_eq!(state.as_deref(), Some(expected), "turn {turn}");
    }
}

#[test]
fn an_invalidated_cursor_is_recovery_and_the_next_turn_takes_a_fresh_one() {
    // D-82: `Invalidated` is not a resting state. NFR-18 forbids requiring the user to ask.
    let s = Scratch::new("driver-invalidated");
    let mut account = s.open();
    let adapter = Scripted::new(vec![inbox()]).answering(
        vec![
            page(vec![present("m1", Provenance::Discovered)], "c1", false),
            Err("cursor"),
        ],
        vec![envelope("m1", "one", 100)],
    );
    run::discover_folders(&adapter, &account).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let ids = ids();
    let remote = RemoteFolderId("INBOX".into());

    run::sync_folder(&adapter, &mut account, folder, &remote, &ids, 1).unwrap();
    assert_eq!(
        run::sync_one_page(&adapter, &mut account, folder, &remote, &ids).unwrap(),
        Turn::Invalidated
    );
    assert_eq!(
        ingest::state_of(&account.store, folder).unwrap().as_deref(),
        Some("Invalidated")
    );
    run::clear_cursor(&account, folder).unwrap();
    assert_eq!(ingest::cursor_of(&account.store, folder).unwrap(), None);
    assert_eq!(
        ingest::state_of(&account.store, folder).unwrap().as_deref(),
        Some("Recovering"),
        "recovery is progress, not a fault"
    );
}

#[test]
fn a_settled_failure_is_recorded_with_the_reason_nfr29_requires() {
    let s = Scratch::new("driver-degraded");
    let mut account = s.open();
    let adapter = Scripted::new(vec![inbox()]).answering(vec![Err("gone")], vec![]);
    run::discover_folders(&adapter, &account).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let outcome = run::sync_one_page(
        &adapter,
        &mut account,
        folder,
        &RemoteFolderId("INBOX".into()),
        &ids(),
    );
    assert!(outcome.is_err());
    let reason: Option<String> = account
        .store
        .query_row(
            "SELECT degraded_reason FROM folder_sync_state WHERE folder_id = ?1",
            rusqlite::params![folder],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(reason.as_deref(), Some("gone"));
}

#[test]
fn a_transient_failure_does_not_degrade_the_folder() {
    // The captive-portal case, reaching the folder state machine instead of the credential
    // store. An unparseable answer says nothing about the account.
    let s = Scratch::new("driver-transient");
    let mut account = s.open();
    let adapter = Scripted::new(vec![inbox()]).answering(vec![Err("something else")], vec![]);
    run::discover_folders(&adapter, &account).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let _ = run::sync_one_page(
        &adapter,
        &mut account,
        folder,
        &RemoteFolderId("INBOX".into()),
        &ids(),
    );
    assert_ne!(
        ingest::state_of(&account.store, folder).unwrap().as_deref(),
        Some("Degraded")
    );
}
