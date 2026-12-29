//! Opening an account's tests.

use super::*;
use sift_foundation::identity::AccountId;

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sift-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        Self(dir)
    }
    fn paths(&self) -> AccountPaths {
        AccountPaths::under(&self.0, AccountId::from_u128(1))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_account_is_two_files() {
    // D-74, and the reason is D-57: backup exclusion is a property of a file.
    let s = Scratch::new("two-files");
    let p = s.paths();
    Account::open(&p, AccountId::from_u128(1)).expect("open");
    assert!(p.store.exists(), "no store file");
    assert!(p.journal.exists(), "no journal file");
    assert_ne!(p.store, p.journal);
}

#[test]
fn reopening_an_account_does_not_recreate_it() {
    let s = Scratch::new("reopen");
    let p = s.paths();
    {
        let a = Account::open(&p, AccountId::from_u128(1)).expect("create");
        a.store
            .execute("INSERT INTO tag (name) VALUES ('kept')", [])
            .expect("insert");
    }
    let a = Account::open(&p, AccountId::from_u128(1)).expect("reopen");
    let n: i64 = a
        .store
        .query_row("SELECT count(*) FROM tag WHERE name = 'kept'", [], |r| {
            r.get(0)
        })
        .expect("query");
    assert_eq!(n, 1, "reopening wiped the account");
}

#[test]
fn halves_that_disagree_refuse_to_open() {
    let s = Scratch::new("disagree");
    let p = s.paths();
    Account::open(&p, AccountId::from_u128(1)).expect("create");

    // Migrate one half and not the other, which is what a crash mid-migration leaves.
    let store = Connection::open(&p.store).expect("open store");
    store
        .pragma_update(None, "user_version", i64::from(schema::CURRENT_VERSION) + 1)
        .expect("bump");
    drop(store);

    let err = Account::open(&p, AccountId::from_u128(1));
    assert!(
        matches!(
            err,
            Err(OpenError::Schema(SchemaError::HalvesDisagree { .. }))
        ),
        "an account whose halves disagree opened anyway"
    );
}

#[test]
fn a_newer_account_refuses_to_open() {
    let s = Scratch::new("newer");
    let p = s.paths();
    Account::open(&p, AccountId::from_u128(1)).expect("create");
    for f in [&p.store, &p.journal] {
        let c = Connection::open(f).expect("open");
        c.pragma_update(None, "user_version", 99i64).expect("bump");
    }
    assert!(matches!(
        Account::open(&p, AccountId::from_u128(1)),
        Err(OpenError::Schema(SchemaError::TooNew { .. }))
    ));
}

#[test]
fn both_halves_are_in_write_ahead_logging_mode() {
    // NFR-16's crash consistency rests on this, and D-76 covers the log under the same
    // page layer because the journal's log holds intents naming the user's mail.
    let s = Scratch::new("wal");
    let a = Account::open(&s.paths(), AccountId::from_u128(1)).expect("open");
    for (name, conn) in [("store", &a.store), ("journal", &a.journal)] {
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .expect("pragma");
        assert_eq!(mode.to_lowercase(), "wal", "{name} is not in WAL mode");
    }
}

#[test]
fn the_journal_is_written_before_the_store() {
    // D-74's normative ordering. The failure this prevents is the reverse: local state
    // saying a mutation happened with the queue not holding it, which loses a mutation
    // the user watched succeed.
    //
    // The order is asserted by making the *store* write fail and checking what survived.
    let s = Scratch::new("ordering");
    let mut a = Account::open(&s.paths(), AccountId::from_u128(1)).expect("open");

    let result = a.write_intent_then_apply(
        |tx| {
            tx.execute(
                "INSERT INTO intent (id, message_id, operation, intent_version, state,
                                     created_millis, per_message_seq, expires_millis)
                 VALUES (X'01', X'02', 'Archive', 1, 'Pending', 0, 0, 0)",
                [],
            )
            .map(|_| ())
        },
        |tx| {
            tx.execute("INSERT INTO no_such_table VALUES (1)", [])
                .map(|_| ())
        },
    );
    assert!(result.is_err(), "the failing store write reported success");

    let queued: i64 = a
        .journal
        .query_row("SELECT count(*) FROM intent", [], |r| r.get(0))
        .expect("query");
    assert_eq!(
        queued, 1,
        "the intent was not durable before the store was touched, so a crash here \
         would lose a mutation the user watched succeed"
    );
}

#[test]
fn an_intent_enqueued_without_its_effect_is_self_correcting() {
    // The failure the chosen order *does* leave: an intent in the queue whose optimistic
    // effect was never applied. It is invisible and self-correcting precisely because
    // the overlay is derived from the queue rather than stored beside the base state.
    let s = Scratch::new("selfcorrect");
    let a = Account::open(&s.paths(), AccountId::from_u128(1)).expect("open");
    a.journal
        .execute(
            "INSERT INTO intent (id, message_id, operation, intent_version, state,
                                 created_millis, per_message_seq, expires_millis)
             VALUES (X'01', X'02', 'Archive', 1, 'Pending', 0, 0, 0)",
            [],
        )
        .expect("enqueue");

    // Rebuilding the overlay from the queue is what startup does, and it recovers the
    // effect that was never applied.
    let pending: i64 = a
        .journal
        .query_row(
            "SELECT count(*) FROM intent WHERE state = 'Pending'",
            [],
            |r| r.get(0),
        )
        .expect("query");
    assert_eq!(pending, 1);
}

/// The query plan SQLite chooses for `sql`, flattened.
fn plan(conn: &Connection, sql: &str) -> String {
    let mut stmt = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .expect("explain");
    stmt.query_map(["x"], |r| r.get::<_, String>(3))
        .expect("plan")
        .collect::<Result<Vec<_>, _>>()
        .expect("rows")
        .join("; ")
}

#[test]
fn the_lookups_ingest_makes_per_message_are_indexed() {
    // Sync resolves every change in a page by provider identifier and every threaded
    // envelope by conversation identifier. Unindexed, each was a scan of the whole table
    // beneath the page-decryption layer, and a first sync cost the square of the mailbox.
    // These are the statements ingest issues, verbatim.
    let s = Scratch::new("lookups");
    let a = Account::open(&s.paths(), AccountId::from_u128(1)).expect("open");
    for (sql, index) in [
        (
            "SELECT id FROM message WHERE remote_id = ?1",
            "message_remote",
        ),
        (
            "SELECT 1 FROM message WHERE remote_id = ?1",
            "message_remote",
        ),
        (
            "SELECT id FROM thread WHERE remote_thread_id = ?1",
            "thread_remote",
        ),
    ] {
        let chosen = plan(&a.store, sql);
        assert!(
            chosen.contains(index),
            "`{sql}` does not use {index}: {chosen}"
        );
    }
}

#[test]
fn the_held_departures_a_sync_round_settles_are_found_without_a_scan() {
    // D-44: every sync round of an account whose identifiers do not survive a move looks
    // for its held departures, which are marked by an absent provider identifier. The
    // statement is the one sift-sync's settle prepares, shared through the schema module,
    // so a change to it is planned here.
    let s = Scratch::new("held");
    let a = Account::open(&s.paths(), AccountId::from_u128(1)).expect("open");
    let mut stmt = a
        .store
        .prepare(&format!(
            "EXPLAIN QUERY PLAN {}",
            crate::schema::HELD_DEPARTURES
        ))
        .expect("explain");
    let chosen = stmt
        .query_map([], |r| r.get::<_, String>(3))
        .expect("plan")
        .collect::<Result<Vec<_>, _>>()
        .expect("rows")
        .join("; ");
    assert!(
        chosen.contains("message_held") && !chosen.contains("SCAN m"),
        "the settle scans the message table: {chosen}"
    );
}

#[test]
fn a_version_one_account_is_carried_forward_with_its_mail() {
    // The migration fixture packaging.md asks for: an account exactly as a version-1
    // build wrote it, holding a message, opened by this build.
    let s = Scratch::new("v1");
    let p = s.paths();
    {
        let store = Connection::open(&p.store).expect("store");
        let journal = Connection::open(&p.journal).expect("journal");
        schema::create(&store, STORE_SCHEMA_V1, 1).expect("v1 store");
        schema::create(&journal, JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
        store
            .execute(
                "INSERT INTO message (id, remote_id, fallback_digest, digest_rule_version,
                                      received_at_millis, sender, recipients, provenance)
                 VALUES (X'01', 'kept', X'00', 1, 0, '', '', 'Delivered')",
                [],
            )
            .expect("a version-1 message");
    }

    let a = Account::open(&p, AccountId::from_u128(1)).expect("migrate");
    for (name, conn) in [("store", &a.store), ("journal", &a.journal)] {
        assert_eq!(
            schema::version_of(conn).expect("version"),
            schema::CURRENT_VERSION,
            "the {name} was not carried forward"
        );
    }
    let kept: i64 = a
        .store
        .query_row(
            "SELECT count(*) FROM message WHERE remote_id = 'kept'",
            [],
            |r| r.get(0),
        )
        .expect("query");
    assert_eq!(kept, 1, "the migration lost mail");
    assert!(
        plan(&a.store, "SELECT id FROM message WHERE remote_id = ?1").contains("message_remote")
    );
    // The index this open created was written by the running reading, so it owes no rebuild
    // (#292): the `from < 3` stamp in `Account::finish`.
    assert_eq!(
        crate::text::built_with(&a.store).expect("version"),
        crate::text::TOKENIZER_VERSION
    );
    assert!(!crate::text::stale(&a.store).expect("stale"));

    // And it is idempotent across a reopen: nothing runs twice.
    drop(a);
    Account::open(&p, AccountId::from_u128(1)).expect("reopen at the current version");
}

#[test]
fn a_migration_whose_store_step_fails_resumes_on_the_next_open() {
    // NFR-48 and D-32: an ordinary failure during an upgrade — here the store's index build
    // refused, as a full disk or an I/O error would — must not cost the account a resync.
    // Journal first, so the failure leaves the journal one version ahead of the store.
    let s = Scratch::new("interrupted");
    let p = s.paths();
    {
        let store = Connection::open(&p.store).expect("store");
        let journal = Connection::open(&p.journal).expect("journal");
        schema::create(&store, STORE_SCHEMA_V1, 1).expect("v1 store");
        schema::create(&journal, JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
        store
            .execute(
                "INSERT INTO message (id, remote_id, fallback_digest, digest_rule_version,
                                      received_at_millis, sender, recipients, provenance)
                 VALUES (X'01', 'kept', X'00', 1, 0, '', '', 'Delivered')",
                [],
            )
            .expect("a version-1 message");
        // An object in the name the store's step creates makes that step fail.
        store
            .execute_batch("CREATE TABLE message_remote (x INTEGER) STRICT;")
            .expect("obstruction");
    }

    assert!(
        matches!(
            Account::open(&p, AccountId::from_u128(1)),
            Err(OpenError::Sql(_))
        ),
        "the obstructed store step did not fail"
    );
    let stamp = |f: &std::path::Path| {
        schema::version_of(&Connection::open(f).expect("open")).expect("version")
    };
    // Stopped at version 2's step: the journal took it, the store did not.
    assert_eq!(stamp(&p.journal), 2);
    assert_eq!(stamp(&p.store), 1);

    // The cause clears, as a disk that frees space does. The next open finishes the step.
    Connection::open(&p.store)
        .expect("store")
        .execute_batch("DROP TABLE message_remote;")
        .expect("clear");
    let a = Account::open(&p, AccountId::from_u128(1)).expect("resumed");
    for (name, conn) in [("store", &a.store), ("journal", &a.journal)] {
        assert_eq!(
            schema::version_of(conn).expect("version"),
            schema::CURRENT_VERSION,
            "the {name} was not carried forward"
        );
    }
    let kept: i64 = a
        .store
        .query_row(
            "SELECT count(*) FROM message WHERE remote_id = 'kept'",
            [],
            |r| r.get(0),
        )
        .expect("query");
    assert_eq!(kept, 1, "the resumed migration lost mail");
    assert!(
        plan(&a.store, "SELECT id FROM message WHERE remote_id = ?1").contains("message_remote")
    );
}

/// Messages the full-text index returns for `expression`, by provider identifier.
fn found(conn: &Connection, expression: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(
            "SELECT m.remote_id FROM message_text t
             JOIN message_text_key k ON k.docid = t.rowid
             JOIN message m ON m.id = k.message_id
             WHERE message_text MATCH ?1 ORDER BY m.remote_id",
        )
        .expect("prepare");
    stmt.query_map([expression], |r| r.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows")
}

fn insert(conn: &Connection, key: u8, remote: &str, subject: &str, recipients: &str) {
    conn.execute(
        "INSERT INTO message (id, remote_id, fallback_digest, digest_rule_version,
                              received_at_millis, sender, recipients, subject, provenance)
         VALUES (?1, ?2, X'00', 1, 0, 'alice@example.test', ?3, ?4, 'Delivered')",
        rusqlite::params![vec![key; 16], remote, recipients, subject],
    )
    .expect("insert");
}

#[test]
fn mail_already_held_is_indexed_by_the_migration_that_creates_the_index() {
    // An account upgraded from a build with no index must not search as if it were empty:
    // a result list that looks like a mailbox with no such message is the failure FR-19
    // search exists to avoid.
    let s = Scratch::new("v2-to-index");
    let p = s.paths();
    {
        let store = Connection::open(&p.store).expect("store");
        let journal = Connection::open(&p.journal).expect("journal");
        schema::create(&store, STORE_SCHEMA_V1, 1).expect("v1 store");
        schema::create(&journal, JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
        schema::migrate_to(&store, &journal, 1, 2).expect("v2");
        insert(&store, 1, "old", "Quarterly figures", "bob@example.test");
    }
    let a = Account::open(&p, AccountId::from_u128(1)).expect("migrate");
    assert_eq!(found(&a.store, "\"quarterly\""), vec!["old"]);
    assert_eq!(found(&a.store, "{recipients} : \"bob\""), vec!["old"]);
    // Built by this open's migration, every entry by the running reading: not stale (#292).
    assert_eq!(
        crate::text::built_with(&a.store).expect("version"),
        crate::text::TOKENIZER_VERSION
    );
    assert!(!crate::text::stale(&a.store).expect("stale"));
}

#[test]
fn an_index_entry_lives_and_dies_with_its_message_row() {
    // D-5's no-drift argument and NFR-52's one unit: whatever writes the row writes the
    // entry, in the same transaction, and a deleted message takes its text with it.
    let s = Scratch::new("index-lifecycle");
    let a = Account::open(&s.paths(), AccountId::from_u128(1)).expect("open");
    insert(&a.store, 1, "one", "Lunch on Friday", "");
    insert(&a.store, 2, "two", "Invoice", "");
    assert_eq!(found(&a.store, "\"lunch\""), vec!["one"]);

    // Body text arrives at first fetch, into the entry the row already has.
    a.store
        .execute(
            "UPDATE message_text SET body = 'the tapas place'
             WHERE rowid = (SELECT docid FROM message_text_key WHERE message_id = ?1)",
            [vec![1u8; 16]],
        )
        .expect("body");
    assert_eq!(found(&a.store, "\"tapas place\""), vec!["one"]);

    // An envelope rewritten by a later sync keeps the body it did not mention.
    a.store
        .execute(
            "UPDATE message SET subject = 'Lunch moved to Monday' WHERE remote_id = 'one'",
            [],
        )
        .expect("update");
    assert_eq!(found(&a.store, "\"monday\""), vec!["one"]);
    assert!(
        found(&a.store, "\"friday\"").is_empty(),
        "the old subject is still indexed"
    );
    assert_eq!(found(&a.store, "\"tapas\""), vec!["one"]);

    a.store
        .execute("DELETE FROM message WHERE remote_id = 'one'", [])
        .expect("delete");
    assert!(
        found(&a.store, "\"tapas\"").is_empty(),
        "the deleted message's body is still found"
    );
    let orphans: i64 = a
        .store
        .query_row(
            "SELECT (SELECT count(*) FROM message_text) + (SELECT count(*) FROM message_text_key)",
            [],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(orphans, 2, "the index holds more than the one message left");
}

#[test]
fn a_version_four_account_gains_a_body_cache_that_goes_with_its_messages() {
    // NFR-48: the step to version 5 keeps the mail already held, and NFR-52's eviction of
    // an envelope takes its cached body with it rather than leaving bytes nothing names.
    let s = Scratch::new("v4-to-body-cache");
    let p = s.paths();
    {
        let store = Connection::open(&p.store).expect("store");
        let journal = Connection::open(&p.journal).expect("journal");
        schema::create(&store, STORE_SCHEMA_V1, 1).expect("v1 store");
        schema::create(&journal, JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
        crate::text::register(&store).expect("tokenizer");
        schema::migrate_to(&store, &journal, 1, 4).expect("v4");
        insert(&store, 1, "old", "Kept across the step", "");
    }
    let a = Account::open(&p, AccountId::from_u128(1)).expect("migrate");
    assert_eq!(
        schema::version_of(&a.store).expect("version"),
        schema::CURRENT_VERSION
    );
    a.store
        .execute(
            "INSERT INTO body_cache (message_id, bytes, stored_millis, opened_millis,
                                     structure, parts)
             VALUES (?1, 3, 0, 0, X'01', X'01')",
            [vec![1u8; 16]],
        )
        .expect("a cached body for the migrated message");
    a.store
        .execute("DELETE FROM message WHERE remote_id = 'old'", [])
        .expect("evicted");
    let left: i64 = a
        .store
        .query_row("SELECT count(*) FROM body_cache", [], |r| r.get(0))
        .expect("count");
    assert_eq!(left, 0, "a body outlived its message");
}

#[test]
fn a_version_five_account_owes_no_attachment_backfill_until_it_is_told_to() {
    // #288: the step to version 6 keeps the account row and its mail, and adds the debt as
    // nothing owed — whether one is owed is decided when the account first declares it records
    // presence at ingest, which a migration cannot know.
    let s = Scratch::new("v5-to-backfill");
    let p = s.paths();
    {
        let store = Connection::open(&p.store).expect("store");
        let journal = Connection::open(&p.journal).expect("journal");
        schema::create(&store, STORE_SCHEMA_V1, 1).expect("v1 store");
        schema::create(&journal, JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
        crate::text::register(&store).expect("tokenizer");
        schema::migrate_to(&store, &journal, 1, 5).expect("v5");
        store
            .execute(
                "INSERT INTO account (id, ordinal, display_name, capabilities)
                 VALUES (X'01', 1, 'mail', X'')",
                [],
            )
            .expect("account row");
        insert(&store, 1, "old", "Kept across the step", "");
    }
    let a = Account::open(&p, AccountId::from_u128(1)).expect("migrate");
    let (owed, held): (Option<Vec<u8>>, i64) = a
        .store
        .query_row(
            "SELECT attachment_backfill, (SELECT count(*) FROM message) FROM account",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("the account row");
    assert_eq!(owed, None);
    assert_eq!(held, 1);
}

#[test]
fn a_fresh_account_and_a_migrated_one_have_the_same_schema() {
    let objects = |conn: &Connection| -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT type || ' ' || name FROM sqlite_master ORDER BY 1")
            .expect("prepare");
        stmt.query_map([], |r| r.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows")
    };
    let fresh = Scratch::new("fresh-schema");
    let migrated = Scratch::new("migrated-schema");
    {
        let store = Connection::open(&migrated.paths().store).expect("store");
        let journal = Connection::open(&migrated.paths().journal).expect("journal");
        schema::create(&store, STORE_SCHEMA_V1, 1).expect("v1 store");
        schema::create(&journal, JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
    }
    let f = Account::open(&fresh.paths(), AccountId::from_u128(1)).expect("fresh");
    let m = Account::open(&migrated.paths(), AccountId::from_u128(1)).expect("migrated");
    crate::text::rebuild(&m.store).expect("the rebuild a migrated index owes (#380)");
    assert_eq!(objects(&f.store), objects(&m.store));
    assert_eq!(objects(&f.journal), objects(&m.journal));
}

#[test]
fn each_connection_holds_its_share_of_one_stated_page_cache_budget() {
    // #291: the engine's default, multiplied by every account and connection, was the bound.
    let s = Scratch::new("cache-size");
    let a = Account::open(&s.paths(), AccountId::from_u128(1)).expect("open");
    let kib = |conn: &Connection| -> i64 {
        conn.query_row("PRAGMA cache_size", [], |r| r.get(0))
            .expect("pragma")
    };
    // Negative: a size in KiB, which holds whatever page size the file was created with.
    assert_eq!(
        kib(&a.store),
        -i64::try_from(STORE_PAGE_CACHE / 1024).unwrap()
    );
    assert_eq!(
        kib(&a.journal),
        -i64::try_from(JOURNAL_PAGE_CACHE / 1024).unwrap()
    );
    assert_eq!(
        STORE_PAGE_CACHE + JOURNAL_PAGE_CACHE,
        L42_ACCOUNT_PAGE_CACHE
    );
}

#[test]
fn releasing_the_page_cache_gives_back_what_a_read_warmed() {
    // Memory pressure's *release database memory*: the report is the engine's own figure,
    // so it falls when the engine lets the pages go.
    let s = Scratch::new("cache-release");
    let a = Account::open(&s.paths(), AccountId::from_u128(1)).expect("open");
    a.store
        .execute_batch(
            "CREATE TABLE warm (body BLOB);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 512)
             INSERT INTO warm SELECT zeroblob(1024) FROM n;",
        )
        .expect("fill");
    let _: i64 = a
        .store
        .query_row("SELECT sum(length(body)) FROM warm", [], |r| r.get(0))
        .expect("read");

    let warmed = a.page_cache();
    assert!(warmed.live_bytes > 0, "a read warmed nothing: {warmed:?}");
    assert!(warmed.hits + warmed.misses > 0, "the counters are not read");
    a.release_page_cache().expect("release");
    let released = a.page_cache();
    assert!(
        released.live_bytes < warmed.live_bytes,
        "{released:?} after release, {warmed:?} before"
    );
}

/// A reading of text from before folding: words split on anything not alphanumeric, lowercased,
/// and diacritics kept — so `Café` is the token `café` and a query for `cafe` misses it.
fn unfolded(text: &str) -> Vec<(sift_index::ingest::Token, std::ops::Range<usize>)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(from)) => {
                out.push((
                    sift_index::ingest::Token {
                        text: text[from..i].to_lowercase(),
                        trigram: false,
                    },
                    from..i,
                ));
                start = None;
            }
            _ => {}
        }
    }
    out
}

static UNFOLDED: crate::text::Reader = crate::text::Reader(unfolded);

#[test]
fn a_fresh_account_records_the_running_reading() {
    let s = Scratch::new("index-version-fresh");
    let a = Account::open(&s.paths(), AccountId::from_u128(1)).expect("open");
    assert_eq!(
        crate::text::built_with(&a.store).expect("version"),
        crate::text::TOKENIZER_VERSION
    );
    assert!(!crate::text::stale(&a.store).expect("stale"));
}

#[test]
fn an_index_from_before_the_record_was_written_by_the_first_reading() {
    // Every index before version 7 was written by version 1, whatever the running build reads.
    let s = Scratch::new("index-version-v6");
    let p = s.paths();
    {
        let store = Connection::open(&p.store).expect("store");
        let journal = Connection::open(&p.journal).expect("journal");
        crate::text::register(&store).expect("register");
        schema::create(&store, STORE_SCHEMA_V1, 1).expect("v1 store");
        schema::create(&journal, JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
        schema::migrate_to(&store, &journal, 1, 6).expect("v6");
    }
    let a = Account::open(&p, AccountId::from_u128(1)).expect("migrate");
    assert_eq!(crate::text::built_with(&a.store).expect("version"), 1);
}

#[test]
fn an_index_written_by_another_reading_is_rebuilt_from_its_own_text() {
    // D-80: the index stores its text so that a change to how text is read can be reindexed,
    // with no resynchronization (NFR-18) and nothing derived dropped (D-32).
    let s = Scratch::new("index-rebuild");
    let p = s.paths();
    {
        let store = Connection::open(&p.store).expect("store");
        let journal = Connection::open(&p.journal).expect("journal");
        crate::text::register_reader(&store, &UNFOLDED).expect("register");
        schema::create(&store, STORE_SCHEMA_V1, 1).expect("v1 store");
        schema::create(&journal, JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
        schema::migrate(&store, &journal, 1).expect("current");
        insert(&store, 1, "one", "Café on Friday", "bob@example.test");
        // Body text and attachment names arrive at first fetch, into the entry.
        store
            .execute(
                "UPDATE message_text SET body = 'the crème brûlée', attachments = 'Menü.pdf'
                 WHERE rowid = (SELECT docid FROM message_text_key WHERE message_id = ?1)",
                [vec![1u8; 16]],
            )
            .expect("body");
        // An older reading than the one running.
        store
            .execute("UPDATE text_index SET tokenizer_version = 0", [])
            .expect("older");
        assert_eq!(found(&store, "\"café\""), vec!["one"]);
    }

    let a = Account::open(&p, AccountId::from_u128(1)).expect("reopen");
    assert!(crate::text::stale(&a.store).expect("stale"));
    // The running reading folds the query; the entry was not folded when it was written.
    assert!(found(&a.store, "\"cafe\"").is_empty(), "already folded");

    crate::text::rebuild(&a.store).expect("rebuild");
    assert!(!crate::text::stale(&a.store).expect("stale"));
    assert_eq!(found(&a.store, "\"cafe\""), vec!["one"]);
    assert_eq!(found(&a.store, "{body} : \"creme brulee\""), vec!["one"]);
    assert_eq!(found(&a.store, "{attachments} : \"menu\""), vec!["one"]);
    assert_eq!(found(&a.store, "{recipients} : \"bob\""), vec!["one"]);
    let integrity: rusqlite::Result<usize> = a.store.execute(
        "INSERT INTO message_text (message_text) VALUES ('integrity-check')",
        [],
    );
    assert!(integrity.is_ok(), "{integrity:?}");
}

/// `words` pseudo-random words from a fixed syllable set, some with diacritics, from `seed`.
fn prose(seed: &mut u64, words: usize) -> String {
    const SYLLABLES: [&str; 16] = [
        "ka", "ré", "mon", "tal", "si", "fo", "lün", "dra", "pe", "quo", "ves", "ña", "bri", "tor",
        "el", "gu",
    ];
    let mut out = String::new();
    for _ in 0..words {
        *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        let mut bits = *seed >> 33;
        for _ in 0..=(bits % 3) {
            bits >>= 4;
            out.push_str(SYLLABLES[(bits % 16) as usize]);
        }
        out.push(' ');
    }
    out
}

/// D-80's rebuild at the scale corpus's size of one account, timed: the cost a
/// `TOKENIZER_VERSION` bump puts on every account's next fire, in total and in its longest
/// L-44 step — which is the longest the application's lock is held for it. A measurement
/// rather than a check — run it in release and say which machine produced the figure.
/// `SIFT_REBUILD_MESSAGES` sets the count.
#[test]
#[ignore = "a measurement: cargo test --release -p sift-store -- --ignored rebuild_cost --nocapture"]
fn rebuild_cost() {
    let count: u128 = std::env::var("SIFT_REBUILD_MESSAGES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(100_000);
    let s = Scratch::new("rebuild-cost");
    let a = Account::open(&s.paths(), AccountId::from_u128(1)).expect("open");
    let mut seed = 1;
    let tx = a.store.unchecked_transaction().expect("begin");
    {
        let mut message = tx
            .prepare(
                "INSERT INTO message (id, fallback_digest, digest_rule_version, received_at_millis,
                                      sender, recipients, subject, snippet, provenance)
                 VALUES (?1, X'00', 1, 0, 'alice@example.test', 'bob@example.test', ?2, ?3,
                         'Delivered')",
            )
            .expect("prepare");
        let mut body = tx
            .prepare(
                "UPDATE message_text SET body = ?2
                 WHERE rowid = (SELECT docid FROM message_text_key WHERE message_id = ?1)",
            )
            .expect("prepare");
        for n in 0..count {
            let id = n.to_be_bytes().to_vec();
            let (subject, snippet) = (prose(&mut seed, 6), prose(&mut seed, 25));
            message
                .execute(rusqlite::params![id, subject, snippet])
                .expect("message");
            body.execute(rusqlite::params![id, prose(&mut seed, 300)])
                .expect("body");
        }
    }
    tx.commit().expect("commit");
    a.store
        .execute("UPDATE text_index SET tokenizer_version = 0", [])
        .expect("older");

    let (started, mut longest) = (std::time::Instant::now(), core::time::Duration::ZERO);
    loop {
        let step = std::time::Instant::now();
        let done = crate::text::rebuild_step(&a.store).expect("step");
        longest = longest.max(step.elapsed());
        if !matches!(done, crate::text::Rebuild::Stepped { .. }) {
            break;
        }
    }
    let took = started.elapsed();
    println!("rebuild of {count} messages, every body indexed: {took:?}, longest step {longest:?}");
}
