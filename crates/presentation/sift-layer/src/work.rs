//! The vocabulary of work and replies: the jobs the worker runs, and the sinks and answers the
//! shell's callbacks are handed back through.
//!
//! **A sink is a closure the shell gave, called once with no lock held**, on the shell's loop.
//! One whose answer never comes — a request withdrawn by a cancellation or a shutdown — is
//! dropped uncalled, wherever the withdrawal happened.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use sift_app::rows::MessageRow;
use sift_foundation::identity::AccountId;
use sift_session::{Generation, ObservationId};

use crate::accounts::AccountAnswer;
use crate::bodies::{BodyAnswer, Saved};
use crate::documents::OpenDocument;
use crate::flush::FlushAnswer;
use crate::search::ServerAnswer;
use crate::sign_in::SignedIn;

/// Work that runs on the layer's worker rather than on the shell's loop.
///
/// A closed vocabulary rather than a boxed closure because the worker coalesces equal jobs,
/// which is what bounds its queue: there is at most one of each of these waiting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Job {
    /// A wheel fire came due. Do its work, hop the completion, and re-arm.
    Fire,
    /// A shell asked for one account to be synced now.
    Sync(String),
    /// FR-4's best-effort revocation of a removed account's grant — a provider round trip,
    /// so it runs here and not on the loop that asked for the removal. Its `Debug` names the
    /// kind and not the token it carries.
    Revoke(sift_app::Revocation),
    /// FR-21's server half of a search. **Carries nothing**: the request is read from
    /// [`ServerSearch::request`] when the job runs, so every queued search is equal to every
    /// other and the worker coalesces them into one — the queue holds at most one search
    /// however fast a person types, and the one that runs asks the newest question. It also
    /// keeps the query out of the job's `Debug`, because a query is not retained.
    Search,
    /// FR-1's check of a password sign-in against its server, and the add that follows it.
    /// **Carries nothing**, for the reason [`Job::Search`] does: the sign-in — and the password
    /// in it — is read from [`SignIn::request`], so it is in no job's `Debug` and the queue
    /// holds at most one.
    SignIn,
    /// Body requests waiting for a provider (#258). **Carries nothing**, for the reason
    /// [`Job::Search`] does: the requests are the application's queue, so the worker's holds at
    /// most one of these however many a reader makes.
    Bodies,
    /// Documents waiting to be rendered (#492). **Carries nothing**, for the reason
    /// [`Job::Bodies`] does.
    Render,
    /// The messages either side of the one being read are to be fetched (D-73, #492). **Carries
    /// nothing**: the application holds the set, which each choice replaces.
    Ahead,
    /// FR-34's runtime panel asked for one account's queue to be sent now (#262). The tickets
    /// waiting for it are in [`Flushes`]; two asks for one account coalesce into one job, and
    /// one asked after its flush began is served by another.
    Flush(String),
    /// Account work a shell asked for (#271). **Carries nothing**, for the reason
    /// [`Job::Search`] does: the requests — a password among them — are read from
    /// [`AccountRequests`] in the order they were asked, so none is in a job's `Debug`.
    Accounts,
    /// Build D-10's filter engine and install it if it is still wanted (#120). **Carries
    /// nothing**: the application claimed the build when it said it wanted one, so there is
    /// never a second.
    Filter,
    /// Read the lists and the counts a shell draws (D-152). **Carries nothing**: what was asked
    /// for is in [`Reads`](crate::reads::Reads), so the lane's queue holds at most one of these.
    Reads,
}

/// The launch's facts, held from initialization to the open (#271).
#[derive(Debug)]
pub(crate) struct Launch {
    pub(crate) root: String,
    pub(crate) oauth_clients: String,
    pub(crate) registered_schemes: Vec<String>,
    pub(crate) core_dumps_disabled: bool,
    /// The tests' scratch session, already opened at initialization — a temporary directory
    /// and no credential store, so nothing for the open to wait on.
    pub(crate) ephemeral: bool,
}

/// Account work asked for and not yet answered, by ticket (#271).
///
/// **Exactly one answer per ticket**, in the order asked: a removal asked after a sign-in is
/// made after it, so a person who adds an account and removes the one it replaces sees both
/// happen in that order.
#[derive(Default)]
pub(crate) struct AccountRequests {
    /// The last ticket issued. Tickets start at one.
    pub(crate) next: u64,
    pub(crate) waiting: VecDeque<(u64, AccountRequest, AccountSink)>,
    /// Answers made on the worker, waiting for the hop.
    pub(crate) done: Vec<(u64, AccountSink, AccountAnswer)>,
    /// Whether the launch's open has been asked for. It is asked once.
    pub(crate) open_asked: bool,
    /// Why the launch's open was last refused, and whether the registry could be set aside
    /// then — what [`Layer::open_refusal`](crate::Layer::open_refusal) reads (#231). `None`
    /// until a refusal, and again once a set-aside is asked for.
    pub(crate) refused: Option<(sift_app::container::OpenRefusal, bool)>,
}

/// One piece of account work (#271).
///
/// Its `Debug` is written out below: a callback holds a code, and a password is one.
pub(crate) enum AccountRequest {
    /// Open the container the launch named.
    Open,
    /// Redeem a browser sign-in's callback, with the kind and the client the flow was begun
    /// with.
    Authorize {
        callback: String,
        display_name: String,
        kind: sift_app::authorize::ProviderKind,
        client_id: String,
    },
    /// Remove an account, by D-89's identity.
    Forget(AccountId),
    /// Store a new password for an account, by label.
    SetPassword { label: String, password: String },
    /// Set aside the registry the launch's open refused, and open again (#231).
    SetAsideRegistry,
    /// Replace the installation secret, as a discard-and-refill (#154).
    DiscardAndRefill,
    /// Save the image proxy's login, or remove it where both are empty (D-135).
    SetImageProxyLogin { user: String, password: String },
}

/// Who a piece of account work is answered to: the ticket, and what it came to.
pub(crate) type AccountSink = Box<dyn FnOnce(u64, AccountAnswer) + Send>;

/// Names the work and nothing it carries: a callback holds a code, and a password is one.
impl core::fmt::Debug for AccountRequest {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Open => "Open",
            Self::Authorize { .. } => "Authorize",
            Self::Forget(_) => "Forget",
            Self::SetPassword { .. } => "SetPassword",
            Self::SetAsideRegistry => "SetAsideRegistry",
            Self::DiscardAndRefill => "DiscardAndRefill",
            Self::SetImageProxyLogin { .. } => "SetImageProxyLogin",
        })
    }
}

/// Who each body request is answered to (#258).
///
/// **Exactly one answer per ticket.** A request is answered with what it asked for, with a
/// failure, or — where a newer request from the same reader for the same kind superseded it —
/// with a failure the reader discards because its ticket is no longer the one it is waiting
/// for. So a shell that retained something for the request can release it in the callback.
#[derive(Default)]
pub(crate) struct BodySinks {
    /// The last ticket issued. Tickets start at one, so zero is never one.
    pub(crate) next: u64,
    /// Every request not yet answered, by ticket: the reader that asked, and its callback.
    pub(crate) sinks: BTreeMap<u64, BodySink>,
    /// The newest request from each reader for each kind — by reader and kind. An answer to
    /// any other ticket is stale, and its document is revoked rather than handed over.
    pub(crate) current: BTreeMap<(usize, u8), u64>,
}

/// Where one body request's answer goes.
pub(crate) struct BodySink {
    /// The reader, as it names itself.
    pub(crate) reader: usize,
    pub(crate) reply: Reply,
}

/// One callback a body request is answered through.
pub(crate) type Answer<T> = Box<dyn FnOnce(u64, BodyAnswer<T>) + Send>;

/// The callback a body request is answered through — one per kind, because each carries a
/// different payload.
pub(crate) enum Reply {
    Document(Answer<Arc<OpenDocument>>),
    Source(Answer<String>),
    Attachments(Answer<Vec<sift_app::attachment::Attachment>>),
    /// NFR-53's save (#262).
    Save(Answer<Saved>),
    /// What a verdict read after a cached open changes (#269).
    Verdict(Answer<sift_app::body::Reconsidered>),
}

impl Reply {
    /// The kind, as the supersession key reads it.
    pub(crate) const fn kind(&self) -> u8 {
        match self {
            Self::Document(_) => 0,
            Self::Source(_) => 1,
            Self::Attachments(_) => 2,
            Self::Save(_) => 3,
            Self::Verdict(_) => 4,
        }
    }

    /// Whether a newer request of this kind from the same reader makes an older one stale.
    ///
    /// **A save never does.** Each is a file the person confirmed by its path, and two saves in
    /// a row are two files: withdrawing the first would drop a write somebody asked for, and
    /// answering a written file as failed would tell them the file is not there when it is.
    pub(crate) const fn supersedes(&self) -> bool {
        !matches!(self, Self::Save(_))
    }
}

/// FR-34's flushes asked for and not yet answered, by ticket (#262).
///
/// **Exactly one answer per ticket**, as for a body. A flush job answers the tickets that were
/// waiting when it began, so one asked while a flush was already out is answered by the next
/// flush — which sends what was queued after the first began — rather than by a flush that may
/// not have included it.
#[derive(Default)]
pub(crate) struct Flushes {
    /// The last ticket issued, shared with nothing else. Tickets start at one.
    pub(crate) next: u64,
    /// Every flush asked for and not yet begun, by ticket: the account, and who to answer.
    pub(crate) waiting: BTreeMap<u64, (String, FlushSink)>,
    /// Answers made on the worker, waiting for the hop.
    pub(crate) done: Vec<(u64, FlushSink, FlushAnswer)>,
}

/// Who a flush is answered to.
pub(crate) type FlushSink = Box<dyn FnOnce(u64, FlushAnswer) + Send>;

/// FR-1's sign-in by password, between the call, the worker and the hop (#248).
///
/// **One at a time.** A newer sign-in replaces an older one that has not been taken, and one
/// already being checked is superseded: its answer is not delivered and — the point — its
/// account is not added, because the person has moved on from the screen that asked.
#[derive(Default)]
pub(crate) struct SignIn {
    /// The current sign-in. Every request and every cancellation takes the next value.
    pub(crate) generation: u64,
    /// The newest sign-in not yet taken by the worker, with its generation.
    pub(crate) request: Option<(u64, sift_app::signin::PasswordSignIn)>,
    /// Where the answer to the current sign-in goes, with its generation. Cleared by a
    /// cancellation.
    pub(crate) sink: Option<(u64, SignInSink)>,
    /// The answer computed on the worker, waiting for the main-loop hop.
    pub(crate) done: Option<(u64, SignedIn)>,
}

/// The shell's callback for one sign-in.
pub(crate) type SignInSink = Box<dyn FnOnce(SignedIn) + Send>;

/// FR-21's server half, between the call that asks for it and the delivery that answers it.
#[derive(Default)]
pub(crate) struct ServerSearch {
    /// The newest request not yet taken by the worker.
    pub(crate) request: Option<SearchRequest>,
    /// Where the answer to the current request goes, with its generation. Replaced by the next
    /// request, and cleared by a cancellation, so a delivery finds nothing to call once its
    /// asker has moved on.
    pub(crate) sink: Option<(u64, SearchSink)>,
    /// The answer computed on the worker, waiting for the main-loop hop.
    pub(crate) done: Option<(u64, ServerAnswer)>,
}

/// One server-half request, as the worker reads it.
///
/// **No `Debug`, deliberately**: privacy's *queries are not retained*, and a `Debug` is how one
/// would end up in a log.
pub(crate) struct SearchRequest {
    pub(crate) generation: u64,
    pub(crate) query: String,
    pub(crate) account: Option<AccountId>,
    /// One of that account's folders, or none for all of them — FR-20's narrowing (#196).
    pub(crate) folder: Option<i64>,
    pub(crate) limit: u32,
}

/// The shell's callback for one server-half request.
pub(crate) type SearchSink = Box<dyn FnOnce(u64, ServerAnswer) + Send>;

/// One authorization in progress. Empty means none.
#[derive(Debug, Default)]
pub(crate) struct Flow {
    /// The kind the flow was begun for. The callback is completed against this one and no
    /// other: its code is redeemable only at the token endpoint of the provider that issued
    /// it.
    pub(crate) kind: Option<sift_app::authorize::ProviderKind>,
    pub(crate) client_id: String,
}

/// Where one observation's batches go. Shared rather than boxed, because it is called for as
/// long as the observation lives and with no lock held.
pub(crate) type Sink = Arc<dyn Fn(ObservationId, Generation, &[MessageRow]) + Send + Sync>;

#[cfg(test)]
mod tests {
    use super::*;

    /// A request waits in the layer's queue with the login inside it, and what a log or a crash
    /// report could print of it is its name.
    #[test]
    fn a_waiting_login_is_not_shown() {
        let request = AccountRequest::SetImageProxyLogin {
            user: "someone".to_owned(),
            password: "secret".to_owned(),
        };
        assert_eq!(format!("{request:?}"), "SetImageProxyLogin");
    }
}
