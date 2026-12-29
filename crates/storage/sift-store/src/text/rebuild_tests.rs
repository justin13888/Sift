//! D-80's rebuild in L-44's steps (#339): bounded, carrying the writes made between steps, and
//! resumable.

use super::*;
use crate::schema;

/// More entries than two whole steps, so a rebuild takes two steps and a short last one.
const ENTRIES: u32 = 2 * REBUILD_STEP as u32 + 7;

/// An account's store at the current schema, holding [`ENTRIES`] messages, recorded as built by
/// a reading older than the running one.
fn stale_store(conn: &Connection) {
    let journal = Connection::open_in_memory().expect("journal");
    register(conn).expect("register");
    schema::create(conn, schema::STORE_SCHEMA_V1, 1).expect("v1 store");
    schema::create(&journal, schema::JOURNAL_SCHEMA_V1, 1).expect("v1 journal");
    schema::migrate(conn, &journal, 1).expect("current");
    let tx = conn.unchecked_transaction().expect("begin");
    for n in 1..=ENTRIES {
        insert(&tx, n, &format!("quokka number{n}"));
    }
    tx.commit().expect("commit");
    conn.execute("UPDATE text_index SET tokenizer_version = 0", [])
        .expect("older");
}

fn key(n: u32) -> Vec<u8> {
    let mut id = vec![0; 12];
    id.extend(n.to_be_bytes());
    id
}

fn insert(conn: &Connection, n: u32, subject: &str) {
    conn.execute(
        "INSERT INTO message (id, fallback_digest, digest_rule_version, received_at_millis,
                              sender, recipients, subject, provenance)
         VALUES (?1, X'00', 1, 0, 'alice@example.test', 'bob@example.test', ?2, 'Delivered')",
        rusqlite::params![key(n), subject],
    )
    .expect("insert");
}

/// How many entries of the live index match `expression`.
fn matches(conn: &Connection, expression: &str) -> i64 {
    conn.query_row(
        "SELECT count(*) FROM message_text WHERE message_text MATCH ?1",
        [expression],
        |r| r.get(0),
    )
    .expect("match")
}

fn reached(conn: &Connection) -> i64 {
    conn.query_row("SELECT reached FROM text_rebuild WHERE id = 0", [], |r| {
        r.get(0)
    })
    .expect("reached")
}

/// The index is whole: the engine's own check, and nothing of the rebuild left in the schema.
fn assert_whole(conn: &Connection) {
    conn.execute(
        "INSERT INTO message_text (message_text) VALUES ('integrity-check')",
        [],
    )
    .expect("integrity");
    let left: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_schema
             WHERE name LIKE 'message_text_next%' OR name LIKE 'message_text_old%'
                OR name = 'text_rebuild'",
            [],
            |r| r.get(0),
        )
        .expect("schema");
    assert_eq!(left, 0, "the rebuild left part of itself behind");
    assert!(!owed(conn).expect("owed"));
    assert!(!rebuilding(conn).expect("rebuilding"));
}

/// How many rows the index being discarded still has to give up, or nothing where none is.
fn left_over(conn: &Connection) -> Option<i64> {
    discard::left(conn).expect("left").then(|| {
        conn.query_row(
            "SELECT (SELECT count(*) FROM message_text_old_content)
                  + (SELECT count(*) FROM message_text_old_data)",
            [],
            |r| r.get(0),
        )
        .expect("rows")
    })
}

/// Take steps until the second index has been swapped in and the first is being discarded.
fn until_swapped(conn: &Connection) {
    while !discard::left(conn).expect("left") {
        assert!(matches!(
            rebuild_step(conn).expect("step"),
            Rebuild::Stepped { .. }
        ));
    }
    assert!(!stale(conn).expect("stale"));
    assert!(!filling(conn).expect("filling"));
}

#[test]
fn no_step_re_reads_or_discards_more_than_l44_entries() {
    let conn = Connection::open_in_memory().expect("open");
    stale_store(&conn);
    let (mut steps, mut left) = (Vec::new(), Vec::new());
    loop {
        let step = rebuild_step(&conn).expect("step");
        steps.push(step);
        let (Rebuild::Stepped { copied } | Rebuild::Finished { copied }) = step else {
            panic!("a stale index was current: {steps:?}");
        };
        assert!(copied <= REBUILD_STEP, "{steps:?}");
        if matches!(step, Rebuild::Finished { .. }) {
            break;
        }
        // Between steps one index still answers every query: the one being replaced, which says
        // it is behind, and from the swap the one that replaced it, which is not.
        assert_eq!(stale(&conn).expect("stale"), steps.len() < 3, "{steps:?}");
        assert!(owed(&conn).expect("owed"));
        assert!(rebuilding(&conn).expect("rebuilding"));
        assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES));
        // The step that swaps leaves the whole of the old one, and each after it takes a part.
        if let Some(rows) = left_over(&conn) {
            left.push(rows);
        }
    }
    let whole = Rebuild::Stepped {
        copied: REBUILD_STEP,
    };
    assert_eq!(steps[..3], [whole, whole, Rebuild::Stepped { copied: 7 }]);
    assert_eq!(steps.last(), Some(&Rebuild::Finished { copied: 0 }));
    let step = i64::try_from(REBUILD_STEP).expect("step");
    assert!(left[0] > i64::from(ENTRIES), "{left:?}");
    assert!(
        left.windows(2).all(|two| two[0] - two[1] == step),
        "{left:?}"
    );
    assert!(left[left.len() - 1] <= step, "{left:?}");
    assert_whole(&conn);
    assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES));
    assert_eq!(rebuild_step(&conn).expect("again"), Rebuild::Current);

    // The swapped-in index is the one the message triggers now keep.
    insert(&conn, ENTRIES + 1, "a wombat");
    assert_eq!(matches(&conn, "wombat"), 1);
    conn.execute("DELETE FROM message WHERE id = ?1", [key(1)])
        .expect("delete");
    assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES) - 1);
    assert_whole(&conn);
}

#[test]
fn the_writes_made_between_steps_are_in_the_index_swapped_in() {
    // Each write once to an entry the rebuild has passed, and once to one it has not.
    let conn = Connection::open_in_memory().expect("open");
    stale_store(&conn);
    assert!(matches!(
        rebuild_step(&conn).expect("step"),
        Rebuild::Stepped { .. }
    ));
    let passed = u32::try_from(reached(&conn)).expect("reached");
    let ahead = passed + 50;

    for n in [1, ahead] {
        conn.execute(
            "UPDATE message SET subject = 'kiwi fruit' WHERE id = ?1",
            [key(n)],
        )
        .expect("envelope");
    }
    for n in [2, ahead + 1] {
        assert_eq!(
            write_body(&conn, &key(n), "the tapas place", "menu.pdf").expect("body"),
            1
        );
    }
    for n in [3, ahead + 2] {
        conn.execute("DELETE FROM message WHERE id = ?1", [key(n)])
            .expect("delete");
    }
    insert(&conn, ENTRIES + 1, "quokka arriving mid-rebuild");

    rebuild(&conn).expect("rebuild");
    assert_whole(&conn);
    // Two renamed, two deleted, one arrived.
    assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES) - 4 + 1);
    assert_eq!(matches(&conn, "kiwi"), 2);
    assert_eq!(matches(&conn, "{body} : tapas"), 2);
    assert_eq!(matches(&conn, "{attachments} : menu"), 2);
    assert_eq!(matches(&conn, "number3"), 0);
    assert_eq!(matches(&conn, "arriving"), 1);
}

/// Received order as the store keeps it with documents, and as its two sources say it is.
fn orders(conn: &Connection) -> [Vec<(i64, Vec<u8>, i64)>; 2] {
    [
        "SELECT received_at_millis, message_id, docid FROM message_text_order
         ORDER BY received_at_millis DESC, message_id DESC",
        "SELECT m.received_at_millis, m.id, k.docid
         FROM message m JOIN message_text_key k ON k.message_id = m.id
         ORDER BY m.received_at_millis DESC, m.id DESC",
    ]
    .map(|sql| {
        conn.prepare(sql)
            .expect("prepare")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows")
    })
}

/// A store from before version 12, whose index reads text as this build does and is declared
/// another way: nothing is stale, and a rebuild is owed (#380).
fn earlier_store(conn: &Connection) {
    stale_store(conn);
    stamp(conn).expect("stamp");
    conn.execute("DELETE FROM message_text_order", [])
        .expect("before the order");
    assert!(!stale(conn).expect("stale"));
    assert!(!declared(conn).expect("declared"));
    assert!(owed(conn).expect("owed"));
}

#[test]
fn an_index_declared_another_way_is_rebuilt_and_its_order_entered() {
    let conn = Connection::open_in_memory().expect("open");
    earlier_store(&conn);
    assert!(matches!(
        rebuild_step(&conn).expect("step"),
        Rebuild::Stepped { .. }
    ));
    let passed = u32::try_from(reached(&conn)).expect("reached");
    // Moved, deleted and arrived between steps, on each side of where the rebuild has reached.
    for n in [1, passed + 50] {
        conn.execute(
            "UPDATE message SET received_at_millis = 90 WHERE id = ?1",
            [key(n)],
        )
        .expect("moved");
    }
    for n in [2, passed + 51] {
        conn.execute("DELETE FROM message WHERE id = ?1", [key(n)])
            .expect("delete");
    }
    insert(&conn, ENTRIES + 1, "quokka arriving mid-rebuild");

    rebuild(&conn).expect("rebuild");
    assert_whole(&conn);
    assert!(!owed(&conn).expect("owed"));
    assert_eq!(rebuild_step(&conn).expect("again"), Rebuild::Current);
    let [kept, meant] = orders(&conn);
    assert_eq!(kept.len(), ENTRIES as usize - 1);
    assert_eq!(kept, meant);

    // The triggers keep it from here.
    insert(&conn, ENTRIES + 2, "after");
    for sql in [
        "UPDATE message SET received_at_millis = 91 WHERE id = ?1",
        "UPDATE message SET subject = 'renamed' WHERE id = ?1",
    ] {
        conn.execute(sql, [key(5)]).expect("update");
    }
    conn.execute("DELETE FROM message WHERE id = ?1", [key(1)])
        .expect("delete");
    let [kept, meant] = orders(&conn);
    assert_eq!(kept.len(), ENTRIES as usize - 1);
    assert_eq!(kept, meant);
}

#[test]
fn a_rebuild_an_earlier_build_began_is_begun_again_under_this_declaration() {
    let conn = Connection::open_in_memory().expect("open");
    earlier_store(&conn);
    rebuild_step(&conn).expect("step");
    conn.execute_batch(
        "DROP TABLE message_text_next;
         CREATE VIRTUAL TABLE message_text_next USING fts5(
             subject, sender, recipients, snippet, body, attachments, tokenize = 'sift'
         );",
    )
    .expect("as the earlier build declared it");
    rebuild(&conn).expect("rebuild");
    assert_whole(&conn);
    assert!(declared(&conn).expect("declared"));
    assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES));
    let [kept, meant] = orders(&conn);
    assert_eq!(kept, meant);
}

#[test]
fn each_match_is_credited_for_every_column_it_is_in_and_no_other() {
    let conn = Connection::open_in_memory().expect("open");
    stale_store(&conn);
    rebuild(&conn).expect("rebuild");
    let docid = |n: u32| -> i64 {
        conn.query_row(
            "SELECT docid FROM message_text_key WHERE message_id = ?1",
            [key(n)],
            |r| r.get(0),
        )
        .expect("docid")
    };
    write_body(&conn, &key(1), "number1 and the zebra crossing", "").expect("body");
    write_body(&conn, &key(2), "crossing the zebra", "zebra.pdf").expect("body");
    // Subject, sender, recipients, snippet, body, attachments, each its own bit.
    let bits = [1, 2, 4, 8, 16, 32];
    let credits = |expression: &str, bits| credited(&conn, expression, bits).expect(expression);

    assert_eq!(
        credits("{subject body} : \"number1\"", bits)[0],
        (docid(1), 17)
    );
    assert_eq!(credits("{body} : \"number1\"", bits), [(docid(1), 16)]);
    // A prefix this short is answered from its own list, which says the columns as well.
    assert_eq!(credits("\"z\"*", bits), [(docid(1), 16), (docid(2), 48)]);
    // A phrase is credited where the whole of it is.
    assert_eq!(credits("\"zebra crossing\"", bits), [(docid(1), 16)]);
    // Two terms join their credits, and both must match.
    assert_eq!(
        credits("(\"zebra\") AND (\"number2\")", bits),
        [(docid(2), 49)]
    );
    // With one credit for every column, every match earns it wherever it is.
    assert_eq!(
        credits("\"zebra\"", [0; COLUMNS]),
        [(docid(1), 0), (docid(2), 0)]
    );
    assert!(credits("\"absent\"", bits).is_empty());
    assert_eq!(credits("\"quokka\"", bits).len(), ENTRIES as usize);
    assert!(credited(&conn, "\"unclosed", bits).is_err());
    // The function is nobody else's to call: without what `credited` lends it, it refuses.
    assert!(
        conn.query_row(
            "SELECT sift_credit(message_text, 1) FROM message_text WHERE message_text MATCH 'zebra'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .is_err()
    );
}

#[test]
fn a_body_already_written_is_not_written_again() {
    let conn = Connection::open_in_memory().expect("open");
    stale_store(&conn);
    rebuild_step(&conn).expect("step");
    assert_eq!(write_body(&conn, &key(1), "text", "").expect("first"), 1);
    assert_eq!(write_body(&conn, &key(1), "text", "").expect("again"), 0);
    assert_eq!(
        write_body(&conn, &key(ENTRIES + 9), "text", "").expect("none"),
        0
    );
}

/// A scratch store file, removed on drop.
struct Scratch(std::path::PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let file = std::env::temp_dir().join(format!("sift-test-{name}-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&file);
        Self(file)
    }

    /// The store as the next run of the application finds it.
    fn open(&self) -> Connection {
        let conn = Connection::open(&self.0).expect("open");
        register(&conn).expect("register");
        conn
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn a_discard_resumes_after_every_restart_and_searches_are_right_throughout() {
    let file = Scratch::new("text-discard");
    {
        let conn = file.open();
        stale_store(&conn);
        until_swapped(&conn);
    }
    // One message goes and another arrives while the old index still holds the first.
    let expected = i64::from(ENTRIES);
    {
        let conn = file.open();
        conn.execute("DELETE FROM message WHERE id = ?1", [key(ENTRIES)])
            .expect("delete");
        insert(&conn, ENTRIES + 1, "quokka arriving mid-discard");
        write_body(&conn, &key(ENTRIES + 1), "the tapas place", "").expect("body");
    }
    let mut before = i64::MAX;
    loop {
        let conn = file.open();
        assert_eq!(matches(&conn, "quokka"), expected);
        assert_eq!(matches(&conn, &format!("number{ENTRIES}")), 0);
        assert_eq!(matches(&conn, "{body} : tapas"), 1);
        assert!(!stale(&conn).expect("stale"));
        let Some(rows) = left_over(&conn) else { break };
        assert!(owed(&conn).expect("owed"));
        assert!(rebuilding(&conn).expect("rebuilding"));
        assert!(rows < before, "a step discarded nothing");
        before = rows;
        rebuild_step(&conn).expect("step");
    }
    let conn = file.open();
    assert_whole(&conn);
    assert_eq!(rebuild_step(&conn).expect("again"), Rebuild::Current);
}

#[test]
fn a_discard_step_the_store_refuses_changes_nothing_and_is_owed_again() {
    let file = Scratch::new("text-discard-refused");
    let conn = file.open();
    stale_store(&conn);
    until_swapped(&conn);
    let rows = left_over(&conn);
    assert!(rows.is_some());
    // As a store that cannot be written refuses it.
    conn.pragma_update(None, "query_only", true).expect("off");
    rebuild_step(&conn).expect_err("a store that refuses writes");
    conn.pragma_update(None, "query_only", false).expect("on");
    assert_eq!(left_over(&conn), rows);
    assert!(owed(&conn).expect("owed"));
    assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES));
    rebuild(&conn).expect("rebuild");
    assert_whole(&conn);
}

#[test]
fn a_swap_the_store_refuses_leaves_the_live_index_answering() {
    // Refused at its last write, with both indexes already renamed.
    let conn = Connection::open_in_memory().expect("open");
    stale_store(&conn);
    for _ in 0..2 {
        rebuild_step(&conn).expect("step");
    }
    conn.execute_batch(
        "CREATE TRIGGER refuse BEFORE UPDATE ON text_index
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .expect("refuse");
    rebuild_step(&conn).expect_err("the swap");
    assert!(stale(&conn).expect("stale"));
    assert!(filling(&conn).expect("filling"));
    assert_eq!(left_over(&conn), None);
    // The live index still answers and is still kept, and so is the second one.
    insert(&conn, ENTRIES + 1, "quokka after the refusal");
    assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES) + 1);
    conn.execute_batch("DROP TRIGGER refuse;").expect("allow");
    rebuild(&conn).expect("rebuild");
    assert_whole(&conn);
    assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES) + 1);
}

#[test]
fn a_rebuild_owed_while_an_index_is_discarded_waits_for_it() {
    // A build that reads text another way takes over part-way through a discard. The old index
    // goes before a second one is begun, so the store never holds three.
    let conn = Connection::open_in_memory().expect("open");
    stale_store(&conn);
    until_swapped(&conn);
    conn.execute("UPDATE text_index SET tokenizer_version = 0", [])
        .expect("older");
    while left_over(&conn).is_some() {
        assert!(!filling(&conn).expect("filling"));
        assert_eq!(
            rebuild_step(&conn).expect("step"),
            Rebuild::Stepped { copied: 0 }
        );
    }
    assert!(stale(&conn).expect("stale"));
    rebuild(&conn).expect("rebuild");
    assert_whole(&conn);
    assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES));
}

#[test]
fn an_index_with_gaps_in_its_numbers_is_discarded_in_whole_steps() {
    // Most of a mailbox evicted leaves entries far apart, and a step is still a step.
    let conn = Connection::open_in_memory().expect("open");
    stale_store(&conn);
    conn.execute("UPDATE message_text_key SET docid = docid * 1000003", [])
        .expect("apart");
    conn.execute_batch(
        "INSERT INTO message_text (rowid, subject)
             SELECT docid, 'quokka apart' FROM message_text_key;
         DELETE FROM message_text WHERE rowid < 1000003;",
    )
    .expect("entries");
    until_swapped(&conn);
    let step = i64::try_from(REBUILD_STEP).expect("step");
    let mut rows = left_over(&conn);
    while let Some(before) = rows {
        rebuild_step(&conn).expect("step");
        rows = left_over(&conn);
        assert_eq!(rows.unwrap_or(0), (before - step).max(0));
    }
    assert_whole(&conn);
    assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES));
}

#[test]
fn a_rebuild_the_build_before_this_one_left_half_way_is_finished_and_not_begun_again() {
    // Exactly what #380's build writes, so that a change to what this one writes cannot leave
    // a store of its behind.
    let conn = Connection::open_in_memory().expect("open");
    earlier_store(&conn);
    conn.execute_batch(
        "CREATE VIRTUAL TABLE message_text_next USING fts5(
             subject, sender, recipients, snippet, body, attachments,
             tokenize = 'sift', prefix = '1 2', columnsize = 0
         );
         CREATE TABLE text_rebuild (
             id                  INTEGER PRIMARY KEY CHECK (id = 0),
             tokenizer_version   INTEGER NOT NULL,
             reached             INTEGER NOT NULL
         ) STRICT;
         CREATE TRIGGER message_text_next_insert AFTER INSERT ON message_text_key
             WHEN new.docid <= (SELECT reached FROM text_rebuild WHERE id = 0)
         BEGIN
             INSERT INTO message_text_next (rowid, subject, sender, recipients, snippet)
                 SELECT new.docid, subject, sender, recipients, snippet
                 FROM message WHERE id = new.message_id;
         END;
         CREATE TRIGGER message_text_next_envelope
             AFTER UPDATE OF subject, sender, recipients, snippet ON message
             WHEN old.subject IS NOT new.subject OR old.sender IS NOT new.sender
               OR old.recipients IS NOT new.recipients OR old.snippet IS NOT new.snippet
         BEGIN
             UPDATE message_text_next
                 SET subject = new.subject, sender = new.sender,
                     recipients = new.recipients, snippet = new.snippet
                 WHERE rowid = (SELECT docid FROM message_text_key WHERE message_id = new.id);
         END;
         CREATE TRIGGER message_text_next_delete AFTER DELETE ON message_text_key BEGIN
             DELETE FROM message_text_next WHERE rowid = old.docid;
         END;
         INSERT INTO message_text_next
                (rowid, subject, sender, recipients, snippet, body, attachments)
             SELECT rowid, subject, sender, recipients, snippet, body, attachments
             FROM message_text WHERE rowid <= 200;
         INSERT INTO message_text_order (received_at_millis, message_id, docid)
             SELECT m.received_at_millis, k.message_id, k.docid
             FROM message_text_key k JOIN message m ON m.id = k.message_id WHERE k.docid <= 200;",
    )
    .expect("half way");
    conn.execute(
        "INSERT INTO text_rebuild VALUES (0, ?1, 200)",
        [TOKENIZER_VERSION],
    )
    .expect("reached");
    // Taken up where it was: the next step copies the next entries.
    rebuild_step(&conn).expect("step");
    assert_eq!(
        reached(&conn),
        200 + i64::try_from(REBUILD_STEP).expect("step")
    );
    rebuild(&conn).expect("rebuild");
    assert_whole(&conn);
    assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES));
    let [kept, meant] = orders(&conn);
    assert_eq!(kept.len(), ENTRIES as usize);
    assert_eq!(kept, meant);
}

#[test]
fn a_rebuild_resumes_where_it_stopped_and_restarts_for_another_reading() {
    let file = Scratch::new("text-rebuild");
    {
        let conn = Connection::open(&file.0).expect("open");
        stale_store(&conn);
        rebuild_step(&conn).expect("first step");
    }
    // A restart: a new connection carries on from the rowid the last one reached.
    let conn = Connection::open(&file.0).expect("reopen");
    register(&conn).expect("register");
    let first = reached(&conn);
    assert!(rebuilding(&conn).expect("rebuilding"));
    rebuild_step(&conn).expect("second step");
    assert!(reached(&conn) > first);

    // A rebuild begun by a build that read text another way is begun again, not finished, once
    // what it had filled is discarded, a step at a time like any other.
    conn.execute("UPDATE text_rebuild SET tokenizer_version = 0", [])
        .expect("older rebuild");
    let step = i64::try_from(REBUILD_STEP).expect("step");
    let mut left = Vec::new();
    while filling(&conn).expect("filling") || left_over(&conn).is_some() {
        assert_eq!(
            rebuild_step(&conn).expect("discard"),
            Rebuild::Stepped { copied: 0 }
        );
        assert!(stale(&conn).expect("stale"));
        assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES));
        left.extend(left_over(&conn));
    }
    assert!(left[0] > 2 * step, "{left:?}");
    assert!(
        left.windows(2).all(|two| two[0] - two[1] == step),
        "{left:?}"
    );
    assert_eq!(
        rebuild_step(&conn).expect("restart"),
        Rebuild::Stepped {
            copied: REBUILD_STEP
        }
    );
    assert_eq!(reached(&conn), first);
    let carried: i64 = conn
        .query_row("SELECT count(*) FROM message_text_next", [], |r| r.get(0))
        .expect("count");
    assert_eq!(carried, step);

    rebuild(&conn).expect("rest");
    assert_whole(&conn);
    assert_eq!(matches(&conn, "quokka"), i64::from(ENTRIES));
}
