//! #340 — the order a keystroke reads without a message row per match is the order D-79 and
//! D-55 define, whichever way each tier is read.
//!
//! Under test a tier of more than a handful is walked for rather than looked up, and the
//! unread and folder operators narrow to their own indexes' lists, so a mailbox of sixty
//! messages reaches the direct lookup, the walk, the narrowed walk and the predicates the
//! narrowing does not answer. Each query's result is held to the order computed here from the
//! messages themselves.

use super::*;

/// One message's facts, as the expected order reads them.
struct Fact {
    id: LocalId,
    subject: bool,
    sender: bool,
    unread: bool,
    archived: bool,
    received: u64,
}

fn mailbox() -> (App, Vec<Fact>) {
    let mut app = one_account();
    let archive = {
        let account = app.account("work").unwrap();
        account
            .store
            .store
            .execute(
                "INSERT INTO folder (special_use, display_name) VALUES ('Archive', 'Archive')",
                [],
            )
            .unwrap();
        account.store.store.last_insert_rowid()
    };
    let mut facts = Vec::new();
    for n in 0..60u64 {
        let subject = n % 3 == 0;
        let sender = n % 4 == 0;
        let id = put(
            &mut app,
            "work",
            &Mail {
                subject: if subject { "Your invoice" } else { "Hello" },
                sender: if sender {
                    "invoices@example.test"
                } else {
                    "someone@example.test"
                },
                // Distinct, and not in the order the messages were written.
                received: (n * 37) % 61,
                ..Mail::default()
            },
        );
        let unread = n % 5 != 0;
        let archived = n % 2 == 0;
        let store = &app.account("work").unwrap().store.store;
        if !unread {
            store
                .execute(
                    "UPDATE message SET flags = 1 WHERE id = ?1",
                    [id.to_bytes().to_vec()],
                )
                .unwrap();
        }
        if archived {
            store
                .execute(
                    "UPDATE message_location SET folder_id = ?2 WHERE message_id = ?1",
                    rusqlite::params![id.to_bytes().to_vec(), archive],
                )
                .unwrap();
        }
        facts.push(Fact {
            id,
            subject,
            sender,
            unread,
            archived,
            received: (n * 37) % 61,
        });
    }
    (app, facts)
}

/// The facts that `keep` admits, in D-79's order — subject 4, sender 2, then newest first —
/// or D-55's where `ranked` is false.
fn expected(facts: &[Fact], ranked: bool, keep: impl Fn(&Fact) -> bool) -> Vec<LocalId> {
    let mut kept: Vec<&Fact> = facts.iter().filter(|f| keep(f)).collect();
    kept.sort_by_key(|f| {
        let weight = if ranked {
            4 * u8::from(f.subject) + 2 * u8::from(f.sender)
        } else {
            0
        };
        core::cmp::Reverse((weight, f.received))
    });
    kept.iter().map(|f| f.id).collect()
}

/// The account's index and received order as a build before version 12 left them: declared
/// without the lists of short prefixes, and no message's document in the order (#380).
fn as_an_earlier_build_left_it(app: &mut App) {
    let store = &app.account("work").unwrap().store.store;
    let triggers = [
        "message_text_insert",
        "message_text_envelope",
        "message_text_delete",
    ]
    .map(|name| {
        let sql: String = store
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type = 'trigger' AND name = ?1",
                [name],
                |r| r.get(0),
            )
            .unwrap();
        store
            .execute_batch(&format!("DROP TRIGGER {name};"))
            .unwrap();
        sql
    });
    store
        .execute_batch(
            "CREATE VIRTUAL TABLE earlier USING fts5(
                 subject, sender, recipients, snippet, body, attachments, tokenize = 'sift'
             );
             INSERT INTO earlier (rowid, subject, sender, recipients, snippet, body, attachments)
                 SELECT rowid, subject, sender, recipients, snippet, body, attachments
                 FROM message_text;
             DROP TABLE message_text;
             ALTER TABLE earlier RENAME TO message_text;
             DELETE FROM message_text_order;",
        )
        .unwrap();
    for sql in triggers {
        store.execute_batch(&sql).unwrap();
    }
    assert!(sift_store::text::owed(store).unwrap());
}

#[test]
fn every_way_of_reading_a_tier_keeps_the_defined_order() {
    let (mut app, facts) = mailbox();
    assert_the_defined_order(&mut app, &facts);
}

#[test]
fn an_index_an_earlier_build_declared_answers_the_same_until_and_after_its_rebuild() {
    let (mut app, facts) = mailbox();
    as_an_earlier_build_left_it(&mut app);
    assert_the_defined_order(&mut app, &facts);
    // It reads text as this build does, so nothing is missed and nothing is said.
    let report = app.search("invoice", None, 10).unwrap();
    assert_eq!(report.rebuilding_accounts, 0);

    let id = app.account("work").unwrap().id;
    assert!(app.index_owed(id));
    while let sift_store::text::Rebuild::Stepped { .. } = app.reindex(id).unwrap().unwrap() {}
    assert!(!app.index_owed(id));
    assert_the_defined_order(&mut app, &facts);
}

#[test]
fn the_wheel_rebuilds_an_index_an_earlier_build_declared_and_only_once() {
    // How every account an earlier build wrote gets the lists: its index is owed the rebuild
    // without being stale, so a wheel that asked only for stale ones would never do it.
    let hand = super::reconcile::Hand::default();
    let (mut app, _) = mailbox();
    app.clock = Box::new(hand.clone());
    as_an_earlier_build_left_it(&mut app);
    let id = app.account("work").unwrap().id;
    assert!(!app.index_stale(id));

    app.arm_periodic();
    hand.advance(core::time::Duration::from_secs(65));
    let due = app.begin_fire();
    assert_eq!(due.first(), Some(&crate::Due::Reindex(id)), "{due:?}");

    let mut report = crate::TickReport::default();
    app.perform(&crate::Due::Reindex(id), &mut report);
    assert_eq!(report.reindexed, vec!["work".to_owned()]);

    // The next fire reaches the account again, and has no rebuild to do.
    hand.advance(core::time::Duration::from_secs(65));
    let due = app.begin_fire();
    assert!(due.contains(&crate::Due::Sync(id)), "{due:?}");
    assert!(!due.contains(&crate::Due::Reindex(id)), "{due:?}");
}

fn assert_the_defined_order(app: &mut App, facts: &[Fact]) {
    let invoice = |f: &Fact| f.subject || f.sender;
    let cases: Vec<(&str, Vec<LocalId>)> = vec![
        ("invoice", expected(facts, true, invoice)),
        (
            "invoice is:unread",
            expected(facts, true, |f| invoice(f) && f.unread),
        ),
        (
            "invoice is:read",
            expected(facts, true, |f| invoice(f) && !f.unread),
        ),
        // #353: the subject tier narrows to a handful and is looked up; the sender tier
        // after it stays large and is walked for.
        (
            "invoice in:archive",
            expected(facts, true, |f| invoice(f) && f.archived),
        ),
        (
            "invoice in:archive is:unread",
            expected(facts, true, |f| invoice(f) && f.archived && f.unread),
        ),
        ("is:unread", expected(facts, false, |f| f.unread)),
        (
            "is:unread in:archive",
            expected(facts, false, |f| f.unread && f.archived),
        ),
        ("in:inbox", expected(facts, false, |f| !f.archived)),
        ("in:nowhere", Vec::new()),
        ("from:invoices", expected(facts, false, |f| f.sender)),
    ];
    for (query, want) in cases {
        assert!(query == "in:nowhere" || !want.is_empty(), "{query}");
        assert_eq!(found(app, query, 100), want, "{query}");
        // A cut page, and every page after it, are the same order continued.
        for limit in [1, 3, 7] {
            assert_eq!(paged(app, query, limit), want, "{query} by {limit}");
        }
    }
}
