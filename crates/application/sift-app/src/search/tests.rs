use super::searching::{Assembling, Gathered, Gathering};
use super::*;

struct Mail<'a> {
    sender: &'a str,
    recipients: &'a str,
    subject: &'a str,
    received: u64,
}

impl Default for Mail<'_> {
    fn default() -> Self {
        Self {
            sender: "someone@example.test",
            recipients: "me@example.test",
            subject: "",
            received: 1,
        }
    }
}

/// A message written the way ingest writes one: a row, which brings its index entry.
fn put(app: &mut App, account: &str, mail: &Mail<'_>) -> LocalId {
    let account = app.account(account).unwrap();
    let id = account.ids.next();
    account
        .store
        .store
        .execute(
            "INSERT INTO message (id, fallback_digest, digest_rule_version,
                                      received_at_millis, sender, recipients, subject,
                                      provenance)
                 VALUES (?1, X'00', 1, ?2, ?3, ?4, ?5, 'Delivered')",
            rusqlite::params![
                id.to_bytes().to_vec(),
                i64::try_from(mail.received).unwrap(),
                mail.sender,
                mail.recipients,
                mail.subject
            ],
        )
        .unwrap();
    account
        .store
        .store
        .execute(
            "INSERT INTO message_location (message_id, folder_id) VALUES (?1, 1)",
            [id.to_bytes().to_vec()],
        )
        .unwrap();
    id
}

fn found(app: &mut App, query: &str, limit: u32) -> Vec<LocalId> {
    app.search(query, None, limit)
        .unwrap()
        .hits
        .iter()
        .map(|h| h.row.id)
        .collect()
}

fn one_account() -> App {
    let mut app = App::new();
    app.add_account("work", "rich").unwrap();
    app
}

#[test]
fn a_folder_scope_finds_only_what_that_folder_holds() {
    // FR-20's *narrow to this folder* (#196): a scope, by D-83's identity, inside one
    // account — never a display name, and never without the account it belongs to.
    let mut app = one_account();
    let inbox = put(
        &mut app,
        "work",
        &Mail {
            subject: "Budget review",
            received: 1,
            ..Mail::default()
        },
    );
    let filed = put(
        &mut app,
        "work",
        &Mail {
            subject: "Budget archive",
            received: 2,
            ..Mail::default()
        },
    );
    let store = &app.account("work").unwrap().store.store;
    store
        .execute(
            "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (2, 'filed', NULL, 'Filed', 1)",
            [],
        )
        .unwrap();
    store
        .execute(
            "UPDATE message_location SET folder_id = 2 WHERE message_id = ?1",
            [filed.to_bytes().to_vec()],
        )
        .unwrap();

    let in_folder = |app: &mut App, folder| -> Vec<LocalId> {
        app.search_in("budget", Some("work"), Some(folder), 10)
            .unwrap()
            .hits
            .iter()
            .map(|h| h.row.id)
            .collect()
    };
    assert_eq!(in_folder(&mut app, 1), [inbox]);
    assert_eq!(in_folder(&mut app, 2), [filed]);
    assert_eq!(
        found(&mut app, "budget", 10).len(),
        2,
        "unscoped finds both"
    );

    // A folder must belong to the account named, and an account must be named.
    assert!(app.search_in("budget", Some("work"), Some(9), 10).is_err());
    assert!(app.search_in("budget", None, Some(1), 10).is_err());
}

#[test]
fn a_match_older_than_the_limit_is_still_found() {
    // The defect this module used to have: the newest page was read first and filtered
    // second, so a sender whose last message was older than it did not exist.
    let mut app = one_account();
    let old = put(
        &mut app,
        "work",
        &Mail {
            sender: "Rare Sender <rare@example.test>",
            subject: "Once upon a time",
            received: 1,
            ..Mail::default()
        },
    );
    for n in 0..250 {
        put(
            &mut app,
            "work",
            &Mail {
                subject: "Newsletter",
                received: 1_000 + n,
                ..Mail::default()
            },
        );
    }
    assert_eq!(found(&mut app, "from:rare", 200), vec![old]);
    assert_eq!(found(&mut app, "upon", 200), vec![old]);
    assert_eq!(
        found(&mut app, "newsletter", 200).len(),
        200,
        "the limit was not applied"
    );
}

#[test]
fn a_phrase_only_in_a_fetched_body_is_found_and_goes_with_its_message() {
    let mut app = one_account();
    let id = put(&mut app, "work", &Mail::default());
    assert!(found(&mut app, "\"tapas place\"", 10).is_empty());

    // First fetch writes the body into the entry the row already has.
    let account = app.account("work").unwrap();
    crate::document::index_body(account, id, "Meet at\nthe tapas place on Fifth", &[], false)
        .unwrap();
    assert_eq!(found(&mut app, "\"tapas place\"", 10), vec![id]);
    let caveats = app.search("tapas", None, 10).unwrap().caveats;
    assert!(
        caveats[0].contains("only for messages you have opened"),
        "{caveats:?}"
    );

    // NFR-14 evicts the body for space and leaves its indexed text: the message stays
    // findable and meets FR-12's "not cached" state rather than vanishing from search.
    app.account("work")
        .unwrap()
        .store
        .store
        .execute("DELETE FROM body_cache", [])
        .unwrap();
    assert_eq!(found(&mut app, "\"tapas place\"", 10), vec![id]);

    // NFR-52 evicts the message itself, and its index entry goes with it as one unit.
    app.account("work")
        .unwrap()
        .store
        .store
        .execute(
            "DELETE FROM message WHERE id = ?1",
            [id.to_bytes().to_vec()],
        )
        .unwrap();
    assert!(found(&mut app, "\"tapas place\"", 10).is_empty());
}

#[test]
fn an_opened_body_records_whether_it_carries_an_attachment() {
    // #288: the structure a fetch brought back decides `has:attachment`, both ways, and a
    // reopen that finds the attachment gone records that too.
    let mut app = one_account();
    let with = put(&mut app, "work", &Mail::default());
    let without = put(&mut app, "work", &Mail::default());
    let account = app.account("work").unwrap();
    crate::document::index_body(account, with, "See attached", &["a.pdf"], true).unwrap();
    crate::document::index_body(account, without, "Nothing attached", &[], false).unwrap();
    assert_eq!(found(&mut app, "has:attachment", 10), vec![with]);

    let account = app.account("work").unwrap();
    crate::document::index_body(account, with, "See attached", &[], false).unwrap();
    assert!(found(&mut app, "has:attachment", 10).is_empty());
}

#[test]
fn an_unsegmentable_body_is_found_by_a_substring() {
    let mut app = one_account();
    let id = put(&mut app, "work", &Mail::default());
    let account = app.account("work").unwrap();
    crate::document::index_body(account, id, "明日の東京都の天気予報です", &[], false).unwrap();
    assert_eq!(found(&mut app, "天気予報", 10), vec![id]);
    assert_eq!(found(&mut app, "東京", 10), vec![id]);
    assert!(found(&mut app, "大阪", 10).is_empty());
}

#[test]
fn composed_and_decomposed_forms_find_each_other() {
    let mut app = one_account();
    let composed = put(
        &mut app,
        "work",
        &Mail {
            subject: "R\u{e9}sum\u{e9} attached",
            ..Mail::default()
        },
    );
    let decomposed = put(
        &mut app,
        "work",
        &Mail {
            subject: "Cafe\u{301} tonight",
            received: 2,
            ..Mail::default()
        },
    );
    assert_eq!(found(&mut app, "re\u{301}sume\u{301}", 10), vec![composed]);
    assert_eq!(found(&mut app, "caf\u{e9}", 10), vec![decomposed]);
    // And diacritics fold, as D-81 requires.
    assert_eq!(found(&mut app, "resume", 10), vec![composed]);
}

#[test]
fn to_searches_the_recipients_and_nothing_else() {
    let mut app = one_account();
    let to_bob = put(
        &mut app,
        "work",
        &Mail {
            recipients: "Bob <bob@example.test>, carol@example.test",
            ..Mail::default()
        },
    );
    put(
        &mut app,
        "work",
        &Mail {
            sender: "bob@example.test",
            subject: "bob",
            received: 2,
            ..Mail::default()
        },
    );
    assert_eq!(found(&mut app, "to:bob", 10), vec![to_bob]);
    assert_eq!(found(&mut app, "to:carol@example", 10), vec![to_bob]);
    let report = app.search("to:bob", None, 10).unwrap();
    assert!(report.caveats.is_empty(), "{:?}", report.caveats);
    assert_eq!(report.interpretation, vec!["to: bob".to_owned()]);
}

#[test]
fn a_message_one_was_only_copied_on_is_a_local_hit_for_to() {
    // #289: ingest writes Cc beside To as recipient text, so the local half of `to:` asks
    // what a server's does, and the answer needs no server at all.
    let mut app = one_account();
    let account = app.account("work").unwrap();
    let envelope = sift_provider::adapter::Envelope {
        id: sift_provider::adapter::RemoteMessageId("cc-only".into()),
        thread_id: Some("t-cc-only".into()),
        internet_message_id: Some("<cc-only@example.test>".into()),
        from: Some("someone@example.test".into()),
        to: vec!["bob@example.test".into()],
        cc: vec!["alice@example.test".into()],
        received_at_millis: 1,
        ..Default::default()
    };
    let found =
        sift_sync::ingest::ingest_found(&mut account.store.store, &[envelope], &account.ids)
            .unwrap();
    let report = app.search("to:alice", None, 10).unwrap();
    let hits: Vec<(LocalId, Source)> = report.hits.iter().map(|h| (h.row.id, h.source)).collect();
    assert_eq!(hits, vec![(found[0].1, Source::Local)]);
    assert_eq!(report.delegable_accounts, 0, "the shell was sent to ask");
}

#[test]
fn operators_are_predicates_on_the_indexed_rows() {
    let mut app = one_account();
    let early = put(
        &mut app,
        "work",
        &Mail {
            subject: "Invoice",
            received: 1_000,
            ..Mail::default()
        },
    );
    let late = put(
        &mut app,
        "work",
        &Mail {
            subject: "Invoice",
            received: 5_000,
            ..Mail::default()
        },
    );
    assert_eq!(found(&mut app, "invoice before:1970-01-01", 10), Vec::new());
    assert_eq!(found(&mut app, "invoice", 10), vec![late, early]);
    assert_eq!(
        found(&mut app, "invoice after:1970-01-01", 10),
        vec![late, early]
    );
    assert_eq!(found(&mut app, "invoice in:inbox", 10), vec![late, early]);
    assert!(found(&mut app, "invoice in:archive", 10).is_empty());
    // No text at all: every message, in D-55's order.
    assert_eq!(found(&mut app, "is:unread", 10), vec![late, early]);
    assert!(found(&mut app, "is:read", 10).is_empty());
}

#[test]
fn accounts_merge_under_d79_and_the_limit_comes_after_the_merge() {
    let mut app = one_account();
    app.add_account("home", "rich").unwrap();
    // The newer message matches only in its sender; the older one in its subject. D-79
    // puts the subject match first whichever account it is in, and a limit of one keeps it.
    put(
        &mut app,
        "work",
        &Mail {
            sender: "invoices@example.test",
            received: 9_000,
            ..Mail::default()
        },
    );
    let subject = put(
        &mut app,
        "home",
        &Mail {
            subject: "Your invoice",
            received: 1,
            ..Mail::default()
        },
    );
    assert_eq!(found(&mut app, "invoice", 1), vec![subject]);
    let hits = app.search("invoice", None, 10).unwrap().hits;
    assert_eq!(hits.len(), 2);
    assert!(hits[0].features.matched_subject && hits[1].features.matched_sender);
    // One account, by name, sees only its own.
    let home = app.search("invoice", Some("home"), 10).unwrap().hits;
    assert_eq!(
        home.iter().map(|h| h.row.id).collect::<Vec<_>>(),
        vec![subject]
    );
}

#[test]
fn the_field_credit_decides_which_rows_survive_an_accounts_cut() {
    // D-79 within one account: the statement cuts at `limit`, so its ORDER BY — not the
    // merge — decides which rows are read at all. The subject match is the oldest; recency
    // alone would cut it at a limit of one.
    let mut app = one_account();
    let subject = put(
        &mut app,
        "work",
        &Mail {
            subject: "Your invoice",
            received: 1,
            ..Mail::default()
        },
    );
    let sender = put(
        &mut app,
        "work",
        &Mail {
            sender: "invoices@example.test",
            received: 5_000,
            ..Mail::default()
        },
    );
    let body = put(
        &mut app,
        "work",
        &Mail {
            received: 9_000,
            ..Mail::default()
        },
    );
    let account = app.account("work").unwrap();
    crate::document::index_body(account, body, "The invoice is attached", &[], false).unwrap();

    assert_eq!(found(&mut app, "invoice", 1), vec![subject]);
    assert_eq!(found(&mut app, "invoice", 2), vec![subject, sender]);
    assert_eq!(found(&mut app, "invoice", 3), vec![subject, sender, body]);
}

#[test]
fn typing_finds_a_word_before_it_is_finished() {
    // FR-19: results as the user types, so the last word is usually half a word.
    let mut app = one_account();
    let id = put(
        &mut app,
        "work",
        &Mail {
            subject: "Quarterly report",
            ..Mail::default()
        },
    );
    for typed in ["q", "quar", "quarterly rep", "from:some"] {
        assert_eq!(found(&mut app, typed, 10), vec![id], "{typed}");
    }
    // Punctuation alone asks nothing, and does not empty the list.
    assert_eq!(found(&mut app, "-", 10), vec![id]);
    // Nothing a person types is read as the index's own syntax.
    for hostile in [
        "\"",
        "a\"b",
        "NEAR(",
        "x OR",
        "*",
        "{subject}:x",
        "-quarterly",
    ] {
        let _ = app.search(hostile, None, 10).unwrap();
    }
}

#[test]
fn a_body_is_indexed_when_a_message_is_first_opened() {
    // The whole first-fetch path, over the recorded corpus: sync, open, and the body the
    // reader was shown is in the index.
    let mut app = App::new();
    app.add_replayed_account("mail").unwrap();
    app.sync("mail", 10).unwrap();
    let account = app.account("mail").unwrap();
    let rows = crate::rows::message_rows(account, 50).unwrap();
    let mut indexed = 0;
    for row in rows {
        if app.open_document(row.id, false, false).is_err() {
            continue;
        }
        let account = app.account("mail").unwrap();
        let body: String = account
            .store
            .store
            .query_row(
                "SELECT coalesce(body, '') FROM message_text
                     WHERE rowid = (SELECT docid FROM message_text_key WHERE message_id = ?1)",
                [row.id.to_bytes().to_vec()],
                |r| r.get(0),
            )
            .unwrap();
        if body.trim().is_empty() {
            continue;
        }
        indexed += 1;
        // Nothing the sanitizer removes is searchable: markup is not text.
        assert!(!body.contains('<'), "markup was indexed: {body}");
    }
    assert!(indexed > 0, "no opened message had its body indexed");
}

#[test]
fn an_attachment_is_found_by_its_filename_once_its_message_is_opened() {
    // D-81: filenames arrive with the structure, which is fetched when a message is opened,
    // so before that the name is nowhere in the index and after it the message is found by
    // it. The replayed corpus's ordinary messages carry `statement.pdf`.
    let mut app = App::new();
    app.add_replayed_account("mail").unwrap();
    app.sync("mail", 10).unwrap();
    let rows = crate::rows::message_rows(app.account("mail").unwrap(), 50).unwrap();
    let before = found(&mut app, "statement.pdf", 50);
    let opened = rows
        .iter()
        .map(|r| r.id)
        .find(|id| !before.contains(id) && app.open_document(*id, false, false).is_ok())
        .expect("no message outside the results opened");

    let attachments: String = app
        .account("mail")
        .unwrap()
        .store
        .store
        .query_row(
            "SELECT coalesce(attachments, '') FROM message_text
                 WHERE rowid = (SELECT docid FROM message_text_key WHERE message_id = ?1)",
            [opened.to_bytes().to_vec()],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        attachments.contains("statement.pdf"),
        "the filename was not indexed: {attachments:?}"
    );
    assert!(found(&mut app, "statement.pdf", 50).contains(&opened));
    assert!(found(&mut app, "statem", 50).contains(&opened));
}

fn mark_read(app: &mut App, account: &str, id: LocalId) {
    app.account(account)
        .unwrap()
        .store
        .store
        .execute(
            "UPDATE message SET flags = ?1 WHERE id = ?2",
            rusqlite::params![sift_store::flags::READ, id.to_bytes().to_vec()],
        )
        .unwrap();
}

#[test]
fn the_overlay_decides_what_fills_the_limit() {
    // The statement cuts each account at `limit` plus the messages the overlay names. A
    // cut at `limit` alone would spend a place on the archived row and return one short;
    // an unread check on the server's flags alone would miss the message the user has
    // just marked unread.
    let mut app = one_account();
    let ids: Vec<LocalId> = (1..=5)
        .map(|n| {
            let id = put(
                &mut app,
                "work",
                &Mail {
                    subject: "Report",
                    received: n,
                    ..Mail::default()
                },
            );
            mark_read(&mut app, "work", id);
            id
        })
        .collect();
    let queue = &mut app.accounts.get_mut("work").unwrap().queue;
    queue.enqueue(1, ids[0], sift_mutations::intent::Intent::MarkUnread, 0);
    queue.enqueue(2, ids[4], sift_mutations::intent::Intent::Archive, 0);

    assert_eq!(found(&mut app, "is:unread", 1), vec![ids[0]]);
    assert_eq!(found(&mut app, "is:read", 2), vec![ids[3], ids[2]]);
    assert_eq!(found(&mut app, "report is:read", 2), vec![ids[3], ids[2]]);
    assert_eq!(
        found(&mut app, "report", 5),
        vec![ids[3], ids[2], ids[1], ids[0]]
    );
}

#[test]
fn a_keystroke_reads_no_more_rows_than_it_can_show() {
    // NFR-5: neither a bare operator nor a one-letter prefix over a large mailbox takes
    // every matching message out of the store.
    let mut app = one_account();
    for n in 0..300 {
        put(
            &mut app,
            "work",
            &Mail {
                subject: "Report",
                received: n,
                ..Mail::default()
            },
        );
    }
    for query in ["is:unread", "r", "report", "\"report\"", "from:someone"] {
        let rows = gathered(&app, &Query::parse(query), 20).candidates;
        assert_eq!(rows.len(), 20, "{query} read {} rows", rows.len());
    }
}

/// Every account's leading `limit` local matches, as one pass of a search gathers them.
fn gathered(app: &App, query: &Query, limit: u32) -> Gathered {
    let ids: Vec<AccountId> = app
        .scope(None)
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let mut gathering = Gathering::new(&ids, None, None, limit, None);
    while !gathering.step(app, query, 7).unwrap() {}
    gathering.gathered
}

#[test]
fn a_cut_page_says_more_exist_and_a_complete_one_does_not() {
    // #293: 200 results of 250 and 200 of 200 must not read the same.
    let mut app = one_account();
    for n in 0..250 {
        put(
            &mut app,
            "work",
            &Mail {
                subject: "Report",
                received: n,
                ..Mail::default()
            },
        );
    }
    for query in ["report", "from:someone"] {
        let cut = app.search(query, None, 200).unwrap();
        assert_eq!(cut.hits.len(), 200, "{query}");
        assert!(cut.next.is_some(), "{query} at 250 of 200");
        assert!(
            app.search(query, None, 250).unwrap().next.is_none(),
            "{query} at 250"
        );
        let first = cut.next.unwrap();
        let rest = app.search_after(query, None, None, first, 200).unwrap();
        assert_eq!(rest.hits.len(), 50, "{query}");
        assert!(rest.next.is_none(), "{query}");
    }
}

#[test]
fn fewer_matches_than_the_limit_is_a_complete_answer() {
    let mut app = one_account();
    for n in 0..150 {
        put(
            &mut app,
            "work",
            &Mail {
                subject: "Report",
                received: n,
                ..Mail::default()
            },
        );
    }
    let report = app.search("report", None, 200).unwrap();
    assert_eq!(report.hits.len(), 150);
    assert!(report.next.is_none());
}

/// Every page of `query` at `limit`, followed to its end.
fn paged(app: &mut App, query: &str, limit: u32) -> Vec<LocalId> {
    let mut report = app.search(query, None, limit).unwrap();
    let mut all: Vec<LocalId> = report.hits.iter().map(|h| h.row.id).collect();
    while let Some(next) = report.next {
        report = app.search_after(query, None, None, next, limit).unwrap();
        assert!(!report.hits.is_empty(), "a page said more and found none");
        // Which would otherwise be followed for ever.
        assert!(
            report.hits.iter().all(|h| !all.contains(&h.row.id)),
            "a page repeated what an earlier one showed"
        );
        all.extend(report.hits.iter().map(|h| h.row.id));
    }
    all
}

#[test]
fn pages_across_accounts_continue_the_merged_order_without_gaps_or_repeats() {
    // #293 under D-79: the next page is the same merged order, picked up where the last one
    // stopped — in both orders, received time alone and the field credit.
    let mut app = one_account();
    app.add_account("home", "rich").unwrap();
    for n in 0..37u64 {
        let account = if n % 3 == 0 { "home" } else { "work" };
        // Some share a received time, so the order's last tiebreak is exercised across pages.
        let received = n / 2;
        let mail = match n % 4 {
            0 => Mail {
                subject: "Your invoice",
                received,
                ..Mail::default()
            },
            1 => Mail {
                sender: "invoices@example.test",
                received,
                ..Mail::default()
            },
            2 => Mail {
                sender: "invoices@example.test",
                subject: "invoice",
                received,
                ..Mail::default()
            },
            _ => Mail {
                recipients: "invoice@example.test",
                received,
                ..Mail::default()
            },
        };
        put(&mut app, account, &mail);
    }
    for query in ["invoice", "from:someone", "from:invoices"] {
        let whole: Vec<LocalId> = app
            .search(query, None, 1_000)
            .unwrap()
            .hits
            .iter()
            .map(|h| h.row.id)
            .collect();
        assert!(!whole.is_empty(), "{query}");
        for limit in [1, 4, 7] {
            assert_eq!(paged(&mut app, query, limit), whole, "{query} by {limit}");
        }
    }
}

mod every;
mod memory;
mod paging;
mod reconcile;
mod server;
mod stepping;
mod walk;
