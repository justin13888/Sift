//! D-158 — a search let go of between any two of its steps answers what one made in one call
//! does, and nothing that stopped being an answer in the meantime.
//!
//! Each change is made after the first step, then after the second, and so on to the last, so
//! that every place a search can be let go of is one a change was made at.

use std::collections::HashSet;

use super::*;
use sift_mutations::intent::Intent;

/// Queries that reach each way of reading: by text alone, narrowed to a listed operator, by a
/// listed operator alone, and by asking every message.
const QUERIES: [&str; 7] = [
    "invoice",
    "from:invoices",
    "invoice is:unread",
    "in:inbox",
    "is:unread",
    "before:2100-01-01",
    "",
];

fn mailbox() -> (App, Vec<LocalId>) {
    let mut app = one_account();
    app.add_account("home", "rich").unwrap();
    let ids = (0..36_u64)
        .map(|n| {
            put(
                &mut app,
                if n % 4 == 1 { "home" } else { "work" },
                &Mail {
                    subject: if n % 2 == 0 { "Your invoice" } else { "Hello" },
                    sender: if n % 3 == 0 {
                        "invoices@example.test"
                    } else {
                        "someone@example.test"
                    },
                    // Not in the order they were written.
                    received: (n * 37) % 83 + 1,
                    ..Mail::default()
                },
            )
        })
        .collect();
    (app, ids)
}

/// Make a search with `change` made once `before` steps have been taken. `None` once it ends
/// sooner than that.
fn interrupted(
    app: &mut App,
    query: &str,
    limit: u32,
    before: usize,
    change: impl FnOnce(&mut App),
) -> Option<Report> {
    let mut searching = app.begin_search(query, None, None, None, limit).unwrap();
    for _ in 0..before {
        if searching.step(app, 5).unwrap().is_some() {
            return None;
        }
    }
    change(app);
    loop {
        if let Some(report) = searching.step(app, 5).unwrap() {
            return Some(report);
        }
    }
}

fn ids(report: &Report) -> Vec<LocalId> {
    report.hits.iter().map(|h| h.row.id).collect()
}

#[test]
fn a_search_in_the_smallest_steps_answers_what_one_call_does() {
    let (mut app, _) = mailbox();
    for query in QUERIES {
        for limit in [0, 1, 7, 200] {
            let whole = app.search(query, None, limit).unwrap();
            let mut searching = app.begin_search(query, None, None, None, limit).unwrap();
            let stepped = loop {
                if let Some(report) = searching.step(&app, 1).unwrap() {
                    break report;
                }
            };
            assert_eq!(ids(&stepped), ids(&whole), "{query:?} at {limit}");
            assert_eq!(stepped.next, whole.next, "{query:?} at {limit}");
        }
    }
}

#[test]
fn what_stopped_matching_during_a_search_is_not_in_its_answer() {
    type Change = fn(&mut App, LocalId);
    let changes: [(&str, Change); 3] = [
        ("deleted", |app, id| {
            on(app, id, "DELETE FROM message WHERE id = ?1");
        }),
        ("reworded", |app, id| {
            on(
                app,
                id,
                "UPDATE message SET subject = 'Hello', sender = 'x@example.test' WHERE id = ?1",
            );
        }),
        ("archived", |app, id| {
            let owner = app.owner_of_stored(id).unwrap();
            let group = app.next_intent_id();
            app.enqueue_intent(&owner, id, &Intent::Archive, group, 1)
                .unwrap();
        }),
    ];
    for (what, change) in changes {
        let (mut app, _) = mailbox();
        for before in 0.. {
            // The last match is the last whose row is read, so every step leaves it to be met.
            let last = put(
                &mut app,
                "work",
                &Mail {
                    // Matched by its sender alone, which weighs less than a subject.
                    subject: "Hello",
                    sender: "invoices@example.test",
                    received: 0,
                    ..Mail::default()
                },
            );
            let whole = found(&mut app, "invoice", 200);
            assert_eq!(whole.last(), Some(&last));
            let Some(report) =
                interrupted(&mut app, "invoice", 200, before, |app| change(app, last))
            else {
                assert!(before > 8, "{what}: the search took {before} steps");
                break;
            };
            assert_eq!(
                ids(&report),
                whole[..whole.len() - 1],
                "{what} after {before} steps"
            );
            // An archived one still matches and is only hidden, so it would be met after the
            // next round's. Each round starts from the same mailbox.
            if what != "deleted" {
                on(&mut app, last, "DELETE FROM message WHERE id = ?1");
            }
        }
    }
}

/// Run one statement about one message in the account that holds it.
fn on(app: &mut App, id: LocalId, sql: &str) {
    let owner = app.owner_of_stored(id).unwrap();
    app.account(&owner)
        .unwrap()
        .store
        .store
        .execute(sql, [id.to_bytes().to_vec()])
        .unwrap();
}

#[test]
fn a_page_whose_matches_went_away_is_filled_from_those_after_them() {
    // Several of the first page's hits are deleted while it is being made. The page is still
    // full, and the next one starts after it with nothing left out between them.
    for query in ["invoice", "is:unread"] {
        for before in 0.. {
            let (mut app, _) = mailbox();
            let whole = found(&mut app, query, 200);
            let gone = whole[1..6].to_vec();
            let doomed = gone.clone();
            let Some(first) = interrupted(&mut app, query, 8, before, |app| {
                for id in doomed {
                    on(app, id, "DELETE FROM message WHERE id = ?1");
                }
            }) else {
                break;
            };
            let shown = ids(&first);
            assert_eq!(shown.len(), 8, "{query} after {before} steps");
            let next = first.next.expect("more exist");
            let mut all = shown.clone();
            all.extend(ids(&app
                .search_after(query, None, None, next, 200)
                .unwrap()));
            all.retain(|id| !gone.contains(id));
            let left: Vec<LocalId> = whole
                .iter()
                .copied()
                .filter(|id| !gone.contains(id))
                .collect();
            assert_eq!(all, left, "{query} after {before} steps");
        }
    }
}

#[test]
fn a_document_number_taken_over_during_a_search_names_nothing_it_did_not_match() {
    // The index numbers its documents from the highest it holds, so deleting the newest message
    // and storing another gives the other its number.
    for before in 0.. {
        let (mut app, _) = mailbox();
        let newest = put(
            &mut app,
            "work",
            &Mail {
                // The oldest of what only its subject matches, which is all of them, so its row is
                // the last one read and every step leaves it to be met.
                subject: "Hello",
                received: 0,
                ..Mail::default()
            },
        );
        let whole = found(&mut app, "hello", 200);
        assert_eq!(whole.last(), Some(&newest));
        let mut other = None;
        let Some(report) = interrupted(&mut app, "hello", 200, before, |app| {
            on(app, newest, "DELETE FROM message WHERE id = ?1");
            other = Some(put(
                app,
                "work",
                &Mail {
                    // Matched too, in a field of less weight than the one it takes over from.
                    recipients: "hello@example.test",
                    received: 1,
                    ..Mail::default()
                },
            ));
        }) else {
            break;
        };
        let other = other.expect("stored");
        let found = ids(&report);
        if before > 0 && found.contains(&other) {
            assert!(
                report
                    .hits
                    .iter()
                    .any(|h| h.row.id == other && !h.features.matched_subject),
                "after {before} steps it took the other's credit"
            );
        }
        let kept: Vec<LocalId> = found.into_iter().filter(|id| *id != other).collect();
        assert_eq!(
            kept,
            whole
                .iter()
                .copied()
                .filter(|id| *id != newest)
                .collect::<Vec<_>>(),
            "after {before} steps"
        );
    }
}

#[test]
fn every_hit_is_what_had_arrived_when_it_was_asked() {
    let (mut app, _) = mailbox();
    let whole = found(&mut app, "invoice", 200);
    for before in 0.. {
        let arrived = app.arrived();
        // One stored between the asking and the first step, and one after some steps.
        let late = |app: &mut App| {
            put(
                app,
                "work",
                &Mail {
                    subject: "Your invoice",
                    received: 5_000,
                    ..Mail::default()
                },
            )
        };
        let first = late(&mut app);
        let mut every = app
            .begin_every_hit_by("invoice", None, None, Shown::default(), arrived, 6)
            .unwrap();
        let mut answer = None;
        for _ in 0..before {
            answer = every.step(&app, 3).unwrap();
            if answer.is_some() {
                break;
            }
        }
        if let Some(answer) = answer {
            assert_eq!(answer, whole);
            break;
        }
        let second = late(&mut app);
        assert_eq!(every.finish(&app).unwrap(), whole, "after {before} steps");
        // The next round starts from the same mailbox.
        for id in [first, second] {
            on(&mut app, id, "DELETE FROM message WHERE id = ?1");
        }
    }
}

#[test]
fn an_account_removed_during_a_search_of_it_fails_it_and_of_all_leaves_the_rest() {
    let (mut app, _) = mailbox();
    let home = app.search("invoice", Some("home"), 200).unwrap();
    let mut both = app.begin_search("invoice", None, None, None, 200).unwrap();
    let mut one = app
        .begin_search("invoice", Some("work"), None, None, 200)
        .unwrap();
    assert!(both.step(&app, 3).unwrap().is_none());
    assert!(one.step(&app, 3).unwrap().is_none());
    app.forget_account("work").unwrap();
    assert!(one.step(&app, 3).is_err());
    assert_eq!(ids(&both.finish(&app).unwrap()), ids(&home));
}

/// A search of either kind, taken as the lane takes one: a page, or every hit in passes of six.
/// Answers what it found after `change` was made once `before` steps had been taken, or `None`
/// where it ends sooner than that.
fn identities_after(
    app: &mut App,
    (query, account, folder): (&str, Option<&str>, Option<i64>),
    every: bool,
    before: usize,
    change: impl FnOnce(&mut App),
) -> Option<Vec<LocalId>> {
    type Step = Box<dyn FnMut(&App) -> Option<Vec<LocalId>>>;
    let mut step: Step = if every {
        let mut every = app
            .begin_every_hit_by(query, account, folder, Shown::default(), app.arrived(), 6)
            .unwrap();
        Box::new(move |app| every.step(app, 5).unwrap())
    } else {
        let mut page = app.begin_search(query, account, folder, None, 200).unwrap();
        Box::new(move |app| page.step(app, 5).unwrap().map(|report| ids(&report)))
    };
    for _ in 0..before {
        if step(app).is_some() {
            return None;
        }
    }
    change(app);
    loop {
        if let Some(found) = step(app) {
            return Some(found);
        }
    }
}

/// Another folder of the account, for a message to leave the first one for.
fn filed_folder(app: &mut App, account: &str) {
    app.account(account)
        .unwrap()
        .store
        .store
        .execute(
            "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (2, 'filed', NULL, 'Filed', 1)",
            [],
        )
        .unwrap();
}

const MOVED: &str = "UPDATE message_location SET folder_id = 2 WHERE message_id = ?1";
const REWORDED: &str =
    "UPDATE message SET subject = 'Hello', sender = 'x@example.test' WHERE id = ?1";
const DELETED: &str = "DELETE FROM message WHERE id = ?1";
const REDATED: &str = "UPDATE message SET received_at_millis = 86400000 WHERE id = ?1";

#[test]
fn what_left_a_search_during_it_is_in_neither_a_page_nor_every_hit() {
    // Each way of leaving is through what only one of the two askings sees: the text, or the
    // operators and the folder scope beside it. Every way of reading the operators is here, by a
    // walk and by a narrowed listing, with text and without.
    let inbox = Some(1);
    let (mut app, _) = mailbox();
    filed_folder(&mut app, "work");
    for (scope, change) in [
        (("in:inbox", None, None), MOVED),
        (("invoice in:inbox", None, None), MOVED),
        (("", Some("work"), inbox), MOVED),
        (("invoice", Some("work"), inbox), MOVED),
        (("before:1970-01-02", None, None), REDATED),
        (("invoice", None, None), REWORDED),
        (("invoice", None, None), DELETED),
        (("in:inbox", None, None), DELETED),
    ] {
        for every in [false, true] {
            for before in 0.. {
                // The last row read, so every step leaves it to be met.
                let last = put(
                    &mut app,
                    "work",
                    &Mail {
                        subject: "Hello",
                        sender: "invoices@example.test",
                        received: 0,
                        ..Mail::default()
                    },
                );
                let (query, account, folder) = scope;
                let whole = ids(&app.search_in(query, account, folder, 200).unwrap());
                assert_eq!(whole.last(), Some(&last), "{scope:?}");
                let Some(found) = identities_after(&mut app, scope, every, before, |app| {
                    on(app, last, change);
                }) else {
                    assert!(before > 4, "{scope:?}: {before} steps");
                    on(&mut app, last, DELETED);
                    break;
                };
                assert_eq!(
                    found,
                    whole[..whole.len() - 1],
                    "{scope:?}, {change}, every hit: {every}, after {before} steps"
                );
                // Each round starts from the same mailbox.
                if change != DELETED {
                    on(&mut app, last, DELETED);
                }
            }
        }
    }
}

#[test]
fn what_arrives_during_a_search_is_not_in_its_page() {
    let (mut app, _) = mailbox();
    for query in QUERIES {
        // The first step is the one that finds where the account ends.
        for before in 1.. {
            let scope = (query, Some("work"), None);
            let whole = ids(&app.search_in(query, Some("work"), None, 200).unwrap());
            let mut late = None;
            let Some(found) = identities_after(&mut app, scope, false, before, |app| {
                late = Some(put(
                    app,
                    "work",
                    &Mail {
                        subject: "Your invoice",
                        sender: "invoices@example.test",
                        received: 0,
                        ..Mail::default()
                    },
                ));
            }) else {
                break;
            };
            assert_eq!(found, whole, "{query:?} after {before} steps");
            // Not because it does not match.
            let late = late.unwrap();
            assert!(self::found(&mut app, query, 200).contains(&late));
            on(&mut app, late, DELETED);
        }
    }
}

#[test]
fn a_page_starts_strictly_after_the_place_it_is_given() {
    // From every place there is, however the query is read. Messages share their times, so
    // identity alone decides which side of the place some of them are. Few match by subject, and
    // are looked up one by one; more match by sender alone, and are walked for.
    let mut app = one_account();
    for n in 0..28_u64 {
        put(
            &mut app,
            "work",
            &Mail {
                subject: if n % 8 < 2 { "Your invoice" } else { "Hello" },
                sender: if n % 2 == 0 {
                    "invoices@example.test"
                } else {
                    "someone@example.test"
                },
                received: n / 4 + 1,
                ..Mail::default()
            },
        );
    }
    for query in QUERIES {
        let whole = found(&mut app, query, 200);
        assert!(whole.len() > 8, "{query:?}");
        for shown in 1..whole.len() {
            let first = app
                .search(query, None, u32::try_from(shown).unwrap())
                .unwrap();
            assert_eq!(ids(&first), whole[..shown], "{query:?}");
            let next = first.next.expect("more exist");
            let rest = app.search_after(query, None, None, next, 200).unwrap();
            assert_eq!(ids(&rest), whole[shown..], "{query:?} after {shown}");
        }
    }
}

#[test]
fn a_message_whose_place_changes_between_two_passes_is_one_hit() {
    let mut met_twice = false;
    let (mut app, _) = mailbox();
    for before in 0.. {
        let first = put(
            &mut app,
            "work",
            &Mail {
                sender: "invoices@example.test",
                received: 500,
                ..Mail::default()
            },
        );
        // To the end, where a later pass meets it again.
        let Some(every) = identities_after(
            &mut app,
            ("from:invoices", None, None),
            true,
            before,
            |app| {
                on(
                    app,
                    first,
                    "UPDATE message SET received_at_millis = 0 WHERE id = ?1",
                );
            },
        ) else {
            break;
        };
        met_twice |= every.first() == Some(&first);
        let once: HashSet<LocalId> = every.iter().copied().collect();
        assert_eq!(once.len(), every.len(), "after {before} steps: {every:?}");
        assert!(once.contains(&first), "after {before} steps");
        on(&mut app, first, DELETED);
    }
    assert!(met_twice, "it was never read before it moved");
}

#[test]
fn an_account_added_since_every_hit_was_asked_for_has_none_of_them() {
    let (mut app, _) = mailbox();
    let whole = found(&mut app, "invoice", 200);
    let arrived = app.arrived();
    app.add_account("later", "rich").unwrap();
    let late = put(
        &mut app,
        "later",
        &Mail {
            subject: "Your invoice",
            ..Mail::default()
        },
    );
    let every = app
        .begin_every_hit("invoice", None, None, Shown::default(), arrived)
        .unwrap()
        .finish(&app)
        .unwrap();
    assert_eq!(every, whole);
    assert!(found(&mut app, "invoice", 200).contains(&late));
}
