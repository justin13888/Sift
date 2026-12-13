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
//! # Cache first
//!
//! A body NFR-14's cache holds ([`crate::body_cache`]) needs no provider and no lend at all, so
//! [`App::request_body`] answers it at once; a miss is fetched by whoever has the account, and
//! what the fetch brought back is kept.
//!
//! # A cached body's verdict, read behind it
//!
//! A cache hit asks no provider, so a body opened from the cache before its message's FR-28
//! verdict was stored is drawn under a null origin (#269). It is not held back for the verdict:
//! the hit answers at once, and **one** read of the verdict is queued here like any other
//! request — [`Kind::Verdict`], under [`UNASKED`] until a reader asks to hear what it changes.
//! The answer, [`Reconsidered`], says whether the sender can now carry a durable allowance and
//! whether the body should be opened again; the documents drawn under null are attested in
//! place, so only content the verdict newly permits costs a reload.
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
use crate::{App, Live, Locked};

/// What a request asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The rendered body, as [`App::open_document`] renders it.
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reconsidered {
    /// Whether "always load from this sender" now has an attested sender to key on — the
    /// bar's button and D-98's menu item, which are present exactly where this is true.
    pub may_always_allow: bool,
    /// Whether a document of the message drawn under null now withholds fewer positions than
    /// it was drawn withholding: the one case the reader opens the body again, because only a
    /// new document can load what the body view was already refused.
    pub permits_more: bool,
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
    answered: VecDeque<Answered>,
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
    Document(Fetched),
    Source(String),
    Attachments(Vec<PartDescriptor>),
    Saved {
        written: u64,
        warning: crate::attachment::Warning,
    },
    /// FR-28's read, where it answered.
    Verdict(Option<sift_provider::adapter::AuthenticationReport>),
}

/// Whose adapter a served request is asked through.
enum Via {
    /// The caller's: the job serving the request has this account lent already.
    InHand,
    /// Lent for this request alone, and given back after it.
    Lent(Live),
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
    /// **Answered at once where no provider is needed** — a body the cache holds, an
    /// attachment list from the structure a live document was opened from, a message no
    /// account holds — and queued otherwise. Returns whether it was queued, which is whether
    /// somebody now has to serve it ([`App::serve_bodies_held`]). Nothing here reaches a
    /// provider, and no adapter is lent.
    ///
    /// **A cached body whose verdict is still to be read** is answered at once all the same,
    /// and queues that read — once per message, however often it is opened — so this returns
    /// true for it too: somebody has the read to serve (#269).
    pub fn request_body(&mut self, request: Request) -> bool {
        let answered = match request.kind {
            Kind::Document {
                dark,
                increased_contrast,
            } => self
                .open_cached(request.message, dark, increased_contrast, false)
                .map(|opened| {
                    opened
                        .map(|d| Answer::Document(Box::new(d)))
                        .map_err(Failure::Failed)
                }),
            Kind::Attachments => self
                .opened_structure(request.message)
                .map(|parts| Ok(Answer::Attachments(crate::attachment::listed(parts)))),
            Kind::Verdict => self
                .verdict_settled(request.message)
                .then(|| Ok(Answer::Reconsidered(self.reconsider(request.message)))),
            // D-126: a source is never kept, so it is always asked for; and a save's bytes are
            // the provider's, fetched when the person confirmed the path.
            Kind::Source | Kind::Save => None,
        };
        let answered = answered.or_else(|| {
            self.owner_of_stored(request.message)
                .is_none()
                .then(|| Err(Failure::Failed("no account holds this message".to_owned())))
        });
        match answered {
            Some(result) => {
                let verifying = matches!(&result, Ok(Answer::Document(d)) if d.verifying);
                self.answer_body(request, result);
                verifying && self.queue_verdict(request.message, UNASKED)
            }
            None if request.kind == Kind::Verdict => {
                self.queue_verdict(request.message, request.ticket)
            }
            None => {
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

    /// Withdraw a request still waiting — a newer one from the same reader supersedes it.
    /// It is answered as failed, so every request is answered exactly once; one already
    /// being served is not withdrawn, and its answer is the caller's to discard.
    pub fn withdraw_body(&mut self, ticket: u64) -> bool {
        let Some(at) = self.bodies.pending.iter().position(|r| r.ticket == ticket) else {
            return false;
        };
        if let Some(request) = self.bodies.pending.remove(at) {
            self.answer_body(
                request,
                Err(Failure::Failed("superseded by a newer request".to_owned())),
            );
        }
        true
    }

    /// Whether any request is waiting for a provider.
    #[must_use]
    pub fn bodies_pending(&self) -> bool {
        !self.bodies.pending.is_empty()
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
    /// Returns how many were served.
    pub fn serve_bodies_held<L: Locked + ?Sized>(
        lock: &mut L,
        in_hand: Option<(AccountId, &dyn ErasedAdapter)>,
    ) -> usize {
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
                                .with(|app| app.fail_bodies_of(&owner, &unreached.why))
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
            let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                adapter.map_or_else(
                    || Err(Failure::Failed("no adapter was in hand".to_owned())),
                    |adapter| ask_provider(adapter, &ask),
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
                if let Via::Lent(live) = via {
                    app.give_back(account, live);
                }
                app.finish_body(request, &ask, got);
            });
            served += 1;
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
                let reconsidered = self.reconsider(request.message);
                self.answer_body(request, Ok(Answer::Reconsidered(reconsidered)));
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
                    self.answer_body(request, Err(Failure::Failed(why)));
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
                        self.answer_body(request, Err(Failure::Failed(unreached.why)));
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
            return Some(Next::Step(Step { request, ask, via }));
        }
        None
    }

    /// Answer every request waiting for `owner` as failed, with `why` — an account that could
    /// not be reconnected. Returns how many were answered.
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
            self.answer_body(request, Err(Failure::Failed(why.to_owned())));
            answered += 1;
        }
        answered
    }

    /// The last held step of a served request: render what came back, and queue the answer.
    fn finish_body(&mut self, request: Request, ask: &Ask, got: Result<Got, Failure>) {
        let owner = &ask.target().owner;
        let result = got.and_then(|got| match (got, request.kind) {
            (
                Got::Document(fetched),
                Kind::Document {
                    dark,
                    increased_contrast,
                },
            ) => self
                .render_fetched(request.message, owner, fetched, dark, increased_contrast)
                .map(|d| Answer::Document(Box::new(d)))
                .map_err(Failure::Failed),
            (Got::Source(source), _) => Ok(Answer::Source(source)),
            (Got::Attachments(parts), _) => {
                Ok(Answer::Attachments(crate::attachment::listed(&parts)))
            }
            (Got::Saved { written, warning }, _) => Ok(Answer::Saved { written, warning }),
            (Got::Verdict(report), _) => {
                // Stored as the open path stores it: a read that found nothing is held, one
                // that failed or was not offered is not, and the next cached open asks again.
                if let (Some(report), Ok(account)) = (report, self.account(owner)) {
                    let _ = sift_sync::ingest::store_opened_authentication(
                        &account.store.store,
                        request.message,
                        &report,
                    );
                }
                Ok(Answer::Reconsidered(self.reconsider(request.message)))
            }
            (Got::Document(_), _) => Err(Failure::Failed("an answer of the wrong kind".to_owned())),
        });
        self.answer_body(request, result);
    }
}

/// The unheld middle of a served request: its round trips, and nothing of the application.
fn ask_provider(adapter: &dyn ErasedAdapter, ask: &Ask) -> Result<Got, Failure> {
    match ask {
        Ask::Document(target) => crate::document::fetch_body(adapter, target).map(Got::Document),
        Ask::Source(target) => {
            crate::document::fetch_source(adapter, &target.remote).map(Got::Source)
        }
        Ask::Attachments(target) => adapter
            .structure(&target.remote)
            .map(Got::Attachments)
            .map_err(|e| Failure::of(&e)),
        // The write is the disk's and not the application's, so it is made here too, with
        // nothing held: a forty-megabyte part written under the hold would be a gesture on the
        // shell's loop waiting for a disk.
        Ask::Save(target, plan) => {
            let bytes = adapter
                .fetch_part(&target.remote, &plan.part)
                .map_err(|e| Failure::of(&e))?;
            crate::attachment::write_fetched(plan, &bytes)
                .map(|(written, warning)| Got::Saved { written, warning })
                .map_err(Failure::Failed)
        }
        // A read that failed withholds nothing — the document is already on screen — so it is
        // an answer that changes nothing rather than a failure.
        Ask::Verdict(target) => Ok(Got::Verdict(adapter.authentication(&target.remote).ok())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synced message from the recorded corpus, in an account called `mail`.
    fn a_synced_message(app: &mut App) -> LocalId {
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
        listed.first().expect("the corpus has a message").0
    }

    fn document(ticket: u64, message: LocalId) -> Request {
        Request {
            ticket,
            message,
            kind: Kind::Document {
                dark: false,
                increased_contrast: false,
            },
        }
    }

    /// #258 — a body NFR-14's cache holds opens with no provider asked and no adapter lent:
    /// the account's adapter is out with a job the whole time, and the request is still
    /// answered at once, with the body, and the job's lend is untouched.
    #[test]
    fn a_cached_body_opens_without_a_lend() {
        let mut app = App::new();
        let id = a_synced_message(&mut app);
        // The first open fetches, and keeps what it fetched.
        let first = app.open_document(id, false, false).expect("opened");
        assert!(app.close_document(&first.token));
        let hits = app.body_cache_report().hits;

        // A job has the account: its adapter is out.
        let account = app.account("mail").expect("open");
        account.lent = true;
        let adapter = account.adapter.take();

        // Answered at once; what is queued is FR-28's read alone, which the corpus's envelopes
        // did not carry (#269) — and nothing was lent for it.
        app.request_body(document(1, id));
        assert!(
            app.bodies.pending().all(|r| r.kind == Kind::Verdict),
            "a cached body was queued for a provider"
        );
        let answered = app.take_answered();
        assert_eq!(answered.len(), 1);
        let Ok(Answer::Document(opened)) = &answered[0].result else {
            panic!("the cached body did not open: {:?}", answered[0].result);
        };
        assert_eq!(
            opened.html, first.html,
            "the cache rendered a different body"
        );
        assert_eq!(app.body_cache_report().hits, hits + 1);
        // And the attachment list under it is read from the structure the open used.
        assert!(!app.request_body(Request {
            ticket: 2,
            message: id,
            kind: Kind::Attachments,
        }));
        assert!(matches!(
            app.take_answered()[0].result,
            Ok(Answer::Attachments(_))
        ));

        let account = app.account("mail").expect("open");
        assert!(
            account.lent && account.adapter.is_none(),
            "the job's lend was touched"
        );
        account.adapter = adapter;
        account.lent = false;
    }

    /// The application, held by a sync as the worker holds it — and a person who clicks the
    /// message once the sync has the account out.
    struct Clicking<'a> {
        app: &'a mut App,
        click: Option<Request>,
        /// Whether the account was still lent to the sync when the answer was made.
        lent_when_answered: Option<bool>,
    }

    impl Locked for Clicking<'_> {
        fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
            if self.app.account("mail").is_ok_and(|a| a.lent)
                && let Some(click) = self.click.take()
            {
                assert!(self.app.request_body(click), "the click was not queued");
            }
            Some(step(self.app))
        }

        fn answered(&mut self) {
            self.lent_when_answered = self.app.account("mail").ok().map(|a| a.lent);
        }
    }

    /// #258, D-122 as amended — a body asked for while a sync has the account is queued
    /// behind it, and **the sync serves it between two of its steps**, through the adapter it
    /// already has: answered before the walk ends, with the account still lent to the walk,
    /// and nothing else having borrowed it.
    #[test]
    fn a_body_asked_for_during_a_sync_is_served_by_the_sync_between_its_steps() {
        let mut app = App::new();
        let id = a_synced_message(&mut app);
        let mut held = Clicking {
            app: &mut app,
            click: Some(document(7, id)),
            lent_when_answered: None,
        };
        App::sync_held(&mut held, "mail", 5).expect("synced");
        assert!(held.click.is_none(), "the sync never had the account out");
        assert_eq!(
            held.lent_when_answered,
            Some(true),
            "the body was not answered while the sync still had the account"
        );
        let answered = app.take_answered();
        assert_eq!(answered.len(), 1);
        assert_eq!(answered[0].ticket, 7);
        assert!(matches!(answered[0].result, Ok(Answer::Document(_))));
        assert!(!app.bodies_pending());
        let account = app.account("mail").expect("open");
        assert!(!account.lent && account.adapter.is_some());
    }

    /// With nobody holding the account, the worker borrows it for the request alone and gives
    /// it back; with somebody else holding it, the request waits for them.
    #[test]
    fn a_request_borrows_a_free_account_and_waits_for_a_lent_one() {
        let mut app = App::new();
        let id = a_synced_message(&mut app);

        let account = app.account("mail").expect("open");
        account.lent = true;
        let adapter = account.adapter.take();
        assert!(app.request_body(document(1, id)));
        assert_eq!(App::serve_bodies_held(&mut app, None), 0);
        assert!(
            app.bodies_pending(),
            "a request for a lent account was dropped"
        );

        let account = app.account("mail").expect("open");
        account.adapter = adapter;
        account.lent = false;
        assert_eq!(App::serve_bodies_held(&mut app, None), 1);
        assert!(matches!(
            app.take_answered()[0].result,
            Ok(Answer::Document(_))
        ));
        let account = app.account("mail").expect("open");
        assert!(
            !account.lent && account.adapter.is_some(),
            "the borrow was not given back"
        );

        // A newer request withdraws a waiting one, which is answered rather than lost. A source,
        // because the body is cached now and would be answered at once.
        let account = app.account("mail").expect("open");
        account.lent = true;
        let adapter = account.adapter.take();
        assert!(app.request_body(Request {
            ticket: 2,
            message: id,
            kind: Kind::Source,
        }));
        assert!(app.withdraw_body(2));
        assert!(!app.bodies_pending());
        assert!(matches!(
            app.take_answered()[0].result,
            Err(Failure::Failed(_))
        ));
        let account = app.account("mail").expect("open");
        account.adapter = adapter;
        account.lent = false;
    }

    /// #262 — a save is queued like a body: it returns at once, is served by the worker with
    /// the account borrowed for it alone, and writes exactly the path its plan showed, with
    /// the application let go of across both the fetch and the write. A second request for a
    /// plan already written finds the file there and overwrites nothing.
    #[test]
    fn a_save_is_queued_and_written_off_the_hold() {
        /// Removed on success and on panic alike — #137.
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let mut app = App::new();
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        // The oldest message of the corpus is the one with an attachment recorded.
        let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
        let id = listed.last().expect("the corpus has a message").0;
        let attachment = app
            .attachments(id)
            .expect("listed")
            .into_iter()
            .next()
            .expect("the oldest message carries an attachment");
        let part = &attachment.part;
        let directory = Scratch(std::env::temp_dir().join(format!(
            "sift-body-save-{}-{}",
            std::process::id(),
            id.as_u128()
        )));
        let directory = &directory.0;
        std::fs::create_dir_all(directory).expect("scratch");
        let plan = app
            .plan_attachment_save(id, part, directory)
            .expect("planned");
        let path = plan.final_path.clone();

        assert!(app.request_save(1, plan.clone()), "the save was not queued");
        assert!(!path.exists(), "asking wrote before anything served it");
        assert_eq!(App::serve_bodies_held(&mut app, None), 1);
        let answered = app.take_answered();
        assert!(
            matches!(answered[0].result, Ok(Answer::Saved { .. })),
            "{:?}",
            answered[0].result
        );
        assert!(path.exists(), "the shown path was not written");
        let account = app.account("mail").expect("open");
        assert!(!account.lent && account.adapter.is_some());

        assert!(app.request_save(2, plan));
        App::serve_bodies_held(&mut app, None);
        assert!(
            matches!(app.take_answered()[0].result, Err(Failure::Failed(_))),
            "a second write of one plan overwrote the first"
        );
    }
}
