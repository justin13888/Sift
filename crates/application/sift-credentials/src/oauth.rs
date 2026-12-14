//! The authorization flow, driven — D-88 and D-36 in one place.
//!
//! # Why this is here and not in the adapter
//!
//! The adapter declares its endpoints and its scope set as data
//! ([`OAuthProfile`](sift_provider::oauth::OAuthProfile)); this runs the flow against them.
//! Four rules would otherwise exist four times and differ four ways: single-flight refresh,
//! write-before-use, the failure classifier, and the refusal to begin a flow whose callback
//! has nowhere to arrive.
//!
//! # The five points of D-88, and where each one is
//!
//! 1. **A public client with PKCE and no embedded secret.** In
//!    [`sift_provider::oauth`], because the request bodies are built there and a reviewer
//!    checking for a client secret should have one place to look.
//! 2. **A permanent minimum scope set, with none requested for sending and none wider than
//!    the minimum.** Declared by the adapter, and checked here by [`begin`] before the user
//!    is sent anywhere. Where the minimum itself can send, the adapter's committed endpoint
//!    list is the check instead.
//! 3. **Single-flight refresh per account.** [`Broker::refresh`], over
//!    [`SingleFlight`](crate::refresh::SingleFlight).
//! 4. **Write before use, retaining the previous pair.** [`Broker::store_pair`], and the
//!    credential store's four-item set is what makes it survive a crash.
//! 5. **A refresh failure is non-transient only on a well-formed provider denial.**
//!    [`classify`], over the answer parser in [`sift_provider::oauth`].

use crate::flow::{Flows, InFlight, may_begin};
use crate::refresh::{FailureKind, Pair, SingleFlight};
use crate::store::{CredentialStore, Item, StoreError};
use sift_foundation::identity::AccountId;
use sift_provider::oauth::{
    self, OAuthProfile, Pkce, TokenAnswer, authorization_url, exchange_body, granted_covers,
    refresh_body,
};
use sift_provider::transport::{Request, Transport, TransportError};

/// Why an authorization or a refresh did not produce a usable pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    /// The callback scheme is not registered, so the flow has nowhere to return to.
    ///
    /// Checked **before** a flow starts, per D-36 — discovering it afterwards means the user
    /// has already been sent to a browser and returned to nothing.
    NoCallbackRegistration,
    /// The profile asks for a scope named for sending, or one the adapter declared as adding
    /// a submission path over the minimum.
    ///
    /// D-88's check against scopes wider than the minimum for read, search and FR-13. This
    /// refuses to *begin*: a granted submission capability beyond the minimum is an outbound
    /// message path whether or not any code calls it. It does not prove the grant cannot
    /// send; where the minimum itself can, no-send rests on the adapter's endpoint list.
    ScopeWouldAuthorizeSending,
    /// The callback matched no flow in progress.
    ///
    /// **Discarded without comment** rather than reported: the registered scheme is one of
    /// only two local attack surfaces Sift has, and any process running as the user can
    /// invoke it. Reporting an unmatched callback would turn that into a way to make Sift
    /// say things.
    NoSuchFlow,
    /// The user declined, or the provider did.
    Declined(String),
    /// The provider granted less than was asked for.
    NarrowerThanAsked { granted: String },
    /// It did not work, and the classification says what that means.
    Failed(FailureKind),
    /// The credential store refused. D-71: a security absence refuses.
    Store(StoreError),
    /// Randomness was unavailable, so PKCE would prove nothing.
    NoEntropy,
}

impl core::fmt::Display for AuthError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoCallbackRegistration => {
                write!(f, "the callback scheme is not registered with the system")
            }
            Self::ScopeWouldAuthorizeSending => write!(
                f,
                "the scope set would authorize sending, which this product does not do"
            ),
            Self::NoSuchFlow => write!(f, "no authorization is in progress"),
            Self::Declined(why) => write!(f, "authorization was declined: {why}"),
            Self::NarrowerThanAsked { granted } => {
                write!(f, "the provider granted only `{granted}`")
            }
            Self::Failed(kind) => write!(f, "the token exchange failed: {kind:?}"),
            Self::Store(e) => write!(f, "{e}"),
            Self::NoEntropy => write!(f, "the platform's randomness was unavailable"),
        }
    }
}

impl std::error::Error for AuthError {}

impl From<StoreError> for AuthError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// Classify what came back from the token endpoint — D-88's fifth point.
#[must_use]
pub fn classify(answer: &TokenAnswer) -> FailureKind {
    match answer {
        // Only this. Everything else is transient, because the alternative is worse in a way
        // users experience directly.
        TokenAnswer::GrantDenied { .. } => FailureKind::ProviderDeniedTheGrant,
        TokenAnswer::Refused { .. } => FailureKind::ServerError,
        TokenAnswer::Unparseable => FailureKind::Unparseable,
        TokenAnswer::Granted(_) => FailureKind::ServerError,
    }
}

fn classify_transport(error: &TransportError) -> FailureKind {
    match error {
        TransportError::Throttled { .. } => FailureKind::Throttled,
        TransportError::Unknown => FailureKind::Timeout,
        TransportError::ServerError { .. } => FailureKind::ServerError,
        _ => FailureKind::Transport,
    }
}

/// What revoking a grant at the provider came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revoked {
    /// The provider accepted the revocation.
    Accepted,
    /// The profile declares no revocation endpoint, so nothing was sent. Not a failure: some
    /// platforms offer a public client no way to revoke its own grant, and FR-4's erasure is
    /// local and complete without it.
    NoEndpoint,
}

/// FR-4's best-effort revocation of a grant at the provider — **after** local erasure, and
/// never in its way.
///
/// A free function rather than a broker method, because by the time it runs the credential
/// store holds nothing for the account: the token was read out before the erasure, and this is
/// the one use it is put to. `transport` is bound to the revocation endpoint's host by the
/// caller, as it is for a refresh.
///
/// # Errors
/// [`AuthError::Failed`] where the request did not reach the provider or the provider refused
/// it. The caller reports it and does nothing else — the account is already gone here.
pub fn revoke<T: Transport>(
    transport: &mut T,
    profile: &OAuthProfile,
    token: &str,
) -> Result<Revoked, AuthError> {
    let Some(endpoint) = &profile.revoke else {
        return Ok(Revoked::NoEndpoint);
    };
    let body = oauth::revoke_body(token);
    let request = Request::new("POST", &endpoint.path)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body.as_bytes());
    match transport.exchange(&request) {
        // RFC 7009 §2.2: 200 whether or not the token was valid, so a token the provider had
        // already invalidated is a success rather than something to retry.
        Ok(response) if (200..300).contains(&response.status) => Ok(Revoked::Accepted),
        Ok(response) => Err(AuthError::Failed(classify(&oauth::read_token_answer(
            response.status,
            &response.body,
        )))),
        Err(e) => Err(AuthError::Failed(classify_transport(&e))),
    }
}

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

/// A refresh begun by [`Broker::begin_refresh`] and not yet finished: the request to send, and
/// the account whose single-flight slot it holds.
///
/// **Holds the refresh token**, because the request body is made of it — so it has no
/// `Debug` that prints it, and lives only for the one round trip.
pub struct Refreshing {
    account: AccountId,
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
        let Self {
            account,
            held_refresh,
            ..
        } = self;
        answer.and_then(|answer| {
            let TokenAnswer::Granted(grant) = answer else {
                return Err(AuthError::Failed(classify(&answer)));
            };
            let pair = Pair {
                access: grant.access,
                // A provider that does not rotate returns no new refresh token, and the one
                // held is still good. Treating the absence as a loss would break the account.
                refresh: grant.refresh.unwrap_or(held_refresh),
            };
            store_pair(store, account, &pair)?;
            Ok(pair)
        })
    }
}

/// An authorization begun by [`Broker::begin_complete`] and not yet finished: the request
/// that redeems the callback's code.
///
/// **Holds the code and the PKCE verifier**, because the request body is made of them — so it
/// has no `Debug` that prints them, and lives only for the one round trip.
pub struct Completing {
    profile: OAuthProfile,
    body: String,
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

/// The pair to present, read from `store` — [`Broker::usable`] for a caller holding the
/// store and not the broker (#271).
///
/// # Errors
/// See [`AuthError`].
pub fn usable<S: CredentialStore + ?Sized>(
    store: &S,
    account: AccountId,
) -> Result<Pair, AuthError> {
    let access = store
        .read(account, Item::Access)
        .or_else(|_| store.read(account, Item::SupersededAccess))?;
    let refresh = store
        .read(account, Item::Refresh)
        .or_else(|_| store.read(account, Item::SupersededRefresh))?;
    Ok(Pair { access, refresh })
}

/// D-88's fourth point: **the write precedes the use, and the previous pair is kept.**
///
/// The failure it prevents is total. Against a provider that rotates refresh tokens, a crash
/// between receiving a new pair and successfully using it would leave the account with a
/// token the provider has already invalidated and no way back — the user's only recovery
/// being to re-add the account.
///
/// # Errors
/// [`AuthError::Store`] where the credential store refused.
pub fn store_pair<S: CredentialStore + ?Sized>(
    store: &S,
    account: AccountId,
    pair: &Pair,
) -> Result<(), AuthError> {
    if let Ok(previous) = store.read(account, Item::Access) {
        store.write(account, Item::SupersededAccess, &previous)?;
    }
    if let Ok(previous) = store.read(account, Item::Refresh) {
        store.write(account, Item::SupersededRefresh, &previous)?;
    }
    store.write(account, Item::Access, &pair.access)?;
    store.write(account, Item::Refresh, &pair.refresh)?;
    Ok(())
}

fn post_token<T: Transport + ?Sized>(
    transport: &mut T,
    profile: &OAuthProfile,
    body: &[u8],
) -> Result<TokenAnswer, AuthError> {
    let request = Request::new("POST", &profile.token.path)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("accept", "application/json")
        .body(body);
    match transport.exchange(&request) {
        Ok(response) => Ok(oauth::read_token_answer(response.status, &response.body)),
        Err(e) => Err(AuthError::Failed(classify_transport(&e))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_provider::oauth::Endpoint;
    use sift_provider::transport::{Replay, Response};
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// A store that keeps items in memory, so the flow can be tested without a keychain.
    ///
    /// **Not a substitute for the platform store** — it exists only here, and the real one
    /// has its own round-trip test against the platform.
    #[derive(Debug, Default)]
    struct InMemory(RefCell<BTreeMap<String, String>>);

    impl CredentialStore for InMemory {
        fn write(&self, a: AccountId, i: Item, secret: &str) -> Result<(), StoreError> {
            self.0
                .borrow_mut()
                .insert(crate::store::key_for(a, i), secret.to_owned());
            Ok(())
        }
        fn read(&self, a: AccountId, i: Item) -> Result<String, StoreError> {
            self.0
                .borrow()
                .get(&crate::store::key_for(a, i))
                .cloned()
                .ok_or(StoreError::NotFound)
        }
        fn delete(&self, a: AccountId, i: Item) -> Result<(), StoreError> {
            self.0.borrow_mut().remove(&crate::store::key_for(a, i));
            Ok(())
        }
    }

    fn profile() -> OAuthProfile {
        OAuthProfile {
            authorize: Endpoint::new("auth.example.test", "/authorize"),
            token: Endpoint::new("token.example.test", "/token"),
            revoke: None,
            scopes: vec!["read".into(), "modify".into()],
            authorize_parameters: vec![],
            sending_scopes: vec!["https://mail.example.test/".into()],
        }
    }

    fn broker() -> Broker<InMemory> {
        Broker::new(InMemory::default())
    }

    fn registration() -> Registration {
        Registration {
            profile: profile(),
            client_id: "c".into(),
            redirect_uri: "net.example:/cb".into(),
        }
    }

    fn account() -> AccountId {
        AccountId::from_u128(1)
    }

    fn granting(body: &str) -> Replay {
        let mut r = Replay::new();
        r.on("POST", "/token", body.as_bytes());
        r
    }

    fn state_of(url: &str) -> String {
        oauth::callback_parameter(url, "state").expect("no state in the authorization url")
    }

    #[test]
    fn an_authorization_does_not_begin_without_somewhere_to_return_to() {
        // D-36, checked before the user is sent to a browser rather than after they come
        // back to nothing.
        let mut b = broker();
        assert_eq!(
            b.begin(&registration(), false, 0),
            Err(AuthError::NoCallbackRegistration)
        );
        assert_eq!(b.flows_in_progress(), 0);
    }

    #[test]
    fn an_authorization_that_would_ask_for_a_sending_scope_never_starts() {
        // D-88's check against scopes wider than the minimum, made before the user is sent
        // to a browser. It refuses a sending scope; it does not prove the minimum cannot send.
        let mut sending = registration();
        sending
            .profile
            .scopes
            .push("https://mail.example.test/".into());
        let mut b = broker();
        assert_eq!(
            b.begin(&sending, true, 0),
            Err(AuthError::ScopeWouldAuthorizeSending)
        );
    }

    #[test]
    fn a_completed_flow_stores_the_pair_before_anything_uses_it() {
        // D-88's fourth point. The write precedes the use.
        let mut b = broker();
        let url = b.begin(&registration(), true, 0).unwrap();
        let mut t = granting(r#"{"access_token":"at","refresh_token":"rt","scope":"read modify"}"#);
        let pair = b
            .complete(
                &mut t,
                &registration(),
                account(),
                &format!("net.example:/cb?state={}&code=abc", state_of(&url)),
                0,
            )
            .unwrap();
        assert_eq!(pair.access, "at");
        assert_eq!(b.store().read(account(), Item::Access).unwrap(), "at");
        assert_eq!(b.store().read(account(), Item::Refresh).unwrap(), "rt");
    }

    #[test]
    fn the_exchange_sends_the_verifier_that_matches_the_challenge_and_no_secret() {
        let mut b = broker();
        let url = b.begin(&registration(), true, 0).unwrap();
        let challenge = oauth::callback_parameter(&url, "code_challenge").unwrap();
        let mut t = granting(r#"{"access_token":"at","refresh_token":"rt"}"#);
        b.complete(
            &mut t,
            &registration(),
            account(),
            &format!("net.example:/cb?state={}&code=abc", state_of(&url)),
            0,
        )
        .unwrap();
        let sent = String::from_utf8(t.bodies[0].clone()).unwrap();
        let verifier = sent
            .split('&')
            .find_map(|f| f.strip_prefix("code_verifier="))
            .expect("no verifier was sent");
        assert!(
            !sent.contains("client_secret"),
            "a public client sent a secret"
        );
        // The verifier's own challenge is the one the browser was given. Without this the
        // exchange could send any verifier at all and the test would still pass.
        assert_eq!(
            oauth::base64url(&sha256(verifier.as_bytes())),
            challenge,
            "the verifier does not match the challenge the user authorized against"
        );
    }

    fn sha256(bytes: &[u8]) -> [u8; 32] {
        use sha2::Digest as _;
        sha2::Sha256::digest(bytes).into()
    }

    #[test]
    fn a_forged_callback_is_discarded_and_does_not_disturb_the_real_flow() {
        // Any process running as the user can invoke the registered scheme.
        let mut b = broker();
        let _ = b.begin(&registration(), true, 0).unwrap();
        let mut t = granting(r#"{"access_token":"at"}"#);
        assert_eq!(
            b.complete(
                &mut t,
                &registration(),
                account(),
                "net.example:/cb?state=forged&code=abc",
                0,
            ),
            Err(AuthError::NoSuchFlow)
        );
        assert_eq!(b.flows_in_progress(), 1, "the real flow was disturbed");
        assert!(
            t.performed.is_empty(),
            "a forged callback reached the network"
        );
    }

    #[test]
    fn a_user_who_declines_is_told_that_rather_than_shown_a_failure() {
        let mut b = broker();
        let url = b.begin(&registration(), true, 0).unwrap();
        let mut t = granting(r#"{"access_token":"at"}"#);
        assert_eq!(
            b.complete(
                &mut t,
                &registration(),
                account(),
                &format!(
                    "net.example:/cb?error=access_denied&state={}",
                    state_of(&url)
                ),
                0,
            ),
            Err(AuthError::Declined("access_denied".into()))
        );
    }

    #[test]
    fn a_narrower_grant_than_was_asked_for_stops_the_account_being_added() {
        // The scope set is already the minimum. A narrower grant is an account that will
        // fail later in a way nothing connects back to the consent screen.
        let mut b = broker();
        let url = b.begin(&registration(), true, 0).unwrap();
        let mut t = granting(r#"{"access_token":"at","refresh_token":"rt","scope":"read"}"#);
        assert_eq!(
            b.complete(
                &mut t,
                &registration(),
                account(),
                &format!("net.example:/cb?state={}&code=abc", state_of(&url)),
                0,
            ),
            Err(AuthError::NarrowerThanAsked {
                granted: "read".into()
            })
        );
        assert!(
            b.store().read(account(), Item::Access).is_err(),
            "a pair that does not cover the scope set was stored"
        );
    }

    #[test]
    fn a_refresh_keeps_the_previous_pair_until_the_new_one_is_confirmed() {
        let mut b = broker();
        b.store_pair(
            account(),
            &Pair {
                access: "old-at".into(),
                refresh: "old-rt".into(),
            },
        )
        .unwrap();
        let mut t = granting(r#"{"access_token":"new-at","refresh_token":"new-rt"}"#);
        b.refresh(&mut t, &registration(), account()).unwrap();

        assert_eq!(
            b.store().read(account(), Item::SupersededRefresh).unwrap(),
            "old-rt",
            "the previous pair was discarded before the new one proved itself"
        );
        b.confirm(account()).unwrap();
        assert!(b.store().read(account(), Item::SupersededRefresh).is_err());
    }

    #[test]
    fn a_refresh_split_around_its_round_trip_stays_single_flight() {
        // D-122 lets the token endpoint's round trip run with the application let go of, so
        // the slot D-88's third point needs has to span the gap rather than one call.
        let mut b = broker();
        b.store_pair(
            account(),
            &Pair {
                access: "old-at".into(),
                refresh: "old-rt".into(),
            },
        )
        .unwrap();
        let out = b.begin_refresh(&registration(), account()).unwrap();
        assert_eq!(out.host(), "token.example.test");
        assert!(
            !format!("{out:?}").contains("old-rt"),
            "a begun refresh printed its token"
        );
        assert_eq!(
            b.begin_refresh(&registration(), account()).unwrap_err(),
            AuthError::Failed(FailureKind::Transport),
            "a second refresh began while one was out"
        );

        let mut t = granting(r#"{"access_token":"new-at"}"#);
        let answer = out.exchange(&mut t);
        let sent = String::from_utf8(t.bodies[0].clone()).unwrap();
        assert!(sent.contains("refresh_token=old-rt"), "{sent}");
        let pair = b.finish_refresh(out, answer).unwrap();
        assert_eq!(pair.access, "new-at");
        assert_eq!(
            pair.refresh, "old-rt",
            "a non-rotating provider lost the token"
        );
        assert_eq!(b.store().read(account(), Item::Access).unwrap(), "new-at");

        // Finished, whatever the answer, so the next one may begin.
        let again = b.begin_refresh(&registration(), account()).unwrap();
        b.finish_refresh(again, Err(AuthError::Failed(FailureKind::Timeout)))
            .unwrap_err();
        assert!(b.begin_refresh(&registration(), account()).is_ok());
    }

    #[test]
    fn a_refresh_that_cannot_read_its_token_gives_its_slot_back() {
        let mut b = broker();
        assert!(b.begin_refresh(&registration(), account()).is_err());
        b.store_pair(
            account(),
            &Pair {
                access: "at".into(),
                refresh: "rt".into(),
            },
        )
        .unwrap();
        assert!(b.begin_refresh(&registration(), account()).is_ok());
    }

    #[test]
    fn a_provider_that_does_not_rotate_does_not_lose_the_refresh_token() {
        let mut b = broker();
        b.store_pair(
            account(),
            &Pair {
                access: "old-at".into(),
                refresh: "kept-rt".into(),
            },
        )
        .unwrap();
        let mut t = granting(r#"{"access_token":"new-at"}"#);
        let pair = b.refresh(&mut t, &registration(), account()).unwrap();
        assert_eq!(pair.refresh, "kept-rt");
    }

    #[test]
    fn a_captive_portal_does_not_log_the_user_out() {
        // NFR-34's cascade, arriving from the credential store rather than the network. An
        // unparseable answer treated as authoritative prompts for re-authentication on
        // every account at once.
        let mut b = broker();
        b.store_pair(
            account(),
            &Pair {
                access: "at".into(),
                refresh: "rt".into(),
            },
        )
        .unwrap();
        let mut t = Replay::new();
        t.respond(
            "POST",
            "/token",
            Response {
                status: 200,
                headers: vec![],
                body: b"<html>Sign in to the network</html>".to_vec(),
            },
        );
        let outcome = b.refresh(&mut t, &registration(), account());
        assert_eq!(outcome, Err(AuthError::Failed(FailureKind::Unparseable)));
        assert!(!FailureKind::Unparseable.is_non_transient());
        assert_eq!(
            b.store().read(account(), Item::Refresh).unwrap(),
            "rt",
            "a hotel network discarded the account's credentials"
        );
    }

    #[test]
    fn only_a_well_formed_denial_asks_the_user_to_sign_in_again() {
        let mut b = broker();
        b.store_pair(
            account(),
            &Pair {
                access: "at".into(),
                refresh: "rt".into(),
            },
        )
        .unwrap();
        let mut t = Replay::new();
        t.respond(
            "POST",
            "/token",
            Response {
                status: 400,
                headers: vec![],
                body: br#"{"error":"invalid_grant"}"#.to_vec(),
            },
        );
        let Err(AuthError::Failed(kind)) = b.refresh(&mut t, &registration(), account()) else {
            panic!("the refresh did not fail");
        };
        assert!(kind.is_non_transient());
    }

    #[test]
    fn a_throttled_refresh_goes_to_the_scheduler_rather_than_to_the_user() {
        let mut b = broker();
        b.store_pair(
            account(),
            &Pair {
                access: "at".into(),
                refresh: "rt".into(),
            },
        )
        .unwrap();
        let mut t = Replay::new();
        t.on("POST", "/token", b"{}").fail_nth(
            "POST",
            "/token",
            0,
            TransportError::Throttled {
                retry_after_millis: 1000,
            },
        );
        assert_eq!(
            b.refresh(&mut t, &registration(), account()),
            Err(AuthError::Failed(FailureKind::Throttled))
        );
        assert!(!FailureKind::Throttled.is_non_transient());
    }

    #[test]
    fn a_profile_with_no_revocation_endpoint_sends_nothing() {
        let mut t = Replay::new();
        assert_eq!(revoke(&mut t, &profile(), "rt"), Ok(Revoked::NoEndpoint));
        assert!(t.performed.is_empty(), "a revocation reached the network");
    }

    #[test]
    fn a_revocation_posts_the_refresh_token_to_the_declared_endpoint() {
        let mut p = profile();
        p.revoke = Some(Endpoint::new("token.example.test", "/revoke"));
        let mut t = Replay::new();
        t.on("POST", "/revoke", b"");
        assert_eq!(revoke(&mut t, &p, "the-rt"), Ok(Revoked::Accepted));
        let sent = String::from_utf8(t.bodies[0].clone()).unwrap();
        assert!(sent.contains("token=the-rt"), "{sent}");
        assert!(!sent.contains("client_secret"));
    }

    #[test]
    fn a_refused_or_unreachable_revocation_is_reported_rather_than_retried() {
        let mut p = profile();
        p.revoke = Some(Endpoint::new("token.example.test", "/revoke"));
        let mut refused = Replay::new();
        refused.respond(
            "POST",
            "/revoke",
            Response {
                status: 400,
                headers: vec![],
                body: br#"{"error":"invalid_request"}"#.to_vec(),
            },
        );
        assert!(matches!(
            revoke(&mut refused, &p, "rt"),
            Err(AuthError::Failed(_))
        ));
        let mut down = Replay::new();
        down.on("POST", "/revoke", b"")
            .fail_nth("POST", "/revoke", 0, TransportError::Unknown);
        assert!(matches!(
            revoke(&mut down, &p, "rt"),
            Err(AuthError::Failed(_))
        ));
    }

    #[test]
    fn erasure_leaves_nothing_and_says_so_by_enumeration() {
        // FR-4, and the enumeration is what makes the claim checkable rather than hopeful.
        let b = broker();
        b.store_pair(
            account(),
            &Pair {
                access: "at".into(),
                refresh: "rt".into(),
            },
        )
        .unwrap();
        b.store_pair(
            account(),
            &Pair {
                access: "at2".into(),
                refresh: "rt2".into(),
            },
        )
        .unwrap();
        assert_eq!(b.store().remaining(account()).len(), 4);
        b.erase(account()).unwrap();
        assert!(b.store().remaining(account()).is_empty());
    }

    #[test]
    fn erasing_one_account_leaves_another_alone() {
        let b = broker();
        let other = AccountId::from_u128(2);
        for id in [account(), other] {
            b.store_pair(
                id,
                &Pair {
                    access: "at".into(),
                    refresh: "rt".into(),
                },
            )
            .unwrap();
        }
        b.erase(account()).unwrap();
        assert_eq!(b.store().remaining(other).len(), 2);
    }
}
