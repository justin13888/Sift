//! Asking for a message's body, its source or its attachment list — or saving one of its
//! attachments — without the shell's loop waiting on a provider or a disk: #258 and #262,
//! D-122 as amended.
//!
//! # Queued for whoever has the account, rather than refused
//!
//! D-122 used to refuse a gesture that needed a lent account's provider and ask the shell to
//! try again once the job gave the adapter back — so a person who clicked a message while its
//! account synced saw it a sync's whole turn later, and one who clicked several saw none of
//! them. A request is now **queued**, and served by whatever has the account:
//!
//! - a job that has it lent — a sync between its pages, a flush or a server search between its
//!   round trips — serves it with the adapter it already holds, through
//!   [`App::serve_bodies_held`];
//! - otherwise the worker borrows the account for the request alone, the way a job would.
//!
//! Either way the request waits for at most the round trip in flight, never for a whole job,
//! and the shell's loop waits for nothing: the answer is collected here and handed over on a
//! later hop.
//!
//! # Cache first, and rendered by nobody the shell waits for
//!
//! A body NFR-14's cache holds ([`crate::body_cache`]) needs no provider and no lend at all, so
//! a document goes to whoever renders ([`render`]), who reads the cache and draws it without
//! waiting for a provider round trip on any account; a miss is fetched by whoever has the
//! account, what the fetch brought back is kept, and it is rendered in the same place. **The
//! call that asks renders nothing** (#492): how long a body takes is its sender's choice.
//!
//! # A cached body's verdict, read behind it
//!
//! A cache hit asks no provider, so a body opened from the cache before its message's FR-28
//! verdict was stored is drawn under a null origin (#269). It is not held back for the verdict:
//! the hit is answered first, and **one** read of the verdict is queued here like any other
//! request — [`Kind::Verdict`], under [`UNASKED`] until a reader asks to hear what it changes.
//! The answer, [`Reconsidered`], says whether the sender can now carry a durable allowance and
//! whether the body should be opened again; the documents drawn under null are attested in
//! place, so only content the verdict newly permits costs a reload.
//!
//! **A body drawn before the filter engine was built is the same case** (#120). The engine is
//! built off the shell's loop as a window opens, an absent one denies, and a document refused
//! something for that alone says so the same way; the reader's request is answered when the
//! build comes back, and the body is opened again only where the engine now permits more.
//!
//! # Bounded
//!
//! Every waiting request is one a shell asked for, and the boundary lets a shell have one of
//! each kind waiting per reader: a newer request supersedes an older one still waiting
//! ([`App::withdraw_body`]). Answers wait here only until the next hop takes them.

use std::collections::{BTreeMap, VecDeque};

use sift_foundation::identity::{AccountId, LocalId};
use sift_mime::select::PartDescriptor;
use sift_provider::adapter::Failure as ProviderFailure;
use sift_provider::erased::{ErasedAdapter, ProviderError};

use crate::attachment::{Attachment, SavePlan};
use crate::document::{BodyTarget, Document, Fetched};
use crate::reach::noted;
use crate::{App, Locked, loan::Lent};

mod render;

/// What a request asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The rendered body, as [`App::open_document`] renders it: queued for whoever renders,
    /// whether or not a provider has to be asked for it first (#492).
    Document {
        dark: bool,
        increased_contrast: bool,
    },
    /// FR-9's raw source — D-126's one whole-message fetch.
    Source,
    /// FR-10's attachment list.
    Attachments,
    /// NFR-53's save: one part fetched and written to the path its plan showed (#262). The
    /// plan travels beside the request, through [`App::request_save`].
    Save,
    /// FR-28's verdict, for a message whose body opened from the cache before the verdict was
    /// stored (#269): read in the background and answered with what it changes. Answered at
    /// once where the verdict is stored already, or there is nobody to ask.
    Verdict,
}

/// The ticket of a request nobody is waiting to be answered — the verdict read a cache hit
/// queues on its own (#269). The boundary issues tickets from one, so this is never a reader's,
/// and a reader's request for the same message takes the read over rather than adding one.
pub const UNASKED: u64 = 0;

/// What a verdict read after a cached open changes for the reader (#269).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reconsidered {
    /// Whether "always load from this sender" now has an attested sender to key on — the
    /// bar's button and D-98's menu item, which are present exactly where this is true.
    pub may_always_allow: bool,
    /// Whether a document of the message drawn under null now withholds fewer positions than
    /// it was drawn withholding: the one case the reader opens the body again, because only a
    /// new document can load what the body view was already refused.
    pub permits_more: bool,
    /// FR-42's destination where the message's header declares one, which the read that brought
    /// the verdict brought too. `None` leaves what the document found in its body; see
    /// [`Document::reconsidered`].
    pub unsubscribe: Option<crate::document::Unsubscribe>,
}

/// One request, as a shell made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    /// The shell's handle on the answer. Unique per request; the boundary assigns it.
    pub ticket: u64,
    pub message: LocalId,
    pub kind: Kind,
}

/// Why a request was not answered with what it asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The provider asked Sift to wait this long before asking again — a throttle or a
    /// service-unavailable answer with its delay. **Not a failure to render**: the reader
    /// says it is waiting and asks again after the delay, which it does not do after a failure.
    Throttled { retry_after_millis: u64 },
    /// Anything else: no account holds the message, the provider failed, a stage refused it,
    /// or a newer request superseded this one before it was served. The words are the layer's
    /// and are not shown — D-56 keeps prose on the shell's side.
    Failed(String),
}

impl Failure {
    /// A provider's failure, classified where the adapter classified it — D-87's throttle is
    /// the one this answer distinguishes.
    #[must_use]
    pub fn of(error: &ProviderError) -> Self {
        match error.failure {
            ProviderFailure::Throttled { retry_after_millis } => {
                Self::Throttled { retry_after_millis }
            }
            _ => Self::Failed(error.to_string()),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Throttled { retry_after_millis } => write!(
                f,
                "the provider asked for a pause of {retry_after_millis} ms before asking again"
            ),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

/// What a request was answered with.
#[derive(Debug)]
pub enum Answer {
    Document(Box<Document>),
    Source(String),
    Attachments(Vec<Attachment>),
    /// The part was written: how many bytes, and FR-10's warning with the fourth source — the
    /// content's own — now that the content exists.
    Saved {
        written: u64,
        warning: crate::attachment::Warning,
    },
    /// What FR-28's verdict changes — [`Kind::Verdict`]'s answer.
    Reconsidered(Reconsidered),
}

/// One request's answer, waiting for the hop that hands it to the shell.
#[derive(Debug)]
pub struct Answered {
    pub ticket: u64,
    pub message: LocalId,
    pub kind: Kind,
    pub result: Result<Answer, Failure>,
}

/// The requests waiting for a provider, and the answers waiting for a hop.
#[derive(Debug, Default)]
pub struct Bodies {
    pending: VecDeque<Request>,
    /// Documents waiting to be rendered — bounded by the readers, as `pending` is.
    renders: VecDeque<render::Waiting>,
    /// Bodies a provider sent for documents withdrawn on the shell's loop, for whoever renders to
    /// write to the cache. At most the documents that waited for a render, and written first.
    unshown: VecDeque<render::Unshown>,
    /// Documents a provider is being asked for or a render is being made of, by ticket: what
    /// stops the render, and what says its answer is still to be made.
    out: BTreeMap<u64, (Request, render::Wanted)>,
    answered: VecDeque<Answered>,
    /// Readers' [`Kind::Verdict`] requests whose verdict is settled and whose answer still
    /// turns on the filter engine being built (#120). Emptied when the build comes back,
    /// whatever it came to; bounded by the readers, as `pending` is.
    awaiting_engine: Vec<Request>,
    /// The plan each waiting save writes, by ticket — bounded with `pending`, which holds one
    /// request per plan and is taken from as it is served.
    saves: BTreeMap<u64, SavePlan>,
}

impl Bodies {
    /// Every request waiting for a provider, oldest first.
    #[cfg(test)]
    pub(crate) fn pending(&self) -> impl Iterator<Item = &Request> {
        self.pending.iter()
    }
}

/// What stage 2 left of a message, from a fetch or from NFR-14's body cache: the structure, the
/// part the open chose, and D-39's state — everything stages 3 to 7 need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Body {
    pub parts: Vec<PartDescriptor>,
    pub selected: sift_pipeline::Selected,
    pub sealed: Option<sift_mime::select::Sealed>,
    /// FR-45's event, raw, where the message is an invitation.
    pub invitation: Option<sift_mime::calendar::Invitation>,
}

/// What one served request asks its provider.
enum Ask {
    Document(BodyTarget),
    Source(BodyTarget),
    Attachments(BodyTarget),
    Save(BodyTarget, Box<SavePlan>),
    Verdict(BodyTarget),
}

impl Ask {
    const fn target(&self) -> &BodyTarget {
        match self {
            Self::Document(t)
            | Self::Source(t)
            | Self::Attachments(t)
            | Self::Save(t, _)
            | Self::Verdict(t) => t,
        }
    }
}

/// What the provider answered, before it is rendered under the hold.
enum Got {
    Document(Box<Fetched>),
    Source(String),
    Attachments(Vec<PartDescriptor>),
    Saved {
        written: u64,
        warning: crate::attachment::Warning,
    },
    /// FR-28's read, and FR-42's beside it, where it answered.
    Verdict(Option<sift_provider::adapter::OpenedHeaders>),
}

/// Whose adapter a served request is asked through.
enum Via {
    /// The caller's: the job serving the request has this account lent already.
    InHand,
    /// Lent for this request alone, and given back after it.
    Lent(Lent),
}

/// One request taken from the queue, with what to ask and through which adapter.
/// What the queue holds next for the worker.
enum Next {
    /// A request to ask a provider, its adapter in hand.
    Step(Step),
    /// A request whose account must be reconnected first — a released step, not a held one.
    Reconnect(String),
}

struct Step {
    request: Request,
    ask: Ask,
    via: Via,
}

impl App {
    /// Ask for a body, a source or an attachment list — #258.
    ///
    /// **Answered at once where there is nothing to do** — an attachment list from the
    /// structure a live document was opened from, a message no account holds — and queued
    /// otherwise. Returns whether it was queued, which is whether somebody now has to serve it:
    /// a document through [`App::serve_renders_held`], which asks the cache first, and the rest
    /// through [`App::serve_bodies_held`]. Nothing here reaches a provider, no adapter is lent,
    /// and nothing is rendered (#492).
    pub fn request_body(&mut self, request: Request) -> bool {
        let answered = match request.kind {
            Kind::Document { .. } => {
                self.leave_allowed_once(request.message);
                None
            }
            Kind::Attachments => self
                .opened_structure(request.message)
                .map(|parts| Ok(Answer::Attachments(crate::attachment::listed(parts)))),
            Kind::Verdict if self.verdict_settled(request.message) => {
                self.answer_verdict(request);
                return false;
            }
            // Its read is queued below.
            Kind::Verdict => None,
            // D-126: a source is never kept, so it is always asked for; and a save's bytes are
            // the provider's, fetched when the person confirmed the path.
            Kind::Source | Kind::Save => None,
        };
        let answered = answered.or_else(|| {
            self.owner_of_stored(request.message)
                .is_none()
                .then(|| Err(Failure::Failed("no account holds this message".to_owned())))
        });
        match (answered, request.kind) {
            (Some(result), _) => {
                self.answer_body(request, result);
                false
            }
            (None, Kind::Document { .. }) => self.queue_stored(request),
            (None, Kind::Verdict) => self.queue_verdict(request.message, request.ticket),
            (None, _) => {
                self.bodies.pending.push_back(request);
                true
            }
        }
    }

    /// Whether a verdict request for `message` needs no read: the verdict is stored, or nobody
    /// could be asked for it (#269).
    fn verdict_settled(&self, message: LocalId) -> bool {
        self.owner_of_stored(message)
            .is_some_and(|owner| !self.verdict_to_read(&owner, message))
    }

    /// Answer a request whose verdict is settled with what is now known, or — where that still
    /// turns on the filter engine being built — keep it until the build comes back.
    ///
    /// A read nobody asked to hear is not kept: its answer goes to nobody, and what it stored
    /// is what the reader's own request will be answered from.
    fn answer_verdict(&mut self, request: Request) {
        match self.reconsider(request.message) {
            Some(reconsidered) => {
                self.answer_body(request, Ok(Answer::Reconsidered(reconsidered)));
            }
            None if request.ticket == UNASKED => {}
            None => self.bodies.awaiting_engine.push(request),
        }
    }

    /// Answer a request whose account could not be asked. A document, a source, a list or a
    /// save has failed; **a verdict that could not be read is an answer that changes nothing by
    /// itself**, as one the provider refused is — the document is on screen already, and it may
    /// be waiting for the filter engine besides, which arrives whatever became of the read.
    fn answer_unserved(&mut self, request: Request, why: Failure) {
        if request.kind == Kind::Verdict {
            self.answer_verdict(request);
        } else {
            self.answer_body(request, Err(why));
        }
    }

    /// The filter engine's build came back: answer every reader waiting on it.
    pub(crate) fn answer_waiting_for_engine(&mut self) {
        for request in core::mem::take(&mut self.bodies.awaiting_engine) {
            self.answer_verdict(request);
        }
    }

    /// Queue FR-28's read for `message` under `ticket` — **one per message**: a read already
    /// waiting that nobody asked to hear is taken over by a reader's ticket, and one a reader
    /// is waiting on already serves an [`UNASKED`] one too. A second reader's request waits
    /// behind the first and is answered from the verdict the first stored. Returns true:
    /// somebody has a read to serve.
    fn queue_verdict(&mut self, message: LocalId, ticket: u64) -> bool {
        if let Some(waiting) = self
            .bodies
            .pending
            .iter_mut()
            .find(|r| r.kind == Kind::Verdict && r.message == message)
        {
            if waiting.ticket == UNASKED {
                waiting.ticket = ticket;
                return true;
            }
            if ticket == UNASKED {
                return true;
            }
        }
        self.bodies.pending.push_back(Request {
            ticket,
            message,
            kind: Kind::Verdict,
        });
        true
    }

    /// Ask for one attachment to be fetched and written where `plan` said — NFR-53's save,
    /// off the shell's loop (#262).
    ///
    /// **Queued, as a body is**: whoever has the account serves it — a sync between its pages
    /// through the adapter it holds, or the worker borrowing a free account for it alone — and
    /// the fetch and the write are both made with the application let go of. Returns whether it
    /// was queued; a message no account holds is answered at once, as failed.
    pub fn request_save(&mut self, ticket: u64, plan: SavePlan) -> bool {
        let request = Request {
            ticket,
            message: plan.message,
            kind: Kind::Save,
        };
        if self.owner_of_stored(plan.message).is_none() {
            self.answer_body(
                request,
                Err(Failure::Failed("no account holds this message".to_owned())),
            );
            return false;
        }
        self.bodies.saves.insert(ticket, plan);
        self.bodies.pending.push_back(request);
        true
    }

    /// Withdraw a request — a newer one from the same reader supersedes it. It is answered as
    /// failed, so every request is answered exactly once. **A document is withdrawn wherever it
    /// is**, being fetched or rendered included, and its render stops at the next stage (D-92);
    /// any other request already being served is not, and its answer is the caller's to discard.
    pub fn withdraw_body(&mut self, ticket: u64) -> bool {
        if let Some(request) = self.withdraw_document(ticket) {
            self.answer_superseded(request);
            return true;
        }
        let pending = self.bodies.pending.iter().position(|r| r.ticket == ticket);
        let waiting = &mut self.bodies.awaiting_engine;
        let request = match pending {
            Some(at) => self.bodies.pending.remove(at),
            None => waiting
                .iter()
                .position(|r| r.ticket == ticket)
                .map(|at| waiting.remove(at)),
        };
        let Some(request) = request else {
            return false;
        };
        self.answer_superseded(request);
        true
    }

    fn answer_superseded(&mut self, request: Request) {
        let why = "superseded by a newer request".to_owned();
        self.answer_body(request, Err(Failure::Failed(why)));
    }

    /// Whether any request is waiting to be served, by a provider or by a render.
    #[must_use]
    pub fn bodies_pending(&self) -> bool {
        !self.bodies.pending.is_empty() || self.renders_pending()
    }

    /// Whether anything a reader asked for is waiting, or out with a provider or a render.
    pub(crate) fn bodies_under_way(&self) -> bool {
        self.bodies_pending() || !self.bodies.out.is_empty()
    }

    /// Whether any answer is waiting for a hop.
    #[must_use]
    pub fn bodies_answered(&self) -> bool {
        !self.bodies.answered.is_empty()
    }

    /// Every answer waiting for a hop, oldest first.
    pub fn take_answered(&mut self) -> Vec<Answered> {
        self.bodies.answered.drain(..).collect()
    }

    fn answer_body(&mut self, request: Request, result: Result<Answer, Failure>) {
        // A save answered without being served leaves no plan behind.
        self.bodies.saves.remove(&request.ticket);
        self.bodies.answered.push_back(Answered {
            ticket: request.ticket,
            message: request.message,
            kind: request.kind,
            result,
        });
    }

    /// Serve every waiting request that can be served now, holding `lock` only across store
    /// work — D-122.
    ///
    /// `in_hand` is the account the caller already has lent, and its adapter: a sync between
    /// its pages, a flush or a search between its round trips. A request for that account is
    /// asked through it, so the job's conversation is the one that answers — there is never a
    /// second. A request for any other account borrows that account for itself alone, unless
    /// something else has it lent, in which case it waits for whoever that is. Each answer is
    /// announced through [`Locked::answered`] as it is made, so a reader is not kept waiting
    /// for the rest of the queue — or of the job.
    ///
    /// **A document is rendered elsewhere** where `lock` has an elsewhere
    /// ([`Locked::renders_elsewhere`]), so that the provider's conversation goes on meanwhile;
    /// a hold that does not renders it here, between two requests.
    ///
    /// Returns how many a provider was asked for.
    pub fn serve_bodies_held<L: Locked + ?Sized>(
        lock: &mut L,
        in_hand: Option<(AccountId, &dyn ErasedAdapter)>,
    ) -> usize {
        fn hand_over<L: Locked + ?Sized>(lock: &mut L) {
            if lock.with(|app| app.renders_pending()) == Some(true) && !lock.renders_elsewhere() {
                App::serve_renders_held(lock);
            }
        }
        hand_over(lock);
        let mut served = 0;
        while let Some(Some(next)) = lock.with(|app| app.next_body(in_hand.map(|(id, _)| id))) {
            let step = match next {
                Next::Step(step) => step,
                // A restored account with no adapter yet, and nobody holding it: reconnected
                // here, with the application let go of (#271), and the queue looked at again.
                // One that cannot be reached answers every request waiting for it, so the queue
                // never asks it twice.
                Next::Reconnect(owner) => {
                    match App::reconnect_held(lock, &owner) {
                        Ok(Ok(())) => {}
                        Ok(Err(unreached)) => {
                            let answered = lock
                                .with(|app| {
                                    app.stopped_at_sign_in(&owner, unreached.sign_in());
                                    app.fail_bodies_of(&owner, &unreached.why)
                                })
                                .unwrap_or(0);
                            served += answered;
                            if answered > 0 {
                                lock.answered();
                            }
                        }
                        Err(_) => break,
                    }
                    continue;
                }
            };
            let Step { request, ask, via } = step;
            let account = ask.target().account;
            // `next_body` answers *in hand* only where there is a hand.
            let adapter: Option<&dyn ErasedAdapter> = match &via {
                Via::Lent(live) => Some(live.as_ref()),
                Via::InHand => in_hand.map(|(_, adapter)| adapter),
            };
            let mut heard = false;
            let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                adapter.map_or_else(
                    || Err(Failure::Failed("no adapter was in hand".to_owned())),
                    |adapter| ask_provider(adapter, &ask, &mut heard),
                )
            }));
            // The adapter goes back before the answer is examined, as a sync's does — and a
            // panic is answered rather than carried on, so a request never leaves an account
            // lent and is never left unanswered.
            let panicked = got.is_err();
            let got = got.unwrap_or_else(|_| {
                Err(Failure::Failed(
                    "the provider's answer could not be read".to_owned(),
                ))
            });
            lock.with(|app| {
                if heard {
                    app.answered(account);
                }
                // Now, for the job that has the account in hand and may ask for more.
                if let Err(Failure::Throttled { retry_after_millis }) = &got {
                    app.asked_to_wait(account, *retry_after_millis);
                }
                if let Via::Lent(live) = via {
                    app.give_back(account, live);
                }
                app.finish_body(request, &ask, got);
            });
            served += 1;
            hand_over(lock);
            lock.answered();
            if panicked {
                break;
            }
        }
        served
    }

    /// The next request that can be served now, taken off the queue — or answered at once,
    /// where it cannot be served at all, and the search goes on. `None` where nothing waiting
    /// can be served: a request whose account is lent to somebody else stays queued for them.
    fn next_body(&mut self, in_hand: Option<AccountId>) -> Option<Next> {
        let mut at = 0;
        while at < self.bodies.pending.len() {
            let request = self.bodies.pending[at];
            let Some(owner) = self.owner_of_stored(request.message) else {
                self.bodies.pending.remove(at);
                self.answer_body(
                    request,
                    Err(Failure::Failed("no account holds this message".to_owned())),
                );
                continue;
            };
            // A verdict another read stored meanwhile, or that nobody can be asked for now, is
            // answered from what is stored — no lend, and never a reconnect (#269).
            if request.kind == Kind::Verdict && self.verdict_settled(request.message) {
                self.bodies.pending.remove(at);
                self.answer_verdict(request);
                continue;
            }
            let Some(open) = self.accounts.get(&owner) else {
                at += 1;
                continue;
            };
            let mine = in_hand == Some(open.id);
            if !mine && open.lent {
                // Somebody else's conversation; they serve it, or the worker does once the
                // adapter is back.
                at += 1;
                continue;
            }
            // Not a held step's work: the caller reconnects it and asks again.
            if !mine && open.adapter.is_none() {
                return Some(Next::Reconnect(owner));
            }
            let target = match request.kind {
                Kind::Document { .. } | Kind::Attachments | Kind::Verdict => {
                    self.body_target(request.message)
                }
                Kind::Source => self.source_target(request.message),
                Kind::Save => self.save_target(request.message),
            };
            let target = match target {
                Ok(target) => target,
                Err(why) => {
                    self.bodies.pending.remove(at);
                    self.answer_unserved(request, Failure::Failed(why));
                    continue;
                }
            };
            let via = if mine {
                Via::InHand
            } else {
                match self.lend(&owner) {
                    Ok((_, live)) => Via::Lent(live),
                    Err(unreached) if unreached.skip == crate::diagnostics::Skip::Busy => {
                        at += 1;
                        continue;
                    }
                    Err(unreached) => {
                        self.bodies.pending.remove(at);
                        self.answer_unserved(request, Failure::Failed(unreached.why));
                        continue;
                    }
                }
            };
            self.bodies.pending.remove(at);
            let ask = match request.kind {
                Kind::Document { .. } => Ask::Document(target),
                Kind::Source => Ask::Source(target),
                Kind::Attachments => Ask::Attachments(target),
                Kind::Verdict => Ask::Verdict(target),
                Kind::Save => match self.bodies.saves.remove(&request.ticket) {
                    Some(plan) => Ask::Save(target, Box::new(plan)),
                    None => {
                        // Never queued without its plan; answered rather than lost if it were.
                        if let Via::Lent(live) = via {
                            self.give_back(target.account, live);
                        }
                        self.answer_body(request, Err(Failure::Failed("no plan".to_owned())));
                        continue;
                    }
                },
            };
            if let Ask::Document(_) = &ask {
                self.bodies.take_out(request);
            }
            return Some(Next::Step(Step { request, ask, via }));
        }
        None
    }

    /// Settle every request waiting for `owner` as one that could not be served, with `why` —
    /// an account that could not be reconnected. Returns how many left the queue.
    fn fail_bodies_of(&mut self, owner: &str, why: &str) -> usize {
        let mut answered = 0;
        let mut at = 0;
        while at < self.bodies.pending.len() {
            let request = self.bodies.pending[at];
            if self.owner_of_stored(request.message).as_deref() != Some(owner) {
                at += 1;
                continue;
            }
            self.bodies.pending.remove(at);
            self.answer_unserved(request, Failure::Failed(why.to_owned()));
            answered += 1;
        }
        answered
    }

    /// The last held step of a served request: queue the answer, or a document's render.
    fn finish_body(&mut self, request: Request, ask: &Ask, got: Result<Got, Failure>) {
        let owner = &ask.target().owner;
        let got = match got {
            Ok(Got::Document(fetched)) => {
                self.queue_fetched(request, ask.target().account, *fetched);
                return;
            }
            // Superseded while the provider was asked, and answered then.
            _ if matches!(ask, Ask::Document(_))
                && self.bodies.out.remove(&request.ticket).is_none() =>
            {
                return;
            }
            got => got,
        };
        // FR-28's read: stored as the open path stores it. One that found nothing is held; one
        // that failed or was not offered is not, and the next cached open asks again.
        if let Ok(Got::Verdict(report)) = got {
            if let (Some(report), Ok(account)) = (report, self.account(owner)) {
                let _ = sift_sync::ingest::store_opened_headers(
                    &account.store.store,
                    request.message,
                    &report,
                );
            }
            self.answer_verdict(request);
            return;
        }
        let got = match got {
            Ok(got) => got,
            Err(why) => {
                self.answer_unserved(request, why);
                return;
            }
        };
        let result = match got {
            Got::Source(source) => Ok(Answer::Source(source)),
            Got::Attachments(parts) => Ok(Answer::Attachments(crate::attachment::listed(&parts))),
            Got::Saved { written, warning } => Ok(Answer::Saved { written, warning }),
            // Both went their own way above.
            Got::Document(_) | Got::Verdict(_) => {
                Err(Failure::Failed("an answer of the wrong kind".to_owned()))
            }
        };
        self.answer_body(request, result);
    }
}

/// The unheld middle of a served request: its round trips, and nothing of the application.
/// `heard` is set where the server answered any of them, with the message or not (#404).
fn ask_provider(adapter: &dyn ErasedAdapter, ask: &Ask, heard: &mut bool) -> Result<Got, Failure> {
    match ask {
        Ask::Document(target) => {
            // An open whose structure went unanswered asks nothing more.
            let parts = noted(heard, adapter, |a| a.structure(&target.remote))
                .map_err(|e| Failure::of(&e))?;
            crate::document::fetch_body_of(adapter, target, parts)
                .map(|f| Got::Document(Box::new(f)))
        }
        Ask::Source(target) => {
            let source = noted(heard, adapter, |a| a.fetch_source(&target.remote))
                .map_err(|e| Failure::of(&e))?;
            crate::document::source_text(source).map(Got::Source)
        }
        Ask::Attachments(target) => noted(heard, adapter, |a| a.structure(&target.remote))
            .map(Got::Attachments)
            .map_err(|e| Failure::of(&e)),
        // The write is the disk's and not the application's, so it is made here too, with
        // nothing held: a forty-megabyte part written under the hold would be a gesture on the
        // shell's loop waiting for a disk.
        Ask::Save(target, plan) => {
            let bytes = noted(heard, adapter, |a| a.fetch_part(&target.remote, &plan.part))
                .map_err(|e| Failure::of(&e))?;
            crate::attachment::write_fetched(plan, &bytes)
                .map(|(written, warning)| Got::Saved { written, warning })
                .map_err(Failure::Failed)
        }
        // A read that failed withholds nothing — the document is already on screen — so it is
        // an answer that changes nothing rather than a failure.
        Ask::Verdict(target) => Ok(Got::Verdict(
            noted(heard, adapter, |a| a.opened_headers(&target.remote)).ok(),
        )),
    }
}

#[cfg(test)]
mod tests;
