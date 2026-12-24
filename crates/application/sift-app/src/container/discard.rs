//! The installation secret's discard-and-refill — D-43, D-76, #154.
//!
//! D-22's lazy rotation is refused for this secret, because it derives every convergent blob
//! address: a new one makes the blob store unreachable, so replacing it discards that store
//! and the provider refills it. **It is never called a rotation** to a person.
//!
//! # The registry is the half nothing can refill
//!
//! The same secret seals the installation registry, which is the only record of which accounts
//! exist and whether writes are authorised for each. So the registry is re-sealed rather than
//! discarded, and at once rather than lazily: both secrets are held, every page is rewritten
//! under the new one, and only then is the old one destroyed.
//!
//! # What a crash finds
//!
//! The order is the whole of the safety, and each step leaves something the next open can
//! read:
//!
//! 1. The old secret is written to the retiring item, then the new one replaces it. From here
//!    until step 4 the credential store holds both, so whichever sealed a page is held.
//! 2. The registry is opened under both and rewritten whole. The rewrite is one transaction,
//!    and the page layer records which counter the old secret sealed through before it seals
//!    anything under the new one.
//! 3. The registry is closed, the pages still under the old secret are counted from disk, and
//!    it is struck from the headers only where there are none.
//! 4. The old secret is destroyed.
//!
//! An open that finds the retiring item resumes at step 2. One whose rewrite fails — a full
//! disk — opens under both and leaves the rest for the next.
//!
//! # The blob store
//!
//! Nothing in the application keeps one yet, so nothing is deleted here. It joins step 1 when
//! it exists: discarded before the old secret is, because its index is unreadable after.

use super::{Connection, Container, CredentialStore, INSTALLATION, Item, REGISTRY};
use super::{held_key, mint_generation};
use sift_crypto::derive::{Role, file_key_id};
use std::path::Path;

/// Step 1, for a caller holding no container: mint the secret that replaces `owner`, the one
/// the open container is under. Touches the credential store and nothing else.
///
/// **The registry MUST be wholly under `owner`** — [`Container::reseal`] has answered `Ok` —
/// because a retiring item an earlier attempt could not destroy is destroyed first.
///
/// # Errors
/// The credential store refused, or it holds a secret this container was not opened under.
pub(crate) fn mint_installation_secret<S: CredentialStore>(
    credentials: &S,
    owner: &[u8; 32],
) -> Result<[u8; 32], String> {
    let current = held_key(credentials, INSTALLATION, Item::DatabaseKey)?;
    if current.as_ref() != Some(owner) {
        // An earlier attempt's write that reported a failure and landed anyway. The registry
        // is still under the retiring secret, so destroying that now would lose it.
        let retiring = held_key(credentials, INSTALLATION, Item::RetiringDatabaseKey)?;
        return match current {
            Some(next) if retiring.as_ref() == Some(owner) => Ok(next),
            _ => Err("the installation secret in the credential store is not this one".to_owned()),
        };
    }
    discard_retired_secret(credentials)?;
    mint_generation(credentials, INSTALLATION)
}

/// Step 4: destroy the replaced secret, once no page of the registry carries it.
///
/// # Errors
/// The credential store refused. The next open tries again.
pub(crate) fn discard_retired_secret<S: CredentialStore>(credentials: &S) -> Result<(), String> {
    credentials
        .delete(INSTALLATION, Item::RetiringDatabaseKey)
        .map_err(|e| e.to_string())
}

impl Container {
    /// Replace the installation secret: the blob store it addresses is discarded, to be
    /// refilled by the provider, and the registry is re-sealed under the new secret with every
    /// account, write authorisation and setting it held.
    ///
    /// # Errors
    /// The credential store refused, or the registry could not be rewritten. Nothing recorded
    /// is lost either way: both secrets stay held, and the next open finishes it.
    pub fn discard_and_refill<S: CredentialStore>(
        &mut self,
        credentials: &S,
    ) -> Result<(), String> {
        self.reseal()?;
        let next = mint_installation_secret(credentials, &self.owner)?;
        self.adopt_secret(next)?;
        discard_retired_secret(credentials)
    }

    /// Steps 2 and 3, under a secret [`mint_installation_secret`] has just made durable.
    ///
    /// # Errors
    /// As [`Self::reseal`].
    pub(crate) fn adopt_secret(&mut self, next: [u8; 32]) -> Result<(), String> {
        self.retiring = Some(std::mem::replace(&mut self.owner, next));
        self.reseal()
    }

    /// Rewrite the registry wholly under the current secret, where a replaced one may still
    /// have pages in it. `Ok` is that nothing in the registry needs the replaced secret.
    ///
    /// # Errors
    /// The registry could not be closed, rewritten or read back. It is reopened under both
    /// secrets; where even that is refused, [`stand_in`] answers every read as it was and
    /// refuses every write, until this is asked again or the next open.
    pub(crate) fn reseal(&mut self) -> Result<(), String> {
        let Some(old) = self.retiring else {
            return Ok(());
        };
        let path = self.root.join(REGISTRY);
        // The pages are counted from a closed file, and only a reopen changes the keys one is
        // sealed under, so something has to stand in meanwhile.
        let copy =
            stand_in(&self.registry).map_err(|e| format!("the registry could not be read: {e}"))?;
        let open = std::mem::replace(&mut self.registry, copy);
        if let Err((open, why)) = open.close() {
            self.registry = open;
            return Err(format!("the registry did not close: {why}"));
        }
        let rewritten = rewrite(&path, &self.owner, &old);
        if rewritten.is_ok() {
            self.retiring = None;
        }
        match Self::open_registry_under(&path, &self.owner, self.retiring.as_ref()) {
            Ok(registry) => self.registry = registry,
            Err(why) => return Err(rewritten.err().unwrap_or(why)),
        }
        rewritten
    }

    /// An open that found the retiring item: finish what an earlier run began. **Never a
    /// refused open** — with both secrets held the registry is readable as it is, and the next
    /// open tries again.
    pub(super) fn finish_discard<S: CredentialStore>(&mut self, credentials: &S) {
        if self.reseal().is_ok() {
            let _ = discard_retired_secret(credentials);
        }
    }
}

/// What answers for `registry` while it is closed, and after if it cannot be reopened: every
/// row it holds, in memory, refusing writes.
///
/// **The rows rather than nothing**, because the application reads a setting whose lookup
/// failed as its default (`App::setting`): from an empty registry a data limit would be no
/// limit and a paused account would sync. Writes are refused because they would not survive.
fn stand_in(registry: &Connection) -> rusqlite::Result<Connection> {
    let copy = Connection::open_in_memory()?;
    // Copied a table at a time, in whatever order the schema lists them.
    copy.pragma_update(None, "foreign_keys", false)?;
    let tables = registry
        .prepare(
            "SELECT name, sql FROM sqlite_schema
             WHERE type = 'table' AND name NOT GLOB 'sqlite_*'",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    for (name, sql) in tables {
        copy.execute_batch(&sql)?;
        let mut read = registry.prepare(&format!("SELECT * FROM \"{name}\""))?;
        let columns = read.column_count();
        let mut write = copy.prepare(&format!(
            "INSERT INTO \"{name}\" VALUES ({})",
            vec!["?"; columns].join(", ")
        ))?;
        let mut rows = read.query([])?;
        while let Some(row) = rows.next()? {
            let values = (0..columns)
                .map(|at| row.get(at))
                .collect::<rusqlite::Result<Vec<rusqlite::types::Value>>>()?;
            write.execute(rusqlite::params_from_iter(values))?;
        }
    }
    copy.pragma_update(None, "query_only", true)?;
    Ok(copy)
}

/// Every page of the registry at `path` rewritten under `owner`, then `old` struck from its
/// headers. The registry MUST be closed, and is closed again on return.
fn rewrite(path: &Path, owner: &[u8; 32], old: &[u8; 32]) -> Result<(), String> {
    let registry = Container::open_registry_under(path, owner, Some(old))?;
    // The engine writes every page back in one transaction, and the checkpoint then carries
    // them out of the write-ahead log and into the database itself.
    registry
        .execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
        .map_err(|e| format!("the registry was not rewritten: {e}"))?;
    registry
        .close()
        .map_err(|(_, e)| format!("the registry did not close: {e}"))?;
    // Counts what is durable first, and refuses while any page still carries it.
    sift_store::vfs::forget_retired(path, file_key_id(old, Role::Policy))
        .map_err(|e| format!("the registry still needs its old secret: {e}"))
}
