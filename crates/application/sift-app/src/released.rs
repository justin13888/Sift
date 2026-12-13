//! Account work that waits on a provider or on the credential store, split so that wait is
//! made with the application let go of (#271).
//!
//! Four operations used to run whole under the session: a browser sign-in's token exchange and
//! mailbox-address lookup, a new password's write to the credential store, an account's
//! erasure, and the reconnect that rebuilds an adapter for an account the last run left behind.
//! A shell's loop waited for each — the first three because the boundary ran them inside the
//! call that asked, the last because it held the session every gesture on the loop takes.
//!
//! Each is now three steps, as a flush and a mid-run refresh already were (D-122): a **held**
//! step that reads and decides, a **released** step that makes the round trip or touches the
//! credential store or the disk, and a **held** step that records what came of it. The
//! released step carries what it needs — a handle on the credential store, a bound transport,
//! the adapter constructor — so it reaches nothing the session protects, and it fails a debug
//! build where it is made on the shell's loop.
//!
//! The one-call forms ([`App::complete_authorization`], [`App::set_password`],
//! [`App::forget_account`], [`App::reconnect`]) are the same steps through the application
//! held outright, for the harness and the tests.

use crate::{
    App, BearerConnect, Credentials, Forgotten, Live, Locked, REPLAYED_KIND, Revocation,
    UNREACHABLE, Unreached, authorize, container, diagnostics, shape_named, takes_password,
};
use sift_credentials::store::CredentialStore as _;
use sift_foundation::identity::AccountId;
use sift_foundation::shell_loop::assert_off;
use std::path::PathBuf;

// ── A browser sign-in, completed ───────────────────────────────────────────────────────────

/// A browser sign-in whose callback matched its flow, ready to redeem its code — the first
/// held step's answer.
///
/// **Holds the code and the PKCE verifier**, inside the request it will send, so it has no
/// `Debug` that prints them.
pub struct Completion {
    name: String,
    kind: sift_registry::ProviderKind,
    descriptor: &'static sift_registry::Descriptor,
    identity: AccountId,
    completing: sift_credentials::oauth::Completing,
    transport: Box<dyn sift_provider::transport::Transport + Send>,
    tokens: Credentials,
    bearer: BearerConnect,
}

impl std::fmt::Debug for Completion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Completion")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// What the token endpoint granted, stored, with the adapter it reaches the mailbox through —
/// the released step's answer, waiting for the account to be created.
pub struct Exchanged {
    name: String,
    kind: sift_registry::ProviderKind,
    identity: AccountId,
    adapter: Live,
    address: Option<String>,
    tokens: Credentials,
}

impl std::fmt::Debug for Exchanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Exchanged")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Completion {
    /// The released step: redeem the code, store the pair under the identity drawn for the
    /// account, build its adapter, and ask the mailbox's address (D-89).
    ///
    /// A pair that was stored and then could not be used is erased again, so nothing is left
    /// in the credential store for an account that was never created.
    ///
    /// # Errors
    /// The token endpoint could not be reached or did not grant, the credential store refused,
    /// or the adapter could not be built.
    ///
    /// # Panics
    /// In a debug build, on the shell's loop (#262).
    pub fn exchange(self) -> Result<Exchanged, String> {
        assert_off("a sign-in's token exchange");
        let Self {
            name,
            kind,
            descriptor,
            identity,
            completing,
            mut transport,
            tokens,
            bearer,
        } = self;
        let answer = completing.exchange(&mut *transport);
        let pair = completing
            .finish(&tokens, identity, answer)
            .map_err(|e| e.to_string())?;
        let adapter = match bearer(descriptor, &pair.access) {
            Ok(adapter) => adapter,
            Err(why) => {
                let _ = tokens.erase(identity);
                return Err(why);
            }
        };
        // Read here, once — this is the sign-in, and the adapter has just been handed its first
        // token. A provider that cannot say leaves it unknown rather than failing a sign-in that
        // has already succeeded.
        let address = adapter.mailbox_address().ok().flatten();
        Ok(Exchanged {
            name,
            kind,
            identity,
            adapter,
            address,
            tokens,
        })
    }
}

impl App {
    /// The first held step of a browser sign-in's completion: refuse what was always going to
    /// be refused, draw the account's identity, and spend the flow the callback matches.
    ///
    /// # Errors
    /// The kind does not authorize, the label is taken, the token endpoint has no transport,
    /// or the callback matches no flow in progress or carries a refusal.
    pub fn begin_completion(
        &mut self,
        name: &str,
        kind: sift_registry::ProviderKind,
        client_id: &str,
        callback: &str,
        now_millis: u64,
    ) -> Result<Completion, String> {
        let descriptor = sift_registry::by_id(kind.as_str())
            .ok_or_else(|| format!("no such provider: {kind}"))?;
        let registration = authorize::registration(kind, client_id)?;
        // Before anything is spent or stored, so a refusal that was always going to happen
        // spends nothing.
        if self.accounts.contains_key(name) {
            return Err(format!("an account named `{name}` already exists"));
        }
        let identity = self.draw_identity();
        let transport = (self.token_transport)(&registration.profile.token.host)?;
        let completing = self
            .broker
            .begin_complete(&registration, callback, now_millis)
            .map_err(|e| e.to_string())?;
        Ok(Completion {
            name: name.to_owned(),
            kind,
            descriptor,
            identity,
            completing,
            transport,
            tokens: self.broker.store().clone(),
            bearer: self.bearer.clone(),
        })
    }

    /// The last held step: create the account under the identity its pair was stored under.
    ///
    /// # Errors
    /// The label was taken meanwhile, or the account could not be created. The pair is then
    /// the caller's to erase, with the application let go of — see [`Abandoned::erase`].
    fn finish_completion(&mut self, exchanged: Exchanged) -> Result<AccountId, Abandoned> {
        let Exchanged {
            name,
            kind,
            identity,
            adapter,
            address,
            tokens,
        } = exchanged;
        match self.add_account_of_kind_as(Some(identity), &name, adapter, kind.as_str()) {
            Ok(id) => {
                self.record_address(&name, id, address);
                Ok(id)
            }
            Err(why) => Err(Abandoned {
                why,
                identity,
                tokens,
            }),
        }
    }

    /// D-88's sign-in, finished, through a [`Locked`] — held only for the two store steps,
    /// and let go of across the token exchange, the credential store's writes and the address
    /// lookup (#271).
    ///
    /// # Errors
    /// What [`App::begin_completion`] refuses, what [`Completion::exchange`] could not do, or
    /// the account could not be created.
    pub fn complete_authorization_held<L: Locked + ?Sized>(
        lock: &mut L,
        name: &str,
        kind: sift_registry::ProviderKind,
        client_id: &str,
        callback: &str,
        now_millis: u64,
    ) -> Result<AccountId, String> {
        let completion = lock
            .with(|app| app.begin_completion(name, kind, client_id, callback, now_millis))
            .ok_or(UNREACHABLE)??;
        let exchanged = completion.exchange()?;
        lock.with(|app| app.finish_completion(exchanged))
            .ok_or(UNREACHABLE)?
            .map_err(Abandoned::erase)
    }
}

/// A sign-in whose pair was stored and whose account could not be created.
struct Abandoned {
    why: String,
    identity: AccountId,
    tokens: Credentials,
}

impl Abandoned {
    /// Erase the pair nothing will ever read — FR-4's erasure enumerates accounts that exist —
    /// and say why the account was not created.
    fn erase(self) -> String {
        let _ = self.tokens.erase(self.identity);
        self.why
    }
}

// ── A new password ─────────────────────────────────────────────────────────────────────────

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

// ── An account, erased ─────────────────────────────────────────────────────────────────────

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

// ── A reconnect ────────────────────────────────────────────────────────────────────────────

/// How a restored account's adapter is rebuilt, decided under the hold — the first held
/// step's answer. The account is marked lent until the last step, so no other job reconnects
/// it or lends it meanwhile.
pub(crate) struct Reconnecting {
    name: String,
    id: AccountId,
    how: How,
}

enum How {
    /// FR-1's server account: its password is read from the credential store, and nothing is
    /// sent until the job that asked for the adapter uses it.
    Password {
        descriptor: &'static sift_registry::Descriptor,
        server: container::Server,
        store: Credentials,
    },
    /// A token account: D-88's refresh, its single-flight slot already claimed.
    Token {
        descriptor: &'static sift_registry::Descriptor,
        registration: Box<sift_credentials::oauth::Registration>,
        transport: Box<dyn sift_provider::transport::Transport + Send>,
        tokens: Credentials,
        bearer: BearerConnect,
    },
}

/// What the released step came to.
pub(crate) struct Reconnected {
    id: AccountId,
    /// Whether the broker's single-flight slot is to be given back.
    claimed: bool,
    adapter: Result<Live, Unreached>,
    /// A refresh that did not produce a pair, for NFR-55's log and D-88's latch.
    refresh: Option<sift_credentials::oauth::AuthError>,
    /// A refresh that did.
    renewed: bool,
}

impl Reconnecting {
    /// The released step: read the stored credential, refresh where the account has a token,
    /// and build the adapter.
    ///
    /// # Panics
    /// In a debug build, on the shell's loop (#262).
    pub(crate) fn reach(self) -> Reconnected {
        use diagnostics::Skip;
        assert_off("a reconnect");
        let unreached = |skip: Skip, why: String| Unreached { skip, why };
        let id = self.id;
        let name = self.name;
        match self.how {
            How::Password {
                descriptor,
                server,
                store,
            } => {
                // The store `add_password_account` wrote it to: a password is not a token, so
                // the broker has no part in it.
                let adapter = match store.read(id, sift_credentials::store::Item::Password) {
                    Ok(password) => descriptor
                        .connect_to_server(&server.address, &server.username, &password)
                        .map_err(|why| unreached(Skip::Connect, why)),
                    // FR-2's prompt is what asks for it, and it is raised by this state: without
                    // it the account could only be removed.
                    Err(sift_credentials::store::StoreError::NotFound) => Err(unreached(
                        Skip::NoCredentials,
                        format!(
                            "`{name}` has no stored password, so it cannot be reached. Enter \
                             its password again."
                        ),
                    )),
                    Err(e) => Err(unreached(Skip::CredentialStore, e.to_string())),
                };
                Reconnected {
                    id,
                    claimed: false,
                    adapter,
                    refresh: None,
                    renewed: false,
                }
            }
            How::Token {
                descriptor,
                registration,
                mut transport,
                tokens,
                bearer,
            } => {
                use sift_credentials::oauth::AuthError;
                // A container written before the corpus had a kind of its own records a fixture
                // account as a provider. It has no credentials, and reading them first is what
                // turns that into a sentence naming the account rather than a store error
                // naming an item.
                let refreshing = match sift_credentials::oauth::Refreshing::prepare(
                    &tokens,
                    &registration,
                    id,
                ) {
                    Ok(refreshing) => refreshing,
                    Err(AuthError::Store(sift_credentials::store::StoreError::NotFound)) => {
                        return Reconnected {
                            id,
                            claimed: true,
                            adapter: Err(unreached(
                                Skip::NoCredentials,
                                format!(
                                    "`{name}` has no stored credentials, so it cannot be \
                                         reached. Remove it and add it again."
                                ),
                            )),
                            refresh: None,
                            renewed: false,
                        };
                    }
                    Err(e) => {
                        return Reconnected {
                            id,
                            claimed: true,
                            adapter: Err(unreached(Skip::CredentialStore, e.to_string())),
                            refresh: None,
                            renewed: false,
                        };
                    }
                };
                let answer = refreshing.exchange(&mut *transport);
                match refreshing.settle(&tokens, answer) {
                    Ok(pair) => Reconnected {
                        id,
                        claimed: true,
                        adapter: bearer(descriptor, &pair.access)
                            .map_err(|why| unreached(Skip::Connect, why)),
                        refresh: None,
                        renewed: true,
                    },
                    Err(error) => {
                        let skip = match &error {
                            AuthError::Store(sift_credentials::store::StoreError::Unavailable(
                                _,
                            )) => Skip::CredentialStore,
                            _ => Skip::Refresh(diagnostics::refresh_outcome(&error)),
                        };
                        Reconnected {
                            id,
                            claimed: true,
                            adapter: Err(unreached(skip, error.to_string())),
                            refresh: Some(error),
                            renewed: false,
                        }
                    }
                }
            }
        }
    }
}

/// What the first held step of a reconnect decided.
pub(crate) enum Reconnect {
    /// The account has its adapter — or was given one with nothing to wait for.
    Connected,
    /// The rest is a released step.
    Off(Reconnecting),
}

impl App {
    /// The first held step of a reconnect: answer at once where nothing need be waited for,
    /// refuse where nothing could be reached, and otherwise decide how — classified, so no
    /// way of failing to reach an account can leave it reading healthy (see
    /// [`App::reconnect`]).
    ///
    /// # Errors
    /// There is no such account, it is lent, its password was refused, or it cannot be reached
    /// by anything this build has.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn begin_reconnect(&mut self, name: &str) -> Result<Reconnect, Unreached> {
        use diagnostics::Skip;
        let unreached = |skip: Skip, why: String| Unreached { skip, why };
        let gone = |why: String| unreached(Skip::NotAProvider, why);
        let account = self.account(name).map_err(gone)?;
        if account.lent {
            return Err(unreached(
                Skip::Busy,
                format!("`{name}` is already talking to its provider"),
            ));
        }
        if account.adapter.is_some() {
            return Ok(Reconnect::Connected);
        }
        // Not once a minute with a password the server has already refused.
        account
            .may_send(name)
            .map_err(|why| unreached(Skip::PasswordRefused, why))?;
        let kind = account.kind.clone();
        let id = account.id;
        let server = account.server.clone();
        let how = self.plan_reach(name, &kind, server);
        let account = self.account(name).map_err(gone)?;
        match how {
            Ok(Planned::Ready(adapter)) => {
                account.adapter = Some(adapter);
                account.adopt_declared();
                account.unreachable = false;
                account.credentials_unavailable = false;
                Ok(Reconnect::Connected)
            }
            Ok(Planned::Off(how)) => {
                account.lent = true;
                Ok(Reconnect::Off(Reconnecting {
                    name: name.to_owned(),
                    id,
                    how,
                }))
            }
            Err(failed) => {
                self.classify_unreached(id, &failed);
                Err(failed)
            }
        }
    }

    /// The local half of building a restored account's adapter: everything that can be
    /// decided without the credential store or the network.
    fn plan_reach(
        &mut self,
        name: &str,
        kind: &str,
        server: Option<container::Server>,
    ) -> Result<Planned, Unreached> {
        use diagnostics::Skip;
        let unreached = |skip: Skip, why: String| Unreached { skip, why };
        // **Not a `match` over provider names.** The registry column holds the register's
        // opaque kind, and this asks the questions it can answer about it instead. Is it the
        // recorded corpus? Is it one of the capability shapes the planner tests use? Every
        // other value is an account with a provider behind it, resolved through the register —
        // which keeps a real kind out of the arm that reports it as a shape.
        if kind == REPLAYED_KIND {
            return sift_registry::KINDS
                .first()
                .map(|d| Planned::Ready(d.replayed()))
                .ok_or_else(|| {
                    unreached(
                        Skip::UnknownKind,
                        "this build has no provider adapters".to_owned(),
                    )
                });
        }
        if shape_named(kind).is_ok() {
            return Err(unreached(
                Skip::NotAProvider,
                format!("`{name}` is a capability shape rather than an account with a provider"),
            ));
        }
        // **The account's own kind, never the first one registered.** Every step of a
        // refresh — which client, which token endpoint, which adapter — follows from it, and
        // resolving "the first" here sent a second provider's refresh token to the first
        // provider. A row written before the kind was recorded resolves through the register's
        // legacy rule rather than here.
        let descriptor = sift_registry::by_persisted(kind).ok_or_else(|| {
            unreached(
                Skip::UnknownKind,
                format!(
                    "`{name}` was added by a build with a provider this one does not have, so it \
                     cannot be reached"
                ),
            )
        })?;
        let id = self
            .account(name)
            .map_err(|why| unreached(Skip::NotAProvider, why))?
            .id;
        if descriptor.authentication == sift_registry::Authentication::Password {
            // FR-1's server account: no client and no refresh. Its server and user name are
            // the registry's, its password the credential store's.
            let server = server.ok_or_else(|| {
                unreached(
                    Skip::NoServer,
                    format!("`{name}` has no server recorded, so it cannot be reached"),
                )
            })?;
            return Ok(Planned::Off(How::Password {
                descriptor,
                server,
                store: self.credentials.clone(),
            }));
        }
        // The local question first, so a build with no client never reaches the credential
        // store — which on this platform means never prompting for keychain access to answer
        // something already decided.
        let Some(client) = self
            .oauth_client(descriptor.kind.as_str())
            .map(str::to_owned)
        else {
            return Err(unreached(
                Skip::NoClient,
                "this build has no OAuth client configured for this account's provider, so an \
                 account it did not add cannot be reached"
                    .to_owned(),
            ));
        };
        let registration = authorize::registration(descriptor.kind, &client)
            .map_err(|why| unreached(Skip::UnknownKind, why))?;
        let transport = (self.token_transport)(&registration.profile.token.host)
            .map_err(|why| unreached(Skip::TokenTransport, why))?;
        // D-88's third point. A second refresh of this account already out is refused rather
        // than sent, as `Broker::begin_refresh` refuses it.
        if !self.broker.claim_refresh(id) {
            let error = sift_credentials::oauth::AuthError::Failed(
                sift_credentials::refresh::FailureKind::Transport,
            );
            self.diagnose(&diagnostics::refresh_event(id.as_u128(), &error));
            return Err(unreached(
                Skip::Refresh(diagnostics::refresh_outcome(&error)),
                error.to_string(),
            ));
        }
        Ok(Planned::Off(How::Token {
            descriptor,
            registration: Box::new(registration),
            transport,
            tokens: self.broker.store().clone(),
            bearer: self.bearer.clone(),
        }))
    }

    /// D-49's condition from a reconnect that could not reach the account.
    fn classify_unreached(&mut self, id: AccountId, unreached: &Unreached) {
        use diagnostics::Skip;
        let Some(account) = self.by_id(id) else {
            return;
        };
        match unreached.skip {
            Skip::NoCredentials => account.needs_authentication = true,
            Skip::CredentialStore => account.credentials_unavailable = true,
            Skip::NoClient | Skip::UnknownKind | Skip::NoServer => {
                account.unreachable = true;
            }
            _ => {}
        }
    }

    /// The last held step of a reconnect: give the slot back, record what the refresh came
    /// to, and hand the account its adapter — or its condition.
    ///
    /// # Errors
    /// The account could not be reached, or was removed meanwhile.
    pub(crate) fn finish_reconnect(&mut self, reconnected: Reconnected) -> Result<(), Unreached> {
        let Reconnected {
            id,
            claimed,
            adapter,
            refresh,
            renewed,
        } = reconnected;
        if claimed {
            self.broker.release_refresh(id);
        }
        if let Some(error) = &refresh {
            // NFR-55: by kind, before anything else is decided about it.
            self.diagnose(&diagnostics::refresh_event(id.as_u128(), error));
            // **Only a well-formed denial latches.** D-88 makes every other outcome transient,
            // and NFR-34's cascade is what that rule defends: a captive portal answering with a
            // login page is unparseable, not a denial, and treating it as one would ask a
            // person to sign in to every account at once because they joined a hotel network.
            if matches!(error, sift_credentials::oauth::AuthError::Failed(kind)
                if kind.is_non_transient())
                && let Some(account) = self.by_id(id)
            {
                account.needs_authentication = true;
            }
        }
        let Some(account) = self.by_id(id) else {
            // Removed while the credential store or the token endpoint was asked: FR-4 has
            // erased its credentials, and the adapter is dropped with nothing to return to.
            return Err(Unreached {
                skip: diagnostics::Skip::NotAProvider,
                why: "the account was removed while it was being reconnected".to_owned(),
            });
        };
        account.lent = false;
        match adapter {
            Ok(adapter) => {
                // It worked, so whatever it was is over.
                if renewed {
                    account.needs_authentication = false;
                }
                if let Some(password) = account.fresh_password.take() {
                    adapter.present_credential(&password);
                }
                account.adapter = Some(adapter);
                // #275: what it declares replaces what it was restored with, and is kept.
                account.adopt_declared();
                account.unreachable = false;
                account.credentials_unavailable = false;
                Ok(())
            }
            Err(unreached) => {
                self.classify_unreached(id, &unreached);
                Err(unreached)
            }
        }
    }

    /// Rebuild a restored account's adapter through a [`Locked`], let go of across the
    /// credential store and the token endpoint (#271).
    ///
    /// An account that already has its adapter, or is lent, is answered at once — the second
    /// as busy, as `lend` answers it.
    ///
    /// # Errors
    /// The outer error is the application being unreachable; the inner one is the account's,
    /// classified.
    pub(crate) fn reconnect_held<L: Locked + ?Sized>(
        lock: &mut L,
        name: &str,
    ) -> Result<Result<(), Unreached>, &'static str> {
        let begun = lock
            .with(|app| app.begin_reconnect(name))
            .ok_or(UNREACHABLE)?;
        let reconnecting = match begun {
            Ok(Reconnect::Connected) => return Ok(Ok(())),
            Ok(Reconnect::Off(reconnecting)) => reconnecting,
            Err(unreached) => return Ok(Err(unreached)),
        };
        let reconnected = reconnecting.reach();
        lock.with(|app| app.finish_reconnect(reconnected))
            .ok_or(UNREACHABLE)
    }
}

/// What [`App::plan_reach`] decided.
enum Planned {
    /// An adapter with nothing behind it to wait for — the recorded corpus.
    Ready(Live),
    Off(How),
}
