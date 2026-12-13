//! Asking for a message's body, its source or its attachment list without the shell's loop
//! waiting on a provider — #258, D-122 as amended.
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
//! A body the cache holds needs no provider and no lend at all, so [`App::request_body`]
//! answers it at once. The cache itself is #259's; what is here is the seam it plugs into
//! ([`BodyCache`]), with a default that holds nothing.
//!
//! # Bounded
//!
//! Every waiting request is one a shell asked for, and the boundary lets a shell have one of
//! each kind waiting per reader: a newer request supersedes an older one still waiting
//! ([`App::withdraw_body`]). Answers wait here only until the next hop takes them.

use std::collections::VecDeque;

use sift_foundation::identity::{AccountId, LocalId};
use sift_mime::select::PartDescriptor;
use sift_provider::adapter::Failure as ProviderFailure;
use sift_provider::erased::{ErasedAdapter, ProviderError};

use crate::attachment::Attachment;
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
}

/// What the body cache keeps of a message: the structure, the part the open chose, and
/// D-39's state — everything stages 3 to 7 need, so a cached body renders with no request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Body {
    pub parts: Vec<PartDescriptor>,
    pub selected: sift_pipeline::Selected,
    pub sealed: Option<sift_mime::select::Sealed>,
}

/// The seam an open consults before it asks a provider — #259's body cache.
///
/// A cache behind it must keep the hard constraint every cache does: an explicit byte budget,
/// an eviction policy, and its live size reported through [`BodyCache::bytes`].
pub trait BodyCache: Send {
    /// The body of `message` in `account`, where the cache holds it.
    fn body(&mut self, account: AccountId, message: LocalId) -> Option<Body>;
    /// Offer a body a provider just answered with. A cache may decline it.
    fn keep(&mut self, account: AccountId, message: LocalId, body: &Body);
    /// What the cache holds now, in bytes.
    fn bytes(&self) -> u64;
}

/// The default: holds nothing, so every open asks its provider, exactly as before the seam.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoBodyCache;

impl BodyCache for NoBodyCache {
    fn body(&mut self, _: AccountId, _: LocalId) -> Option<Body> {
        None
    }
    fn keep(&mut self, _: AccountId, _: LocalId, _: &Body) {}
    fn bytes(&self) -> u64 {
        0
    }
}

/// What one served request asks its provider.
enum Ask {
    Document(BodyTarget),
    Source(BodyTarget),
    Attachments(BodyTarget),
}

impl Ask {
    const fn target(&self) -> &BodyTarget {
        match self {
            Self::Document(t) | Self::Source(t) | Self::Attachments(t) => t,
        }
    }
}

/// What the provider answered, before it is rendered under the hold.
enum Got {
    Document(Fetched),
    Source(String),
    Attachments(Vec<PartDescriptor>),
}

/// Whose adapter a served request is asked through.
enum Via {
    /// The caller's: the job serving the request has this account lent already.
    InHand,
    /// Lent for this request alone, and given back after it.
    Lent(Live),
}

/// One request taken from the queue, with what to ask and through which adapter.
struct Step {
    request: Request,
    ask: Ask,
    via: Via,
}

impl App {
    /// Replace the body cache — #259's, or a test's.
    pub fn set_body_cache(&mut self, cache: Box<dyn BodyCache>) {
        self.body_cache = cache;
    }

    /// What the body cache holds now, in bytes.
    #[must_use]
    pub fn body_cache_bytes(&self) -> u64 {
        self.body_cache.bytes()
    }

    /// Ask for a body, a source or an attachment list — #258.
    ///
    /// **Answered at once where no provider is needed** — a body the cache holds, an
    /// attachment list from the structure a live document was opened from, a message no
    /// account holds — and queued otherwise. Returns whether it was queued, which is whether
    /// somebody now has to serve it ([`App::serve_bodies_held`]). Nothing here reaches a
    /// provider, and no adapter is lent.
    pub fn request_body(&mut self, request: Request) -> bool {
        let answered = match request.kind {
            Kind::Document {
                dark,
                increased_contrast,
            } => self
                .open_cached(request.message, dark, increased_contrast)
                .map(|opened| {
                    opened
                        .map(|d| Answer::Document(Box::new(d)))
                        .map_err(Failure::Failed)
                }),
            Kind::Attachments => self
                .opened_structure(request.message)
                .map(|parts| Ok(Answer::Attachments(crate::attachment::listed(parts)))),
            // D-126: a source is never kept, so it is always asked for.
            Kind::Source => None,
        };
        let answered = answered.or_else(|| {
            self.owner_of_stored(request.message)
                .is_none()
                .then(|| Err(Failure::Failed("no account holds this message".to_owned())))
        });
        match answered {
            Some(result) => {
                self.answer_body(request, result);
                false
            }
            None => {
                self.bodies.pending.push_back(request);
                true
            }
        }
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
        while let Some(Some(step)) = lock.with(|app| app.next_body(in_hand.map(|(id, _)| id))) {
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
    fn next_body(&mut self, in_hand: Option<AccountId>) -> Option<Step> {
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
            let target = match request.kind {
                Kind::Document { .. } | Kind::Attachments => self.body_target(request.message),
                Kind::Source => self.source_target(request.message),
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
            };
            return Some(Step { request, ask, via });
        }
        None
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

    /// A cache holding one body, and counting how often it was offered one.
    struct Holding {
        body: Option<Body>,
        offered: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl BodyCache for Holding {
        fn body(&mut self, _: AccountId, _: LocalId) -> Option<Body> {
            self.body.clone()
        }
        fn keep(&mut self, _: AccountId, _: LocalId, _: &Body) {
            self.offered
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        fn bytes(&self) -> u64 {
            0
        }
    }

    /// #258 — a body the cache holds opens with no provider asked and no adapter lent: the
    /// account's adapter is out with a job the whole time, and the request is still answered
    /// at once, with the body, and the job's lend is untouched.
    #[test]
    fn a_cached_body_opens_without_a_lend() {
        let mut app = App::new();
        let id = a_synced_message(&mut app);
        let target = app.body_target(id).expect("a target");
        let body = {
            let account = app.account("mail").expect("open");
            let adapter = account.adapter.as_ref().expect("an adapter");
            crate::document::fetch_body(adapter.as_ref(), &target)
                .expect("fetched")
                .body
        };
        let offered = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        app.set_body_cache(Box::new(Holding {
            body: Some(body),
            offered: offered.clone(),
        }));

        // A job has the account: its adapter is out.
        let account = app.account("mail").expect("open");
        account.lent = true;
        let adapter = account.adapter.take();

        assert!(
            !app.request_body(document(1, id)),
            "a cached body was queued for a provider"
        );
        let answered = app.take_answered();
        assert_eq!(answered.len(), 1);
        let Ok(Answer::Document(opened)) = &answered[0].result else {
            panic!("the cached body did not open: {:?}", answered[0].result);
        };
        assert!(!opened.html.is_empty());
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
        assert_eq!(
            offered.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "a body the cache answered was offered back to it"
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

        // A newer request withdraws a waiting one, which is answered rather than lost.
        let account = app.account("mail").expect("open");
        account.lent = true;
        let adapter = account.adapter.take();
        assert!(app.request_body(document(2, id)));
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
}
