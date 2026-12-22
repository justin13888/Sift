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

pub(super) fn in_conversation(id: &str, conversation: &str, received: u64) -> Envelope {
    let mut envelope = envelope(id, id, received);
    envelope.thread_id = Some(conversation.into());
    envelope
}

/// A message's thread: its identity, its conversation, and the count it keeps.
pub(super) fn thread_of(account: &Account, remote: &str) -> (Vec<u8>, Option<String>, i64) {
    account
        .store
        .query_row(
            "SELECT t.id, t.remote_thread_id, t.message_count
             FROM message m JOIN thread t ON t.id = m.thread_id WHERE m.remote_id = ?1",
            [remote],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
}

fn local_of(account: &Account, remote: &str) -> Vec<u8> {
    account
        .store
        .query_row(
            "SELECT id FROM message WHERE remote_id = ?1",
            [remote],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn a_held_message_seen_with_no_conversation_stays_in_the_thread_it_shares() {
    // D-103: a thread never splits. An envelope that names no conversation is no evidence
    // against the one the message is in.
    let s = Scratch::new("thread-less-stays");
    let mut account = s.open();
    let ids = ids();
    ingest::ingest_found(
        &mut account.store,
        &[
            in_conversation("m1", "conversation", 100),
            in_conversation("m2", "conversation", 200),
        ],
        &ids,
    )
    .unwrap();
    let (before, _, _) = thread_of(&account, "m2");

    ingest::ingest_found(&mut account.store, &[thread_less("m2", "two", 300)], &ids).unwrap();

    assert_eq!(
        count(&account, "SELECT count(*) FROM thread"),
        1,
        "the thread split"
    );
    let (after, remote, held) = thread_of(&account, "m2");
    assert_eq!(after, before);
    assert_eq!(remote.as_deref(), Some("conversation"));
    assert_eq!(held, 2);
}

#[test]
fn a_thread_less_message_joining_a_newer_conversation_keeps_its_older_identity() {
    // D-103's merge: the older identity survives, and takes the conversation and its messages.
    let s = Scratch::new("thread-less-older-survives");
    let mut account = s.open();
    let ids = ids();
    ingest::ingest_found(&mut account.store, &[thread_less("m1", "one", 100)], &ids).unwrap();
    ingest::ingest_found(
        &mut account.store,
        &[in_conversation("m2", "conversation", 200)],
        &ids,
    )
    .unwrap();
    let older = local_of(&account, "m1");
    assert!(older < local_of(&account, "m2"));

    ingest::ingest_found(
        &mut account.store,
        &[in_conversation("m1", "conversation", 100)],
        &ids,
    )
    .unwrap();

    assert_eq!(count(&account, "SELECT count(*) FROM thread"), 1);
    for remote in ["m1", "m2"] {
        let (thread, conversation, held) = thread_of(&account, remote);
        assert_eq!(thread, older, "the newer identity survived the merge");
        assert_eq!(conversation.as_deref(), Some("conversation"));
        assert_eq!(held, 2);
    }
}

#[test]
fn a_newer_thread_less_message_joining_an_older_conversation_retires_its_own_thread() {
    // D-103's merge with the roles reversed (#363): the message's own thread is the newer, so
    // it is the one retired, and the survivor counts the message once — `leave` finds the
    // retired row gone rather than taking the message back off the survivor.
    let s = Scratch::new("thread-less-newer-retired");
    let mut account = s.open();
    let ids = ids();
    ingest::ingest_found(
        &mut account.store,
        &[in_conversation("m1", "conversation", 100)],
        &ids,
    )
    .unwrap();
    ingest::ingest_found(&mut account.store, &[thread_less("m2", "two", 200)], &ids).unwrap();
    let older = local_of(&account, "m1");
    let newer = local_of(&account, "m2");
    assert!(older < newer);
    assert_eq!(thread_of(&account, "m2").0, newer);

    ingest::ingest_found(
        &mut account.store,
        &[in_conversation("m2", "conversation", 200)],
        &ids,
    )
    .unwrap();

    assert_eq!(count(&account, "SELECT count(*) FROM thread"), 1);
    assert_eq!(
        count(
            &account,
            "SELECT count(*) FROM message m JOIN thread t ON t.id = m.thread_id"
        ),
        2,
        "a message still names the retired thread"
    );
    for remote in ["m1", "m2"] {
        let (thread, conversation, held) = thread_of(&account, remote);
        assert_eq!(thread, older, "the newer identity survived the merge");
        assert_eq!(conversation.as_deref(), Some("conversation"));
        assert_eq!(held, 2, "the merge did not count both messages once");
    }
}

#[test]
fn a_message_alone_in_its_conversation_carries_its_thread_into_a_new_one() {
    // The provider moved the only message of a conversation to one nobody holds: the same
    // thread, now recorded under the new conversation.
    let s = Scratch::new("conversation-renamed");
    let mut account = s.open();
    let ids = ids();
    ingest::ingest_found(&mut account.store, &[in_conversation("m1", "a", 100)], &ids).unwrap();
    let (before, _, _) = thread_of(&account, "m1");

    ingest::ingest_found(&mut account.store, &[in_conversation("m1", "b", 100)], &ids).unwrap();

    assert_eq!(count(&account, "SELECT count(*) FROM thread"), 1);
    let (after, remote, held) = thread_of(&account, "m1");
    assert_eq!(after, before);
    assert_eq!(
        remote.as_deref(),
        Some("b"),
        "the new conversation was not recorded"
    );
    assert_eq!(held, 1);
}

#[test]
fn a_message_moved_out_of_a_shared_conversation_gets_a_thread_under_a_new_identity() {
    // m1 started the conversation, so its own identity names the thread m2 still holds. Moved
    // by the provider to a conversation nobody holds, it cannot reuse that identity.
    let s = Scratch::new("conversation-moved");
    let mut account = s.open();
    let ids = ids();
    ingest::ingest_found(
        &mut account.store,
        &[
            in_conversation("m1", "a", 100),
            in_conversation("m2", "a", 200),
        ],
        &ids,
    )
    .unwrap();
    let (shared, _, _) = thread_of(&account, "m2");
    assert_eq!(shared, local_of(&account, "m1"));

    ingest::ingest_found(&mut account.store, &[in_conversation("m1", "b", 100)], &ids).unwrap();

    assert_eq!(count(&account, "SELECT count(*) FROM thread"), 2);
    assert_eq!(
        thread_of(&account, "m2"),
        (shared.clone(), Some("a".into()), 1)
    );
    let (moved, remote, held) = thread_of(&account, "m1");
    assert_ne!(moved, shared);
    assert_eq!(remote.as_deref(), Some("b"));
    assert_eq!(held, 1);
}
