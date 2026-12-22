//! #356: an envelope that names no conversation is a thread of its own, and that thread is a
//! row, so the message's foreign key holds and one such message cannot fail its page.

use super::*;
use sift_sync::budget;
use std::collections::BTreeSet;

fn count(account: &Account, sql: &str) -> i64 {
    account.store.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn thread_less(id: &str, subject: &str, received: u64) -> Envelope {
    let mut envelope = envelope(id, subject, received);
    envelope.thread_id = None;
    envelope
}

/// A scratch account with `envelopes` applied as one page of the inbox.
fn ingested(s: &Scratch, envelopes: &[Envelope]) -> Account {
    let mut account = s.open();
    ingest::reconcile_folders(&account.store, &[inbox()]).unwrap();
    let folder = ingest::folder_local_id(&account.store, &RemoteFolderId("INBOX".into())).unwrap();
    let changes = envelopes
        .iter()
        .map(|e| present(&e.id.0, Provenance::Delivered))
        .collect();
    ingest::apply_page(
        &mut account.store,
        folder,
        &page(changes, "c1", false).unwrap(),
        envelopes,
        &ids(),
    )
    .expect("a thread-less envelope failed its page");
    account
}

#[test]
fn a_thread_less_envelope_lands_beside_an_ordinary_one_in_a_thread_of_its_own() {
    let s = Scratch::new("thread-less");
    let account = ingested(
        &s,
        &[
            thread_less("m1", "Re: Lonely", 100),
            envelope("m2", "two", 200),
        ],
    );

    assert_eq!(count(&account, "SELECT count(*) FROM message"), 2);
    assert_eq!(
        count(
            &account,
            "SELECT count(*) FROM message m JOIN thread t ON t.id = m.thread_id"
        ),
        2,
        "a message's thread id names no thread row"
    );
    let (own, remote, subject, activity, held): (bool, Option<String>, Option<String>, i64, i64) =
        account
            .store
            .query_row(
                "SELECT t.id = m.id, t.remote_thread_id, t.normalized_subject,
                        t.last_activity_millis, t.message_count
                 FROM message m JOIN thread t ON t.id = m.thread_id WHERE m.remote_id = 'm1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
    assert!(own, "the thread-less message's thread is not its own");
    assert_eq!(remote, None);
    assert!(
        subject.is_some(),
        "the thread was not seeded from the subject"
    );
    assert_eq!(activity, 100);
    assert_eq!(held, 1);
}

#[test]
fn seen_again_it_keeps_its_thread_and_counts_once() {
    let s = Scratch::new("thread-less-again");
    let mut account = ingested(&s, &[thread_less("m1", "one", 100)]);

    ingest::ingest_found(&mut account.store, &[thread_less("m1", "one", 150)], &ids()).unwrap();

    assert_eq!(count(&account, "SELECT count(*) FROM thread"), 1);
    let (held, activity): (i64, i64) = account
        .store
        .query_row(
            "SELECT message_count, last_activity_millis FROM thread",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(held, 1, "the same message counted itself in twice");
    assert_eq!(activity, 150);
}

#[test]
fn given_a_conversation_later_it_joins_it_and_leaves_no_empty_thread() {
    let s = Scratch::new("thread-less-joins");
    let mut account = ingested(
        &s,
        &[thread_less("m1", "one", 100), thread_less("m2", "two", 200)],
    );
    let mut first = envelope("m1", "one", 100);
    first.thread_id = Some("conversation".into());
    let mut second = envelope("m2", "two", 200);
    second.thread_id = Some("conversation".into());

    // The first names its own row with the conversation nobody held; the second joins it.
    ingest::ingest_found(&mut account.store, &[first, second], &ids()).unwrap();

    assert_eq!(count(&account, "SELECT count(*) FROM thread"), 1);
    assert_eq!(
        count(&account, "SELECT count(DISTINCT thread_id) FROM message"),
        1
    );
    assert_eq!(
        count(
            &account,
            "SELECT count(*) FROM thread WHERE remote_thread_id = 'conversation'"
        ),
        1
    );
}

#[test]
fn eviction_retires_its_thread_and_a_later_arrival_does_not_collide() {
    let s = Scratch::new("thread-less-evict");
    let mut account = ingested(
        &s,
        &[thread_less("m1", "one", 100), envelope("m2", "two", 200)],
    );

    let evicted = budget::evict_oldest(&mut account.store, 0, &BTreeSet::new()).unwrap();
    assert_eq!(evicted.messages, 2, "{evicted:?}");
    assert_eq!(evicted.threads, 2, "{evicted:?}");
    assert_eq!(count(&account, "SELECT count(*) FROM thread"), 0);

    // Found again, it is a new message with a new identity, and so a new thread.
    ingest::ingest_found(&mut account.store, &[thread_less("m1", "one", 100)], &ids()).unwrap();
    assert_eq!(count(&account, "SELECT count(*) FROM message"), 1);
    assert_eq!(
        count(
            &account,
            "SELECT count(*) FROM message m JOIN thread t ON t.id = m.thread_id"
        ),
        1
    );
}
