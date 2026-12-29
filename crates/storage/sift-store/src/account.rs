//! Opening an account: two files, one version, and the ordering between them.

use crate::schema::{self, JOURNAL_SCHEMA_V1, Migration, STORE_SCHEMA_V1, SchemaError, admit_pair};
use rusqlite::Connection;
use sift_crypto::derive;
use sift_foundation::identity::AccountId;
use sift_foundation::limits::L42_ACCOUNT_PAGE_CACHE;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum OpenError {
    Schema(SchemaError),
    Sql(rusqlite::Error),
    /// The sealing layer refused. Distinct from a SQL error because the answer is different:
    /// a file that does not authenticate is discarded and resynced, never repaired.
    Sealing(String),
    /// Pages of a file are sealed under a key this open was not given.
    ///
    /// **Recognised, not corrupt** — D-76's key identifier exists for this. The files name
    /// the key they need and it is not held: destroyed with the account, or retired before the
    /// last page under it was re-sealed. Distinct from [`Sealing`](Self::Sealing) because it
    /// is a statement about a key, not about the integrity of the bytes.
    KeyNotHeld {
        key_id: sift_crypto::page::KeyId,
        /// How many sealed units carry it.
        pages: u64,
    },
}

impl From<rusqlite::Error> for OpenError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}
impl From<SchemaError> for OpenError {
    fn from(e: SchemaError) -> Self {
        Self::Schema(e)
    }
}

impl core::fmt::Display for OpenError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Schema(e) => write!(f, "{e}"),
            Self::Sql(e) => write!(f, "{e}"),
            Self::Sealing(e) => write!(f, "{e}"),
            Self::KeyNotHeld { pages, .. } => write!(
                f,
                "{pages} sealed pages are under a key this installation no longer holds"
            ),
        }
    }
}
impl std::error::Error for OpenError {}

/// Where an account's two files live.
#[derive(Debug, Clone)]
pub struct AccountPaths {
    pub store: PathBuf,
    pub journal: PathBuf,
}

impl AccountPaths {
    /// Under the application's own container.
    ///
    /// The layout MUST NOT live anywhere the operating system may purge on its own: a purge
    /// would remove blobs while leaving the encrypted shared blob index referencing them,
    /// and the refcount rebuild covers abnormal termination rather than the OS deleting
    /// files underneath a running application.
    #[must_use]
    pub fn under(root: &Path, account: AccountId) -> Self {
        let name = format!("{account}");
        Self {
            store: root.join(format!("{name}.store")),
            journal: root.join(format!("{name}.journal")),
        }
    }
}

/// The page cache the store connection may hold — three quarters of L-42.
///
/// The store holds every envelope and the full-text index (D-5), so a keystroke's pages are
/// its pages; the journal holds only the queue, and a quarter is more than it touches.
pub const STORE_PAGE_CACHE: u64 = L42_ACCOUNT_PAGE_CACHE / 4 * 3;
/// The page cache the journal connection may hold — the rest of L-42.
pub const JOURNAL_PAGE_CACHE: u64 = L42_ACCOUNT_PAGE_CACHE - STORE_PAGE_CACHE;

/// What one account's page cache holds now, across both connections.
///
/// Read from the engine rather than counted here: the engine fills and evicts the cache on its
/// own, and a count kept beside it would be a second opinion that drifts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PageCache {
    /// Heap the two connections' page caches hold, in bytes.
    pub live_bytes: u64,
    /// Page reads the cache answered.
    pub hits: u64,
    /// Page reads that went to the file.
    pub misses: u64,
}

/// One connection's page-cache statistic, by its `SQLITE_DBSTATUS_*` operation.
fn db_status(conn: &Connection, op: core::ffi::c_int) -> u64 {
    let (mut current, mut highwater) = (0, 0);
    // SAFETY: the handle is this live connection's own, `op` is a status operation the engine
    // defines, and the two out-pointers are locals that outlive the call. A reset flag of zero
    // leaves the counters as they are.
    let rc = unsafe {
        rusqlite::ffi::sqlite3_db_status(conn.handle(), op, &raw mut current, &raw mut highwater, 0)
    };
    if rc == rusqlite::ffi::SQLITE_OK {
        u64::try_from(current).unwrap_or(0)
    } else {
        0
    }
}

/// An open account.
///
/// Holds both halves, because neither is usable without the other: the base state is in the
/// store and the overlay that must be read *through* is derived from the journal.
#[derive(Debug)]
pub struct Account {
    pub store: Connection,
    pub journal: Connection,
    pub id: AccountId,
}

impl Account {
    /// Open or create an account.
    ///
    /// Refuses rather than guesses on every version disagreement — including the one D-74
    /// adds, where the two halves disagree with each other.
    pub fn open(paths: &AccountPaths, id: AccountId) -> Result<Self, OpenError> {
        let store = Connection::open(&paths.store)?;
        let journal = Connection::open(&paths.journal)?;
        Self::configure(&store, STORE_PAGE_CACHE)?;
        Self::configure(&journal, JOURNAL_PAGE_CACHE)?;

        Self::finish(store, journal, id)
    }

    fn finish(store: Connection, journal: Connection, id: AccountId) -> Result<Self, OpenError> {
        // Before anything reads or writes a message: the full-text table is kept by triggers on
        // the message row, and it cannot be touched on a connection that does not know its
        // tokenizer — including by the migration that creates it.
        crate::text::register(&store)?;
        let store_version = schema::version_of(&store)?;
        let journal_version = schema::version_of(&journal)?;

        // A fresh account is both halves at zero. One at zero and the other not is a
        // half-created account, and it is a disagreement like any other.
        //
        // Created at version 1 and carried forward by the same chain an existing account
        // takes, so a fresh account and a migrated one cannot differ.
        if store_version == 0 && journal_version == 0 {
            schema::create(&store, STORE_SCHEMA_V1, 1)?;
            schema::create(&journal, JOURNAL_SCHEMA_V1, 1)?;
            schema::migrate(&store, &journal, 1)?;
            crate::text::stamp(&store)?;
            // The chain declares the index as its first build did. An empty one is declared
            // again in one step.
            crate::text::rebuild_step(&store)?;
            return Ok(Self { store, journal, id });
        }

        match admit_pair(store_version, journal_version)? {
            Migration::None => {}
            // Forward-only, ordered, and both halves together.
            Migration::Forward { from } => {
                schema::migrate(&store, &journal, from)?;
                // An index this open created was written by the running reading, every entry
                // of it, so it owes no rebuild. One that already existed keeps the version
                // its own step recorded.
                if from < 3 {
                    crate::text::stamp(&store)?;
                }
            }
        }
        Ok(Self { store, journal, id })
    }

    /// Open or create an account **sealed** under a key derived from its own.
    ///
    /// D-74 gives an account two files and D-106 gives each of them its own derived key, so the
    /// two never share a counter space — one key over two files is nonce reuse, which costs
    /// confidentiality and authenticity both.
    ///
    /// The keys are lent to the VFS for the duration of the open and withdrawn immediately
    /// after: the files stay sealed, and nothing new can be opened against them. `PageKey`
    /// zeroes itself when the registry drops it.
    ///
    /// # Errors
    /// As [`open`](Self::open), plus a refusal where the VFS cannot be registered or where a
    /// file does not authenticate under the key presented — which D-73 makes a refusal rather
    /// than a repair.
    pub fn open_sealed(
        paths: &AccountPaths,
        id: AccountId,
        owner_key: &[u8; 32],
    ) -> Result<Self, OpenError> {
        Self::open_sealed_rotating(paths, id, owner_key, None)
    }

    /// Open an account part-way through D-22's lazy key rotation: `owner_key` is the current
    /// account key and `retiring` the one being retired, if any.
    ///
    /// Files still under the retiring key begin their rotation at their first write, and from
    /// then on every page is re-sealed under the current key as the engine writes it. Pages not
    /// yet rewritten stay readable under the retiring key. [`retiring_pages`](Self::retiring_pages)
    /// is how the caller learns when none is left and the retiring key may be destroyed.
    ///
    /// Before anything is opened, each file's header is checked for a key it names that this
    /// open was not given. Where one names a key that still carries pages, the open is refused
    /// with [`OpenError::KeyNotHeld`] — recognised, rather than surfacing later as a page that
    /// fails to read.
    ///
    /// # Errors
    /// As [`open_sealed`](Self::open_sealed), and [`OpenError::KeyNotHeld`] as above.
    pub fn open_sealed_rotating(
        paths: &AccountPaths,
        id: AccountId,
        owner_key: &[u8; 32],
        retiring: Option<&[u8; 32]>,
    ) -> Result<Self, OpenError> {
        crate::vfs::register().map_err(OpenError::Sealing)?;
        for (path, role) in Self::sealed_files(paths) {
            let held = [
                Some(derive::file_key_id(owner_key, role)),
                retiring.map(|k| derive::file_key_id(k, role)),
            ];
            Self::refuse_unheld(path, &held)?;
        }
        for (path, role) in Self::sealed_files(paths) {
            let key = derive::file_key(owner_key, role);
            let key_id = derive::file_key_id(owner_key, role);
            match retiring {
                Some(old) => crate::vfs::present_rotating_key(
                    path,
                    key,
                    key_id,
                    derive::file_key(old, role),
                    derive::file_key_id(old, role),
                ),
                None => crate::vfs::present_key(path, key, key_id),
            }
        }
        let opened = Self::open_through(paths, id, Some(crate::vfs::VFS_NAME));
        crate::vfs::withdraw_key(&paths.store);
        crate::vfs::withdraw_key(&paths.journal);
        opened
    }

    /// How many sealed pages of an account's files are still under `retiring`, the account key
    /// being retired.
    ///
    /// D-22: the old key is destroyed only when this is zero. It reads every page's counter and
    /// decrypts nothing. The account MUST be closed, so the count is of what is durable rather
    /// than of what the engine is part-way through writing.
    ///
    /// # Errors
    /// A file could not be read.
    pub fn retiring_pages(paths: &AccountPaths, retiring: &[u8; 32]) -> std::io::Result<u64> {
        let mut total = 0;
        for (path, role) in Self::sealed_files(paths) {
            let id = derive::file_key_id(retiring, role);
            total += crate::vfs::generations(path)?
                .get(&id)
                .copied()
                .unwrap_or(0);
        }
        Ok(total)
    }

    /// Strike the retired account key from both files' headers, once no page carries it — the
    /// step before the key itself is destroyed. The account MUST be closed.
    ///
    /// # Errors
    /// A page still carries it, or a file could not be read or written.
    pub fn forget_retired(paths: &AccountPaths, retired: &[u8; 32]) -> std::io::Result<()> {
        for (path, role) in Self::sealed_files(paths) {
            crate::vfs::forget_retired(path, derive::file_key_id(retired, role))?;
        }
        Ok(())
    }

    const fn sealed_files(paths: &AccountPaths) -> [(&PathBuf, derive::Role); 2] {
        [
            (&paths.store, derive::Role::Store),
            (&paths.journal, derive::Role::Journal),
        ]
    }

    /// Refuse a file whose header names a key not in `held` while pages still carry it.
    ///
    /// The header read is one per file and needs no key; the page count behind it is paid only
    /// when a header names something unheld.
    fn refuse_unheld(
        path: &Path,
        held: &[Option<sift_crypto::page::KeyId>],
    ) -> Result<(), OpenError> {
        let io = |e: std::io::Error| OpenError::Sealing(format!("{}: {e}", path.display()));
        let named = crate::vfs::headers(path)
            .map_err(io)?
            .into_iter()
            .flat_map(|h| std::iter::once(h.key_id).chain(h.retiring.map(|r| r.key_id)));
        let unheld: Vec<_> = named.filter(|id| !held.contains(&Some(*id))).collect();
        if unheld.is_empty() {
            return Ok(());
        }
        let counts = crate::vfs::generations(path).map_err(io)?;
        for key_id in unheld {
            let pages = counts.get(&key_id).copied().unwrap_or(0);
            if pages > 0 {
                return Err(OpenError::KeyNotHeld { key_id, pages });
            }
        }
        Ok(())
    }

    fn open_through(
        paths: &AccountPaths,
        id: AccountId,
        vfs_name: Option<&str>,
    ) -> Result<Self, OpenError> {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
            | rusqlite::OpenFlags::SQLITE_OPEN_URI
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let (store, journal) = match vfs_name {
            Some(name) => (
                Connection::open_with_flags_and_vfs(&paths.store, flags, name)?,
                Connection::open_with_flags_and_vfs(&paths.journal, flags, name)?,
            ),
            None => (
                Connection::open(&paths.store)?,
                Connection::open(&paths.journal)?,
            ),
        };
        // **Before anything writes.** `page_size` cannot be changed once a database has pages,
        // and a database created at the engine's default would have every write straddle two
        // sealed blocks for the rest of its life.
        if vfs_name.is_some() {
            for conn in [&store, &journal] {
                conn.pragma_update(
                    None,
                    "page_size",
                    i64::from(crate::vfs::LOGICAL_BLOCK as u32),
                )?;
                conn.pragma_update(None, "temp_store", "MEMORY")?;
                conn.pragma_update(None, "mmap_size", 0i64)?;
                let _: String =
                    conn.pragma_update_and_check(None, "locking_mode", "EXCLUSIVE", |r| r.get(0))?;
            }
        }
        Self::configure(&store, STORE_PAGE_CACHE)?;
        Self::configure(&journal, JOURNAL_PAGE_CACHE)?;
        if vfs_name.is_some() {
            for conn in [&store, &journal] {
                crate::vfs::assert_pragmas(conn).map_err(OpenError::Sealing)?;
            }
        }
        Self::finish(store, journal, id)
    }

    /// The pragmas NFR-16 depends on, and the page cache L-42 bounds.
    fn configure(conn: &Connection, cache: u64) -> Result<(), rusqlite::Error> {
        // A negative `cache_size` is a size in KiB rather than in pages, so the bound holds
        // whatever page size the file was created with — the sealed layer's or the engine's.
        conn.pragma_update(
            None,
            "cache_size",
            -i64::try_from(cache / 1024).unwrap_or(0),
        )?;
        // "The store runs in write-ahead-logging mode with a durable commit." Both halves:
        // D-76 covers the write-ahead log under the same page layer, and the journal holds
        // intents naming the user's mail.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // FULL rather than NORMAL. NORMAL can lose the last transactions on power loss,
        // and the failure model's whole durability argument is that nothing the user
        // watched succeed is lost.
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        Ok(())
    }

    /// What both connections' page caches hold — NFR-5's declared cache, the index's pages
    /// included.
    #[must_use]
    pub fn page_cache(&self) -> PageCache {
        use rusqlite::ffi::{
            SQLITE_DBSTATUS_CACHE_HIT, SQLITE_DBSTATUS_CACHE_MISS, SQLITE_DBSTATUS_CACHE_USED,
        };
        [&self.store, &self.journal]
            .into_iter()
            .fold(PageCache::default(), |sum, conn| PageCache {
                live_bytes: sum.live_bytes + db_status(conn, SQLITE_DBSTATUS_CACHE_USED),
                hits: sum.hits + db_status(conn, SQLITE_DBSTATUS_CACHE_HIT),
                misses: sum.misses + db_status(conn, SQLITE_DBSTATUS_CACHE_MISS),
            })
    }

    /// Give back every page neither connection is using — memory pressure's *release database
    /// memory*.
    ///
    /// Every unpinned page goes, so between statements this is the cache's floor; the cache
    /// refills from the file on the next read, which is the cold path NFR-5 is measured
    /// against after a shed. The bound is not lowered: what refills is still held to L-42.
    ///
    /// # Errors
    /// The engine refused, which leaves the cache as it was.
    pub fn release_page_cache(&self) -> Result<(), rusqlite::Error> {
        self.store.release_memory()?;
        self.journal.release_memory()
    }

    /// Apply an intent, in the order D-74 makes normative.
    ///
    /// **Journal first, store second.** The reverse order would leave local state saying a
    /// mutation happened with the queue not holding it — losing a mutation the user watched
    /// succeed. This order can leave an intent enqueued whose optimistic effect was never
    /// applied, which is invisible and self-correcting, because the overlay is derived from
    /// the queue.
    ///
    /// The failure model states the same rule from the other side: *an intent MUST be
    /// durably enqueued before it is applied optimistically to local state, not after.*
    pub fn write_intent_then_apply<J, S>(
        &mut self,
        enqueue: J,
        apply: S,
    ) -> Result<(), rusqlite::Error>
    where
        J: FnOnce(&rusqlite::Transaction<'_>) -> Result<(), rusqlite::Error>,
        S: FnOnce(&rusqlite::Transaction<'_>) -> Result<(), rusqlite::Error>,
    {
        {
            let tx = self.journal.transaction()?;
            enqueue(&tx)?;
            tx.commit()?;
        }
        {
            let tx = self.store.transaction()?;
            apply(&tx)?;
            tx.commit()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
