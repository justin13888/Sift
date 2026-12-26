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

mod broker;
mod complete;
mod refresh;

pub use broker::*;
pub use complete::*;
pub use refresh::*;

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
        TransportError::ServerError { .. } => FailureKind::ServerError,
        other => FailureKind::Transport(other.reason()),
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

/// The pair to present, read from `store` — [`Broker::usable`] for a caller holding the
/// store and not the broker (#271).
///
/// A superseded token stands in only for one that is **gone**. For one the store refused to
/// read (#445) it would be presented as though it were current, and a provider that rotates has
/// already spent it.
///
/// # Errors
/// See [`AuthError`].
pub fn usable<S: CredentialStore + ?Sized>(
    store: &S,
    account: AccountId,
) -> Result<Pair, AuthError> {
    let read = |current, superseded| match store.read(account, current) {
        Err(StoreError::NotFound) => store.read(account, superseded),
        answered => answered,
    };
    Ok(Pair {
        access: read(Item::Access, Item::SupersededAccess)?,
        refresh: read(Item::Refresh, Item::SupersededRefresh)?,
    })
}

/// D-88's fourth point: **the write precedes the use, and the previous pair is kept.**
///
/// The failure it prevents is total. Against a provider that rotates refresh tokens, a crash
/// between receiving a new pair and successfully using it would leave the account with a
/// token the provider has already invalidated and no way back — the user's only recovery
/// being to re-add the account.
///
/// # Errors
/// [`AuthError::Store`] where the credential store refused — the previous pair's reading too,
/// because a pair that cannot be read cannot be kept. Nothing is written then.
pub fn store_pair<S: CredentialStore + ?Sized>(
    store: &S,
    account: AccountId,
    pair: &Pair,
) -> Result<(), AuthError> {
    let previous = |item| match store.read(account, item) {
        Ok(token) => Ok(Some(token)),
        Err(StoreError::NotFound) => Ok(None),
        Err(refused) => Err(refused),
    };
    let access = previous(Item::Access)?;
    let refresh = previous(Item::Refresh)?;
    if let Some(access) = access {
        store.write(account, Item::SupersededAccess, &access)?;
    }
    if let Some(refresh) = refresh {
        store.write(account, Item::SupersededRefresh, &refresh)?;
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
mod tests;
