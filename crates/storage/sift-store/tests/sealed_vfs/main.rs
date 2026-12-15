//! D-42's page encryption, exercised through the engine rather than through the cipher.
//!
//! The unit tests in `sift-crypto` prove that a page round-trips and that a wrong key is
//! refused. What they cannot prove is the part that loses mail: that SQLite, driving this VFS
//! at the offsets and sizes it actually uses — a 100-byte header read, a 32-byte write-ahead
//! log header, a checkpoint, a recovery — reads back exactly what it wrote.
//!
//! So every test here goes through `rusqlite`, and several of them look at the bytes on disk
//! afterwards. A test that only asked SQLite whether it was happy would pass against a VFS
//! that wrote everything in the clear.

use rusqlite::Connection;
use sift_crypto::derive::{Part, Role, file_key, file_key_id, part_key};
use sift_crypto::page::{Header, PageCipher};
use sift_store::vfs;
use std::path::{Path, PathBuf};

mod accounts;
mod old_engine;
mod rotation;
mod seal;
mod wal;

/// A temporary directory, removed when dropped — on success and on panic alike (#137).
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

fn scratch(label: &str) -> Scratch {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "sift-vfs-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&d).expect("scratch");
    Scratch(d)
}

fn owner(seed: u8) -> [u8; 32] {
    [seed; 32]
}

/// Open a sealed connection the way the account store will.
fn open_sealed(path: &Path, owner: &[u8; 32]) -> Connection {
    vfs::register().expect("the VFS registers");
    vfs::present_key(
        path,
        file_key(owner, Role::Store),
        file_key_id(owner, Role::Store),
    );
    let conn = Connection::open_with_flags_and_vfs(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_CREATE,
        vfs::VFS_NAME,
    )
    .expect("open through the sealed VFS");
    apply_pragmas(&conn);
    conn
}

/// The ones the layer cannot work without. Each fails silently, so each is asserted.
fn apply_pragmas(conn: &Connection) {
    conn.pragma_update(None, "page_size", 4096i64)
        .expect("page_size");
    conn.pragma_update(None, "temp_store", "MEMORY")
        .expect("temp_store");
    conn.pragma_update(None, "mmap_size", 0i64)
        .expect("mmap_size");
    let _: String = conn
        .pragma_update_and_check(None, "locking_mode", "EXCLUSIVE", |r| r.get(0))
        .expect("locking_mode");
    let _: String = conn
        .pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))
        .expect("journal_mode");
    vfs::assert_pragmas(conn).expect("the load-bearing pragmas hold");
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}
