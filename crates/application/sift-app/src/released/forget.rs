//! An account, erased — or, where the erasure was refused, put back (D-147).

use super::*;

/// An account taken out of the list, whose credentials and files are still to be erased — the
/// first held step's answer.
///
/// The account itself stays with the application until [`App::complete_forget_held`] answers.
#[derive(Debug)]
pub struct Forgetting {
    /// The label it was listed under, which nothing else can take meanwhile.
    name: String,
    id: AccountId,
    discarded: usize,
    /// The kind and client a revocation would be sent as, where revoking is possible and safe.
    /// The token itself is read in the released step, before the erasure.
    revoke_as: Option<(sift_registry::ProviderKind, String)>,
    /// Where its files are.
    root: Option<PathBuf>,
    /// The credential store, where a container is open — the scratch mode stores none.
    store: Option<Credentials>,
    /// The store the broker keeps a pair in: the revocation's token is read from it, and a pair
    /// granted meanwhile goes back to it if the removal is refused.
    tokens: Credentials,
    grants: Grants,
}

impl Forgetting {
    /// The first released step: read the grant out where it is to be revoked, and erase the
    /// sign-in. The account's keys and files are untouched.
    fn erase_sign_in(&self) -> Result<Option<Revocation>, String> {
        assert_off("erasing an account");
        // First, so no pair is stored behind the erasure's back (#437).
        self.grants.removing(self.id);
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
            container::erase_sign_in(store, self.id)?;
        }
        Ok(revocation)
    }

    /// The second: destroy the keys, then remove the files. A failure between the two leaves
    /// ciphertext nobody can open rather than plaintext nobody has removed.
    fn destroy(&self) -> Result<(), String> {
        assert_off("erasing an account");
        if let Some(store) = &self.store {
            container::destroy_keys(store, self.id)?;
        }
        if let Some(root) = &self.root {
            container::remove_account_files(root, self.id);
        }
        Ok(())
    }
}

impl App {
    /// The first held step of FR-4's removal: decide the revocation, take the account out of
    /// the list, and make sure nothing in this process still names it.
    /// [`Self::complete_forget_held`] is the rest, and MUST follow.
    ///
    /// Work already running for the account is not waited for. A sync or a flush holds the
    /// application only across its store work (D-122), so its next held step finds no account
    /// with this identity and writes nothing but the answer to what it had already sent.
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

        if let Some((name, account)) = self.accounts.remove_entry(name) {
            self.leaving.insert(name, account);
        }
        let root = self
            .container
            .as_ref()
            .map(|c| c.root().to_path_buf())
            .or_else(|| self.root.clone());
        self.follow_the_list();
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
            name: name.to_owned(),
            id,
            discarded,
            revoke_as,
            root,
            store: self.container.is_some().then(|| self.credentials.clone()),
            tokens: self.broker.store().clone(),
            grants: self.grants.clone(),
        })
    }

    /// The wheel and the broker's allowances, brought back to the accounts now listed.
    ///
    /// Where another account's store cannot be read, the allowances are emptied rather than
    /// left holding a removed account's: blocked is the safe state.
    fn follow_the_list(&mut self) {
        self.arm_periodic();
        if self.restore_sender_allowances().is_err() {
            self.resources.replace_allowances(std::iter::empty());
        }
    }

    /// Whether a new account cannot be labelled `name`: one is listed under it, or one being
    /// removed may yet go back under it (D-147).
    pub(crate) fn label_taken(&self, name: &str) -> bool {
        self.accounts.contains_key(name) || self.leaving.contains_key(name)
    }

    /// The last held step: the registry's rows, in one transaction, and the account let go of.
    fn finish_forget(
        &mut self,
        forgetting: &Forgetting,
        revocation: Option<Revocation>,
    ) -> Result<Forgotten, String> {
        if let Some(container) = self.container.as_mut() {
            container.forget_row(forgetting.id)?;
        }
        self.leaving.remove(&forgetting.name);
        Ok(Forgotten {
            id: forgetting.id,
            discarded: forgetting.discarded,
            revocation,
        })
    }

    /// The last held step of a removal that was refused: the account listed again as it is now
    /// — with its adapter where a job returned it meanwhile, and still lent where one has not.
    fn put_back(&mut self, name: &str) {
        if let Some((name, mut account)) = self.leaving.remove_entry(name) {
            // What an adapter returned meanwhile declares, which was not written then.
            account.adopt_declared();
            self.accounts.insert(name, account);
            self.follow_the_list();
        }
    }

    /// Adopt what this account's adapter declares, and store it — **for a listed account only**:
    /// nothing is written for one being removed but the answer to what it had already sent, and
    /// a refusal makes this up as it puts the account back.
    pub(crate) fn adopt_declared_of(&mut self, id: AccountId) {
        if let Some(account) = self.by_id(id) {
            account.adopt_declared();
        }
    }

    /// The rest of a removal [`Self::begin_forget`] began, let go of across the credential
    /// store and the disk. **Refused, or panicked, it puts the account back** (D-147).
    ///
    /// # Errors
    /// The credential store refused, or the registry refused.
    ///
    /// # Panics
    /// In a debug build, on the shell's loop (#262).
    pub fn complete_forget_held<L: Locked + ?Sized>(
        lock: &mut L,
        forgetting: Forgetting,
    ) -> Result<Forgotten, String> {
        let erased = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let revocation = forgetting.erase_sign_in()?;
            // Before the first key goes: from here the next launch finishes the removal.
            lock.with(|app| match app.container.as_mut() {
                Some(container) => container.record_removal(forgetting.id),
                None => Ok(()),
            })
            .ok_or(UNREACHABLE)??;
            forgetting.destroy()?;
            lock.with(|app| app.finish_forget(&forgetting, revocation))
                .ok_or(UNREACHABLE)?
        }));
        if matches!(erased, Ok(Ok(_))) {
            forgetting.grants.removed(forgetting.id);
        } else {
            forgetting.grants.kept(forgetting.id, &forgetting.tokens);
            lock.with(|app| app.put_back(&forgetting.name));
        }
        erased.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }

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
        Self::complete_forget_held(lock, forgetting)
    }
}
