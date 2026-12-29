//! Every search a shell makes of what Sift holds, made off its loop (D-158, NFR-5).
//!
//! # One slot, and the latest request has it
//!
//! A person typing asks for a search at every keystroke and wants the answer to the last. So
//! there is one request, one being made and one answer waiting, for a search, its next page and
//! the selection of every hit together. A newer request takes the older one's place wherever it
//! had got to, and the older one's answer is never called. A search that is being made finds out
//! between two of its steps, which is as soon as anything can: the index's own statement is not
//! interrupted (D-158).
//!
//! It is made on the reads lane, ahead of the gesture in progress and of the counts, and a list
//! asked for meanwhile is read between two of its steps.
//!
//! # A selection is never half gathered
//!
//! Selecting every hit empties the selection when it is asked and fills it when it is answered, on
//! the shell's loop. Between the two there is nothing selected, so a gesture made then is refused
//! rather than made over part of what the person asked for. A gesture already being carried out
//! took its messages with it when it began (D-156), so what arrives here changes nothing in it.
//!
//! What was asked for is every hit that had arrived **when it was asked**. The answer is thrown
//! away if an account was removed or the application replaced in between, because it names
//! messages of an account that is not there: that is what the selection's epoch is for.

use std::sync::atomic::Ordering;

use sift_app::search::{Arrived, Cursor, EveryHit, Report, Searching, Shown};
use sift_foundation::identity::{AccountId, LocalId};

use crate::Failed;
use crate::accounts::{folder_scope, label_of};
use crate::layer::Layer;
use crate::post::{Task, post};
use crate::reads::step_rows;
use crate::work::Job;

/// Why a search has no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unanswered {
    /// A store could not be read, or what it was asked of is gone.
    Failed,
    /// It panicked and was caught — D-47, which forbids reporting one as an ordinary failure.
    Panicked,
}

impl From<Failed> for Unanswered {
    fn from(Failed: Failed) -> Self {
        Self::Failed
    }
}

/// What a search or its next page came to.
pub type LocalAnswer = Result<Report, Unanswered>;
/// What selecting every hit came to: what is now selected.
pub type EveryAnswer = Result<Vec<LocalId>, Unanswered>;

/// What is searched: the query, and what it is narrowed to.
///
/// **No `Debug`, deliberately**, for the reason `SearchRequest` has none.
#[derive(Clone, PartialEq, Eq)]
struct Scope {
    query: String,
    account: Option<AccountId>,
    folder: Option<i64>,
}

/// One request, as the lane reads it.
enum Asked {
    Page {
        scope: Scope,
        after: Option<Cursor>,
        limit: u32,
    },
    Every {
        scope: Scope,
        shown: Shown,
        arrived: Arrived,
        epoch: u64,
    },
}

/// One being made.
enum Making {
    Page(Box<Searching>),
    Every(Box<EveryHit>, u64),
}

/// One made, waiting for the hop.
enum Made {
    Page(LocalAnswer),
    Every(EveryAnswer, u64),
}

/// Who it is answered to.
enum Sink {
    Page(Box<dyn FnOnce(u64, LocalAnswer) + Send>),
    Every(Box<dyn FnOnce(u64, EveryAnswer) + Send>),
}

/// The slot.
#[derive(Default)]
pub(crate) struct Local {
    /// The last ticket issued. Tickets start at one.
    next: u64,
    /// The request whose answer is wanted. Everything else here is of this ticket, or stale.
    wanted: Option<(u64, Sink)>,
    asked: Option<(u64, Asked)>,
    making: Option<(u64, Making)>,
    made: Option<(u64, Made)>,
    /// The query whose every hit was last selected, and what had arrived when it was. Asking
    /// again while that is still the selection, as a shell does once the servers have answered,
    /// adds what the list now shows and nothing that arrived since.
    selected: Option<(Scope, Arrived)>,
}

impl Local {
    /// Take the slot for a request, whatever had it.
    fn ask(&mut self, asked: Asked, sink: Sink) -> u64 {
        self.next += 1;
        self.withdraw();
        self.wanted = Some((self.next, sink));
        self.asked = Some((self.next, asked));
        self.next
    }

    /// Whatever has the slot is no longer wanted, and is never answered.
    fn withdraw(&mut self) {
        self.wanted = None;
        self.asked = None;
        self.making = None;
        self.made = None;
    }

    fn wants(&self, ticket: u64) -> bool {
        self.wanted.as_ref().is_some_and(|(t, _)| *t == ticket)
    }
}

impl Layer {
    /// The local half, from the top — FR-19. `answer` is called once, on the shell's loop, with
    /// the ticket this returns, unless a newer request or [`Layer::cancel_search`] comes first:
    /// it is then never called.
    ///
    /// `account` narrows it to one account and `folder` to one of that account's folders. A
    /// fresher local half supersedes any server half still in flight.
    ///
    /// # Errors
    /// A folder was named without an account, or the layer is shutting down.
    pub fn search(
        &self,
        query: &str,
        account: Option<AccountId>,
        folder: Option<i64>,
        limit: u32,
        answer: impl FnOnce(u64, LocalAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        let scope = Scope {
            query: query.to_owned(),
            account,
            folder: folder_scope(account, folder)?,
        };
        // A fresher local half supersedes any server half still in flight: its answer was to
        // an older query, and delivering it would replace these rows with that one's.
        self.search_generation.fetch_add(1, Ordering::SeqCst);
        self.local_search.lock()?.selected = None;
        self.ask_local(
            Asked::Page {
                scope,
                after: None,
                limit,
            },
            Sink::Page(Box::new(answer)),
        )
    }

    /// The next page of a local half, after the cursor its last one ended at (#293), answered as
    /// [`Layer::search`] is.
    ///
    /// # Errors
    /// As [`Layer::search`].
    pub fn search_more(
        &self,
        query: &str,
        account: Option<AccountId>,
        folder: Option<i64>,
        after: Cursor,
        limit: u32,
        answer: impl FnOnce(u64, LocalAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        let scope = Scope {
            query: query.to_owned(),
            account,
            folder: folder_scope(account, folder)?,
        };
        self.ask_local(
            Asked::Page {
                scope,
                after: Some(after),
                limit,
            },
            Sink::Page(Box::new(answer)),
        )
    }

    /// Select every hit of a query rather than the rows picked — FR-17 (#294). `shown` is what
    /// the shell's list already holds, by who found it: what the local index found is asked the
    /// query's operators again, and what only a server found is not (#484).
    ///
    /// Nothing is selected from here until `answer` is called with what now is. It is not called
    /// where a newer request, [`Layer::select`] or [`Layer::cancel_search`] comes first.
    ///
    /// # Errors
    /// The account is not held, a folder was named without one, or the layer is shutting down.
    /// The selection is left as it was.
    pub fn select_every_hit(
        &self,
        query: &str,
        account: Option<AccountId>,
        folder: Option<i64>,
        shown: Shown,
        answer: impl FnOnce(u64, EveryAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        let scope = Scope {
            query: query.to_owned(),
            account,
            folder: folder_scope(account, folder)?,
        };
        let now = {
            let mut session = self.locked()?;
            // Unlike a search's, an account that is not held is refused: selecting every
            // account's hits for a scope that named one would act on mail nobody asked for.
            if let Some(account) = account {
                label_of(session.app(), account).ok_or(Failed)?;
            }
            let app = session.app_mut();
            app.selection.clear();
            app.selection_from_search = false;
            app.arrived()
        };
        let epoch = self.selection_changed();
        let arrived = {
            let mut local = self.local_search.lock()?;
            let again = local.selected.take().filter(|(of, _)| *of == scope);
            let arrived = again.map_or(now, |(_, arrived)| arrived);
            local.selected = Some((scope.clone(), arrived.clone()));
            arrived
        };
        self.ask_local(
            Asked::Every {
                scope,
                shown,
                arrived,
                epoch,
            },
            Sink::Every(Box::new(answer)),
        )
    }

    fn ask_local(&self, asked: Asked, sink: Sink) -> Result<u64, Failed> {
        let ticket = self.local_search.lock()?.ask(asked, sink);
        if self.dispatch(Job::Reads) {
            Ok(ticket)
        } else {
            // Nothing will run it, which happens only once the layer is shutting down.
            self.withdraw_local();
            Err(Failed)
        }
    }

    /// Withdraw the local search in progress, whichever kind it is.
    pub(crate) fn withdraw_local(&self) {
        if let Ok(mut local) = self.local_search.lock() {
            local.withdraw();
            local.selected = None;
        }
    }

    /// Withdraw a selection of every hit that is still being gathered: the shell has selected
    /// something else.
    pub(crate) fn withdraw_every(&self) {
        if let Ok(mut local) = self.local_search.lock() {
            local.selected = None;
            if matches!(local.wanted, Some((_, Sink::Every(_)))) {
                local.withdraw();
            }
        }
    }

    /// The selection is not what it was, so one being gathered must not take its place. Answers
    /// the new epoch.
    pub(crate) fn selection_changed(&self) -> u64 {
        self.selection_epoch.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Take the wanted search on by one step, on the reads lane. Returns whether there was one.
    pub(crate) fn search_on(&self) -> bool {
        let Some((ticket, work)) = self.next_search() else {
            return false;
        };
        let every = work.epoch();
        // Caught here rather than by the lane, whose catch would drop the ticket with the job.
        let going =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.step_search(work)))
                .unwrap_or_else(|_| Going::Made(Made::none(every, Unanswered::Panicked)));
        {
            let Ok(mut local) = self.local_search.lock() else {
                return false;
            };
            // Superseded while it was away from the slot.
            if !local.wants(ticket) {
                return true;
            }
            match going {
                Going::On(making) => {
                    local.making = Some((ticket, making));
                    return true;
                }
                Going::Made(made) => local.made = Some((ticket, made)),
            }
        }
        self.while_live(|| post(self, Task::Found));
        true
    }

    /// What the lane is to work on: the search being made, or the one asked for since.
    fn next_search(&self) -> Option<(u64, Work)> {
        let mut local = self.local_search.lock().ok()?;
        if let Some((ticket, making)) = local.making.take() {
            return Some((ticket, Work::On(making)));
        }
        let (ticket, asked) = local.asked.take()?;
        Some((ticket, Work::Begin(asked)))
    }

    /// One held step.
    fn step_search(&self, work: Work) -> Going {
        let every = work.epoch();
        let failed = || Made::none(every, Unanswered::Failed);
        if every.is_some_and(|epoch| self.selection_epoch.load(Ordering::SeqCst) != epoch) {
            return Going::Made(failed());
        }
        self.read_step(|session| match step(session.app(), work) {
            Ok(going) => going,
            Err(Failed) => Going::Made(failed()),
        })
        // Stopped, which nobody is told of, or poisoned, which somebody is.
        .unwrap_or_else(|| Going::Made(failed()))
    }
}

/// One step's work.
enum Work {
    Begin(Asked),
    On(Making),
}

impl Work {
    /// The epoch the selection was in when it was asked, where it is to be the selection.
    const fn epoch(&self) -> Option<u64> {
        match self {
            Self::Begin(Asked::Every { epoch, .. }) | Self::On(Making::Every(_, epoch)) => {
                Some(*epoch)
            }
            Self::Begin(Asked::Page { .. }) | Self::On(Making::Page(_)) => None,
        }
    }
}

/// What a step came to.
enum Going {
    On(Making),
    Made(Made),
}

impl Made {
    /// No answer, to a request of the kind `every` says.
    const fn none(every: Option<u64>, why: Unanswered) -> Self {
        match every {
            Some(epoch) => Self::Every(Err(why), epoch),
            None => Self::Page(Err(why)),
        }
    }
}

fn step(app: &sift_app::App, work: Work) -> Result<Going, Failed> {
    Ok(match work {
        // Finding where to look is a step of its own.
        Work::Begin(Asked::Page {
            scope,
            after,
            limit,
        }) => {
            // The same anchor a message-list observation takes, and none means the same thing:
            // D-4's unified stream rather than an account nobody has. FR-20's narrowing is a
            // scope rather than a query term — an operator would have to be parsed, spelled and
            // translated, and the account is a fact the shell already holds.
            let named = scope.account.and_then(|account| label_of(app, account));
            let searching =
                app.begin_search(&scope.query, named.as_deref(), scope.folder, after, limit)?;
            Going::On(Making::Page(Box::new(searching)))
        }
        Work::Begin(Asked::Every {
            scope,
            shown,
            arrived,
            epoch,
        }) => {
            let named = match scope.account {
                None => None,
                Some(account) => Some(label_of(app, account).ok_or(Failed)?),
            };
            let every =
                app.begin_every_hit(&scope.query, named.as_deref(), scope.folder, shown, arrived)?;
            Going::On(Making::Every(Box::new(every), epoch))
        }
        Work::On(Making::Page(mut searching)) => match searching.step(app, step_rows())? {
            None => Going::On(Making::Page(searching)),
            Some(report) => Going::Made(Made::Page(Ok(report))),
        },
        Work::On(Making::Every(mut every, epoch)) => match every.step(app, step_rows())? {
            None => Going::On(Making::Every(every, epoch)),
            Some(ids) => Going::Made(Made::Every(Ok(ids), epoch)),
        },
    })
}

/// Hand the search that was made to whoever asked, if it is still wanted — on the shell's loop,
/// with no lock held. What it selected is selected here, before anybody is told.
pub(crate) fn deliver_found(layer: &Layer) {
    let (ticket, made, sink) = {
        let Ok(mut local) = layer.local_search.lock() else {
            return;
        };
        let Some((ticket, made)) = local.made.take() else {
            return;
        };
        if !local.wants(ticket) {
            return;
        }
        let Some((_, sink)) = local.wanted.take() else {
            return;
        };
        if matches!(made, Made::Every(Err(_), _)) {
            local.selected = None;
        }
        (ticket, made, sink)
    };
    match (made, sink) {
        (Made::Page(answer), Sink::Page(sink)) => sink(ticket, answer),
        (Made::Every(answer, epoch), Sink::Every(sink)) => {
            sink(ticket, answer.and_then(|ids| install(layer, ids, epoch)));
        }
        // A ticket's request and its answer are of one kind.
        (Made::Page(_), Sink::Every(_)) | (Made::Every(..), Sink::Page(_)) => {}
    }
}

/// Make `ids` the selection, unless it has changed since they were asked for.
fn install(layer: &Layer, ids: Vec<LocalId>, epoch: u64) -> EveryAnswer {
    let mut session = layer.locked()?;
    // Under the session, which whatever changes it from another thread holds too.
    if layer.selection_epoch.load(Ordering::SeqCst) != epoch {
        return Err(Unanswered::Failed);
    }
    let app = session.app_mut();
    app.selection.clone_from(&ids);
    app.selection_from_search = true;
    Ok(ids)
}

#[cfg(test)]
mod tests;
