//! FR-4's erasure, and the removal a later launch finishes — D-147, #430.
//!
//! # The order is the whole of the safety
//!
//! An account whose key is gone and whose files are not cannot be opened, and a launch refuses
//! a container holding one: every account would be lost to a refusal part-way through removing
//! one. So:
//!
//! 1. **The sign-in goes first** — every item that is not a key. A refusal here leaves an
//!    account that opens, whose keys and mail are untouched.
//! 2. **The registry records the removal.** From here the next launch finishes it.
//! 3. **The keys go, then the files**, so a failure between them leaves ciphertext nobody can
//!    open rather than plaintext nobody has removed.
//! 4. **The registry's rows go last**, and the record with them.

use super::{AccountKeys, Container, CredentialStore, Item, Registered};
use super::{account_keys, account_secret, remove_account_files, saved};
use rusqlite::Connection;
use sift_credentials::store::StoreError;
use sift_foundation::identity::AccountId;

/// The keys an account's files are sealed under, the one a new page needs last: while it is
/// held, a launch can give the account an empty store.
const KEYS: [Item; 2] = [Item::RetiringDatabaseKey, Item::DatabaseKey];

/// Step 1: every credential item that is not a key.
///
/// # Errors
/// The credential store refused.
pub(crate) fn erase_sign_in<S: CredentialStore>(
    credentials: &S,
    id: AccountId,
) -> Result<(), String> {
    let sign_in = Item::ALL.iter().filter(|item| !KEYS.contains(item));
    erase(credentials, id, sign_in)
}

/// Step 3's first half: the keys. **Only once [`Container::record_removal`] has answered.**
///
/// # Errors
/// The credential store refused.
pub(crate) fn destroy_keys<S: CredentialStore>(
    credentials: &S,
    id: AccountId,
) -> Result<(), String> {
    erase(credentials, id, KEYS.iter())
}

fn erase<'a, S: CredentialStore>(
    credentials: &S,
    id: AccountId,
    items: impl Iterator<Item = &'a Item>,
) -> Result<(), String> {
    for item in items {
        match credentials.delete(id, *item) {
            Ok(()) | Err(StoreError::NotFound) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

impl Container {
    /// FR-4 — erase an account, by enumeration.
    ///
    /// The registry row, both files, and every credential item, in the module's order. The
    /// ordinal is **not** freed: D-78 makes local identity never reused, and handing the next
    /// account a removed one's ordinal would give it that account's local identities.
    ///
    /// # Errors
    /// The credential store or the registry refused. A file that is already gone is not an
    /// error — the caller's intent is that it must not exist, and it does not.
    pub fn forget<S: CredentialStore>(
        &mut self,
        id: AccountId,
        credentials: &S,
    ) -> Result<(), String> {
        erase_sign_in(credentials, id)?;
        self.record_removal(id)?;
        destroy_keys(credentials, id)?;
        remove_account_files(&self.root, id);
        self.forget_row(id)
    }

    /// Step 2: record that this account is being removed, before its keys begin to go.
    ///
    /// **Never taken back.** Once a key may be gone, the only state the account can safely
    /// reach is erased.
    ///
    /// # Errors
    /// The registry refused.
    pub(crate) fn record_removal(&mut self, id: AccountId) -> Result<(), String> {
        self.registry
            .execute(
                "UPDATE account SET removing = 1 WHERE id = ?1",
                [id.as_u128().to_be_bytes().to_vec()],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Run `sql` on the registry — how a test has it refuse a step.
    #[cfg(test)]
    pub(crate) fn run_for_test(&self, sql: &str) {
        self.registry.execute_batch(sql).expect("the test's SQL");
    }

    /// Step 4: the account's registry and setting rows, once its credentials and its files are
    /// gone — what [`Self::forget`] ends with, for a caller that erased those with the
    /// application let go of (#271).
    ///
    /// # Errors
    /// The registry refused.
    pub fn forget_row(&mut self, id: AccountId) -> Result<(), String> {
        // **One transaction, which is what the schema comment claims.** The settings and the
        // saved searches scoped to it (FR-44) reference the row, so they go first — and all go
        // or none does, or a failure between them leaves an account whose per-account
        // decisions have been erased and which is otherwise intact.
        let removal = self.registry.transaction().map_err(|e| e.to_string())?;
        removal
            .execute(
                "DELETE FROM account_setting WHERE account = ?1",
                [id.as_u128().to_be_bytes().to_vec()],
            )
            .map_err(|e| e.to_string())?;
        saved::forget_account(&removal, id)?;
        removal
            .execute(
                "DELETE FROM account WHERE id = ?1",
                [id.as_u128().to_be_bytes().to_vec()],
            )
            .map_err(|e| e.to_string())?;
        removal.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// The keys a launch opens `row` under — or `None` for an account whose recorded removal
    /// it has just finished.
    ///
    /// Where the removal is refused again the account stays listed, with nothing in it: its
    /// files may be sealed under a key already destroyed, so they go, and it opens under
    /// whatever key it still has. The next launch asks again.
    ///
    /// # Errors
    /// The credential store is unavailable, a stored value is not a key, or the account's
    /// files could not be read.
    pub(crate) fn keys_at_launch<S: CredentialStore>(
        &mut self,
        row: &Registered,
        credentials: &S,
    ) -> Result<Option<AccountKeys>, String> {
        if !row.removing {
            return account_keys(credentials, &self.root, row.id).map(Some);
        }
        if self.forget(row.id, credentials).is_ok() {
            return Ok(None);
        }
        remove_account_files(&self.root, row.id);
        Ok(Some(AccountKeys {
            current: account_secret(credentials, row.id)?,
            retiring: None,
        }))
    }
}

/// D-147's record, added after the account table first shipped: a registry written before it
/// gains the column here, and none of its accounts is being removed.
pub(super) fn add_removing_column(conn: &Connection) -> Result<(), String> {
    let present: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('account') WHERE name = 'removing'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| format!("the registry schema: {e}"))?;
    if present == 0 {
        conn.execute_batch("ALTER TABLE account ADD COLUMN removing INTEGER NOT NULL DEFAULT 0")
            .map_err(|e| format!("the registry schema: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registry_from_before_the_record_gains_it_as_not_being_removed() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(
            "CREATE TABLE account (id BLOB PRIMARY KEY NOT NULL, kind TEXT NOT NULL) STRICT;
             INSERT INTO account (id, kind) VALUES (x'01', 'provider');",
        )
        .expect("the old schema");
        add_removing_column(&conn).expect("migrated");
        add_removing_column(&conn).expect("and again, which is every later open");
        let removing: i64 = conn
            .query_row("SELECT removing FROM account", [], |r| r.get(0))
            .expect("read");
        assert_eq!(removing, 0);
    }
}
