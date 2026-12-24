//! A new password.

use super::*;

/// A password to store for one account, checked — the first held step's answer.
///
/// **Holds the password**, so it has no `Debug` that prints it.
pub struct PasswordChange {
    id: AccountId,
    password: String,
    /// The credential store, where a container is open. The scratch mode stores nothing.
    store: Option<Credentials>,
}

impl std::fmt::Debug for PasswordChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasswordChange")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl PasswordChange {
    /// The released step: write the password to the credential store.
    ///
    /// # Errors
    /// The credential store refused.
    ///
    /// # Panics
    /// In a debug build, on the shell's loop (#262).
    pub fn write(&self) -> Result<(), String> {
        assert_off("a credential store write");
        match &self.store {
            Some(store) => store
                .write(
                    self.id,
                    sift_credentials::store::Item::Password,
                    &self.password,
                )
                .map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }
}

impl App {
    /// The first held step of FR-2's new password: refuse what cannot be stored.
    ///
    /// # Errors
    /// There is no such account, it is not added by password, or the password is empty.
    pub fn begin_password_change(
        &mut self,
        name: &str,
        password: &str,
    ) -> Result<PasswordChange, String> {
        let account = self.account(name)?;
        if !takes_password(&account.kind) {
            return Err(format!("`{name}` does not sign in with a password"));
        }
        if password.is_empty() {
            return Err("a password is needed".to_owned());
        }
        let id = account.id;
        Ok(PasswordChange {
            id,
            password: password.to_owned(),
            store: self.container.is_some().then(|| self.credentials.clone()),
        })
    }

    /// The last held step: end *needs authentication*, and hand the password to the adapter —
    /// now where it is held, or when the job it is lent to gives it back.
    ///
    /// # Errors
    /// The account was removed while its password was being stored.
    fn finish_password_change(&mut self, change: PasswordChange) -> Result<(), String> {
        let account = self
            .by_id(change.id)
            .ok_or("the account was removed while its password was being stored")?;
        account.needs_authentication = false;
        match account.adapter.as_ref() {
            Some(adapter) => adapter.present_credential(&change.password),
            None if account.lent => account.fresh_password = Some(change.password),
            // Reconnected from the credential store when it is next needed.
            None => {}
        }
        Ok(())
    }

    /// FR-2's new password through a [`Locked`], let go of across the credential store's
    /// write (#271).
    ///
    /// # Errors
    /// There is no such account, it is not added by password, the password is empty, the
    /// credential store refused, or the account was removed meanwhile.
    pub fn set_password_held<L: Locked + ?Sized>(
        lock: &mut L,
        name: &str,
        password: &str,
    ) -> Result<(), String> {
        let change = lock
            .with(|app| app.begin_password_change(name, password))
            .ok_or(UNREACHABLE)??;
        change.write()?;
        lock.with(|app| app.finish_password_change(change))
            .ok_or(UNREACHABLE)?
    }
}
