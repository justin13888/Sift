//! FR-44's saved searches, as the registry holds them.
//!
//! # Why the registry, and not an account's store
//!
//! A saved search spans accounts as readily as it names one — FR-19 scopes a search to every
//! account by default — so no one account's store is its home. And an account store is
//! discardable by construction (D-73): a query the user chose to keep must not vanish because
//! one account's file failed to authenticate. The registry is the installation's own sealed
//! database, which is the privacy property the retained query needs: it is encrypted at rest
//! like every other byte of policy, and it is never a credential-store item or a log line.
//!
//! # A scope names an account by identity
//!
//! An account scope is D-89's identity, never the display name, so a rename does not retarget
//! it; and it **references the account's row**, so FR-4's erasure removes the searches scoped
//! to that account in the same transaction as the account itself. A folder scope is D-83's
//! local identity, which means something only beside the account it belongs to — the table
//! refuses one without the other.

use rusqlite::Connection;
use sift_foundation::identity::AccountId;

use super::{Container, be_u128};

/// One saved search, as recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// Assigned once and never reused, so a shell holding a removed search's identity cannot
    /// come to act on a newer one.
    pub id: i64,
    pub name: String,
    /// The query text exactly as the user wrote it — FR-20's grammar is applied when it runs,
    /// so a build that reads an operator more fully reads a kept query more fully too.
    pub query: String,
    /// The account it is narrowed to, or `None` for every account.
    pub account: Option<AccountId>,
    /// The folder of that account it is narrowed to, or `None` for all of them.
    pub folder: Option<i64>,
}

/// The table, created at every open like the registry's others.
pub(super) fn create_table(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS saved_search (
             -- FR-44. AUTOINCREMENT, so an identity is never issued twice.
             id        INTEGER PRIMARY KEY AUTOINCREMENT,
             -- The sidebar's order, which the user sets. Rewritten whole on a move.
             position  INTEGER NOT NULL,
             name      TEXT NOT NULL,
             query     TEXT NOT NULL,
             -- NULL is every account. FR-4's erasure deletes the rows that reference it.
             account   BLOB REFERENCES account(id),
             -- D-83's identity within `account`; meaningless without it.
             folder    INTEGER,
             CHECK (folder IS NULL OR account IS NOT NULL)
         ) STRICT;",
    )
    .map_err(|e| format!("the registry schema: {e}"))
}

/// FR-4's part: the searches scoped to an account go with it, in the caller's transaction.
pub(super) fn forget_account(
    removal: &rusqlite::Transaction<'_>,
    id: AccountId,
) -> Result<(), String> {
    removal
        .execute(
            "DELETE FROM saved_search WHERE account = ?1",
            [id.as_u128().to_be_bytes().to_vec()],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

impl Container {
    /// Every saved search, in the user's order.
    ///
    /// # Errors
    /// The registry could not be read.
    pub fn saved_searches(&self) -> Result<Vec<Saved>, String> {
        let mut statement = self
            .registry
            .prepare(
                "SELECT id, name, query, account, folder FROM saved_search
                 ORDER BY position, id",
            )
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |r| {
                Ok(Saved {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    query: r.get(2)?,
                    account: r
                        .get::<_, Option<Vec<u8>>>(3)?
                        .map(|bytes| AccountId::from_u128(be_u128(&bytes))),
                    folder: r.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    /// Record a new saved search, last in the order, and return its identity.
    ///
    /// # Errors
    /// The registry refused — a folder without an account among them. Whether the account and
    /// folder exist is the caller's to check: the registry does not enforce its references.
    pub fn save_search(
        &mut self,
        name: &str,
        query: &str,
        account: Option<AccountId>,
        folder: Option<i64>,
    ) -> Result<i64, String> {
        self.registry
            .execute(
                "INSERT INTO saved_search (position, name, query, account, folder)
                 VALUES ((SELECT COALESCE(MAX(position), -1) + 1 FROM saved_search),
                         ?1, ?2, ?3, ?4)",
                rusqlite::params![name, query, account.map(account_bytes), folder],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.registry.last_insert_rowid())
    }

    /// Replace a saved search's name, query and scope, keeping its place.
    ///
    /// # Errors
    /// The registry refused, or there is no such search.
    pub fn edit_saved_search(&mut self, saved: &Saved) -> Result<(), String> {
        let changed = self
            .registry
            .execute(
                "UPDATE saved_search SET name = ?2, query = ?3, account = ?4, folder = ?5
                 WHERE id = ?1",
                rusqlite::params![
                    saved.id,
                    saved.name,
                    saved.query,
                    saved.account.map(account_bytes),
                    saved.folder
                ],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err(format!("no saved search {}", saved.id));
        }
        Ok(())
    }

    /// Forget a saved search. One that is already gone is not an error: the intent is that
    /// it must not exist, and it does not.
    ///
    /// # Errors
    /// The registry refused.
    pub fn remove_saved_search(&mut self, id: i64) -> Result<(), String> {
        self.registry
            .execute("DELETE FROM saved_search WHERE id = ?1", [id])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Move a saved search to `to` in the order, the others closing up around it; a place past
    /// the end is the end. The whole order is rewritten in one transaction, so a failure leaves
    /// it as it was rather than with two searches in one place.
    ///
    /// # Errors
    /// The registry refused, or there is no such search.
    pub fn move_saved_search(&mut self, id: i64, to: usize) -> Result<(), String> {
        let mut order: Vec<i64> = self.saved_searches()?.iter().map(|s| s.id).collect();
        let from = order
            .iter()
            .position(|&s| s == id)
            .ok_or_else(|| format!("no saved search {id}"))?;
        order.remove(from);
        order.insert(to.min(order.len()), id);
        let rewrite = self.registry.transaction().map_err(|e| e.to_string())?;
        for (position, id) in order.iter().enumerate() {
            rewrite
                .execute(
                    "UPDATE saved_search SET position = ?2 WHERE id = ?1",
                    rusqlite::params![id, i64::try_from(position).unwrap_or(i64::MAX)],
                )
                .map_err(|e| e.to_string())?;
        }
        rewrite.commit().map_err(|e| e.to_string())
    }
}

fn account_bytes(id: AccountId) -> Vec<u8> {
    id.as_u128().to_be_bytes().to_vec()
}
