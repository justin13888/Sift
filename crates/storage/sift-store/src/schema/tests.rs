//! The schema's tests.

use super::*;

#[test]
fn a_newer_store_is_refused_rather_than_guessed_at() {
    // D-32: "a refusal to open a database newer than the running binary understands."
    // Guessing would discard writes the user watched succeed.
    assert_eq!(
        admit(CURRENT_VERSION + 1),
        Err(SchemaError::TooNew {
            found: CURRENT_VERSION + 1,
            understood: CURRENT_VERSION
        })
    );
}

#[test]
fn a_store_below_the_floor_is_refused() {
    // D-62's floor. Pruning too early strands users the project never knew it had,
    // which is why advancing it is an amendment rather than a deletion.
    let below = MIGRATION_FLOOR.saturating_sub(1);
    if below > 0 {
        assert!(matches!(admit(below), Err(SchemaError::BelowFloor { .. })));
    }
}

#[test]
fn halves_that_disagree_do_not_open() {
    // D-74: "a build MUST refuse to open an account whose two halves disagree about
    // their version." A store migrated without its journal is an account whose overlay
    // no longer describes its base.
    assert_eq!(
        admit_pair(1, 0),
        Err(SchemaError::HalvesDisagree {
            store: 1,
            journal: 0
        })
    );
}

#[test]
fn a_journal_one_step_ahead_is_an_interrupted_migration_and_resumes() {
    // Journal first, store second: a store step that fails or never runs leaves exactly
    // this. Refusing it would cost the account a resync, which D-32 forbids.
    assert_eq!(admit_pair(1, 2), Ok(Migration::Forward { from: 1 }));
}

#[test]
fn every_other_disagreement_is_still_refused() {
    // None of these is a state `migrate` can leave, so D-74's refusal stands for them.
    for (store, journal) in [(2, 1), (1, 3), (0, 1)] {
        assert_eq!(
            admit_pair(store, journal),
            Err(SchemaError::HalvesDisagree { store, journal }),
            "store {store} and journal {journal} opened"
        );
    }
    // A journal one ahead but from a newer build is too new, not resumable.
    assert!(matches!(
        admit_pair(CURRENT_VERSION, CURRENT_VERSION + 1),
        Err(SchemaError::TooNew { .. })
    ));
}

#[test]
fn a_current_pair_needs_no_migration() {
    assert_eq!(
        admit_pair(CURRENT_VERSION, CURRENT_VERSION),
        Ok(Migration::None)
    );
}

/// A floor above what this build writes would refuse every store it creates. Checked at
/// compile time, because it is a property of two constants rather than of a run.
const _: () = assert!(MIGRATION_FLOOR <= CURRENT_VERSION);

#[test]
fn the_store_schema_holds_no_credentials_and_no_contacts() {
    // Two absences that are decisions rather than omissions. NFR-23 puts credentials
    // only in the OS credential store; D-41 resolves contact names on demand and keeps
    // nothing, because a contact entity would be a second sync domain scope excludes.
    let s = STORE_SCHEMA_V1.to_lowercase();
    for forbidden in ["token", "password", "credential", "refresh", "contact"] {
        assert!(
            !s.contains(forbidden),
            "the store schema mentions `{forbidden}`"
        );
    }
}

#[test]
fn a_version_seven_folder_is_standard_by_its_special_use_and_at_the_top() {
    // #285: the step cannot know a parent or a role FR-5 does not name — the next discovery
    // writes those — but a folder with a special use is a standard one by definition.
    let store = Connection::open_in_memory().expect("store");
    let journal = Connection::open_in_memory().expect("journal");
    create(&store, STORE_SCHEMA_V1, 1).expect("v1 store");
    create(&journal, JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
    crate::text::register(&store).expect("tokenizer");
    migrate_to(&store, &journal, 1, 7).expect("v7");
    store
        .execute_batch(
            "INSERT INTO folder (id, remote_id, special_use, display_name)
             VALUES (1, 'a', 'Trash', 'Bin'), (2, 'b', NULL, 'Receipts'), (3, 'c', '', 'X');",
        )
        .expect("folders");
    migrate(&store, &journal, 7).expect("v8");
    let mut stmt = store
        .prepare("SELECT id, system, parent_id FROM folder ORDER BY id")
        .expect("columns");
    let rows: Vec<(i64, i64, Option<i64>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .expect("read")
        .collect::<SqlResult<_>>()
        .expect("rows");
    assert_eq!(rows, [(1, 1, None), (2, 0, None), (3, 0, None)]);
}

#[test]
fn a_version_nine_message_has_no_unsubscribe_row_and_takes_its_row_with_it() {
    // FR-42: no row is what says the header was never read, so the step must not write one.
    let store = Connection::open_in_memory().expect("store");
    let journal = Connection::open_in_memory().expect("journal");
    store
        .pragma_update(None, "foreign_keys", true)
        .expect("enforced");
    create(&store, STORE_SCHEMA_V1, 1).expect("v1 store");
    create(&journal, JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
    crate::text::register(&store).expect("tokenizer");
    migrate_to(&store, &journal, 1, 9).expect("v9");
    store
        .execute_batch(
            "INSERT INTO message (id, fallback_digest, digest_rule_version, received_at_millis,
                                  sender, recipients, provenance)
             VALUES (x'01', x'00', 1, 0, '', '', 'Delivered');",
        )
        .expect("a message");
    migrate(&store, &journal, 9).expect("v10");
    let rows = || -> i64 {
        store
            .query_row("SELECT count(*) FROM unsubscribe_destination", [], |r| {
                r.get(0)
            })
            .expect("counted")
    };
    assert_eq!(rows(), 0);
    store
        .execute_batch(
            "INSERT INTO unsubscribe_destination VALUES (x'01', NULL); DELETE FROM message;",
        )
        .expect("deleted");
    assert_eq!(rows(), 0);
}

/// Every folder's unread messages, counted by walking them.
fn scanned(store: &Connection) -> Vec<(i64, i64)> {
    store
        .prepare(
            "SELECT f.id, (SELECT count(*) FROM message_location l
                           JOIN message m ON m.id = l.message_id
                           WHERE l.folder_id = f.id AND (m.flags & 1) = 0)
             FROM folder f ORDER BY f.id",
        )
        .expect("scan")
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .expect("rows")
        .collect::<SqlResult<_>>()
        .expect("counts")
}

/// The same, as the store keeps them.
fn kept(store: &Connection) -> Vec<(i64, i64)> {
    store
        .prepare("SELECT folder_id, unread FROM folder_unread ORDER BY folder_id")
        .expect("kept")
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .expect("rows")
        .collect::<SqlResult<_>>()
        .expect("counts")
}

/// One random change to the mail, of the kinds ingest makes.
fn disturb(store: &Connection, draw: &mut impl FnMut(u32) -> u32) {
    let (message, folder, other) = (draw(40), draw(5) + 1, draw(5) + 1);
    let id = format!("x'{message:032x}'");
    let sql = match draw(9) {
        0 | 1 => format!(
            "INSERT OR IGNORE INTO message (id, fallback_digest, digest_rule_version,
                 received_at_millis, sender, recipients, provenance, flags)
             VALUES ({id}, x'00', 1, 0, '', '', 'Delivered', {});",
            draw(4)
        ),
        // The second is ignored, and an ignored row must count nothing.
        2 | 3 => format!(
            "INSERT OR IGNORE INTO message_location (message_id, folder_id)
                 SELECT m.id, f.id FROM message m, folder f WHERE m.id = {id} AND f.id = {folder};
             INSERT OR IGNORE INTO message_location (message_id, folder_id)
                 SELECT m.id, f.id FROM message m, folder f WHERE m.id = {id} AND f.id = {folder};"
        ),
        4 => format!("UPDATE message SET flags = {} WHERE id = {id};", draw(4)),
        5 => format!(
            "DELETE FROM message_location WHERE message_id = {id} AND folder_id = {folder};"
        ),
        6 => format!(
            "UPDATE OR IGNORE message_location SET folder_id = {other}
             WHERE message_id = {id} AND folder_id = {folder}
               AND EXISTS (SELECT 1 FROM folder WHERE id = {other});"
        ),
        7 => format!("DELETE FROM message WHERE id = {id};"),
        _ => match draw(8) {
            0 => format!("DELETE FROM folder WHERE id = {folder};"),
            _ => format!(
                "INSERT OR IGNORE INTO folder (id, remote_id, display_name)
                 VALUES ({folder}, 'r{folder}', 'F');"
            ),
        },
    };
    store.execute_batch(&sql).expect("a change");
}

#[test]
fn the_kept_unread_counts_are_what_walking_the_mail_says() {
    // D-152: the counts are the engine's to keep, so nothing that writes mail has to know they
    // are there — and a count that drifted would stay wrong until the account was removed.
    let store = Connection::open_in_memory().expect("store");
    let journal = Connection::open_in_memory().expect("journal");
    store
        .pragma_update(None, "foreign_keys", true)
        .expect("enforced");
    create(&store, STORE_SCHEMA_V1, 1).expect("v1 store");
    create(&journal, JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
    crate::text::register(&store).expect("tokenizer");
    migrate_to(&store, &journal, 1, 10).expect("v10");

    // A fixed sequence, so a failure is the same failure twice.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut draw = |below: u32| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        u32::try_from(state >> 33).unwrap_or(0) % below
    };
    store
        .execute_batch(
            "INSERT INTO folder (id, remote_id, display_name)
             VALUES (1,'r1','F'),(2,'r2','F'),(3,'r3','F'),(4,'r4','F'),(5,'r5','F');",
        )
        .expect("folders");
    for _ in 0..300 {
        disturb(&store, &mut draw);
    }
    let before = scanned(&store);
    assert!(before.iter().any(|(_, n)| *n > 0), "nothing to carry over");

    migrate(&store, &journal, 10).expect("v11");
    assert_eq!(kept(&store), before, "the step did not carry the counts");
    let mut most = 0;
    for step in 0..4_000 {
        disturb(&store, &mut draw);
        let now = kept(&store);
        assert_eq!(now, scanned(&store), "after change {step}");
        most = most.max(now.iter().map(|(_, n)| *n).max().unwrap_or(0));
    }
    assert!(most > 3, "the changes never piled up unread mail: {most}");
}

#[test]
fn the_queue_is_in_the_journal_and_not_in_the_store() {
    // D-74 exists so that D-57 can exclude the cache from backup without excluding the
    // queue with it. If the queue were in the store, that would be unimplementable.
    assert!(JOURNAL_SCHEMA_V1.contains("CREATE TABLE intent"));
    assert!(!STORE_SCHEMA_V1.contains("CREATE TABLE intent"));
    assert!(JOURNAL_SCHEMA_V1.contains("CREATE TABLE overlay"));
    assert!(!STORE_SCHEMA_V1.contains("CREATE TABLE overlay"));
}
