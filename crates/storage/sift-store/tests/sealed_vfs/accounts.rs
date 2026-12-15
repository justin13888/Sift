//! The file's layout on disk, and an account's two files sealed under its own key.

use super::*;

/// The on-disk shape, stated rather than implied: a Sift store begins with the crypto header,
/// and its length is the header plus the meta block plus a whole number of sealed blocks.
#[test]
fn the_file_on_disk_has_the_layout_this_module_documents() {
    let dir = scratch("layout");
    let path = dir.join("account.store");
    let owner = owner(10);
    {
        let conn = open_sealed(&path, &owner);
        conn.execute_batch("CREATE TABLE t (x TEXT); INSERT INTO t VALUES ('hello');")
            .expect("write");
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").ok();
    }
    vfs::withdraw_key(&path);

    let bytes = std::fs::read(&path).expect("read");
    assert_eq!(
        &bytes[..8],
        &sift_crypto::page::MAGIC,
        "the file does not begin with the crypto header, so it was never sealed"
    );
    let data_start = sift_crypto::page::HEADER_LEN as u64 + 88;
    let payload = bytes.len() as u64 - data_start;
    assert_eq!(
        payload % vfs::SEALED_BLOCK as u64,
        0,
        "the file is not a whole number of sealed blocks: {} bytes after {data_start}",
        payload
    );
}

/// The account, opened the way the application opens it: two files, two derived keys, sealed.
#[test]
fn an_account_opens_sealed_and_both_of_its_files_are() {
    use sift_foundation::identity::AccountId;
    use sift_store::account::{Account, AccountPaths};

    let dir = scratch("account");
    let id = AccountId::from_u128(0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10);
    let paths = AccountPaths::under(&dir, id);
    let owner = owner(11);

    {
        let account = Account::open_sealed(&paths, id, &owner).expect("open sealed");
        account
            .store
            .execute(
                "INSERT INTO folder (id, remote_id, special_use, display_name, retired, watched)
                 VALUES (1, 'INBOX', 'inbox', 'Inbox', 0, 1)",
                [],
            )
            .expect("a row with a display name in it");
    }

    for file in [&paths.store, &paths.journal] {
        let bytes = std::fs::read(file).expect("read");
        assert_eq!(
            &bytes[..8],
            &sift_crypto::page::MAGIC,
            "{} is not sealed",
            file.display()
        );
    }
    // And what was written is readable again under the same derived keys.
    let account = Account::open_sealed(&paths, id, &owner).expect("reopen sealed");
    let name: String = account
        .store
        .query_row("SELECT display_name FROM folder WHERE id = 1", [], |r| {
            r.get(0)
        })
        .expect("read back");
    assert_eq!(name, "Inbox");
    drop(account);
}

/// A different account's key does not open this one. FR-4's erasure rests on exactly this:
/// destroying the credential makes the files unreadable rather than merely unreferenced.
#[test]
fn an_accounts_files_do_not_open_under_another_accounts_key() {
    use sift_foundation::identity::AccountId;
    use sift_store::account::{Account, AccountPaths};

    let dir = scratch("erasure");
    let id = AccountId::from_u128(7);
    let paths = AccountPaths::under(&dir, id);
    {
        let _ = Account::open_sealed(&paths, id, &owner(12)).expect("open sealed");
    }
    let refused = Account::open_sealed(&paths, id, &owner(13)).is_err();
    assert!(
        refused,
        "another account's key opened these files, so erasure by credential destruction proves nothing"
    );
}
