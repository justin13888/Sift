//! Opening the installation container, and adding an account to it — by provider, by
//! password, by OAuth, or as a capability shape in a scratch root.

use crate::container::{OpenRefusal, OpenRefused};
use crate::journal::read_intents;
use crate::{
    App, Live, OpenAccount, Scratch, authorize, container, settings, shape_named, signin,
    stored_capabilities, takes_password,
};
use sift_credentials::store::CredentialStore as _;
use sift_foundation::identity::{AccountId, AccountOrdinal, LocalIdGenerator};
use sift_mutations::queue::Queue;
use sift_provider::capability::Capabilities;
use sift_store::account::{Account, AccountPaths};
use std::collections::BTreeMap;
use std::path::PathBuf;

impl App {
    /// Open the installation container, and everything the last run left in it.
    ///
    /// # What happens here that did not happen before
    ///
    /// Each account's files are opened **sealed**, under a key derived from that account's own
    /// key by D-106's role separation, and **its queue is rebuilt from its journal**. The
    /// second one is the reason this is one call rather than two commits: until it existed,
    /// `Queue::new()` started empty and nothing in the product ever read an intent back — which
    /// was harmless only while nothing persisted. The first restart of a durable container
    /// would have silently discarded every gesture a user watched succeed and that had not yet
    /// been issued, which is precisely what D-74 makes the journal undiscardable to prevent.
    ///
    /// # Errors
    /// The container cannot be made or read, the credential store is unavailable — D-71 makes
    /// that a refusal, because the only fallback is a key in a file — or an account's files do
    /// not authenticate, which D-73 makes a refusal rather than a repair. The refusal says
    /// which of those it was as an [`OpenRefusal`] — what [`Self::diagnose_refused_open`]
    /// records — beside text that is never logged.
    ///
    /// # Panics
    /// In a debug build, on the shell's loop (#271): it reads every account's key from the
    /// credential store and opens every account's files, so a launch makes it on the layer's
    /// worker.
    pub fn open_container(&mut self, root: &std::path::Path) -> Result<usize, OpenRefused> {
        sift_foundation::shell_loop::assert_off("opening the container");
        let store = &self.credentials;
        let mut container = container::Container::open_classified(root, store)?;
        let registry = OpenRefused::at(OpenRefusal::Registry);
        let registered = container.accounts().map_err(&registry)?;
        // FR-35's answers, read with the accounts so an unreadable table refuses the open
        // before anything is half-loaded, rather than starting with every override forgotten.
        let overrides = container.network_overrides().map_err(&registry)?;

        for row in &registered {
            // Before the files open: D-22's retirement counts what is on disk.
            let Some(keys) = container
                .keys_at_launch(row, store)
                .map_err(OpenRefused::at(OpenRefusal::AccountKey))?
            else {
                // D-147: a removal the last run could not finish, finished.
                continue;
            };
            let paths = AccountPaths::under(root, row.id);
            let account = Account::open_sealed_rotating(
                &paths,
                row.id,
                &keys.current,
                keys.retiring.as_ref(),
            )
            .map_err(|e| OpenRefused::new(OpenRefusal::AccountStore, e.to_string()))?;

            let journal = OpenRefused::at(OpenRefusal::Journal);
            let mut queue = Queue::new();
            queue.restore(read_intents(&account.journal).map_err(&journal)?);
            // #351: the counter starts at zero in every launch, and the journal is the only
            // record of what earlier launches drew. Left there, the first intent of a relaunch
            // takes a restored one's identifier and the journal refuses its row.
            self.next_intent = self
                .next_intent
                .max(crate::journal::highest_identifier(&account.journal).map_err(&journal)?);
            // D-85: what was `Issued` when the last run ended went out and was never answered,
            // so it reconciles — after this run's first completed sync — rather than replaying.
            queue.recover_after_restart();

            // What the account declared when it was last connected, or — for one added before
            // that was stored — the undeclared set, until its first reconnect replaces it.
            // Never a test shape: an account with a provider behind it is not one (#275).
            let capabilities = stored_capabilities(&account, &row.kind);
            // **Made unique rather than allowed to collide.** A container written before the
            // refusal above could hold two rows with one display name, and inserting both
            // under it would drop the first — the same silent loss, arriving at every launch
            // instead of once. The ordinal is what already distinguishes them and never
            // repeats, so it is what the label borrows.
            let mut label = row.display_name.clone();
            if self.accounts.contains_key(&label) {
                label = format!("{} ({})", row.display_name, row.ordinal.get());
            }
            self.accounts.insert(
                label,
                OpenAccount {
                    id: row.id,
                    kind: row.kind.clone(),
                    capabilities,
                    store: account,
                    queue,
                    ids: LocalIdGenerator::new(row.ordinal),
                    adapter: None,
                    lent: false,
                    // Not latched across a restart: the grant may have been repaired in the
                    // provider's own console since, and a stale prompt asking a person to sign
                    // in to an account that works is a prompt they learn to dismiss.
                    needs_authentication: false,
                    unreachable: false,
                    credentials_unavailable: false,
                    server_unreachable: None,
                    transport_failures: 0,
                    access_refused: None,
                    last_synced: None,
                    writes_enabled: row.writes_enabled,
                    flush_not_before: None,
                    rechecked: None,
                    polled: None,
                    poll_wait: crate::reach::AnswerWait::default(),
                    flush_wait: crate::reach::AnswerWait::default(),
                    not_before: None,
                    went_unanswered: false,
                    poll_timer: None,
                    address: row.address.clone(),
                    server: row.server.clone(),
                    fresh_password: None,
                    subjects: BTreeMap::new(),
                    corrected: std::collections::BTreeSet::new(),
                    envelope_evictions: 0,
                },
            );
            self.next_ordinal = self.next_ordinal.max(row.ordinal.get().saturating_add(1));
        }

        // Reported rather than removed silently: dead bytes in the container are NFR-14's
        // budget being spent on nothing, and a sweep that ran without saying so would be a
        // deletion nobody asked for.
        let orphans = container.orphans().unwrap_or_default();
        // A network report that arrived before the container opened is re-resolved under
        // FR-35's answers.
        self.overrides = overrides;
        self.root = Some(root.to_path_buf());
        self.container = Some(container);
        let _ = orphans;
        self.resolve_network();
        // FR-8's durable allowances, read back from every account's store — #219. Refused
        // rather than skipped, like the overrides above: an allowance list that read as empty
        // would hand every allowed sender's images back to blocked without saying so.
        self.restore_sender_allowances()
            .map_err(OpenRefused::at(OpenRefusal::AccountStore))?;
        Ok(self.accounts.len())
    }

    /// Set the broker's durable allowances to every open account's `sender_allowlist` — FR-8.
    ///
    /// **Stored per account, applied per account.** The table lives in each account's store,
    /// so FR-4's erasure takes an account's allowances with it, and each row is handed to the
    /// broker under its account's name, which is the scope every document of that account is
    /// placed in — so an attested sender allowed while reading one account loads there and
    /// nowhere else, as the data model's account-policy scope requires.
    ///
    /// Called when the container opens and again when an account is forgotten, so an erased
    /// account's allowances stop applying at once rather than at the next launch.
    ///
    /// # Errors
    /// An account's store could not be read.
    pub fn restore_sender_allowances(&mut self) -> Result<(), String> {
        let mut keys = Vec::new();
        for (name, account) in &self.accounts {
            let mut statement = account
                .store
                .store
                .prepare("SELECT attested_origin FROM sender_allowlist ORDER BY allowed_at_millis")
                .map_err(|e| e.to_string())?;
            let rows = statement
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for row in rows {
                keys.push((name.clone(), row.map_err(|e| e.to_string())?));
            }
        }
        self.resources.replace_allowances(keys);
        Ok(())
    }

    /// Add an account with a provider behind it.
    ///
    /// Its capability set comes from the adapter rather than from a name, which is the
    /// difference between this and [`Self::add_account`]: a shape is something a test picks,
    /// and this is what an account actually declares.
    ///
    /// **The kind is recorded**, because it is what the next run refreshes the account's token
    /// against. It is the register's opaque string, persisted and handed back, never branched
    /// on here.
    ///
    /// **The mailbox's address is read here, once** — this is the sign-in, and the adapter
    /// has just been handed its first token. D-89's warning and FR-4's revocation read it
    /// later; see [`OpenAccount::address`]. A provider that cannot say, or a request that
    /// fails, leaves it unknown rather than failing a sign-in that has already succeeded.
    ///
    /// # Errors
    /// The account could not be created.
    pub fn add_provider_account(
        &mut self,
        name: &str,
        kind: sift_registry::ProviderKind,
        adapter: Live,
    ) -> Result<AccountId, String> {
        self.add_provider_account_as(None, name, kind, adapter)
    }

    /// [`Self::add_provider_account`] under an identity drawn beforehand, or a new one.
    fn add_provider_account_as(
        &mut self,
        identity: Option<AccountId>,
        name: &str,
        kind: sift_registry::ProviderKind,
        adapter: Live,
    ) -> Result<AccountId, String> {
        let address = adapter.mailbox_address().ok().flatten();
        let id = self.add_account_of_kind_as(identity, name, adapter, kind.as_str())?;
        self.record_address(name, id, address);
        Ok(id)
    }

    /// FR-1 — add an account of a kind reached at a server the person names, as a user name
    /// with a password, **once the server has accepted them** (#248).
    ///
    /// The three steps of [`signin`] in one call, for a caller that may wait on the network —
    /// the harness and the tests. A shell's loop may not (D-48), so the boundary runs the
    /// check on the layer's worker with the application released between the steps.
    ///
    /// # Errors
    /// What [`Self::prepare_password_account`] refuses; the server check's class, by name; or
    /// what [`Self::add_checked_password_account`] could not store.
    pub fn add_password_account(
        &mut self,
        name: &str,
        kind: sift_registry::ProviderKind,
        server: &str,
        username: &str,
        password: &str,
    ) -> Result<AccountId, String> {
        let sign_in = self.prepare_password_account(name, kind, server, username, password)?;
        let checked = sign_in.check().map_err(|check| check.to_string())?;
        self.add_checked_password_account(checked)
    }

    /// FR-1's first step: read what was typed and refuse what cannot be used. **Nothing is
    /// sent and nothing is stored.**
    ///
    /// The address is normalised by the register into the one form the account records, and a
    /// plain `http` address is refused rather than upgraded. A label already in use is refused
    /// here, before the server is asked, as well as again when the account is created.
    ///
    /// # Errors
    /// The kind is not one this build has or is not added by password; the address, user name
    /// or password is unusable; or the label is taken.
    pub fn prepare_password_account(
        &self,
        name: &str,
        kind: sift_registry::ProviderKind,
        server: &str,
        username: &str,
        password: &str,
    ) -> Result<signin::PasswordSignIn, String> {
        let descriptor = sift_registry::by_id(kind.as_str())
            .filter(|d| d.authentication == sift_registry::Authentication::Password)
            .ok_or_else(|| format!("{kind} is not added with a password"))?;
        let username = username.trim();
        if username.is_empty() {
            return Err("a user name is needed".to_owned());
        }
        // Basic authentication separates the two with a colon, so a name holding one would be
        // read by the server as a different name and a different password.
        if username.contains(':') {
            return Err("a user name may not contain a colon".to_owned());
        }
        if password.is_empty() {
            return Err("a password is needed".to_owned());
        }
        if self.label_taken(name) {
            return Err(format!("an account named `{name}` already exists"));
        }
        let address = descriptor.server_address(server)?;
        Ok(signin::PasswordSignIn {
            name: name.to_owned(),
            descriptor,
            server: container::Server {
                address,
                username: username.to_owned(),
            },
            password: password.to_owned(),
            connect: self.server_connect.clone(),
        })
    }

    /// FR-1's last step: add the account the server accepted.
    ///
    /// Where a container is open the server and user name go to the registry and the password
    /// to the credential store, and nowhere else (NFR-23) — and **only now**, after the server
    /// has accepted them, so no password is stored for an account that was never created
    /// (D-88). An account whose password could not be stored is removed again, because the
    /// next launch could not reach it. The account starts read-only, like every other (D-110),
    /// and keeps the adapter that asked, whose session is already discovered.
    ///
    /// The mailbox's address the session stated is recorded for D-89's warning; a session that
    /// states none leaves it unknown, and the first sync that succeeds tries again.
    ///
    /// # Errors
    /// The label was taken meanwhile, or the account or its credential could not be stored.
    pub fn add_checked_password_account(
        &mut self,
        checked: signin::Checked,
    ) -> Result<AccountId, String> {
        let signin::Checked {
            sign_in,
            adapter,
            address,
        } = checked;
        let name = sign_in.name.as_str();
        let id = self.add_account_of_kind(name, adapter, sign_in.descriptor.kind.as_str())?;
        if let Some(container) = self.container.as_mut() {
            let stored = container.set_server(id, &sign_in.server).and_then(|()| {
                self.credentials
                    .write(
                        id,
                        sift_credentials::store::Item::Password,
                        &sign_in.password,
                    )
                    .map_err(|e| e.to_string())
            });
            if let Err(why) = stored {
                let _ = self.forget_account(name);
                return Err(why);
            }
        }
        self.account(name)?.server = Some(sign_in.server.clone());
        if address.is_some() {
            self.record_address(name, id, address);
        }
        Ok(id)
    }

    /// Build server accounts' adapters with `connect` rather than the register's constructor.
    ///
    /// **For a test**, which cannot reach a server and puts a replay or a fake behind the
    /// sign-in instead. Nothing a shell calls reaches this.
    #[doc(hidden)]
    pub fn connect_servers_with(&mut self, connect: signin::ServerConnect) {
        self.server_connect = connect;
    }

    /// FR-2 for a password account — a new password, for one whose password was refused or
    /// changed on the server.
    ///
    /// It replaces the stored one, ends *needs authentication*, and reaches the adapter: now
    /// where it is held, or when the job it is lent to gives it back. Nothing is sent here;
    /// the next sync is what learns whether the server accepts it.
    ///
    /// # Errors
    /// There is no such account, it is not added by password, the password is empty, or the
    /// credential store refused.
    pub fn set_password(&mut self, name: &str, password: &str) -> Result<(), String> {
        Self::set_password_held(self, name, password)
    }

    /// A password account's password was refused by its server: FR-2's *needs
    /// authentication*, latched.
    ///
    /// **Only for a password account, and only on the adapter's own classification of an
    /// explicit refusal** — a transport failure or an answer that does not parse never reaches
    /// here (D-88). A token account is not latched by this: a refused token is the one the
    /// next refresh replaces, and its own refusal latches in [`Self::reconnect`].
    ///
    /// A password entered while the refused request was out is not overruled by it: the
    /// refusal was of the one it replaces.
    pub(crate) fn password_refused(&mut self, id: AccountId) {
        if let Some(account) = self.by_id(id)
            && takes_password(&account.kind)
            && account.fresh_password.is_none()
        {
            account.needs_authentication = true;
        }
    }

    /// Hold the address with the account, and persist it where there is a registry.
    ///
    /// A refused registry write is not a refused account: the next run reads the address as
    /// unknown, which is the conservative answer.
    pub(crate) fn record_address(&mut self, name: &str, id: AccountId, address: Option<String>) {
        if let Some(container) = self.container.as_mut() {
            let _ = container.set_address(id, address.as_deref());
        }
        if let Some(account) = self.accounts.get_mut(name) {
            account.address = address;
        }
    }

    /// D-89 — the other accounts that appear to be the same mailbox as this one.
    ///
    /// **"Appear to be"**: an address match is corroboration, not proof (D-44), so this raises
    /// a warning and never a refusal. Compared case-insensitively, because the domain is and a
    /// provider that reports the local part in another case still means the same mailbox. An
    /// account whose address is unknown matches nothing here: a warning on no evidence is one
    /// a person learns to dismiss.
    ///
    /// **Across provider kinds, deliberately** — unlike `App::revocation_for`, which looks
    /// only within one kind. An address names one mailbox whichever protocol reaches it, so a
    /// mailbox added once through one kind and again through another is the duplicate D-89
    /// warns about. Revocation is narrower because what it protects is a *grant*, and a grant
    /// belongs to one provider's client: another kind's account holds a different one.
    #[must_use]
    pub fn same_mailbox(&self, name: &str) -> Vec<String> {
        let Some(mine) = self.accounts.get(name).and_then(|a| a.address.as_deref()) else {
            return Vec::new();
        };
        self.accounts
            .iter()
            .filter(|(other, a)| {
                other.as_str() != name
                    && a.address
                        .as_deref()
                        .is_some_and(|theirs| theirs.eq_ignore_ascii_case(mine))
            })
            .map(|(other, _)| other.clone())
            .collect()
    }

    /// Configure the OAuth clients from the shell's statement of them: one `kind=client` per
    /// line.
    ///
    /// A line naming a kind this build does not have is ignored rather than refused — a
    /// bundle configured by a newer build is still a bundle that can sign in to the kinds this
    /// one knows. An empty client is the same as none.
    pub fn configure_oauth_clients(&mut self, stated: &str) {
        self.oauth_clients = stated
            .lines()
            .filter_map(|line| {
                let (kind, client) = line.split_once('=')?;
                let (kind, client) = (kind.trim(), client.trim());
                (authorize::kind(kind).is_some() && !client.is_empty())
                    .then(|| (kind.to_owned(), client.to_owned()))
            })
            .collect();
    }

    /// The client configured for a kind, if there is one.
    #[must_use]
    pub fn oauth_client(&self, kind: &str) -> Option<&str> {
        self.oauth_clients.get(kind).map(String::as_str)
    }

    /// D-71 — whether this client's callback scheme is one the shell's bundle claims.
    #[must_use]
    pub fn scheme_is_registered(&self, client_id: &str) -> bool {
        let required = sift_foundation::identifiers::callback_scheme_for(client_id);
        !client_id.is_empty()
            && self
                .registered_schemes
                .iter()
                .any(|claimed| claimed.trim() == required)
    }

    /// The same, saying what a later run should reconnect it as.
    ///
    /// The distinction is not cosmetic: a restored account with no adapter can fetch nothing,
    /// and the two kinds are reconnected by different means — one through the credential store
    /// and the network, one through the recorded corpus and neither.
    ///
    /// # Errors
    /// The account could not be created.
    pub fn add_account_of_kind(
        &mut self,
        name: &str,
        adapter: Live,
        kind: &str,
    ) -> Result<AccountId, String> {
        self.add_account_of_kind_as(None, name, adapter, kind)
    }

    /// [`Self::add_account_of_kind`] under an identity drawn beforehand, or a new one.
    pub(crate) fn add_account_of_kind_as(
        &mut self,
        identity: Option<AccountId>,
        name: &str,
        adapter: Live,
        kind: &str,
    ) -> Result<AccountId, String> {
        // **The label is the handle, so two accounts cannot share one.** Every account-taking
        // call names an account by it, and the map is keyed on it — so a second account under
        // an existing label used to replace the first in memory while leaving its row in the
        // registry, dropping a sealed store handle and a queue rebuilt from a journal, with
        // nothing said and nothing to say it to. D-89 warns rather than refuses about the same
        // *mailbox* being added twice; this is about the name, which is a different thing.
        if self.label_taken(name) {
            return Err(format!("an account named `{name}` already exists"));
        }
        let capabilities = adapter.capabilities().clone();
        let id = self.create_account(name, capabilities, kind, identity)?;
        self.accounts
            .get_mut(name)
            .ok_or("the account vanished")?
            .adapter = Some(adapter);
        Ok(id)
    }

    /// The identity the next account will be given, drawn so a sign-in's token pair can be
    /// stored under it before the account's files exist.
    ///
    /// D-89: Sift's own, independent of address and provider — and **re-adding is a new
    /// account**, which is what makes FR-4's erasure provable by enumeration. Where a container
    /// is open that is the registry's 128 random bits, and the account is then registered
    /// *under this one* ([`Self::create_account`] is handed it) rather than under a second draw.
    ///
    /// This used to return the scratch mode's sequential identity whatever was open,
    /// while the registry drew its own. The pair went into the credential store under one and
    /// the account was recorded under the other; the session that signed in synced on the
    /// adapter it already held, and every later launch found no pair for the account.
    pub(crate) fn draw_identity(&self) -> AccountId {
        if self.container.is_some() {
            container::new_identity()
        } else {
            AccountId::from_u128(u128::from(self.next_ordinal) + 1)
        }
    }

    /// D-88's sign-in, finished: redeem the code the callback carries, store the pair, and
    /// add the account — **under one identity**.
    ///
    /// `kind` and `client_id` are the ones the flow was begun with: the code is redeemable only
    /// at the token endpoint of the provider that issued it, by the client it was issued to.
    ///
    /// The identity is drawn first, the pair is stored under it, and the account is created
    /// under it, so the pair a later launch reads is the pair this sign-in wrote. An
    /// account that cannot then be created leaves no pair behind: nothing would ever read it,
    /// and FR-4's erasure enumerates accounts that exist.
    ///
    /// # Errors
    /// The kind does not authorize, the label is taken, the token endpoint could not be
    /// reached or did not grant, the credential store refused, or the account could not be
    /// created.
    pub fn complete_authorization(
        &mut self,
        name: &str,
        kind: sift_registry::ProviderKind,
        client_id: &str,
        callback: &str,
        now_millis: u64,
    ) -> Result<AccountId, String> {
        Self::complete_authorization_held(self, name, kind, client_id, callback, now_millis)
    }

    fn root(&mut self) -> PathBuf {
        if let Some(root) = &self.root {
            return root.clone();
        }
        self.open_scratch("sift-harness")
            .expect("scratch root")
            .to_path_buf()
    }

    /// Root this `App` in a temporary directory of its own, which it removes when dropped.
    ///
    /// The scratch mode the harness and the tests run in: no container, no registry, and
    /// nothing that outlives the `App` — **including the directory itself**, which is #137.
    /// A root already set is kept, and nothing new is made.
    ///
    /// # Errors
    /// The directory could not be created.
    pub fn open_scratch(&mut self, prefix: &str) -> Result<&std::path::Path, String> {
        if self.root.is_none() {
            let scratch = Scratch::create(prefix).map_err(|e| e.to_string())?;
            self.root = Some(scratch.0.clone());
            self.scratch = Some(scratch);
        }
        Ok(self
            .root
            .as_deref()
            .unwrap_or_else(|| unreachable!("set above")))
    }

    /// Add an account. Its capability set is chosen by name so that a test can exercise the
    /// planner against a shape rather than against a provider.
    pub fn add_account(&mut self, name: &str, shape: &str) -> Result<(), String> {
        let capabilities = shape_named(shape)?;
        self.create_account(name, capabilities, shape, None)?;
        Ok(())
    }

    fn create_account(
        &mut self,
        name: &str,
        capabilities: Capabilities,
        shape: &str,
        identity: Option<AccountId>,
    ) -> Result<AccountId, String> {
        if self.label_taken(name) {
            return Err(format!("account `{name}` already exists"));
        }
        // D-89: the identity is Sift's own, assigned when the account is added, and
        // independent of address and provider. Re-adding is a new account.
        //
        // Where a container is open the registry assigns it — 128 random bits, with an ordinal
        // that is monotonic and never reclaimed — and the files are **sealed**. Without one,
        // this is the scratch mode the harness runs in: a sequential identity in a temporary
        // directory that nothing outlives.
        let (id, ordinal, root, store) = match self.container.as_mut() {
            Some(container) => {
                let registered = match identity {
                    Some(id) => container.register_as(id, shape, name)?,
                    None => container.register(shape, name)?,
                };
                let root = container.root().to_path_buf();
                let owner = container::account_secret(&self.credentials, registered.id)?;
                let paths = AccountPaths::under(&root, registered.id);
                let store = Account::open_sealed(&paths, registered.id, &owner)
                    .map_err(|e| e.to_string())?;
                (registered.id, registered.ordinal, root, store)
            }
            None => {
                let id = identity
                    .unwrap_or_else(|| AccountId::from_u128(u128::from(self.next_ordinal) + 1));
                let ordinal = AccountOrdinal::new(self.next_ordinal);
                let root = self.root();
                let paths = AccountPaths::under(&root, id);
                let store = Account::open(&paths, id).map_err(|e| e.to_string())?;
                (id, ordinal, root, store)
            }
        };
        self.next_ordinal = self.next_ordinal.max(ordinal.get().saturating_add(1));
        let _ = root;

        // A real account row and a real inbox, so that ingest writes through the same schema
        // a shell would read. A harness that kept its messages in a map would be a mock, and
        // would prove nothing about the store.
        store
            .store
            .execute(
                "INSERT INTO account (id, ordinal, display_name, capabilities)
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![
                    id.as_u128().to_be_bytes().to_vec(),
                    i64::from(ordinal.get()),
                    name,
                    capabilities.encode().into_bytes()
                ],
            )
            .map_err(|e| e.to_string())?;
        // A shape account has no provider to enumerate folders, so it is given the one it
        // needs. **An account with an adapter is not**: D-83 assigns local identity on first
        // discovery, and pre-seeding a folder here would give the enumeration a row it did
        // not create and a remote identifier it did not choose.
        //
        // The test is whether this is a *shape*, not whether it is the literal `"provider"`.
        // It was the latter, and the recorded corpus getting a kind of its own immediately
        // put a phantom inbox in front of an adapter that enumerates four folders — which the
        // harness's own session test caught. A second provider's kind would have done the same.
        if shape_named(shape).is_ok() {
            store
                .store
                .execute(
                    "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                     VALUES (1, 'INBOX', 'Inbox', 'Inbox', 1)",
                    [],
                )
                .map_err(|e| e.to_string())?;
        }

        self.accounts.insert(
            name.to_owned(),
            OpenAccount {
                id,
                kind: shape.to_owned(),
                capabilities,
                store,
                queue: Queue::new(),
                ids: LocalIdGenerator::new(ordinal),
                adapter: None,
                lent: false,
                needs_authentication: false,
                unreachable: false,
                credentials_unavailable: false,
                server_unreachable: None,
                transport_failures: 0,
                access_refused: None,
                last_synced: None,
                // Read-only until somebody says otherwise. The safe state is the default,
                // and it is the default at construction rather than at a call site that
                // could be forgotten.
                writes_enabled: false,
                flush_not_before: None,
                rechecked: None,
                polled: None,
                poll_wait: crate::reach::AnswerWait::default(),
                flush_wait: crate::reach::AnswerWait::default(),
                not_before: None,
                went_unanswered: false,
                poll_timer: None,
                address: None,
                server: None,
                fresh_password: None,
                subjects: BTreeMap::new(),
                corrected: std::collections::BTreeSet::new(),
                envelope_evictions: 0,
            },
        );

        // FR-23: the per-folder rule is *inherited from the installation default at account
        // creation* — recorded now, so that changing the default later changes what new
        // accounts start with and leaves this one as it was added. Without a container there
        // is nowhere to record it, and the account reads the default live instead.
        //
        // A refused write is not a refused account: an account with no recorded rule reads the
        // default, which at this moment is the same rule.
        let inherited = self.default_notification_rule().as_text();
        if let Some(container) = self.container.as_mut() {
            let _ = container.set_account_setting(id, settings::FOLDER_RULES, &inherited);
        }
        Ok(id)
    }
}
