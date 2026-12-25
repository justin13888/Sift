//! FR-19, FR-20 and FR-21 — search: the local half, answered at once, and the server half,
//! made on the worker.

use std::sync::atomic::Ordering;

use sift_app::search::{Cursor, Operator, Report, TokenCheck};
use sift_foundation::identity::{AccountId, LocalId};

use crate::accounts::{folder_scope, label_of};
use crate::bodies::serve_waiting;
use crate::layer::{Held, Layer};
use crate::post::{Task, post};
use crate::work::{Job, SearchRequest};
use crate::{Failed, count};

/// What a server half came to: the local and the server's results merged, or a failure.
pub type ServerAnswer = Result<Report, Failed>;

/// The operators FR-20's grammar has, in the order it lists them.
#[must_use]
pub const fn query_operators() -> &'static [Operator] {
    sift_app::search::OPERATORS
}

/// How each token of a query being typed is read, as the grammar reads it.
#[must_use]
pub fn check_query(query: &str) -> Vec<TokenCheck> {
    sift_app::search::check(query)
}

impl Layer {
    /// The local half, from the top — FR-19.
    ///
    /// `account` narrows it to one account and `folder` to one of that account's folders. A
    /// fresher local half supersedes any server half still in flight.
    ///
    /// # Errors
    /// A folder was named without an account or is not one it has, or the index could not be
    /// read.
    pub fn search(
        &self,
        query: &str,
        account: Option<AccountId>,
        folder: Option<i64>,
        limit: u32,
    ) -> Result<Report, Failed> {
        let report = self.local_search(query, account, folder, None, limit)?;
        // A fresher local half supersedes any server half still in flight: its answer was to
        // an older query, and delivering it would replace these rows with that one's.
        self.search_generation.fetch_add(1, Ordering::SeqCst);
        Ok(report)
    }

    /// The next page of a local half, after the cursor its last one ended at (#293).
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
    ) -> Result<Report, Failed> {
        self.local_search(query, account, folder, Some(after), limit)
    }

    /// Select every hit of a query rather than the rows picked — FR-17 (#294) — and answer how
    /// many. `shown` is what the shell's list already holds.
    ///
    /// # Errors
    /// The account is not held, or the search failed.
    pub fn select_every_hit(
        &self,
        query: &str,
        account: Option<AccountId>,
        folder: Option<i64>,
        shown: &[LocalId],
    ) -> Result<u32, Failed> {
        let folder = folder_scope(account, folder)?;
        let mut session = self.locked()?;
        // Unlike a search's, an account that is not held is refused: selecting every
        // account's hits for a scope that named one would act on mail nobody asked for.
        let named = match account {
            None => None,
            Some(account) => Some(label_of(session.app(), account).ok_or(Failed)?),
        };
        Ok(count(session.app_mut().select_every_hit(
            query,
            named.as_deref(),
            folder,
            shown,
        )?))
    }

    /// Ask the providers that can search server-side, on the worker — FR-21 — and answer the
    /// generation the callback will carry.
    ///
    /// A newer search or [`Layer::cancel_search`] withdraws `answer`, which is then never
    /// called.
    ///
    /// # Errors
    /// A folder was named without an account, or the layer is shutting down.
    pub fn search_server(
        &self,
        query: &str,
        account: Option<AccountId>,
        folder: Option<i64>,
        limit: u32,
        answer: impl FnOnce(u64, ServerAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        let folder = folder_scope(account, folder)?;
        let generation = self.search_generation.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut pending = self.server_search.lock()?;
            pending.request = Some(SearchRequest {
                generation,
                query: query.to_owned(),
                account,
                folder,
                limit,
            });
            pending.sink = Some((generation, Box::new(answer)));
        }
        self.dispatch(Job::Search)
            .then_some(generation)
            .ok_or(Failed)
    }

    /// Withdraw the search in progress: its answer is not delivered.
    ///
    /// # Errors
    /// The search is poisoned.
    pub fn cancel_search(&self) -> Result<(), Failed> {
        self.search_generation.fetch_add(1, Ordering::SeqCst);
        let mut pending = self.server_search.lock()?;
        pending.request = None;
        pending.sink = None;
        pending.done = None;
        Ok(())
    }

    /// The local half, from the top or after a cursor, with the session held for its store
    /// reads.
    fn local_search(
        &self,
        query: &str,
        account: Option<AccountId>,
        folder: Option<i64>,
        after: Option<Cursor>,
        limit: u32,
    ) -> Result<Report, Failed> {
        let folder = folder_scope(account, folder)?;
        let mut session = self.locked()?;
        // The same anchor a message-list observation takes, and none means the same thing:
        // D-4's unified stream rather than an account nobody has. FR-20's narrowing is a scope
        // rather than a query term — an operator would have to be parsed, spelled and
        // translated, and the account is a fact the shell already holds.
        let named = account.and_then(|account| label_of(session.app(), account));
        let app = session.app_mut();
        Ok(match after {
            None => app.search_in(query, named.as_deref(), folder, limit),
            Some(after) => app.search_after(query, named.as_deref(), folder, after, limit),
        }?)
    }
}

/// FR-21's server half, on the worker: ask, then hop the answer to the shell's loop.
///
/// **Held a step at a time** — D-122. [`sift_app::App::search_with_server_held`] lends each
/// account's adapter for its conversation and takes the session only for the plan, the store
/// reads, the ingest and the merge, so a gesture on the shell's loop made during a server
/// search waits for a store step rather than for the provider. An account whose adapter is
/// already out — a flush the shell's loop started — is refused as busy, as D-122 refuses a
/// second job, and the report says its half was skipped.
///
/// A request superseded before this reached it is not sent: nothing leaves the process for a
/// query nobody is looking at any more.
pub(crate) fn search_now(layer: &Layer) {
    let Some(request) = layer
        .server_search
        .lock()
        .ok()
        .and_then(|mut pending| pending.request.take())
    else {
        return;
    };
    if layer.search_generation.load(Ordering::SeqCst) != request.generation {
        return;
    }
    let mut held = Held::new(layer);
    let named = match request.account {
        None => Some(None),
        Some(account) => {
            sift_app::Locked::with(&mut held, |app| label_of(app, account).map(Some)).flatten()
        }
    };
    // `Held` notifies a waiter after every step, which is where an adapter comes back.
    let report = named.and_then(|named| {
        sift_app::App::search_with_server_held(
            &mut held,
            &request.query,
            named.as_deref(),
            request.folder,
            request.limit,
        )
        .ok()
    });
    if let Ok(mut pending) = layer.server_search.lock() {
        pending.done = Some((request.generation, report.ok_or(Failed)));
    }
    serve_waiting(layer);
    layer.while_live(|| {
        post(layer, Task::Searched);
    });
}

/// Hand the server half's answer to the shell that asked, if it is still the current search.
///
/// Taken whole and every lock released before the callback, for the reason
/// [`deliver`](crate::announce::deliver) gives: a shell may call back into the layer on the
/// next turn of its loop, and a search callback that redraws the list can reach [`Layer::search`] synchronously.
pub(crate) fn deliver_search(layer: &Layer) {
    let (generation, report, sink) = {
        let Ok(mut pending) = layer.server_search.lock() else {
            return;
        };
        let Some((generation, report)) = pending.done.take() else {
            return;
        };
        let Some((_, sink)) = pending.sink.take_if(|(g, _)| *g == generation) else {
            return;
        };
        (generation, report, sink)
    };
    // Superseded between the worker's answer and this turn of the loop.
    if layer.search_generation.load(Ordering::SeqCst) != generation {
        return;
    }
    sink(generation, report);
}
