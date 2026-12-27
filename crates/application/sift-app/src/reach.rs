//! What an exchange with an account's servers says about reaching them: D-49's *server
//! unreachable* and *access refused*, and D-137's waits.

use crate::App;
use sift_credentials::oauth::AuthError;
use sift_credentials::refresh::FailureKind;
use sift_credentials::store::StoreError;
use sift_foundation::identity::AccountId;
use sift_provider::erased::{ErasedAdapter, ProviderError};

impl App {
    /// `id`'s server answered something that was not a sync: a flush, a message's body, a
    /// search (#404). It ends *server unreachable* and the account's waits, as an answered sync
    /// does. It is no sync, so *storage unavailable* and *access refused* are left alone.
    pub(crate) fn answered(&mut self, id: AccountId) {
        self.end_waits(id);
        self.reached(
            id,
            Reached::Answered {
                synced: false,
                refused: None,
            },
        );
    }

    /// The same where the exchange stopped at `name`'s sign-in server, before the mail server
    /// was asked: what that server said is read as a sync reads it (#413), except that one out
    /// of reach is not counted, because L-37 counts syncs.
    pub(crate) fn stopped_at_sign_in(&mut self, name: &str, sign_in: SignIn) {
        let Ok(id) = self.account(name).map(|account| account.id) else {
            return;
        };
        if sign_in == SignIn::Granted {
            self.end_waits(id);
        }
        if let answered @ Reached::Answered { .. } = Reached::by_refresh(sign_in) {
            self.reached(id, answered);
        }
    }

    /// D-49's *server unreachable*, from what one sync came to — L-37 — or from an answer
    /// outside one ([`Self::answered`]).
    ///
    /// **Counted only while the network path is up.** With no path every account fails at
    /// once, and that is offline's, which is the network's and not an account's: such a failure
    /// neither counts nor clears. Any answer from the server — a refusal is one — clears it.
    /// For a sync that had to renew its token first, the server is the sign-in server (#413).
    pub(crate) fn reached(&mut self, id: AccountId, reached: Reached) {
        let up = self.network_up();
        let Some(account) = self.by_id(id) else {
            return;
        };
        match reached {
            Reached::Answered { synced, refused } => {
                account.transport_failures = 0;
                account.server_unreachable = None;
                if synced {
                    account.last_synced = Some(std::time::SystemTime::now());
                    account.access_refused = None;
                    account.credentials_unavailable = false;
                }
                // D-49's *access refused*: a settled refusal of the whole account. Any other
                // failure leaves it as it was — a server error says nothing about whether the
                // refusal has been lifted, and only a sync that succeeds does.
                if refused.is_some() {
                    account.access_refused = refused;
                }
            }
            Reached::Not(why) if up => {
                account.transport_failures = account.transport_failures.saturating_add(1);
                if account.transport_failures >= sift_foundation::limits::L37_UNREACHABLE_AFTER {
                    account.server_unreachable = Some(why);
                }
            }
            Reached::Not(_) | Reached::Unknown => {}
        }
    }
}

/// Which transport failure kept an account's server out of reach — D-49's *server
/// unreachable*, with its reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutOfReach {
    /// The host name did not resolve.
    NameUnresolved,
    /// The name resolved, and no address it named accepted a connection.
    NoAddressAnswered,
    /// The certificate the server presented did not pass the platform's trust store, so nothing
    /// was sent. Which check it failed is not known here: an expired one, one for another name
    /// and a private one all arrive as this.
    CertificateUntrusted,
    /// A connection was made and closed, reset or timed out before an answer came back, at
    /// the stage it carries — the cause the account's status names (#284).
    NoAnswer(sift_provider::transport::Stage),
}

impl OutOfReach {
    /// The transport failure a provider reason names, where it names one. Every other reason
    /// is an answer from the server — a refusal is one — or not about reaching it at all.
    #[must_use]
    pub const fn of(reason: sift_provider::adapter::Reason) -> Option<Self> {
        use sift_provider::adapter::Reason;
        match reason {
            Reason::NameUnresolved => Some(Self::NameUnresolved),
            Reason::Unreachable => Some(Self::NoAddressAnswered),
            Reason::CertificateUntrusted => Some(Self::CertificateUntrusted),
            Reason::NoAnswer(stage) => Some(Self::NoAnswer(stage)),
            _ => None,
        }
    }
}

/// What one sync came to, as D-49's *server unreachable* reads it.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Reached {
    /// The server answered — with the mail, or with a refusal of its own, which is the
    /// account-level refusal D-49's *access refused* reads where it is one.
    Answered {
        synced: bool,
        refused: Option<AccessRefusal>,
    },
    /// It could not be reached, and how.
    Not(OutOfReach),
    /// The sync ended for a reason that says nothing about the server.
    Unknown,
}

/// What the token endpoint did for a sync that stopped at it (#413).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignIn {
    /// It was never asked.
    Unasked,
    /// The refresh failed, and how.
    Failed(FailureKind),
    /// It granted a pair, and what stopped the sync came after: the credential store would not
    /// hold the pair, or no adapter could be built with it.
    Granted,
}

impl Reached {
    /// The same for a sync that stopped at the token endpoint, from what that did (#413).
    ///
    /// Counted only where the transport names a cause. An endpoint that answered — a grant, a
    /// server error, a throttle, a page that does not parse, a denial — was reached, though
    /// nothing synced. One that was never asked, a refresh already out included, says nothing.
    pub(crate) const fn by_refresh(sign_in: SignIn) -> Self {
        match sign_in {
            SignIn::Failed(FailureKind::Transport(reason)) if unanswered(reason) => {
                match OutOfReach::of(reason) {
                    Some(why) => Self::Not(why),
                    None => Self::Unknown,
                }
            }
            SignIn::Unasked | SignIn::Failed(FailureKind::AlreadyRunning) => Self::Unknown,
            SignIn::Failed(_) | SignIn::Granted => Self::Answered {
                synced: false,
                refused: None,
            },
        }
    }
}

/// Whether a failed exchange ended with no answer from the server, which is what puts an
/// account's next poll off (D-137).
///
/// Wider than [`OutOfReach`]: a transport that could not be set up is not L-37's *server
/// unreachable*, and nothing answered there either.
pub(crate) const fn unanswered(reason: sift_provider::adapter::Reason) -> bool {
    use sift_provider::adapter::Reason;
    OutOfReach::of(reason).is_some()
        || matches!(
            reason,
            Reason::TransportRefused | Reason::AddressRefused | Reason::Retryable
        )
}

/// Whether a provider's failure outside a sync is an answer: it ends *server unreachable* and
/// the account's waits (D-137, L-37).
///
/// **A refused credential is not.** A sync renews an expired token and says what came of it
/// (#413). Nothing outside one does, so counted here it would clear, from every flush, the
/// condition an unreachable sign-in server has every sync set.
pub(crate) const fn answers(
    failure: sift_provider::adapter::Failure,
    reason: sift_provider::adapter::Reason,
) -> bool {
    !unanswered(reason) && !matches!(failure, sift_provider::adapter::Failure::CredentialRefused)
}

/// What `ask` came to, with `answered` set where the server answered it: `adapter` counted an
/// exchange, since a result alone may have been settled without one (#404), and what it came to
/// [`answers`]. Never unset: once a server has said anything, a later exchange it did not
/// answer does not take that back.
pub(crate) fn noted<T>(
    answered: &mut bool,
    adapter: &dyn ErasedAdapter,
    ask: impl FnOnce(&dyn ErasedAdapter) -> Result<T, ProviderError>,
) -> Result<T, ProviderError> {
    let before = adapter.answers();
    let result = ask(adapter);
    *answered |= adapter.answers() > before
        && result
            .as_ref()
            .map_or_else(|e| answers(e.failure, e.reason), |_| true);
    result
}

/// Why an access token refused mid-run was not renewed.
#[derive(Debug)]
pub(crate) struct NotRenewed {
    pub(crate) sign_in: SignIn,
    pub(crate) why: String,
}

impl NotRenewed {
    /// One that ended before the token endpoint was asked anything.
    pub(crate) fn unasked(why: impl Into<String>) -> Self {
        Self {
            sign_in: SignIn::Unasked,
            why: why.into(),
        }
    }

    /// One the credential store ended after the token endpoint had granted a pair.
    pub(crate) fn not_stored(error: &AuthError) -> Self {
        Self {
            sign_in: SignIn::Granted,
            why: said(error),
        }
    }

    /// Whether the token endpoint was asked, and neither granted nor denied.
    pub(crate) fn undecided(&self) -> bool {
        matches!(self.sign_in, SignIn::Failed(kind)
            if !kind.is_non_transient() && kind != FailureKind::AlreadyRunning)
    }
}

impl From<AuthError> for NotRenewed {
    fn from(error: AuthError) -> Self {
        Self {
            sign_in: match &error {
                AuthError::Failed(kind) => SignIn::Failed(*kind),
                _ => SignIn::Unasked,
            },
            why: said(&error),
        }
    }
}

/// `error` as a sentence, with nothing of the credential store's own words: it says what it
/// likes, and a caller may print this or keep it.
pub(crate) fn said(error: &AuthError) -> String {
    match error {
        AuthError::Store(StoreError::Unavailable(_)) => {
            "the credential store is unavailable".to_owned()
        }
        _ => error.to_string(),
    }
}

/// Why an account's server, having answered, refused it access for a reason that holds for
/// the whole account — D-49's *access refused*, or for a grant that does not cover mail, its
/// *needs authentication*.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessRefusal {
    /// The grant does not cover mail: a permission was declined at the consent screen.
    /// *Needs authentication*, because signing in again and granting it is the remedy.
    NotGranted,
    /// The provider's API is turned off for the application Sift signs in as.
    ServiceDisabled,
    /// Refused for some other stated reason — a policy, an account the provider has closed
    /// to this kind of access.
    Other,
}

impl AccessRefusal {
    /// The account-level refusal a failed sync states, where it states one.
    ///
    /// **Only a settled refusal with the provider's own machine reason** — the adapter's
    /// [`Denial`](sift_provider::adapter::Denial), matched from a closed table. A bare status
    /// says nothing about whether the refusal is of the account or of one request, and a
    /// stated rate limit passes on its own; neither is a standing condition.
    #[must_use]
    pub const fn of(
        failure: sift_provider::adapter::Failure,
        reason: sift_provider::adapter::Reason,
    ) -> Option<Self> {
        use sift_provider::adapter::{Denial, Failure, Reason};
        if !matches!(failure, Failure::Permanent | Failure::CredentialRefused) {
            return None;
        }
        match reason {
            Reason::Denied {
                denial: Denial::ScopeInsufficient,
                ..
            } => Some(Self::NotGranted),
            Reason::Denied {
                denial: Denial::ServiceDisabled,
                ..
            } => Some(Self::ServiceDisabled),
            Reason::Denied {
                status: 401 | 403,
                denial: Denial::Other,
            } => Some(Self::Other),
            _ => None,
        }
    }
}

/// The wait before an account's next poll, or its next flush by the wheel, after attempts in a
/// row that no server answered — D-137, L-24. Each has one of its own.
///
/// Kept apart from [`OpenAccount::transport_failures`], which is L-37's: that one counts only
/// while the path is up, counts a person's syncs, and outlives a path change, because it is
/// what the condition is decided from. This one decides only when to try again.
///
/// **Counted on the wall clock, in L-30 instants**, as [`OpenAccount::polled`] is: the monotonic
/// clock stops while the machine sleeps, and a wait that slept through its end is over.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AnswerWait {
    /// Attempts in a row that were not answered.
    failures: u32,
    /// The L-30 instant the last of them failed in, counted from the wall clock's epoch.
    from: u64,
    /// How many instants after `from` the next attempt is made.
    instants: u64,
}

impl AnswerWait {
    /// The L-30 instant at or before `wall_millis`.
    fn instant(wall_millis: u64) -> u64 {
        let period = sift_foundation::limits::L30_SYNC_POLL.as_millis().max(1);
        u64::try_from(u128::from(wall_millis) / period).unwrap_or(u64::MAX)
    }

    /// An attempt went unanswered at `wall_millis`.
    pub(crate) fn failed(&mut self, wall_millis: u64, jitter_source: u64) {
        self.failures = self.failures.saturating_add(1);
        self.from = Self::instant(wall_millis);
        self.instants = sift_scheduler::wheel::poll_wait(self.failures, jitter_source);
    }

    /// Whether the last attempt went unanswered.
    pub(crate) const fn unanswered(&self) -> bool {
        self.failures > 0
    }

    /// Whether the next attempt is held back past the ordinary one.
    pub(crate) const fn holds(&self) -> bool {
        self.instants > 1
    }

    /// How many L-30 instants past the next one the poll waits: none once the wait is over, or
    /// where the wall clock was set back to before it began.
    pub(crate) fn past_next(&self, wall_millis: u64) -> u64 {
        let now = Self::instant(wall_millis);
        if now < self.from {
            return 0;
        }
        (self.from.saturating_add(self.instants)).saturating_sub(now.saturating_add(1))
    }

    /// Whether an attempt at `wall_millis` is too early. Not where nothing is held back past
    /// the ordinary fire, whatever part of an instant that fire landed in; and not where the
    /// wall clock was set back to before the wait began.
    pub(crate) fn runs(&self, wall_millis: u64) -> bool {
        let now = Self::instant(wall_millis);
        self.holds() && now >= self.from && now < self.from.saturating_add(self.instants)
    }
}
