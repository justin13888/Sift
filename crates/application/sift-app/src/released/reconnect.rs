//! A reconnect.

use super::*;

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
        /// The constructor the sign-in builds its adapter with, so a reconnect builds the
        /// same one — the register's outside a test, a replay in one.
        connect: crate::signin::ServerConnect,
    },
    /// A token account: D-88's refresh, its single-flight slot already claimed.
    Token {
        descriptor: &'static sift_registry::Descriptor,
        registration: Box<sift_credentials::oauth::Registration>,
        transport: Box<dyn sift_provider::transport::Transport + Send>,
        tokens: Credentials,
        /// Where the pair goes if the account is being removed when it is granted (#437).
        grants: Grants,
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
                connect,
            } => {
                // The store `add_password_account` wrote it to: a password is not a token, so
                // the broker has no part in it.
                let adapter = match store.read(id, sift_credentials::store::Item::Password) {
                    Ok(password) => {
                        connect(descriptor, &server.address, &server.username, &password)
                            .map_err(|why| unreached(Skip::Connect, why))
                    }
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
                grants,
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
                match grants.settle(&tokens, id, refreshing, answer) {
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
                connect: self.server_connect.clone(),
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
            grants: self.grants.clone(),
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
        // One still being removed too: a refusal puts it back (D-147).
        let Some(account) = self.by_id_or_leaving(id) else {
            // Removed while the credential store or the token endpoint was asked: FR-4 has
            // erased its credentials, a pair granted since was not stored (#437), and the
            // adapter is dropped with nothing to return to.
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
                account.unreachable = false;
                account.credentials_unavailable = false;
                // #275: what it declares replaces what it was restored with, and is kept.
                self.adopt_declared_of(id);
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
