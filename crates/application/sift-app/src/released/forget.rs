//! An account, erased.

use super::*;

/// An account already closed and taken out of the application, whose credentials and files
/// are still to be erased — the first held step's answer.
#[derive(Debug)]
pub struct Forgetting {
    id: AccountId,
    discarded: usize,
    /// The kind and client a revocation would be sent as, where revoking is possible and safe.
    /// The token itself is read in the released step, before the erasure.
    revoke_as: Option<(sift_registry::ProviderKind, String)>,
    /// Where its files are.
    root: Option<PathBuf>,
    /// The credential store, where a container is open — the scratch mode stores none.
    store: Option<Credentials>,
    /// The store the broker reads a pair from, for the revocation's token.
    tokens: Credentials,
}

impl Forgetting {
    /// The identity being erased.
    #[must_use]
    pub const fn id(&self) -> AccountId {
        self.id
    }

    /// The released step: read the grant out where it is to be revoked, erase every credential
    /// item, and remove the account's files.
    ///
    /// Credentials first, as the container has always erased them: destroying the key is what
    /// makes the files unreadable, so a failure part-way leaves ciphertext nobody can open
    /// rather than plaintext nobody has removed.
    ///
    /// # Errors
    /// The credential store refused.
    ///
    /// # Panics
    /// In a debug build, on the shell's loop (#262).
    pub fn erase(&self) -> Result<Option<Revocation>, String> {
        assert_off("erasing an account");
        let revocation = self.revoke_as.as_ref().and_then(|(kind, client_id)| {
            let token = sift_credentials::oauth::usable(&self.tokens, self.id)
                .ok()?
                .refresh;
            (!token.is_empty()).then(|| Revocation {
                kind: *kind,
                client_id: client_id.clone(),
                token,
            })
        });
        if let Some(store) = &self.store {
            for item in sift_credentials::store::Item::ALL {
                match store.delete(self.id, *item) {
                    Ok(()) | Err(sift_credentials::store::StoreError::NotFound) => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
        if let Some(root) = &self.root {
            container::remove_account_files(root, self.id);
        }
        Ok(revocation)
    }
}

impl App {
    /// The first held step of FR-4's removal: decide the revocation, close the account, and
    /// make sure nothing in this process still names it.
    ///
    /// Work already running for the account is not waited for. A sync or a flush holds the
    /// application only across its store work (D-122), so its next held step finds no account
    /// with this identity, writes nothing, and drops the adapter it was lent.
    ///
    /// # Errors
    /// There is no such account.
    pub fn begin_forget(&mut self, name: &str) -> Result<Forgetting, String> {
        let account = self
            .accounts
            .get(name)
            .ok_or_else(|| format!("no account named `{name}`"))?;
        let id = account.id;
        let kind = account.kind.clone();
        let discarded = account.queue.len();
        let revoke_as = self.revocation_plan(id, &kind);

        self.accounts.remove(name);
        let root = self
            .container
            .as_ref()
            .map(|c| c.root().to_path_buf())
            .or_else(|| self.root.clone());
        self.arm_periodic();
        // The erased store took its allowances with it; the live list follows now rather than
        // at the next launch. Where another account's store cannot be read, the list is
        // emptied rather than left holding the erased account's: blocked is the safe state.
        if self.restore_sender_allowances().is_err() {
            self.resources.replace_allowances(std::iter::empty());
        }
        let held =
            |app: &Self, m: sift_foundation::identity::LocalId| app.owner_of_stored(m).is_some();
        let selection = std::mem::take(&mut self.selection);
        self.selection = selection.into_iter().filter(|m| held(self, *m)).collect();
        if self.open_message.is_some_and(|m| !held(self, m)) {
            self.open_message = None;
        }
        if self.allowed_once_message.is_some_and(|m| !held(self, m)) {
            self.allowed_once_message = None;
        }
        Ok(Forgetting {
            id,
            discarded,
            revoke_as,
            root,
            store: self.container.is_some().then(|| self.credentials.clone()),
            tokens: self.broker.store().clone(),
        })
    }

    /// The last held step: the registry's rows, in one transaction.
    ///
    /// # Errors
    /// The registry refused.
    pub fn finish_forget(
        &mut self,
        forgetting: Forgetting,
        revocation: Option<Revocation>,
    ) -> Result<Forgotten, String> {
        if let Some(container) = self.container.as_mut() {
            container.forget_row(forgetting.id)?;
        }
        Ok(Forgotten {
            id: forgetting.id,
            discarded: forgetting.discarded,
            revocation,
        })
    }
}

impl App {
    /// FR-4's removal through a [`Locked`], let go of across the credential store and the disk
    /// (#271).
    ///
    /// # Errors
    /// There is no such account, the credential store refused, or the registry refused.
    pub fn forget_account_held<L: Locked + ?Sized>(
        lock: &mut L,
        name: &str,
    ) -> Result<Forgotten, String> {
        let forgetting = lock
            .with(|app| app.begin_forget(name))
            .ok_or(UNREACHABLE)??;
        let revocation = forgetting.erase()?;
        lock.with(|app| app.finish_forget(forgetting, revocation))
            .ok_or(UNREACHABLE)?
    }
}
