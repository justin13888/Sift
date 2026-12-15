//! An authorization between its first step and its last.

use super::*;

/// An authorization begun by [`Broker::begin_complete`] and not yet finished: the request
/// that redeems the callback's code.
///
/// **Holds the code and the PKCE verifier**, because the request body is made of them — so it
/// has no `Debug` that prints them, and lives only for the one round trip.
pub struct Completing {
    pub(super) profile: OAuthProfile,
    pub(super) body: String,
}

impl core::fmt::Debug for Completing {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Completing").finish_non_exhaustive()
    }
}

impl Completing {
    /// The host the token endpoint is on, which the caller binds a transport to.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.profile.token.host
    }

    /// The middle step, and the only one that reaches the network: redeem the code at the
    /// token endpoint. Needs nothing from the broker, so nothing need be held across it.
    ///
    /// # Errors
    /// [`AuthError::Failed`] where the request did not reach the provider; what the provider
    /// answered is read by [`Completing::finish`].
    pub fn exchange<T: Transport + ?Sized>(
        &self,
        transport: &mut T,
    ) -> Result<TokenAnswer, AuthError> {
        post_token(transport, &self.profile, self.body.as_bytes())
    }

    /// The last step: refuse a grant narrower than was asked for, and store the pair under
    /// `account` before anything uses it (D-88's fourth point).
    ///
    /// # Errors
    /// See [`AuthError`].
    pub fn finish<S: CredentialStore + ?Sized>(
        self,
        store: &S,
        account: AccountId,
        answer: Result<TokenAnswer, AuthError>,
    ) -> Result<Pair, AuthError> {
        let answer = answer?;
        let TokenAnswer::Granted(grant) = answer else {
            return Err(AuthError::Failed(classify(&answer)));
        };
        if !granted_covers(&self.profile.scopes, grant.scope.as_deref()) {
            return Err(AuthError::NarrowerThanAsked {
                granted: grant.scope.unwrap_or_default(),
            });
        }
        let pair = Pair {
            access: grant.access,
            refresh: grant.refresh.unwrap_or_default(),
        };
        store_pair(store, account, &pair)?;
        Ok(pair)
    }
}
