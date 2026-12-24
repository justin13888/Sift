//! A browser sign-in, completed.

use super::*;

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
