//! The broker: one account's registration, and the flows and refreshes run against it.

use super::*;

/// What one account's authorization is against.
///
/// The three travel together because they are meaningless apart: the redirect must be one
/// the client is registered for, and the client must be one the endpoints know. Passing them
/// separately let a caller mix a profile from one account with a client identifier from
/// another, which fails at the provider with a message nobody can act on.
#[derive(Debug, Clone)]
pub struct Registration {
    pub profile: OAuthProfile,
    /// **No client secret.** D-88's first point: a public client with PKCE, because "a
    /// secret shipped through three channels is not a secret".
    pub client_id: String,
    /// D-36's registered URI scheme. Never a loopback address — NFR-24 admits no listening
    /// socket for any purpose.
    pub redirect_uri: String,
}

/// NFR-23's single place. Everything that touches credential material goes through here.
#[derive(Debug)]
pub struct Broker<S: CredentialStore> {
    store: S,
    flows: Flows,
    in_flight: SingleFlight,
}

impl<S: CredentialStore> Broker<S> {
    pub fn new(store: S) -> Self {
        Self {
            store,
            flows: Flows::default(),
            in_flight: SingleFlight::default(),
        }
    }

    #[must_use]
    pub const fn store(&self) -> &S {
        &self.store
    }

    #[must_use]
    pub fn flows_in_progress(&self) -> usize {
        self.flows.in_flight()
    }

    /// Begin an authorization. Returns the address to open in the user's own browser.
    ///
    /// Two refusals happen **before** the user goes anywhere, and both would be discovered
    /// too late otherwise.
    ///
    /// # Errors
    /// See [`AuthError`].
    pub fn begin(
        &mut self,
        registration: &Registration,
        scheme_is_registered: bool,
        now_millis: u64,
    ) -> Result<String, AuthError> {
        if !may_begin(scheme_is_registered) {
            return Err(AuthError::NoCallbackRegistration);
        }
        if registration.profile.authorizes_sending() {
            return Err(AuthError::ScopeWouldAuthorizeSending);
        }
        let pkce = Pkce::generate().map_err(|_| AuthError::NoEntropy)?;
        let state = oauth::state().map_err(|_| AuthError::NoEntropy)?;
        let url = authorization_url(
            &registration.profile,
            &registration.client_id,
            &registration.redirect_uri,
            &state,
            &pkce,
        );
        self.flows.begin(InFlight {
            state,
            verifier: pkce.verifier,
            started_millis: now_millis,
        });
        Ok(url)
    }

    /// Complete an authorization from the address the system handed back.
    ///
    /// [`Broker::begin_complete`], [`Completing::exchange`] and [`Completing::finish`] in one
    /// call, for a caller with nothing to let go of while the token endpoint answers.
    ///
    /// # Errors
    /// See [`AuthError`].
    pub fn complete<T: Transport + ?Sized>(
        &mut self,
        transport: &mut T,
        registration: &Registration,
        account: AccountId,
        callback: &str,
        now_millis: u64,
    ) -> Result<Pair, AuthError> {
        let completing = self.begin_complete(registration, callback, now_millis)?;
        let answer = completing.exchange(transport);
        completing.finish(&self.store, account, answer)
    }

    /// The first of a completion's three steps: match the callback to its flow, spend the
    /// flow, and build the request that redeems its code (#271).
    ///
    /// **Split so the round trip and the credential store's writes can run with nothing else
    /// held** (D-122): only this step touches the broker, and it touches no network and no
    /// store. A callback that matches no flow, or that carries the user's refusal, ends here
    /// with nothing sent.
    ///
    /// # Errors
    /// [`AuthError::NoSuchFlow`] where the callback matches no flow in progress or carries no
    /// code, and [`AuthError::Declined`] where it carries a refusal.
    pub fn begin_complete(
        &mut self,
        registration: &Registration,
        callback: &str,
        now_millis: u64,
    ) -> Result<Completing, AuthError> {
        let state = oauth::callback_parameter(callback, "state").ok_or(AuthError::NoSuchFlow)?;
        let flow = self
            .flows
            .match_callback(&state, now_millis)
            .ok_or(AuthError::NoSuchFlow)?;

        // The user said no, or the provider did. Either way it is a decision rather than a
        // failure, and it must not present as one.
        if let Some(declined) = oauth::callback_parameter(callback, "error") {
            return Err(AuthError::Declined(declined));
        }
        let code = oauth::callback_parameter(callback, "code").ok_or(AuthError::NoSuchFlow)?;

        let body = exchange_body(
            &registration.client_id,
            &registration.redirect_uri,
            &code,
            &flow.verifier,
        );
        Ok(Completing {
            profile: registration.profile.clone(),
            body,
        })
    }

    /// The pair to present, read from the store.
    ///
    /// # Errors
    /// See [`AuthError`].
    pub fn usable(&self, account: AccountId) -> Result<Pair, AuthError> {
        usable(&self.store, account)
    }

    /// Refresh an account's pair — D-88's third and fourth points together.
    ///
    /// [`Broker::begin_refresh`], [`Refreshing::exchange`] and [`Broker::finish_refresh`] in
    /// one call, for a caller with nothing to let go of while the token endpoint answers.
    ///
    /// # Errors
    /// See [`AuthError`].
    pub fn refresh<T: Transport + ?Sized>(
        &mut self,
        transport: &mut T,
        registration: &Registration,
        account: AccountId,
    ) -> Result<Pair, AuthError> {
        let refreshing = self.begin_refresh(registration, account)?;
        let answer = refreshing.exchange(transport);
        self.finish_refresh(refreshing, answer)
    }

    /// The first of a refresh's three steps: take the account's single-flight slot and read
    /// the refresh token to present.
    ///
    /// **Split so the round trip can run with nothing else held** (D-122): the store work is
    /// here and in [`Broker::finish_refresh`], and only [`Refreshing::exchange`] reaches the
    /// network. The slot is held from here until `finish_refresh` is given the answer, so a
    /// second refresh of the account in between is refused rather than sent — D-88's third
    /// point, which a rotating provider punishes by invalidating the grant.
    ///
    /// # Errors
    /// [`AuthError::Failed`] with a transient kind where a refresh of this account is already
    /// out; and anything reading the held pair can answer.
    pub fn begin_refresh(
        &mut self,
        registration: &Registration,
        account: AccountId,
    ) -> Result<Refreshing, AuthError> {
        // Concurrent refusals otherwise produce concurrent refreshes, and against a provider
        // that rotates refresh tokens the second presents a spent token and the grant is
        // invalidated. "The uncoordinated implementation logs the user out by trying too
        // hard."
        if !self.claim_refresh(account) {
            return Err(AuthError::Failed(FailureKind::Transport));
        }
        match Refreshing::prepare(&self.store, registration, account) {
            Ok(refreshing) => Ok(refreshing),
            Err(e) => {
                self.release_refresh(account);
                Err(e)
            }
        }
    }

    /// Take the account's single-flight slot, or answer `false` where a refresh of it is
    /// already out — D-88's third point, without reading anything.
    ///
    /// For a caller that reads the held pair and stores the new one with the broker let go of
    /// (#271): it claims here, prepares with [`Refreshing::prepare`], settles with
    /// [`Refreshing::settle`], and gives the slot back with [`Broker::release_refresh`]
    /// whatever came of it.
    pub fn claim_refresh(&mut self, account: AccountId) -> bool {
        self.in_flight.begin(account.as_u128())
    }

    /// Give back the slot [`Broker::claim_refresh`] took.
    pub fn release_refresh(&mut self, account: AccountId) {
        self.in_flight.finish(account.as_u128());
    }

    /// The last of a refresh's three steps: store what was granted, before anything uses it,
    /// and give the account's single-flight slot back whatever the answer was.
    ///
    /// # Errors
    /// See [`AuthError`]. Only [`FailureKind::ProviderDeniedTheGrant`] is non-transient.
    pub fn finish_refresh(
        &mut self,
        refreshing: Refreshing,
        answer: Result<TokenAnswer, AuthError>,
    ) -> Result<Pair, AuthError> {
        let account = refreshing.account;
        let outcome = refreshing.settle(&self.store, answer);
        self.release_refresh(account);
        outcome
    }

    /// D-88's fourth point: **the write precedes the use, and the previous pair is kept.**
    ///
    /// The failure it prevents is total. Against a provider that rotates refresh tokens, a
    /// crash between receiving a new pair and successfully using it would leave the account
    /// with a token the provider has already invalidated and no way back — the user's only
    /// recovery being to re-add the account.
    ///
    /// # Errors
    /// [`AuthError::Store`] where the credential store refused.
    pub fn store_pair(&self, account: AccountId, pair: &Pair) -> Result<(), AuthError> {
        store_pair(&self.store, account, pair)
    }

    /// The new pair completed a request. The old one can go.
    ///
    /// # Errors
    /// [`AuthError::Store`] where the credential store refused.
    pub fn confirm(&self, account: AccountId) -> Result<(), AuthError> {
        self.store.delete(account, Item::SupersededAccess)?;
        self.store.delete(account, Item::SupersededRefresh)?;
        Ok(())
    }

    /// FR-4: erase every credential this account has, and prove it by enumeration.
    ///
    /// # Errors
    /// [`AuthError::Store`] where the credential store refused.
    pub fn erase(&self, account: AccountId) -> Result<(), AuthError> {
        self.store.erase(account)?;
        Ok(())
    }
}
