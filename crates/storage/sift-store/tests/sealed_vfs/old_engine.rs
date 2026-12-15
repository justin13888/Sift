//! Files the previous bundled engine wrote still open under this one (#171).

use super::*;

// ---------------------------------------------------------------------------------------
// A file written by an older engine (#171).
// ---------------------------------------------------------------------------------------

/// Files the previous bundled engine wrote, committed so that every later upgrade of it is
/// tested against them. The seal sits beneath the engine (D-42), so an upgrade that changes how
/// the engine drives the VFS — an offset, a header read, a sync — passes every test above, which
/// all write and read under one version, and fails only on a user's existing store.
const OLD_ENGINE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/written-by-rusqlite-0.37"
);

const OLD_ENGINE_ACCOUNT: u128 = 0x0171_0171_0171_0171_0171_0171_0171_0171;
const OLD_ENGINE_ROWS: i64 = 40;

fn old_engine_row(id: i64) -> Vec<u8> {
    vec![u8::try_from(id % 251).unwrap_or(0); 1500]
}

/// Writes the fixtures. Ignored, because it is run once, under the engine being retired, and
/// never again: `SIFT_WRITE_VFS_FIXTURE=1 cargo test -p sift-store --test sealed_vfs --
/// --ignored writes_the_old_engine_fixture`.
#[test]
#[ignore = "writes the committed fixture; run only under the engine being retired"]
fn writes_the_old_engine_fixture() {
    use sift_foundation::identity::AccountId;
    use sift_store::account::{Account, AccountPaths};

    if std::env::var_os("SIFT_WRITE_VFS_FIXTURE").is_none() {
        return;
    }
    let dir = Path::new(OLD_ENGINE);
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).expect("fixture directory");

    {
        let conn = open_sealed(&dir.join("pages.db"), &owner(0x71));
        conn.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, v BLOB NOT NULL);")
            .expect("schema");
        for i in 0..OLD_ENGINE_ROWS {
            conn.execute(
                "INSERT INTO t (id, v) VALUES (?1, ?2)",
                rusqlite::params![i, old_engine_row(i)],
            )
            .expect("insert");
        }
    }
    vfs::withdraw_key(&dir.join("pages.db"));

    let id = AccountId::from_u128(OLD_ENGINE_ACCOUNT);
    let paths = AccountPaths::under(dir, id);
    let account = Account::open_sealed(&paths, id, &owner(0x72)).expect("open sealed");
    account
        .store
        .execute(
            "INSERT INTO folder (id, remote_id, special_use, display_name, retired, watched)
             VALUES (1, 'INBOX', 'inbox', 'Inbox', 0, 1)",
            [],
        )
        .expect("a folder");
    drop(account);
}

/// The issue's acceptance test: a sealed database and a sealed account, both written by the
/// engine before the upgrade, open under this one, read back intact, and take a write.
#[test]
fn files_the_previous_engine_wrote_still_open() {
    use sift_foundation::identity::AccountId;
    use sift_store::account::{Account, AccountPaths};

    // Copied first: opening a file writes its header, and the fixture must stay as written.
    let dir = scratch("old-engine");
    for entry in std::fs::read_dir(OLD_ENGINE).expect("the fixture is committed") {
        let entry = entry.expect("fixture entry");
        std::fs::copy(entry.path(), dir.join(entry.file_name())).expect("copy");
    }

    let path = dir.join("pages.db");
    let check = |conn: &Connection| {
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .expect("integrity_check runs");
        assert_eq!(integrity, "ok");
        let mut stmt = conn
            .prepare("SELECT id, v FROM t WHERE id < ?1 ORDER BY id")
            .expect("prepare");
        let rows: Vec<(i64, Vec<u8>)> = stmt
            .query_map([OLD_ENGINE_ROWS], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("every row reads");
        assert_eq!(rows.len(), usize::try_from(OLD_ENGINE_ROWS).unwrap_or(0));
        for (id, v) in rows {
            assert_eq!(v, old_engine_row(id), "row {id} changed");
        }
    };
    {
        let conn = open_sealed(&path, &owner(0x71));
        check(&conn);
        conn.execute(
            "INSERT INTO t (id, v) VALUES (?1, ?2)",
            rusqlite::params![OLD_ENGINE_ROWS, vec![0xEEu8; 1500]],
        )
        .expect("this engine writes into the old file");
    }
    vfs::withdraw_key(&path);
    let conn = open_sealed(&path, &owner(0x71));
    check(&conn);
    let n: i64 = conn
        .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
        .expect("count");
    assert_eq!(n, OLD_ENGINE_ROWS + 1);
    drop(conn);

    let id = AccountId::from_u128(OLD_ENGINE_ACCOUNT);
    let paths = AccountPaths::under(&dir, id);
    let account = Account::open_sealed(&paths, id, &owner(0x72)).expect("the old account opens");
    let name: String = account
        .store
        .query_row("SELECT display_name FROM folder WHERE id = 1", [], |r| {
            r.get(0)
        })
        .expect("read back");
    assert_eq!(name, "Inbox");
    drop(account);
}
