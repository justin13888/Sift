//! What the stepped count must share with the search it is a count of.

use super::*;
use sift_mutations::intent::Intent;

/// Two accounts, one holding more than L-43 of nearly everything and one a little of it, with
/// mail in two folders at once, unread mail that is pending read and the reverse, and mail the
/// overlay hides.
fn mail() -> App {
    let mut app = App::new();
    for (name, messages) in [("large", 260_u32), ("small", 30)] {
        app.add_account(name, "rich").expect("add");
        let account = app.account(name).expect("open");
        let store = &account.store.store;
        store
            .execute_batch(
                "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                     VALUES (2, 'sent', 'Sent', 'Sent', 1), (3, 'old', NULL, 'Old', 1),
                            (4, 'also', NULL, 'Sent', 1);",
            )
            .expect("folders");
        let mut ids = Vec::new();
        for n in 0..messages {
            let id = account.ids.next();
            let subject = match n % 4 {
                0 => "quarterly report",
                1 => "quarry visit",
                2 => "report",
                _ => "lunch",
            };
            crate::insert_message(account, id, subject, u64::from(n) * 10).expect("insert");
            let key = id.to_bytes().to_vec();
            store
                .execute(
                    "UPDATE message SET flags = ?2, has_attachments = ?3 WHERE id = ?1",
                    rusqlite::params![key, i64::from(n % 3 == 0), i64::from(n % 5 == 0)],
                )
                .expect("flags");
            for folder in [
                (n < 12).then_some(3),
                (n % 2 == 0).then_some(2),
                (n % 6 == 0).then_some(4),
            ]
            .into_iter()
            .flatten()
            {
                store
                    .execute(
                        "INSERT INTO message_location (message_id, folder_id) VALUES (?1, ?2)",
                        rusqlite::params![key, folder],
                    )
                    .expect("location");
            }
            ids.push(id);
        }
        for (n, id) in ids.iter().enumerate().step_by(4) {
            let intent = match n % 12 {
                0 => Intent::MarkRead,
                4 => Intent::MarkUnread,
                _ => Intent::Archive,
            };
            account.queue.enqueue(n as u128 + 1, *id, intent, 0);
        }
    }
    app
}

fn count(app: &App, query: &str, account: Option<&str>, folder: Option<i64>, rows: u32) -> Count {
    let mut counting = app.begin_count(query, account, folder).expect("begun");
    for _ in 0..10_000 {
        if let Some(count) = counting.step(app, rows).expect("step") {
            return count;
        }
    }
    panic!("`{query}` was never counted");
}

#[test]
fn a_count_taken_in_steps_is_how_many_the_search_lists() {
    // FR-44: a smart folder is the search it was made from, so its count is that search's.
    // The two find their rows in different ways, and this is what holds them together.
    let mut app = mail();
    let bound = u32::try_from(L43_SAVED_SEARCH_COUNT).expect("small");
    let mut some = [false; 2];
    for query in [
        "",
        "report",
        "quar",
        "\"quarterly report\"",
        "subject:report quar",
        "from:nobody",
        "report is:unread",
        "is:unread",
        "is:read",
        "is:unread has:attachment",
        "has:attachment",
        "in:sent",
        "in:old is:unread",
        "in:nowhere",
        "in:sent report",
        "before:1970-01-01",
        "after:1970-01-01",
        "after:1969-12-31 is:unread",
        "-",
    ] {
        for (account, folder) in [
            (None, None),
            (Some("large"), None),
            (Some("small"), None),
            (Some("large"), Some(3)),
            (Some("large"), Some(2)),
        ] {
            let listed = app
                .search_in(query, account, folder, bound)
                .expect("searched");
            let listed = Count {
                matches: u32::try_from(listed.hits.len()).expect("small"),
                more: listed.next.is_some(),
            };
            some[usize::from(listed.more)] |= listed.matches > 0;
            for rows in [1, 7, 200] {
                assert_eq!(
                    count(&app, query, account, folder, rows),
                    listed,
                    "`{query}` in {account:?} {folder:?}, {rows} at a time"
                );
            }
        }
    }
    assert_eq!(some, [true, true], "the queries never met both answers");
}

#[test]
fn an_account_removed_during_a_count_is_left_out_of_it() {
    let mut app = mail();
    let mut everywhere = app.begin_count("lunch", None, None).expect("begun");
    let mut there = app
        .begin_count("lunch", Some("small"), None)
        .expect("begun");
    // Past the index's answer and into the first account's matches.
    for counting in [&mut everywhere, &mut there] {
        for _ in 0..2 {
            assert_eq!(counting.step(&app, 1).expect("step"), None);
        }
    }
    app.accounts.remove("small");
    let left = loop {
        if let Some(count) = everywhere.step(&app, 50).expect("step") {
            break count;
        }
    };
    assert_eq!(left, count(&app, "lunch", None, None, 50));
    assert!(
        there.step(&app, 1).is_err(),
        "a search of an account that is gone was counted"
    );
}
