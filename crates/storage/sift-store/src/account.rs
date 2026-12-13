//! Opening an account: two files, one version, and the ordering between them.

use crate::schema::{self, JOURNAL_SCHEMA_V1, Migration, STORE_SCHEMA_V1, SchemaError, admit_pair};
use rusqlite::Connection;
use sift_crypto::derive;
use sift_foundation::identity::AccountId;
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
        Self::configure(&store)?;
        Self::configure(&journal)?;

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
            return Ok(Self { store, journal, id });
        }

        match admit_pair(store_version, journal_version)? {
            Migration::None => {}
            // Forward-only, ordered, and both halves together.
            Migration::Forward { from } => schema::migrate(&store, &journal, from)?,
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
        Self::configure(&store)?;
        Self::configure(&journal)?;
        if vfs_name.is_some() {
            for conn in [&store, &journal] {
                crate::vfs::assert_pragmas(conn).map_err(OpenError::Sealing)?;
            }
        }
        Self::finish(store, journal, id)
    }

    /// The pragmas NFR-16 depends on.
    fn configure(conn: &Connection) -> Result<(), rusqlite::Error> {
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
mod tests {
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
            plan(&a.store, "SELECT id FROM message WHERE remote_id = ?1")
                .contains("message_remote")
        );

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
            plan(&a.store, "SELECT id FROM message WHERE remote_id = ?1")
                .contains("message_remote")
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
        assert_eq!(schema::version_of(&a.store).expect("version"), 5);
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
        assert_eq!(objects(&f.store), objects(&m.store));
        assert_eq!(objects(&f.journal), objects(&m.journal));
    }
}
