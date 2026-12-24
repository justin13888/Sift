//! The vocabulary of work and replies: the jobs the worker runs, and the sinks and answers the
//! shell's callbacks are handed back through.

use super::*;

/// Work that runs on the layer's worker rather than on the shell's loop.
///
/// A closed vocabulary rather than a boxed closure, for the reason [`Task`] is one — and
/// because the worker coalesces equal jobs, which is what bounds its queue: there is at most
/// one of each of these waiting.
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
}

/// The launch's facts, held from initialization to the open (#271).
#[derive(Debug)]
pub(crate) struct Launch {
    pub(crate) root: String,
    pub(crate) oauth_clients: String,
    pub(crate) registered_schemes: Vec<String>,
    pub(crate) core_dumps_disabled: bool,
    /// `SIFT_EPHEMERAL`: the tests' scratch session, already opened at initialization —
    /// a temporary directory and no credential store, so nothing for the open to wait on.
    pub(crate) ephemeral: bool,
}

/// Account work asked for and not yet answered, by ticket (#271).
///
/// **Exactly one answer per ticket**, in the order asked: a removal asked after a sign-in is
/// made after it, so a person who adds an account and removes the one it replaces sees both
/// happen in that order.
#[derive(Debug, Default)]
pub(crate) struct AccountRequests {
    /// The last ticket issued. Tickets start at one.
    pub(crate) next: u64,
    pub(crate) waiting: std::collections::VecDeque<(u64, AccountRequest, AnswerSink)>,
    /// Answers made on the worker, waiting for the hop: the status, and the account it names.
    pub(crate) done: Vec<(u64, AnswerSink, crate::repr::SiftStatus, u128)>,
    /// Whether the launch's open has been asked for. It is asked once.
    pub(crate) open_asked: bool,
    /// Why the launch's open was last refused, and whether the registry could be set aside
    /// then — what `sift_open_refusal` reads (#231). `None` until a refusal, and again once a
    /// set-aside is asked for.
    pub(crate) refused: Option<(sift_app::container::OpenRefusal, bool)>,
}

/// One piece of account work (#271).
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
    Forget(u128),
    /// Store a new password for an account, by label.
    SetPassword { label: String, password: String },
    /// Set aside the registry the launch's open refused, and open again (#231).
    SetAsideRegistry,
    /// Replace the installation secret, as a discard-and-refill (#154).
    DiscardAndRefill,
    /// Save the image proxy's login, or remove it where both are empty (D-135).
    SetImageProxyLogin { user: String, password: String },
}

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

/// Who a piece of account work is answered to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AnswerSink {
    pub(crate) callback: crate::entry::SiftAnswerCallback,
    pub(crate) context: usize,
}

/// Who each body request is answered to (#258).
///
/// **Exactly one answer per ticket.** A request is answered with what it asked for, with a
/// failure, or — where a newer request from the same reader for the same kind superseded it —
/// with a failure the reader discards because its ticket is no longer the one it is waiting
/// for. So a shell that retained its context for the request can release it in the callback.
#[derive(Debug, Default)]
pub(crate) struct BodySinks {
    /// The last ticket issued. Tickets start at one, so zero is never one.
    pub(crate) next: u64,
    /// Every request not yet answered, by ticket.
    pub(crate) sinks: BTreeMap<u64, BodySink>,
    /// The newest request from each reader for each kind — by context and kind. An answer to
    /// any other ticket is stale, and its document is revoked rather than handed over.
    pub(crate) current: BTreeMap<(usize, u8), u64>,
}

/// Where one body request's answer goes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BodySink {
    pub(crate) context: usize,
    pub(crate) reply: Reply,
}

/// The callback a body request is answered through — one per kind, because each carries a
/// different payload.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Reply {
    Document(crate::entry::SiftDocumentCallback),
    Source(crate::entry::SiftSourceCallback),
    Attachments(crate::entry::SiftAttachmentsCallback),
    /// NFR-53's save (#262).
    Save(crate::entry::SiftSaveCallback),
    /// What a verdict read after a cached open changes (#269).
    Verdict(crate::entry::SiftVerdictCallback),
}

impl Reply {
    /// The kind, as the supersession key reads it.
    pub(crate) const fn kind(self) -> u8 {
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
    pub(crate) const fn supersedes(self) -> bool {
        !matches!(self, Self::Save(_))
    }
}

/// FR-34's flushes asked for and not yet answered, by ticket (#262).
///
/// **Exactly one answer per ticket**, as for a body. A flush job answers the tickets that were
/// waiting when it began, so one asked while a flush was already out is answered by the next
/// flush — which sends what was queued after the first began — rather than by a flush that may
/// not have included it.
#[derive(Debug, Default)]
pub(crate) struct Flushes {
    /// The last ticket issued, shared with nothing else. Tickets start at one.
    pub(crate) next: u64,
    /// Every flush asked for and not yet begun, by ticket: the account, and who to answer.
    pub(crate) waiting: BTreeMap<u64, (String, FlushSink)>,
    /// Answers made on the worker, waiting for the hop.
    pub(crate) done: Vec<(u64, FlushSink, FlushAnswer)>,
}

/// Who a flush is answered to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FlushSink {
    pub(crate) callback: crate::entry::SiftFlushCallback,
    pub(crate) context: usize,
}

/// What a flush came to, before it crosses.
#[derive(Debug, Clone, Copy)]
pub(crate) enum FlushAnswer {
    Flushed(crate::entry::SiftFlush),
    /// Another job had the account's adapter out — D-122 — and the job did not wait for it.
    Busy,
    Failed,
}

/// FR-1's sign-in by password, between the call, the worker and the hop (#248).
///
/// **One at a time.** A newer sign-in replaces an older one that has not been taken, and one
/// already being checked is superseded: its answer is not delivered and — the point — its
/// account is not added, because the person has moved on from the screen that asked.
#[derive(Debug, Default)]
pub(crate) struct SignIn {
    /// The current sign-in. Every request and every cancellation takes the next value.
    pub(crate) generation: u64,
    /// The newest sign-in not yet taken by the worker, with its generation.
    pub(crate) request: Option<(u64, sift_app::signin::PasswordSignIn)>,
    /// Where the answer to the current sign-in goes. Cleared by a cancellation.
    pub(crate) sink: Option<SignInSink>,
    /// The answer computed on the worker, waiting for the main-loop hop.
    pub(crate) done: Option<(u64, SignInAnswer)>,
}

/// The shell's callback for one sign-in, and the context it is handed back.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SignInSink {
    pub(crate) generation: u64,
    pub(crate) callback: crate::entry::SiftSignInCallback,
    pub(crate) context: usize,
}

/// What a sign-in came to: one of the `SIFT_SIGN_IN_*` outcomes, the account where one was
/// added, and the mailbox address the server stated, where it stated one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SignInAnswer {
    pub(crate) outcome: u32,
    pub(crate) account: u128,
    pub(crate) address: String,
}

/// FR-21's server half, between the call that asks for it and the delivery that answers it.
#[derive(Debug, Default)]
pub(crate) struct ServerSearch {
    /// The newest request not yet taken by the worker.
    pub(crate) request: Option<SearchRequest>,
    /// Where the answer to the current request goes. Replaced by the next request, and cleared
    /// by a cancellation, so a delivery finds nothing to call once its asker has moved on.
    pub(crate) sink: Option<SearchSink>,
    /// The answer computed on the worker, waiting for the main-loop hop. `None` inside is a
    /// search the store refused.
    pub(crate) done: Option<(u64, Option<sift_app::search::Report>)>,
}

/// One server-half request, as the worker reads it.
pub(crate) struct SearchRequest {
    pub(crate) generation: u64,
    pub(crate) query: String,
    /// Zero is every account — the same anchor [`crate::entry::sift_search`] takes.
    pub(crate) account: u128,
    /// One of that account's folders, or zero for all of them — FR-20's narrowing (#196).
    pub(crate) folder: i64,
    pub(crate) limit: u32,
}

impl core::fmt::Debug for SearchRequest {
    /// Without the query: privacy's *queries are not retained*, and a `Debug` is how one would
    /// end up in a log.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SearchRequest")
            .field("generation", &self.generation)
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

/// The shell's callback for one server-half request, and the context it is handed back.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SearchSink {
    pub(crate) generation: u64,
    pub(crate) callback: crate::entry::SiftSearchCallback,
    pub(crate) context: usize,
}

/// One thread's rows, and the text they borrow — held for the reason a search's are.
#[derive(Debug, Default)]
pub(crate) struct ThreadRows {
    /// The rows themselves, owned here; `rows` borrows from them.
    pub(crate) owned: Vec<sift_app::rows::MessageRow>,
    pub(crate) rows: Vec<crate::entry::SiftMessageRow<'static>>,
}

/// One search's results, and the text they borrow.
#[derive(Debug, Default)]
pub(crate) struct SearchResult {
    /// The rows themselves, owned here. The `repr(C)` records below borrow from these, and
    /// something has to hold them past the call that returns them.
    pub(crate) owned: Vec<sift_app::rows::MessageRow>,
    pub(crate) rows: Vec<crate::entry::SiftMessageRow<'static>>,
    /// In step with `rows`. Kept beside them rather than in them so that a result row is
    /// byte-identical to a list row and a shell draws both with one code path.
    pub(crate) sources: Vec<u32>,
    pub(crate) interpretation: String,
    pub(crate) caveats: String,
    pub(crate) delegable: u32,
    pub(crate) failed: u32,
    /// Where the next page starts, where more local matches exist (#293).
    pub(crate) next: Option<sift_app::search::Cursor>,
}

/// One authorization in progress. Empty means none.
#[derive(Debug, Default)]
pub(crate) struct Flow {
    /// The kind the flow was begun for. The callback is completed against this one and no
    /// other: its code is redeemable only at the token endpoint of the provider that issued
    /// it.
    pub(crate) kind: Option<sift_app::authorize::ProviderKind>,
    pub(crate) client_id: String,
    pub(crate) url: String,
    /// The callback scheme last asked for, kept alive for the string handed back.
    ///
    /// Separate from a flow's own lifetime on purpose: a shell asks for this *before* it
    /// begins anything, to find out whether it can receive a callback at all.
    pub(crate) scheme: String,
}

/// The layer-owned text behind a [`SiftDocument`](crate::entry::SiftDocument).
///
/// The whole document rather than only its HTML, because the reader's chrome is drawn from
/// the parts *around* the body — what was withheld, where each link goes — and those are
/// borrowed row arrays under D-66. A row array has to point at something with a lifetime, and
/// the document's lifetime is the only one that is already correct: it ends at the revocation
/// that makes every address in it dead.
#[derive(Debug)]
pub(crate) struct OpenDocument {
    /// The message this document renders.
    ///
    /// Held because FR-8's consent is a decision about the *message*: accepting re-renders,
    /// and a re-render mints a new token, so an allowance recorded against the token would
    /// not survive the click that granted it. A shell has only a token, so this is where the
    /// token resolves back to what the user actually decided about.
    pub(crate) message: sift_foundation::identity::LocalId,
    pub(crate) document: sift_app::document::Document,
    /// Row arrays are handed out as pointers into a contiguous slice, so the rows are built
    /// once when the document opens rather than per call — a per-call `Vec` would be freed
    /// before the shell read it.
    pub(crate) withheld: Vec<crate::entry::SiftWithheld<'static>>,
    pub(crate) links: Vec<crate::entry::SiftLink<'static>>,
    /// Each different answer given about what the image proxy did not deliver, with the rows it
    /// was given as (D-135). Kept rather than replaced, for the same reason.
    pub(crate) undelivered: Vec<Undelivered>,
}

/// One answer about the image proxy: the positions and why, and their rows.
pub(crate) type Undelivered = (
    Vec<(usize, &'static str)>,
    Vec<crate::entry::SiftWithheld<'static>>,
);

/// Where one observation's batches go.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sink {
    pub(crate) callback: crate::entry::SiftRowsCallback,
    pub(crate) context: usize,
}
