//! Threads, normalized subjects and the verdicts FR-28 stores.

use super::*;

#[test]
fn a_thread_is_joined_on_the_providers_conversation_and_keeps_one_identity() {
    // FR-11 prefers the provider's own identifier, and D-103 makes the identity local:
    // threads merge with the older identity surviving, and never split.
    let s = Scratch::new("threads");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let mut first = envelope("m1", "one", 100);
    let mut second = envelope("m2", "two", 200);
    first.thread_id = Some("conversation".into());
    second.thread_id = Some("conversation".into());

    ingest::apply_page(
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
        &[first, second],
        &ids(),
    )
    .unwrap();

    let threads: i64 = account
        .store
        .query_row("SELECT count(*) FROM thread", [], |r| r.get(0))
        .unwrap();
    assert_eq!(threads, 1, "one conversation became two threads");
    let distinct: i64 = account
        .store
        .query_row("SELECT count(DISTINCT thread_id) FROM message", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(distinct, 1);
}

#[test]
fn a_held_message_seen_again_in_its_thread_is_not_counted_twice() {
    // D-102: a thread's count is of the messages it holds. A refetch after a flag change and
    // a search hit both bring back an envelope for a message the thread already counts (#362).
    let s = Scratch::new("thread-count-reseen");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let in_c = |remote: &str, at: u64| {
        let mut e = envelope(remote, remote, at);
        e.thread_id = Some("c".into());
        e
    };
    let count = |account: &Account| -> i64 {
        account
            .store
            .query_row(
                "SELECT message_count FROM thread WHERE remote_thread_id = 'c'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };

    ingest::apply_page(
        &mut account.store,
        folder,
        &page(vec![present("m1", Provenance::Delivered)], "c1", false).unwrap(),
        &[in_c("m1", 100)],
        &ids(),
    )
    .unwrap();
    assert_eq!(count(&account), 1);

    ingest::ingest_found(&mut account.store, &[in_c("m1", 100)], &ids()).unwrap();
    assert_eq!(
        count(&account),
        1,
        "a search hit counted a held message again"
    );

    ingest::apply_page(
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
        &[in_c("m1", 100)],
        &ids(),
    )
    .unwrap();
    assert_eq!(
        count(&account),
        1,
        "a flag change counted a held message again"
    );

    // A message new to the thread still counts, and seeing either again adds nothing.
    ingest::ingest_found(&mut account.store, &[in_c("m2", 200)], &ids()).unwrap();
    assert_eq!(count(&account), 2);
    ingest::ingest_found(
        &mut account.store,
        &[in_c("m1", 100), in_c("m2", 200)],
        &ids(),
    )
    .unwrap();
    assert_eq!(count(&account), 2);
}

#[test]
fn a_subject_is_normalized_once_before_it_is_stored() {
    // NFR-54, and the coupling D-81 requires: the store's copy and the index's copy come
    // from the same call rather than from two.
    let s = Scratch::new("normalized-subject");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let mut hostile = envelope("m1", "Invoice\u{202e}fdp.exe", 100);
    hostile.subject = Some("Invoice\u{202e}fdp.exe".into());
    ingest::apply_page(
        &mut account.store,
        folder,
        &page(vec![present("m1", Provenance::Delivered)], "c1", false).unwrap(),
        &[hostile],
        &ids(),
    )
    .unwrap();
    let subject: String = account
        .store
        .query_row(
            "SELECT subject FROM message WHERE remote_id = 'm1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(
        subject, "Invoice\u{202e}fdp.exe",
        "a right-to-left override reached the store raw"
    );
}

/// FR-28: the verdict an adapter reported is stored on the message, and an envelope that
/// carries none leaves none behind.
#[test]
fn a_reported_verdict_is_stored_on_the_message_and_follows_the_envelope() {
    use sift_provider::authres::Verdict;
    let s = Scratch::new("authentication");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let apply = |account: &mut Account, envelope: Envelope, cursor: &str| {
        ingest::apply_page(
            &mut account.store,
            folder,
            &page(vec![present("m1", Provenance::Delivered)], cursor, false).unwrap(),
            &[envelope],
            &ids(),
        )
        .unwrap();
    };
    let stored = |account: &Account| -> Option<(Option<String>, Option<bool>, Option<bool>)> {
        account
            .store
            .query_row(
                "SELECT a.signing_domain, a.sender_policy_pass, a.alignment_pass
                 FROM authentication_result a JOIN message m ON m.id = a.message_id
                 WHERE m.remote_id = 'm1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok()
    };

    let mut attested = envelope("m1", "Hello", 100);
    attested.authentication = AuthenticationReport::Reported(Some(Verdict {
        signing_domain: Some("example.test".into()),
        sender_policy_pass: Some(true),
        alignment_pass: Some(false),
    }));
    apply(&mut account, attested, "c1");
    assert_eq!(
        stored(&account),
        Some((Some("example.test".into()), Some(true), Some(false)))
    );

    // A later envelope with a different verdict replaces the row rather than adding one.
    let mut unsigned = envelope("m1", "Hello", 100);
    unsigned.authentication = AuthenticationReport::Reported(Some(Verdict {
        signing_domain: None,
        sender_policy_pass: None,
        alignment_pass: None,
    }));
    apply(&mut account, unsigned, "c2");
    assert_eq!(stored(&account), Some((None, None, None)));

    // And one that reports nothing leaves nothing behind.
    apply(&mut account, envelope("m1", "Hello", 100), "c3");
    assert_eq!(stored(&account), None);
}

/// FR-28 and #225: an envelope that did not ask for a verdict leaves the one the open path
/// read where it is — through a delta's refetch and through a search hit alike — while one
/// that asked and heard nothing still clears it.
#[test]
fn an_envelope_that_did_not_ask_keeps_the_verdict_read_at_open() {
    use sift_provider::authres::Verdict;
    let s = Scratch::new("authentication-unasked");
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let unasked = || {
        let mut e = envelope("m1", "Hello", 100);
        e.authentication = AuthenticationReport::Unasked;
        e
    };
    ingest::apply_page(
        &mut account.store,
        folder,
        &page(vec![present("m1", Provenance::Delivered)], "c1", false).unwrap(),
        &[unasked()],
        &ids(),
    )
    .unwrap();
    let local: Vec<u8> = account
        .store
        .query_row("SELECT id FROM message WHERE remote_id = 'm1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let local = sift_foundation::identity::LocalId::from_bytes(local.try_into().unwrap());
    assert!(!ingest::holds_authentication(&account.store, local).unwrap());

    // The open path's read, stored.
    let read = Verdict {
        signing_domain: Some("news.example".into()),
        sender_policy_pass: Some(true),
        alignment_pass: Some(true),
    };
    ingest::store_opened_authentication(
        &account.store,
        local,
        &AuthenticationReport::Reported(Some(read.clone())),
    )
    .unwrap();
    let stored = |account: &Account| -> Option<Option<String>> {
        account
            .store
            .query_row(
                "SELECT signing_domain FROM authentication_result WHERE message_id = ?1",
                [local.to_bytes().to_vec()],
                |r| r.get(0),
            )
            .ok()
    };
    assert_eq!(stored(&account), Some(Some("news.example".into())));

    // A flag change and a presence in the same page refetch the envelope; it did not ask.
    ingest::apply_page(
        &mut account.store,
        folder,
        &page(
            vec![
                present("m1", Provenance::Delivered),
                Change::FlagsChanged {
                    id: RemoteMessageId("m1".into()),
                },
            ],
            "c2",
            false,
        )
        .unwrap(),
        &[unasked()],
        &ids(),
    )
    .unwrap();
    assert_eq!(stored(&account), Some(Some("news.example".into())));

    // A search hit refreshes the held message from an envelope that did not ask either.
    ingest::ingest_found(&mut account.store, &[unasked()], &ids()).unwrap();
    assert_eq!(stored(&account), Some(Some("news.example".into())));

    // Unasked from the open path itself writes nothing.
    let other = sift_foundation::identity::LocalId::from_u128(9);
    ingest::store_opened_authentication(&account.store, other, &AuthenticationReport::Unasked)
        .unwrap();
    assert!(!ingest::holds_authentication(&account.store, other).unwrap());

    // An envelope that asked and heard nothing is still believed over the stored row.
    ingest::apply_page(
        &mut account.store,
        folder,
        &page(vec![present("m1", Provenance::Delivered)], "c3", false).unwrap(),
        &[envelope("m1", "Hello", 100)],
        &ids(),
    )
    .unwrap();
    assert_eq!(stored(&account), None);

    // An open read that found nothing is stored as a row attesting nothing, so it is held
    // and not asked again.
    ingest::store_opened_authentication(
        &account.store,
        local,
        &AuthenticationReport::Reported(None),
    )
    .unwrap();
    assert!(ingest::holds_authentication(&account.store, local).unwrap());
    assert_eq!(stored(&account), Some(None));
}
