//! The seal itself: a database round-trips, nothing is on disk in the clear, and a wrong key
//! is refused.

use super::*;

#[test]
fn a_database_round_trips_through_the_seal() {
    let dir = scratch("roundtrip");
    let path = dir.join("account.store");
    let owner = owner(1);

    {
        let conn = open_sealed(&path, &owner);
        conn.execute_batch("CREATE TABLE message (id INTEGER PRIMARY KEY, subject TEXT NOT NULL);")
            .expect("schema");
        for i in 0..500 {
            conn.execute(
                "INSERT INTO message (id, subject) VALUES (?1, ?2)",
                rusqlite::params![i, format!("subject number {i}")],
            )
            .expect("insert");
        }
    }
    vfs::withdraw_key(&path);

    // A second process, in effect: nothing carried over but the file and the key.
    let conn = open_sealed(&path, &owner);
    let count: i64 = conn
        .query_row("SELECT count(*) FROM message", [], |r| r.get(0))
        .expect("count");
    assert_eq!(count, 500);
    let subject: String = conn
        .query_row("SELECT subject FROM message WHERE id = 499", [], |r| {
            r.get(0)
        })
        .expect("read");
    assert_eq!(subject, "subject number 499");
    drop(conn);
    vfs::withdraw_key(&path);
}

/// The test that would still pass if the VFS wrote everything in the clear, unless it looks at
/// the bytes. It looks at the bytes.
#[test]
fn nothing_a_sender_wrote_is_on_disk_in_the_clear() {
    let dir = scratch("plaintext");
    let path = dir.join("account.store");
    let owner = owner(2);
    let secret = "Quarterly-Report-Do-Not-Disclose";

    {
        let conn = open_sealed(&path, &owner);
        conn.execute_batch("CREATE TABLE message (id INTEGER PRIMARY KEY, subject TEXT);")
            .expect("schema");
        conn.execute("INSERT INTO message (id, subject) VALUES (1, ?1)", [secret])
            .expect("insert");
    }
    vfs::withdraw_key(&path);

    // Every file the engine produced, not only the database: a write-ahead log left in the
    // clear beside a sealed database is the whole content of the database in the clear.
    let mut inspected = 0;
    for entry in std::fs::read_dir(&dir).expect("readable") {
        let file = entry.expect("entry").path();
        let bytes = std::fs::read(&file).expect("read");
        inspected += 1;
        assert!(
            !contains(&bytes, secret.as_bytes()),
            "{} holds the subject in the clear",
            file.display()
        );
        assert!(
            !contains(&bytes, b"CREATE TABLE message"),
            "{} holds the schema in the clear",
            file.display()
        );
        assert!(
            !bytes.starts_with(b"SQLite format 3"),
            "{} is an ordinary SQLite database",
            file.display()
        );
    }
    assert!(inspected > 0, "the engine produced no files to inspect");
}

/// D-73: a file that fails to authenticate is discarded, never repaired. So the wrong key is a
/// refusal rather than a database that reads as empty.
#[test]
fn the_wrong_key_is_refused_rather_than_producing_an_empty_database() {
    let dir = scratch("wrongkey");
    let path = dir.join("account.store");
    {
        let conn = open_sealed(&path, &owner(3));
        conn.execute_batch("CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (1);")
            .expect("write");
    }
    vfs::withdraw_key(&path);

    let other = owner(4);
    vfs::present_key(
        &path,
        file_key(&other, Role::Store),
        file_key_id(&other, Role::Store),
    );
    let opened = Connection::open_with_flags_and_vfs(
        &path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        vfs::VFS_NAME,
    );
    let refused = match opened {
        Err(_) => true,
        Ok(conn) => conn
            .query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))
            .is_err(),
    };
    assert!(
        refused,
        "a database under the wrong key opened and answered, which is worse than failing"
    );
    vfs::withdraw_key(&path);
}

/// D-106, at the level that matters: the two files of one account are sealed under keys derived
/// for different roles, so neither file's counter space is the other's.
#[test]
fn the_store_and_the_journal_do_not_share_a_key() {
    let owner = owner(5);
    assert_ne!(
        file_key_id(&owner, Role::Store),
        file_key_id(&owner, Role::Journal),
        "one key over two files is the nonce reuse D-106 exists to prevent"
    );
}
