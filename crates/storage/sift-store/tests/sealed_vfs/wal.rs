//! The write-ahead log, checkpoints and nonces: no key and no counter is issued twice.

use super::*;

// ---------------------------------------------------------------------------------------
// #155: D-106 below the database — the database, its log and its journal, and each
// incarnation of any of them, are sealed under keys of their own.
// ---------------------------------------------------------------------------------------

/// Where the sealed meta block starts, and where block zero does.
const META_AT: usize = sift_crypto::page::HEADER_LEN;
const DATA_AT: usize = META_AT + 88;
const META_PAGE: u32 = u32::MAX;

/// Every sealed unit in a file's bytes: `(page number, counter, sealed bytes)`.
fn sealed_units(bytes: &[u8]) -> Vec<(u32, u64, Vec<u8>)> {
    let counter = |at: usize| {
        let mut c = [0u8; 8];
        c.copy_from_slice(&bytes[at..at + 8]);
        u64::from_be_bytes(c)
    };
    let mut out = Vec::new();
    if bytes.len() >= DATA_AT {
        out.push((
            META_PAGE,
            counter(META_AT),
            bytes[META_AT..DATA_AT].to_vec(),
        ));
    }
    let mut at = DATA_AT;
    let mut block = 0u32;
    while at + vfs::SEALED_BLOCK <= bytes.len() {
        out.push((
            block,
            counter(at),
            bytes[at..at + vfs::SEALED_BLOCK].to_vec(),
        ));
        at += vfs::SEALED_BLOCK;
        block += 1;
    }
    out
}

/// The nonce identity of every unit a file holds, under the one owner key a test uses: which
/// key sealed it is the file's part and its salt, and the nonce is the page and the counter.
fn nonces(bytes: &[u8], part: Part) -> Vec<(Part, [u8; 6], u32, u64)> {
    let salt = Header::decode(bytes).expect("a Sift header").salt;
    sealed_units(bytes)
        .into_iter()
        .filter(|(_, counter, _)| *counter != 0)
        .map(|(page, counter, _)| (part, salt, page, counter))
        .collect()
}

/// The cipher a file's own header says it is sealed under, rebuilt from outside the VFS.
fn cipher_of(owner: &[u8; 32], bytes: &[u8], part: Part) -> PageCipher {
    let header = Header::decode(bytes).expect("a Sift header");
    let key = part_key(&file_key(owner, Role::Store), part, &header.salt);
    PageCipher::new(&key, &header)
}

fn wal_of(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push("-wal");
    PathBuf::from(p)
}

/// The issue's first test. While the connection is open, the database and its write-ahead log
/// are both on disk, and each seals under its own key — so a unit of one does not open under
/// the other's, and neither is under the key the database was registered with.
#[test]
fn a_database_and_its_write_ahead_log_are_sealed_under_different_keys() {
    let dir = scratch("wal-key");
    let path = dir.join("account.store");
    let owner = owner(40);
    let conn = open_sealed(&path, &owner);
    conn.execute_batch("CREATE TABLE t (x TEXT);")
        .expect("schema");
    for i in 0..20 {
        conn.execute("INSERT INTO t VALUES (?1)", [format!("row {i}")])
            .expect("insert");
    }

    let db = std::fs::read(&path).expect("the database");
    let wal = std::fs::read(wal_of(&path)).expect("the log, while the connection is open");
    let (db_cipher, wal_cipher) = (
        cipher_of(&owner, &db, Part::Database),
        cipher_of(&owner, &wal, Part::WriteAheadLog),
    );
    let registered = PageCipher::new(
        &file_key(&owner, Role::Store),
        &Header::decode(&db).expect("header"),
    );

    let (db_units, wal_units) = (sealed_units(&db), sealed_units(&wal));
    assert!(
        db_units.len() > 1 && wal_units.len() > 1,
        "nothing to compare"
    );
    for (page, _, sealed) in &db_units {
        db_cipher
            .open(*page, sealed)
            .expect("a database unit opens as the database's");
        assert!(
            wal_cipher.open(*page, sealed).is_err(),
            "a database unit opened as the log's"
        );
        assert!(
            registered.open(*page, sealed).is_err(),
            "sealed under the registered key"
        );
    }
    for (page, _, sealed) in &wal_units {
        wal_cipher
            .open(*page, sealed)
            .expect("a log unit opens as the log's");
        assert!(
            db_cipher.open(*page, sealed).is_err(),
            "a log unit opened as the database's"
        );
    }

    // Both files carry the database's key identifier: it names the generation, which D-22
    // rotates across all of them, and the separation is in the key.
    assert_eq!(
        Header::decode(&db).expect("header").key_id,
        Header::decode(&wal).expect("header").key_id
    );
    drop(conn);
    vfs::withdraw_key(&path);
}

/// The issue's second test. A clean close deletes the write-ahead log, and the next open creates
/// it again at the same path under the same registered key. No nonce the first incarnation
/// issued — no `(key, page, counter)` — is issued again by a later one, or by the database.
#[test]
fn a_write_ahead_log_created_again_at_the_same_path_reissues_no_nonce() {
    let dir = scratch("wal-again");
    let path = dir.join("account.store");
    let owner = owner(41);
    let mut issued = std::collections::BTreeSet::new();
    let mut salts = std::collections::BTreeSet::new();

    for round in 0..4 {
        let conn = open_sealed(&path, &owner);
        conn.execute_batch("CREATE TABLE IF NOT EXISTS t (x TEXT);")
            .expect("schema");
        for i in 0..10 {
            conn.execute("INSERT INTO t VALUES (?1)", [format!("{round}-{i}")])
                .expect("insert");
        }
        let wal = std::fs::read(wal_of(&path)).expect("the log, while the connection is open");
        salts.insert(Header::decode(&wal).expect("header").salt);
        for nonce in nonces(&wal, Part::WriteAheadLog) {
            assert!(issued.insert(nonce), "round {round} reissued {nonce:?}");
        }
        drop(conn);
        vfs::withdraw_key(&path);
        assert!(
            !wal_of(&path).exists(),
            "the log survived the close, so this is not the recreation under test"
        );
    }
    assert_eq!(salts.len(), 4, "an incarnation of the log reused a salt");

    let db = std::fs::read(&path).expect("the database");
    for nonce in nonces(&db, Part::Database) {
        assert!(issued.insert(nonce), "the database reissued {nonce:?}");
    }
}

/// The same property for the database itself: D-73's discard-and-refill deletes a store and
/// creates it again at the same path under the same account key.
#[test]
fn a_database_created_again_at_the_same_path_is_a_new_key() {
    let dir = scratch("db-again");
    let path = dir.join("account.store");
    let owner = owner(42);
    let mut incarnations = Vec::new();

    for _ in 0..2 {
        {
            let conn = open_sealed(&path, &owner);
            conn.execute_batch("CREATE TABLE t (x TEXT); INSERT INTO t VALUES ('refilled');")
                .expect("write");
        }
        vfs::withdraw_key(&path);
        incarnations.push(std::fs::read(&path).expect("the database"));
        std::fs::remove_file(&path).expect("discard");
    }

    let (first, second) = (&incarnations[0], &incarnations[1]);
    assert_ne!(
        Header::decode(first).expect("header").salt,
        Header::decode(second).expect("header").salt
    );
    let second_cipher = cipher_of(&owner, second, Part::Database);
    for (page, _, sealed) in sealed_units(first) {
        assert!(
            second_cipher.open(page, &sealed).is_err(),
            "the discarded store's page {page} opened under the refilled store's key"
        );
    }
}

/// The write-ahead log's header is 32 bytes. A layer that reported lengths rounded up to its
/// block size would report 4096 for it, and recovery would read past what was written.
#[test]
fn a_short_file_reports_its_real_length() {
    let dir = scratch("shortlen");
    let path = dir.join("account.store");
    let owner = owner(6);
    {
        let conn = open_sealed(&path, &owner);
        conn.execute_batch("CREATE TABLE t (x TEXT);")
            .expect("schema");
        conn.execute("INSERT INTO t VALUES ('a')", [])
            .expect("insert");
    }
    vfs::withdraw_key(&path);

    // Reopening exercises recovery over whatever the log holds. A wrong length surfaces here,
    // as a corrupt database rather than as a wrong number.
    let conn = open_sealed(&path, &owner);
    let n: i64 = conn
        .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
        .expect("recovered");
    assert_eq!(n, 1);
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .expect("integrity_check runs");
    assert_eq!(integrity, "ok");
    drop(conn);
    vfs::withdraw_key(&path);
}

/// A checkpoint moves every page of the log into the database, which is the largest single
/// rearrangement the engine performs and the one most likely to expose an offset mistake.
#[test]
fn a_checkpoint_moves_the_log_into_the_database_intact() {
    let dir = scratch("checkpoint");
    let path = dir.join("account.store");
    let owner = owner(7);
    let conn = open_sealed(&path, &owner);
    conn.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, blob BLOB);")
        .expect("schema");
    // Rows larger than a page, so the engine spills onto overflow pages of its own.
    for i in 0..200i64 {
        conn.execute(
            "INSERT INTO t (id, blob) VALUES (?1, ?2)",
            rusqlite::params![i, vec![u8::try_from(i % 251).unwrap_or(0); 9000]],
        )
        .expect("insert");
    }
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .expect("checkpoint");

    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .expect("integrity_check runs");
    assert_eq!(integrity, "ok", "the checkpoint corrupted the database");

    for i in [0i64, 99, 199] {
        let blob: Vec<u8> = conn
            .query_row("SELECT blob FROM t WHERE id = ?1", [i], |r| r.get(0))
            .expect("read back");
        assert_eq!(blob.len(), 9000);
        let expected = u8::try_from(i % 251).unwrap_or(0);
        assert!(blob.iter().all(|b| *b == expected));
    }
    drop(conn);
    vfs::withdraw_key(&path);
}

/// The property the reservation exists for: a counter is never issued twice under one key.
///
/// A run that resumed from the last written header would reissue every counter used since it
/// was written — and reissuing a counter is nonce reuse, which costs confidentiality and
/// authenticity both.
#[test]
fn a_counter_is_never_issued_twice_across_reopening() {
    let dir = scratch("counters");
    let path = dir.join("account.store");
    let owner = owner(8);
    let mut marks = Vec::new();

    for round in 0..5 {
        let conn = open_sealed(&path, &owner);
        conn.execute_batch("CREATE TABLE IF NOT EXISTS t (id INTEGER PRIMARY KEY, v TEXT);")
            .expect("schema");
        conn.execute("INSERT INTO t (v) VALUES (?1)", [format!("round {round}")])
            .expect("insert");
        drop(conn);
        vfs::withdraw_key(&path);

        let bytes = std::fs::read(&path).expect("read");
        let header = sift_crypto::page::Header::decode(&bytes).expect("a Sift header");
        marks.push(header.counter_high_water);
    }

    assert!(
        marks.windows(2).all(|w| w[1] > w[0]),
        "the mark did not move forward every run: {marks:?}"
    );
    assert!(marks[0] > 0, "the first run reserved nothing");
}

/// The pragma assertions are the point, so they are asserted to actually fail.
#[test]
fn the_load_bearing_pragmas_are_checked_rather_than_assumed() {
    let dir = scratch("pragmas");
    let path = dir.join("account.store");
    vfs::register().expect("registers");
    let owner = owner(9);
    vfs::present_key(
        &path,
        file_key(&owner, Role::Store),
        file_key_id(&owner, Role::Store),
    );
    let conn = Connection::open_with_flags_and_vfs(
        &path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_CREATE,
        vfs::VFS_NAME,
    )
    .expect("open");

    // Nothing set: the default locking mode is normal, which is the one that leaves the
    // write-ahead index in a file this layer never sees.
    let complaint = vfs::assert_pragmas(&conn).expect_err("an unconfigured connection is refused");
    assert!(complaint.contains("locking_mode"), "{complaint}");

    drop(conn);
    vfs::withdraw_key(&path);
}
