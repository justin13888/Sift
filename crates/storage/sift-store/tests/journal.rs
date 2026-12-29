//! The journal's version 9: an `Issued` row an earlier build never settled does not survive the
//! upgrade, and nothing else in the queue is touched (#335).

use rusqlite::Connection;
use sift_foundation::identity::AccountId;
use sift_store::account::{Account, AccountPaths};
use sift_store::schema;
use std::path::PathBuf;

/// A temporary directory, removed when dropped — on success and on panic alike.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(label: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("sift-journal-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    Scratch(dir)
}

fn enqueue(journal: &Connection, id: u8, state: &str) {
    journal
        .execute(
            "INSERT INTO intent (id, message_id, operation, intent_version, state,
                                 created_millis, per_message_seq, expires_millis)
             VALUES (?1, X'02', 'Archive', 1, ?2, 0, ?3, 0)",
            rusqlite::params![vec![id], state, i64::from(id)],
        )
        .expect("enqueue");
}

fn states(journal: &Connection) -> Vec<String> {
    let mut statement = journal
        .prepare("SELECT state FROM intent ORDER BY per_message_seq")
        .expect("prepare");
    statement
        .query_map([], |r| r.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows")
}

#[test]
fn an_issued_row_an_earlier_build_left_is_dropped_by_the_upgrade() {
    let dir = scratch("v9");
    let paths = AccountPaths::under(&dir.0, AccountId::from_u128(1));
    {
        let a = Account::open(&paths, AccountId::from_u128(1)).expect("open");
        enqueue(&a.journal, 1, "Issued");
        enqueue(&a.journal, 2, "Pending");
        enqueue(&a.journal, 3, "Quarantined");
        // As the build before version 9 left the pair, with none of what a later one adds.
        a.store
            .execute_batch(
                "DROP TABLE unsubscribe_destination;
                 DROP TRIGGER folder_unread_begin;
                 DROP TRIGGER folder_unread_flags;
                 DROP TRIGGER folder_unread_placed;
                 DROP TRIGGER folder_unread_left;
                 DROP TRIGGER folder_unread_moved;
                 DROP TRIGGER folder_unread_deleted;
                 DROP TABLE folder_unread;
                 DROP INDEX message_tag_carried;
                 DROP TRIGGER message_text_order_insert;
                 DROP TRIGGER message_text_order_moved;
                 DROP TRIGGER message_text_order_delete;
                 DROP TABLE message_text_order;",
            )
            .expect("drop");
        for conn in [&a.store, &a.journal] {
            conn.pragma_update(None, "user_version", 8)
                .expect("downgrade");
        }
    }
    let a = Account::open(&paths, AccountId::from_u128(1)).expect("reopen");
    assert_eq!(
        schema::version_of(&a.journal).expect("version"),
        schema::CURRENT_VERSION
    );
    assert_eq!(states(&a.journal), vec!["Pending", "Quarantined"]);
}

#[test]
fn a_current_journal_keeps_what_it_holds_across_a_reopen() {
    // The step runs once, at the upgrade: an `Issued` row this build wrote is a request out
    // when the process ended, which D-85 reconciles rather than drops.
    let dir = scratch("current");
    let paths = AccountPaths::under(&dir.0, AccountId::from_u128(1));
    {
        let a = Account::open(&paths, AccountId::from_u128(1)).expect("open");
        enqueue(&a.journal, 1, "Issued");
    }
    let a = Account::open(&paths, AccountId::from_u128(1)).expect("reopen");
    assert_eq!(states(&a.journal), vec!["Issued"]);
}
