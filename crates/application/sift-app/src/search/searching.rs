//! A search made in bounded steps, so nobody waits for one that is reading a slow disk
//! (D-158, NFR-5).
//!
//! A search is made at every keystroke and reads every account it covers. Made in one call it
//! holds the application for as long as the disk takes. So it is a value that holds what it has
//! found so far and borrows nothing: [`Searching::step`] does a bounded part of it, and between
//! two steps the caller lets go of the application, looks whether a newer search was asked for,
//! and drops this one if so.
//!
//! [`App::search`] is the same steps run one after another for a caller that shares the
//! application with nobody, so what the harness and the benchmark measure is what a shell gets.
//!
//! # One pass, and another where a pass came up short
//!
//! A pass gathers each account's leading matches ([`Gathering`]) and then reads rows in the merged
//! order ([`Assembling`]) until the page is full. An account that was cut has not said what comes
//! after its last match, so nothing past that place is read from anybody. Where the page is not
//! full by then, because messages went away while the search was being made, the next pass starts
//! after that place. Selecting every hit is the same thing with no page to fill.

use std::collections::{HashSet, VecDeque};

use sift_foundation::limits::L59_READ_STEP_ROWS;
use sift_foundation::shell_loop::assert_off;

use super::matching::{Matched, Matching, still_asked, still_matching};
use super::*;
use crate::budget::Budget;
use crate::pending::Pending;
use crate::rows::{Listed, rows_through};

/// What a debug build says it was doing when it finds one of these on the shell's loop.
const READ: &str = "a search's store read";

/// How much of a step's reading a caller that shares the application with nobody takes at once.
pub(super) fn step_rows() -> u32 {
    u32::try_from(L59_READ_STEP_ROWS).unwrap_or(u32::MAX)
}

/// An open account, by identity.
fn open(app: &App, id: AccountId) -> Option<&OpenAccount> {
    app.accounts.values().find(|a| a.id == id)
}

/// The last message each account held at one moment, by identity.
///
/// Identities are minted in the order messages arrive, so a message that arrived after that moment
/// has a later one. Mail held from a time when the clock was ahead has one too, and is left out
/// with it: an act on every hit then does less than it might, never more.
#[derive(Debug, Clone, Default)]
pub struct Arrived(HashMap<AccountId, LocalId>);

/// Each account's leading matches, being gathered.
pub(super) struct Gathering {
    folder: Option<i64>,
    /// The place in D-79's order they come after, and how many are asked of each account.
    after: Option<Position>,
    limit: u32,
    upto: Option<Arrived>,
    /// The accounts not yet finished, the one being matched first.
    accounts: VecDeque<AccountId>,
    at: Option<Matching>,
    pub(super) gathered: Gathered,
}

/// What a pass gathered.
#[derive(Default)]
pub(super) struct Gathered {
    pub owner: HashMap<u128, AccountId>,
    pub candidates: Vec<Result_>,
    /// How much had been written to each account's store when its matching began.
    written: HashMap<AccountId, u64>,
    /// The earliest place an account was cut at. Nothing past it can be ordered.
    horizon: Option<Position>,
}

impl Gathering {
    pub(super) fn new(
        accounts: &[AccountId],
        folder: Option<i64>,
        after: Option<Position>,
        limit: u32,
        upto: Option<Arrived>,
    ) -> Self {
        Self {
            folder,
            after,
            limit,
            upto,
            accounts: accounts.iter().copied().collect(),
            at: None,
            gathered: Gathered::default(),
        }
    }

    /// Gather some more, and answer whether every account is done with.
    ///
    /// An account removed since the search began contributes nothing.
    pub(super) fn step(&mut self, app: &App, query: &Query, rows: u32) -> Result<bool, String> {
        assert_off(READ);
        let Some(&id) = self.accounts.front() else {
            return Ok(true);
        };
        let Some(account) = open(app, id) else {
            self.next_account();
            return Ok(self.accounts.is_empty());
        };
        let Some(matching) = self.at.as_mut() else {
            let upto = match &self.upto {
                None => None,
                Some(Arrived(held)) => match held.get(&id) {
                    Some(&upto) => Some(upto),
                    // Added since: none of its mail had arrived.
                    None => {
                        self.next_account();
                        return Ok(self.accounts.is_empty());
                    }
                },
            };
            self.at = Matching::begin(account, query, self.folder, self.after, self.limit, upto)?;
            if self.at.is_none() {
                self.next_account();
            }
            return Ok(self.accounts.is_empty());
        };
        if let Some(matched) = matching.step(account, rows)? {
            self.gathered.written.insert(id, matching.written);
            self.gather(id, matched);
            self.next_account();
        }
        Ok(self.accounts.is_empty())
    }

    fn next_account(&mut self) {
        self.accounts.pop_front();
        self.at = None;
    }

    fn gather(&mut self, id: AccountId, matched: Matched) {
        for (message, features) in matched.rows {
            let message = message.as_u128();
            self.gathered.owner.insert(message, id);
            self.gathered.candidates.push(Result_ {
                message,
                source: merge::Source::Local,
                features,
                local_score: None,
            });
        }
        let horizon = self.gathered.horizon.take();
        self.gathered.horizon = match (horizon, matched.cut) {
            (Some(a), Some(b)) => Some(if b.precedes(&a) { b } else { a }),
            (a, b) => a.or(b),
        };
    }
}

/// Rows read in the merged order, until a page is full.
///
/// D-79's order across accounts and sources, and only then the limit — applied to what the user
/// will actually see, so a row the overlay hides does not use up a place.
///
/// Past the limit it goes on only to learn whether one more local row is visible (#293): each
/// account is asked for one more than its share of the limit, so the first visible row past it is
/// among them if it exists, and a page that found exactly `limit` is not reported as cut.
pub(super) struct Assembling {
    order: VecDeque<Result_>,
    owner: HashMap<u128, AccountId>,
    /// How much had been written to each account's store when its matching began, and when the
    /// text was last asked of what is left of its matches.
    written: HashMap<AccountId, u64>,
    asked: HashMap<AccountId, u64>,
    horizon: Option<Position>,
    folder: Option<i64>,
    /// How many hits are wanted. `None` for all there are.
    limit: Option<usize>,
    /// Each account's overlay, made again only where what is pending changes.
    pending: HashMap<AccountId, Pending>,
    /// The hits, for the caller to take, and how many there have been.
    pub(super) hits: Vec<Hit>,
    taken: usize,
    /// Whether a local row past the limit is visible.
    more: bool,
    done: bool,
}

/// Where reading the merged order ended.
pub(super) enum Ended {
    /// These are all of them.
    Whole,
    /// The page is full, and a local row past it is visible.
    Full,
    /// An account was cut here, and what comes after has not been looked at.
    Cut(Position),
}

impl Assembling {
    pub(super) fn new(
        query: &Query,
        gathered: Gathered,
        folder: Option<i64>,
        limit: Option<usize>,
    ) -> Self {
        Self {
            order: merge::merge(query, gathered.candidates).into(),
            owner: gathered.owner,
            asked: gathered.written.clone(),
            written: gathered.written,
            horizon: gathered.horizon,
            folder,
            limit,
            pending: HashMap::new(),
            hits: Vec::new(),
            taken: 0,
            more: false,
            done: false,
        }
    }

    /// Read some more rows, and answer where it ended once it has.
    pub(super) fn step(
        &mut self,
        app: &App,
        query: &Query,
        rows: u32,
    ) -> Result<Option<Ended>, String> {
        assert_off(READ);
        self.ask_again(app, query)?;
        let mut budget = Budget::of(rows);
        while !self.done
            && let Some(some) = budget.take()
        {
            self.read(app, query, some as usize)?;
        }
        Ok(self.done.then_some(match self.horizon {
            _ if self.more => Ended::Full,
            Some(place) => Ended::Cut(place),
            None => Ended::Whole,
        }))
    }

    /// Where an account was written to since its text was last asked, ask it of every match not
    /// yet read. All of them at once, because the index is no quicker about a few.
    fn ask_again(&mut self, app: &App, query: &Query) -> Result<(), String> {
        for (&id, asked) in &mut self.asked {
            let Some(account) = open(app, id) else {
                continue;
            };
            let now = account.store.store.total_changes();
            if *asked == now {
                continue;
            }
            *asked = now;
            let of = |r: &Result_| {
                matches!(r.source, merge::Source::Local) && self.owner.get(&r.message) == Some(&id)
            };
            let left: Vec<LocalId> = self
                .order
                .iter()
                .filter(|r| of(r))
                .map(|r| LocalId::from_u128(r.message))
                .collect();
            if left.is_empty() {
                continue;
            }
            let still = still_matching(account, query, &left)?;
            self.order.retain(|r| !of(r) || still.contains(&r.message));
        }
        Ok(())
    }

    /// The hits as a page of their own, once [`step`](Self::step) has said where they end. One
    /// that came up short continues after the last place looked at, not after its last hit.
    pub(super) fn into_report(self, query: &Query, ended: &Ended) -> Report {
        let next = match ended {
            Ended::Whole => None,
            Ended::Full => Some(after(&self.hits)),
            Ended::Cut(place) => Some(Cursor {
                after: Some(*place),
            }),
        };
        Report::of(query, self.hits, next)
    }

    /// Read the next `some` of the order.
    fn read(&mut self, app: &App, query: &Query, some: usize) -> Result<(), String> {
        // No more than could be shown, and the one past them.
        let room = self.limit.map_or(usize::MAX, |limit| {
            limit.saturating_sub(self.taken).saturating_add(1)
        });
        let mut next: Vec<Result_> = Vec::with_capacity(some);
        while next.len() < some.min(room) {
            let Some(result) = self.order.pop_front() else {
                break;
            };
            let local = matches!(result.source, merge::Source::Local);
            let past = self.horizon.is_some_and(|horizon| {
                let message = LocalId::from_u128(result.message);
                horizon.precedes(&Position::at(message, &result.features))
            });
            if !(local && past) {
                next.push(result);
            }
        }
        self.done = self.order.is_empty();

        // An account at a time, since each is a store of its own.
        let mut asked: HashMap<AccountId, Vec<&Result_>> = HashMap::new();
        for result in &next {
            if let Some(id) = self.owner.get(&result.message) {
                asked.entry(*id).or_default().push(result);
            }
        }
        let mut rows: HashMap<u128, MessageRow> = HashMap::with_capacity(next.len());
        for (id, results) in asked {
            let Some(account) = open(app, id) else {
                continue;
            };
            let overlay = self.pending.entry(id).or_default().overlay(account);
            let (local, server): (Vec<_>, Vec<_>) = results
                .into_iter()
                .partition(|r| matches!(r.source, merge::Source::Local));
            let of = |results: Vec<&Result_>| -> Vec<LocalId> {
                results
                    .into_iter()
                    .map(|r| LocalId::from_u128(r.message))
                    .collect()
            };
            let mut ids = of(local);
            if self.written.get(&id) != Some(&account.store.store.total_changes()) {
                ids = still_asked(account, query, self.folder, overlay, &ids)?;
            }
            // What the server evaluated is the server's to say: the store may not know it.
            ids.extend(of(server));
            for row in rows_through(account, overlay, &Listed::All, &ids)? {
                rows.insert(row.id.as_u128(), row);
            }
        }
        for result in next {
            let full = self.limit.is_some_and(|limit| self.taken >= limit);
            let source = match result.source {
                merge::Source::Local => Source::Local,
                merge::Source::Server => Source::Server,
            };
            // Only a local row can be continued to; the server half's are capped by L-32 and
            // merged into the page they answered.
            if full && source == Source::Server {
                continue;
            }
            let Some(row) = rows.remove(&result.message) else {
                continue;
            };
            if !seen_as_asked(query, &row) {
                continue;
            }
            if full {
                self.more = true;
                self.done = true;
                return Ok(());
            }
            self.taken += 1;
            self.hits.push(Hit {
                row,
                source,
                features: result.features,
            });
        }
        Ok(())
    }
}

/// Where the page after `hits` starts, where there is one.
///
/// The last local hit: a page of the server's alone leaves the local results to start from the
/// top.
fn after(hits: &[Hit]) -> Cursor {
    Cursor {
        after: hits
            .iter()
            .rev()
            .find(|h| h.source == Source::Local)
            .map(Position::of),
    }
}

/// One local search, being made.
pub struct Searching {
    query: Query,
    folder: Option<i64>,
    accounts: Vec<AccountId>,
    /// Whether it was asked of one account, whose going away is then a failure rather than fewer
    /// hits.
    scoped: bool,
    /// Whether it continues a search, whose first page planned the server half.
    continues: bool,
    /// How many hits are wanted, `None` for every one, and how many each pass asks an account for.
    limit: Option<usize>,
    pass: u32,
    upto: Option<Arrived>,
    phase: Phase,
    hits: Vec<Hit>,
    /// The hits so far. A message whose place changed between two passes is one hit.
    found: HashSet<u128>,
    /// The same, in order, where the hits themselves are not wanted.
    every: Vec<LocalId>,
    more: bool,
}

enum Phase {
    Gathering(Box<Gathering>),
    Assembling(Box<Assembling>),
    Done,
}

impl core::fmt::Debug for Searching {
    /// Without the query, which is a person's text and is not written anywhere.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Searching")
            .field("accounts", &self.accounts)
            .field("found", &self.found.len())
            .finish_non_exhaustive()
    }
}

/// How many matches a pass asks of each account when every hit is wanted. Each pass matches the
/// query again, so few passes are wanted; and each keeps what it gathered until the rows are read,
/// so not all of a mailbox is taken at once. A hypothesis, like every figure here.
const EVERY_HIT_PASS: u32 = 10_000;

impl App {
    /// Start a local search, from the top or continuing after a place — [`App::search_in`] and
    /// [`App::search_after`], for a caller that takes the steps itself.
    ///
    /// # Errors
    /// As [`App::search_in`].
    pub fn begin_search(
        &self,
        input: &str,
        account: Option<&str>,
        folder: Option<i64>,
        after: Option<Cursor>,
        limit: u32,
    ) -> Result<Searching, String> {
        let mut searching = self.begin(input, account, folder)?;
        searching.continues = after.is_some();
        searching.limit = Some(limit as usize);
        searching.pass = limit.saturating_add(1);
        searching.gather(after.and_then(|cursor| cursor.after));
        Ok(searching)
    }

    fn begin(
        &self,
        input: &str,
        account: Option<&str>,
        folder: Option<i64>,
    ) -> Result<Searching, String> {
        assert_off(READ);
        let accounts = self.scope(account)?.into_iter().map(|(id, _)| id).collect();
        self.check_folder(account, folder)?;
        Ok(Searching {
            query: Query::parse(input),
            folder,
            accounts,
            scoped: account.is_some(),
            continues: false,
            limit: None,
            pass: EVERY_HIT_PASS,
            upto: None,
            phase: Phase::Done,
            hits: Vec::new(),
            found: HashSet::new(),
            every: Vec::new(),
            more: false,
        })
    }

    /// The last message each account holds now — what [`App::begin_every_hit`] takes, minted when
    /// the person asks. No store is read, so a shell's own call may ask it.
    #[must_use]
    pub fn arrived(&self) -> Arrived {
        Arrived(
            self.accounts
                .values()
                .map(|account| (account.id, account.ids.next()))
                .collect(),
        )
    }

    /// Start finding every hit of a search — [`App::every_hit`], for a caller that takes the steps
    /// itself. Nothing that arrived after `upto` is among them, except one of `shown`.
    ///
    /// # Errors
    /// As [`App::search_in`].
    pub fn begin_every_hit(
        &self,
        input: &str,
        account: Option<&str>,
        folder: Option<i64>,
        shown: Shown,
        upto: Arrived,
    ) -> Result<EveryHit, String> {
        self.begin_every_hit_by(input, account, folder, shown, upto, EVERY_HIT_PASS)
    }

    /// [`App::begin_every_hit`], asking each account for `pass` matches at a time.
    pub(super) fn begin_every_hit_by(
        &self,
        input: &str,
        account: Option<&str>,
        folder: Option<i64>,
        shown: Shown,
        upto: Arrived,
        pass: u32,
    ) -> Result<EveryHit, String> {
        let mut searching = self.begin(input, account, folder)?;
        searching.pass = pass.max(1);
        searching.upto = Some(upto);
        searching.gather(None);
        let of = |ids: Vec<LocalId>, source| ids.into_iter().map(move |id| (id, source));
        Ok(EveryHit {
            searching,
            shown: of(shown.local, Source::Local)
                .chain(of(shown.server, Source::Server))
                .collect(),
        })
    }
}

impl Searching {
    /// Start a pass after `place`.
    fn gather(&mut self, place: Option<Position>) {
        self.phase = Phase::Gathering(Box::new(Gathering::new(
            &self.accounts,
            self.folder,
            place,
            self.pass,
            self.upto.clone(),
        )));
    }

    /// Read at most `rows` rows, and fewer where they are slow to read, and answer once the search
    /// is made.
    ///
    /// # Errors
    /// The one account it was asked of is gone, or a store could not be read.
    pub fn step(&mut self, app: &App, rows: u32) -> Result<Option<Report>, String> {
        if self.advance(app, rows)? {
            return self.report(app).map(Some);
        }
        Ok(None)
    }

    /// Run to the end, without letting go of anything.
    pub(super) fn finish(mut self, app: &App) -> Result<Report, String> {
        loop {
            if let Some(report) = self.step(app, step_rows())? {
                return Ok(report);
            }
        }
    }

    /// One step, answering whether there is none after it.
    fn advance(&mut self, app: &App, rows: u32) -> Result<bool, String> {
        assert_off(READ);
        if self.scoped
            && let Some(&id) = self.accounts.first()
            && open(app, id).is_none()
        {
            return Err("the account was removed".to_owned());
        }
        match &mut self.phase {
            Phase::Gathering(gathering) => {
                if gathering.step(app, &self.query, rows)? {
                    let gathered = core::mem::take(&mut gathering.gathered);
                    let left = self.limit.map(|limit| limit - self.hits.len());
                    self.phase = Phase::Assembling(Box::new(Assembling::new(
                        &self.query,
                        gathered,
                        self.folder,
                        left,
                    )));
                }
                Ok(false)
            }
            Phase::Assembling(assembling) => {
                let ended = assembling.step(app, &self.query, rows)?;
                for hit in assembling.hits.drain(..) {
                    if !self.found.insert(hit.row.id.as_u128()) {
                        continue;
                    }
                    if self.limit.is_some() {
                        self.hits.push(hit);
                    } else {
                        self.every.push(hit.row.id);
                    }
                }
                match ended {
                    None => return Ok(false),
                    Some(Ended::Cut(place)) => {
                        self.gather(Some(place));
                        return Ok(false);
                    }
                    Some(Ended::Full) => self.more = true,
                    Some(Ended::Whole) => {}
                }
                self.phase = Phase::Done;
                Ok(true)
            }
            Phase::Done => Ok(true),
        }
    }

    /// What the search found, and what it understood.
    fn report(&mut self, app: &App) -> Result<Report, String> {
        let hits = core::mem::take(&mut self.hits);
        let next = self.more.then(|| after(&hits));
        let names: Vec<String> = app
            .accounts()
            .filter(|(_, open)| self.accounts.contains(&open.id))
            .map(|(name, _)| name.clone())
            .collect();
        // Nothing leaves the process here. What the server half *would* do is planned, so the
        // shell knows whether to ask for it, and an account the tier or a pause holds back says
        // so now rather than after a second round trip that was never going to happen.
        let mut delegable = 0;
        let mut notes = Vec::new();
        for name in &names {
            match app.plan(name, &self.query) {
                Plan::Ask { .. } => delegable += 1,
                Plan::Skip(Some(note)) => notes.push(note),
                Plan::Skip(None) => {}
            }
        }
        // Nothing was asked of a server, so attachment presence is known exactly where every
        // account in scope records it at ingest (#288).
        let coverage = Coverage {
            bodies: false,
            attachments: names.iter().all(|name| app.records_attachments(name)),
        };
        let mut report = Report::of(&self.query, hits, next);
        report.caveats = caveats(&self.query, coverage);
        report.caveats.extend(notes);
        // The server half is a first-page matter, capped at L-32 per account and already merged
        // into the page it answered, so a continuation has none to ask for.
        report.delegable_accounts = if self.continues { 0 } else { delegable };
        app.note_rebuilding(&names, &self.query, &mut report);
        Ok(report)
    }
}

/// Every hit of a search, being found — [`App::every_hit`].
pub struct EveryHit {
    searching: Searching,
    /// What the shell's list holds of the query, and who found each, not yet looked at.
    shown: VecDeque<(LocalId, Source)>,
}

impl core::fmt::Debug for EveryHit {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("EveryHit").field(&self.searching).finish()
    }
}

impl EveryHit {
    /// Read at most `rows` rows, and answer once every hit is known.
    ///
    /// # Errors
    /// As [`Searching::step`].
    pub fn step(&mut self, app: &App, rows: u32) -> Result<Option<Vec<LocalId>>, String> {
        if !self.searching.advance(app, rows)? {
            return Ok(None);
        }
        let mut budget = Budget::of(rows);
        while !self.shown.is_empty() {
            let Some(some) = budget.take() else {
                return Ok(None);
            };
            let unmet: Vec<(LocalId, Source)> = self
                .shown
                .drain(..(some as usize).min(self.shown.len()))
                .filter(|(message, _)| !self.searching.found.contains(&message.as_u128()))
                .collect();
            let asked = self.searching.asked_again(app, &unmet)?;
            for (message, source) in unmet {
                if source == Source::Local && !asked.contains(&message.as_u128())
                    || !self.searching.still_a_hit(app, message)?
                {
                    continue;
                }
                if self.searching.found.insert(message.as_u128()) {
                    self.searching.every.push(message);
                }
            }
        }
        Ok(Some(core::mem::take(&mut self.searching.every)))
    }

    /// Run to the end, without letting go of anything.
    pub(super) fn finish(mut self, app: &App) -> Result<Vec<LocalId>, String> {
        loop {
            if let Some(every) = self.step(app, step_rows())? {
                return Ok(every);
            }
        }
    }
}

impl Searching {
    /// Which of the local rows among `shown` still answer the query's operators, asked of each
    /// account at once (#484). What only a server found is not asked: it may match in ways the
    /// store does not know.
    fn asked_again(&self, app: &App, shown: &[(LocalId, Source)]) -> Result<HashSet<u128>, String> {
        let mut local: HashMap<String, Vec<LocalId>> = HashMap::new();
        for (message, source) in shown {
            if *source == Source::Local
                && let Some(owner) = app.owner_of_stored(*message)
            {
                local.entry(owner).or_default().push(*message);
            }
        }
        let mut answering = HashSet::new();
        for (owner, ids) in local {
            if let Some(account) = app.accounts.get(&owner) {
                let overlay = account.queue.overlay();
                let still = still_asked(account, &self.query, self.folder, &overlay, &ids)?;
                answering.extend(still.iter().map(|id| id.as_u128()));
            }
        }
        Ok(answering)
    }

    /// Whether a shown message is still a result the user would see: the scope's, in view, and
    /// answering the query's state terms as it reads now.
    fn still_a_hit(&self, app: &App, message: LocalId) -> Result<bool, String> {
        let Some(owner) = app.owner_of_stored(message) else {
            return Ok(false);
        };
        let Some(account) = app
            .accounts
            .get(&owner)
            .filter(|a| self.accounts.contains(&a.id))
        else {
            return Ok(false);
        };
        if let Some(folder) = self.folder
            && !located_in(account, message, folder)?
        {
            return Ok(false);
        }
        Ok(crate::rows::message_row(account, message)?
            .is_some_and(|row| seen_as_asked(&self.query, &row)))
    }
}
