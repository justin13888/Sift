//! Rendering a document that was asked for, with the application let go of: #492, D-92 and D-122
//! as amended.
//!
//! # Three steps, the long one held by nobody
//!
//! 1. **Held:** take the next document off the queue, and read its body from NFR-14's
//!    cache where no fetch brought it.
//! 2. **Let go of:** the stages whose length the sender chose ([`crate::document::prepare`]).
//! 3. **Held:** find the account again by its identity, store what a fetch brought, and give
//!    the page its token.
//!
//! So a request, a store write or another job waits for one of the held steps and never for a
//! render, and a cached body is drawn while a provider is being asked for something else.
//!
//! # Every document asked for is in one place
//!
//! Waiting for a provider ([`Bodies::pending`]), waiting to be rendered ([`Bodies::renders`]),
//! or out with whoever took it from either ([`Bodies::out`]). Its answer is made by whatever
//! takes it out of the last of them, so there is exactly one: a request withdrawn while it is
//! out is answered there and then, its flag stops the render at the next stage, and what comes
//! back finds its ticket gone. **A render nobody wants registers no document**: there is no
//! token to revoke, and the open message does not move. FR-8's *once* ended as it was asked for,
//! not as it is drawn ([`App::leave_allowed_once`]). A body a provider sent for it is kept all
//! the same, as one fetched ahead is, and written by whoever renders rather than by the call
//! that withdrew it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sift_foundation::identity::{AccountId, LocalId};
use sift_foundation::shell_loop::assert_off;

use super::{Answer, Bodies, Failure, Kind, Request, UNASKED};
use crate::document::{Fetched, Prepared, from_cache, prepare};
use crate::{App, Locked};

/// A document asked for and waiting to be rendered.
pub(super) struct Waiting {
    request: Request,
    source: Source,
}

/// Where its body is.
enum Source {
    /// In NFR-14's cache, if anywhere.
    Stored,
    /// Here, from the provider of the account it names.
    Fetched(AccountId, Box<Fetched>),
}

/// A body a provider sent for a document that was withdrawn before its render began.
///
/// **Set down here rather than written where it was withdrawn**: that is the shell's loop,
/// choosing another message, and the write is as long as the body the sender chose.
pub(super) struct Unshown {
    account: AccountId,
    message: LocalId,
    body: Box<Fetched>,
}

/// Whether somebody still wants a document that is out.
pub(super) type Wanted = Arc<AtomicBool>;

/// A document taken off the queue.
enum Taken {
    /// Its body is in hand, or in the cache's own form.
    Render(Request, AccountId, Body, Wanted),
    /// The cache does not hold it: it waits for a provider now.
    Missed,
    /// It could not be rendered at all, and has been answered.
    Settled,
    /// It was a body nobody waits for, and has been written.
    Kept,
}

/// A body before the free step.
enum Body {
    /// As the cache keeps it. Which of its parts is the body is still to be decided, and
    /// deciding reads them, so it is not decided under the hold.
    Cached(Box<crate::body_cache::Body>),
    Fetched(Box<Fetched>),
}

/// What the free step came to.
enum Rendered {
    Page(Box<Fetched>, Box<Prepared>),
    /// The cache's entry lacks a part the body needs.
    Missed,
    /// A stage refused the body, or nobody wants it. What a fetch brought is still here.
    Refused(Box<Fetched>, String),
    /// A stage panicked, and took the body with it.
    Panicked,
}

impl App {
    /// Queue a document for whoever renders. Always true: somebody has it to render.
    pub(super) fn queue_stored(&mut self, request: Request) -> bool {
        self.bodies.renders.push_back(Waiting {
            request,
            source: Source::Stored,
        });
        true
    }

    /// A provider sent a document's body: it is rendered next, unless nobody wants it any more.
    pub(super) fn queue_fetched(&mut self, request: Request, account: AccountId, body: Fetched) {
        if self.bodies.out.remove(&request.ticket).is_none() {
            self.keep_unshown(account, request.message, body);
            return;
        }
        self.bodies.renders.push_back(Waiting {
            request,
            source: Source::Fetched(account, Box::new(body)),
        });
    }

    /// `message`'s body is in the cache now, from a fetch no request made: a document waiting to
    /// ask a provider for it does not have to.
    pub(crate) fn body_arrived(&mut self, message: LocalId) {
        let mut at = 0;
        while at < self.bodies.pending.len() {
            let request = self.bodies.pending[at];
            if request.message == message && matches!(request.kind, Kind::Document { .. }) {
                self.bodies.pending.remove(at);
                self.queue_stored(request);
            } else {
                at += 1;
            }
        }
    }

    /// Whether whoever renders has something to do: a document to render, or the body of one
    /// nobody wants any more to write.
    #[must_use]
    pub fn renders_pending(&self) -> bool {
        !self.bodies.renders.is_empty() || !self.bodies.unshown.is_empty()
    }

    /// Take `ticket` from whoever has it to render, or is fetching or rendering it now.
    /// `None` where nobody does. **Nothing is written here**: a body it already had is left for
    /// whoever renders ([`Unshown`]).
    pub(super) fn withdraw_document(&mut self, ticket: u64) -> Option<Request> {
        if let Some((request, wanted)) = self.bodies.out.remove(&ticket) {
            wanted.store(false, Ordering::Relaxed);
            return Some(request);
        }
        let at = self
            .bodies
            .renders
            .iter()
            .position(|w| w.request.ticket == ticket)?;
        let Waiting { request, source } = self.bodies.renders.remove(at)?;
        if let Source::Fetched(account, body) = source {
            self.bodies.unshown.push_back(Unshown {
                account,
                message: request.message,
                body,
            });
        }
        Some(request)
    }

    /// Answer every document asked for as failed: the views they were for are going (D-92's
    /// *a shed that destroys the view mid-render cancels the render*).
    pub(crate) fn abandon_documents(&mut self) {
        let is_document = |r: &Request| matches!(r.kind, Kind::Document { .. });
        let tickets: Vec<u64> = (self.bodies.pending.iter().filter(|r| is_document(r)))
            .chain(self.bodies.renders.iter().map(|w| &w.request))
            .chain(self.bodies.out.values().map(|(request, _)| request))
            .map(|r| r.ticket)
            .collect();
        for ticket in tickets {
            self.withdraw_body(ticket);
        }
    }

    /// Render every document waiting for it, oldest first, holding `lock` for the store's and
    /// the broker's part of each and for nothing else.
    pub fn serve_renders_held<L: Locked + ?Sized>(lock: &mut L) {
        while let Some(Some(taken)) = lock.with(Self::take_render) {
            let (request, account, body, wanted) = match taken {
                Taken::Render(request, account, body, wanted) => (request, account, body, wanted),
                Taken::Missed => {
                    lock.wants_provider();
                    continue;
                }
                Taken::Settled => {
                    lock.answered();
                    continue;
                }
                Taken::Kept => continue,
            };
            lock.let_go();
            // A panic is this message's and not the queue's: it is answered, and the next is
            // rendered (D-47).
            let rendered = catch_unwind(AssertUnwindSafe(|| render(request, body, &wanted)))
                .unwrap_or(Rendered::Panicked);
            let asks = lock.with(|app| app.finish_render(request, account, rendered));
            if asks == Some(true) {
                lock.wants_provider();
            }
            lock.answered();
        }
    }

    fn take_render(&mut self) -> Option<Taken> {
        // First, so that a document asked for again since finds its body in the cache.
        if let Some(Unshown {
            account,
            message,
            body,
        }) = self.bodies.unshown.pop_front()
        {
            self.keep_unshown(account, message, *body);
            return Some(Taken::Kept);
        }
        let Waiting { request, source } = self.bodies.renders.pop_front()?;
        let owner = self
            .owner_of_stored(request.message)
            .and_then(|owner| self.accounts.get(&owner));
        let Some(account) = owner else {
            self.answer_body(request, Err(gone()));
            return Some(Taken::Settled);
        };
        let (account, body) = match source {
            Source::Fetched(account, body) => (account, Body::Fetched(body)),
            Source::Stored => {
                let now = self.clock.wall_millis();
                let id = account.id;
                match crate::body_cache::get(&account.store.store, request.message, now) {
                    Some(body) => (id, Body::Cached(Box::new(body))),
                    None => {
                        self.count_lookup(false);
                        self.bodies.pending.push_back(request);
                        return Some(Taken::Missed);
                    }
                }
            }
        };
        let wanted = self.bodies.take_out(request);
        Some(Taken::Render(request, account, body, wanted))
    }

    /// The last held step. Whether a provider now has something to be asked: the body, where
    /// the cache turned out not to hold it, or its verdict (#269).
    fn finish_render(&mut self, request: Request, account: AccountId, rendered: Rendered) -> bool {
        let wanted = self.bodies.out.remove(&request.ticket).is_some();
        let (fetched, page) = match rendered {
            Rendered::Missed => {
                self.count_lookup(false);
                if wanted {
                    self.bodies.pending.push_back(request);
                }
                return wanted;
            }
            Rendered::Panicked => {
                if wanted {
                    let why = "a stage of the pipeline failed on it".to_owned();
                    self.answer_body(request, Err(Failure::Failed(why)));
                }
                return false;
            }
            Rendered::Page(fetched, page) => (fetched, Ok(page)),
            Rendered::Refused(fetched, why) => (fetched, Err(why)),
        };
        if fetched.cached {
            self.count_lookup(true);
        }
        if !wanted {
            self.keep_unshown(account, request.message, *fetched);
            return false;
        }
        let page = match page {
            Ok(page) => page,
            Err(why) => {
                self.answer_body(request, Err(Failure::Failed(why)));
                return false;
            }
        };
        // D-122: the account is found again by what does not change, and a message it no longer
        // holds has nothing written for it.
        let Some(owner) = self
            .owner_of_stored(request.message)
            .filter(|owner| self.accounts.get(owner).is_some_and(|a| a.id == account))
        else {
            self.answer_body(request, Err(gone()));
            return false;
        };
        let Kind::Document {
            dark,
            increased_contrast,
        } = request.kind
        else {
            return false;
        };
        // A cached body asked nobody, so its verdict may be still to be read; a fetched one was
        // asked for it with the body.
        let verifying = fetched.cached && self.verdict_to_read(&owner, request.message);
        let result = self
            .commit_rendered(
                request.message,
                &owner,
                *fetched,
                *page,
                dark,
                increased_contrast,
            )
            .map(|mut document| {
                if verifying {
                    self.await_verdict(&mut document);
                }
                Answer::Document(Box::new(document))
            })
            .map_err(Failure::Failed);
        self.answer_body(request, result);
        verifying && self.queue_verdict(request.message, UNASKED)
    }

    /// Keep a body a provider sent for a document nobody is waiting for, as one fetched ahead
    /// is kept: unopened, and indexed when it is opened. Nothing is kept where the message or
    /// its account has gone.
    fn keep_unshown(&mut self, account: AccountId, message: LocalId, fetched: Fetched) {
        assert_off("writing a body nobody waits for");
        let Fetched {
            body,
            headers,
            kept: Some(parts),
            ..
        } = fetched
        else {
            return;
        };
        let body = crate::body_cache::Body {
            structure: body.parts,
            parts,
            invitation: body.invitation,
        };
        // No gate was asked before this fetch, as prefetch's is, so the budget is kept here.
        if (self.keep_prefetched(account, message, &body, headers.as_ref())).is_some() {
            self.tend_over_budget(message);
        }
    }
}

impl Bodies {
    /// Record that `request` is out with a provider or a render, and what stops it.
    pub(super) fn take_out(&mut self, request: Request) -> Wanted {
        let wanted = Arc::new(AtomicBool::new(true));
        self.out
            .insert(request.ticket, (request, Arc::clone(&wanted)));
        wanted
    }
}

/// The free step: which part is the body, and every stage that needs only it.
fn render(request: Request, body: Body, wanted: &Wanted) -> Rendered {
    let fetched = match body {
        Body::Fetched(fetched) => fetched,
        Body::Cached(cached) => match from_cache(*cached) {
            Some(fetched) => Box::new(fetched),
            None => return Rendered::Missed,
        },
    };
    let Kind::Document {
        dark,
        increased_contrast,
    } = request.kind
    else {
        return Rendered::Refused(fetched, "an answer of the wrong kind".to_owned());
    };
    let unwanted = || !wanted.load(Ordering::Relaxed);
    match prepare(&fetched.body, dark, increased_contrast, &unwanted) {
        Ok(page) => Rendered::Page(fetched, Box::new(page)),
        Err(why) => Rendered::Refused(fetched, why),
    }
}

#[cfg(test)]
impl App {
    /// Ask, and render here what the cache holds. Whether a provider has to be asked for
    /// anything now — the body, or its verdict.
    pub(crate) fn ask_drawing(&mut self, request: Request) -> bool {
        self.request_body(request);
        Self::serve_renders_held(self);
        !self.bodies.pending.is_empty()
    }
}

fn gone() -> Failure {
    Failure::Failed("no account holds this message".to_owned())
}

impl core::fmt::Debug for Unshown {
    /// Names the message, and nothing of its body.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Unshown")
            .field("message", &self.message)
            .finish_non_exhaustive()
    }
}

impl core::fmt::Debug for Waiting {
    /// Names the request, and nothing of the body beside it.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Waiting")
            .field("request", &self.request)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
