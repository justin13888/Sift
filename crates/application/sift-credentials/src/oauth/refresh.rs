//! A refresh between its first step and its last.

use super::*;

/// A refresh begun by [`Broker::begin_refresh`] and not yet finished: the request to send, and
/// the account whose single-flight slot it holds.
///
/// **Holds the refresh token**, because the request body is made of it — so it has no
/// `Debug` that prints it, and lives only for the one round trip.
pub struct Refreshing {
    pub(super) account: AccountId,
    profile: OAuthProfile,
    body: String,
    held_refresh: String,
}

impl core::fmt::Debug for Refreshing {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Refreshing")
            .field("account", &self.account)
            .finish_non_exhaustive()
    }
}

impl Refreshing {
    /// The host the token endpoint is on, which the caller binds a transport to.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.profile.token.host
    }

    /// The refresh token this presents, which is what a caller keeping the granted pair has to
    /// know it replaces (#445).
    #[must_use]
    pub fn presented(&self) -> &str {
        &self.held_refresh
    }

    /// The middle step, and the only one that reaches the network: present the refresh token
    /// to the token endpoint. Needs nothing from the broker, so nothing need be held across it.
    ///
    /// # Errors
    /// [`AuthError::Failed`] where the request did not reach the provider; what the provider
    /// answered is read by [`Broker::finish_refresh`].
    pub fn exchange<T: Transport + ?Sized>(
        &self,
        transport: &mut T,
    ) -> Result<TokenAnswer, AuthError> {
        post_token(transport, &self.profile, self.body.as_bytes())
    }
}

impl Refreshing {
    /// Read the pair a refresh presents, for an account whose slot the caller has claimed —
    /// the store's half of [`Broker::begin_refresh`], which a caller can make with the broker
    /// let go of (#271).
    ///
    /// # Errors
    /// Anything reading the held pair can answer.
    pub fn prepare<S: CredentialStore + ?Sized>(
        store: &S,
        registration: &Registration,
        account: AccountId,
    ) -> Result<Self, AuthError> {
        let held = usable(store, account)?;
        Ok(Self {
            account,
            profile: registration.profile.clone(),
            body: refresh_body(&registration.client_id, &held.refresh),
            held_refresh: held.refresh,
        })
    }

    /// Store what was granted, before anything uses it — the store's half of
    /// [`Broker::finish_refresh`]. It does not give the slot back; the caller does.
    ///
    /// # Errors
    /// See [`AuthError`]. Only [`FailureKind::ProviderDeniedTheGrant`] is non-transient.
    pub fn settle<S: CredentialStore + ?Sized>(
        self,
        store: &S,
        answer: Result<TokenAnswer, AuthError>,
    ) -> Result<Pair, AuthError> {
        let account = self.account;
        let pair = self.granted(answer)?;
        store_pair(store, account, &pair)?;
        Ok(pair)
    }

    /// The pair that was granted, **not yet stored** — for a caller that has to know the
    /// account is still there before it stores one (#437).
    ///
    /// # Errors
    /// The request did not reach the provider, or it did not grant a pair.
    pub fn granted(self, answer: Result<TokenAnswer, AuthError>) -> Result<Pair, AuthError> {
        let answer = answer?;
        let TokenAnswer::Granted(grant) = answer else {
            return Err(AuthError::Failed(classify(&answer)));
        };
        Ok(Pair {
            access: grant.access,
            // A provider that does not rotate returns no new refresh token, and the one held
            // is still good. Treating the absence as a loss would break the account.
            refresh: grant.refresh.unwrap_or(self.held_refresh),
        })
    }
}
