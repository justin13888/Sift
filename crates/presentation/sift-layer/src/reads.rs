//! The third lane: every list's rows and every count a sidebar draws, read off the shell's loop
//! (D-152). It also makes the searches ([`crate::searching`], D-158) and carries out the long
//! gestures ([`crate::carrying`], D-156), by the rules below.
//!
//! # Off the loop is not enough
//!
//! The stores are opened exclusively (D-76), so there is no second connection to read through
//! and every read takes the one session. A read moved to a thread and still made under one
//! hold leaves the shell's loop waiting for the same length of time, on a lock instead of on a
//! disk. So each read here is taken in steps of at most L-59 rows and about a frame, but for
//! the four things D-152 names, and the session is let go of after every one.
//!
//! Letting go is not enough either: a mutex is not a queue, and a thread that takes it again at
//! once usually wins. Everybody else therefore takes the session through [`Layer::locked`],
//! which holds a turn while it waits, and a step here waits for that turn to be free before it
//! asks for the session. A call from the shell's loop waits for at most the step in progress.
//!
//! # What is handed over
//!
//! A list's window goes to the observation that asked, on the loop (D-48). Only the latest
//! window computed for each is kept until then, so a loop that was away finds one delivery
//! rather than every one it missed. The counts are published here and read back by the calls
//! that draw them, which then wait for nothing.
//!
//! What is published is what the sidebar shows, once: replaced whole by the next read, dropped
//! with its account. It is not a cache — nothing is looked up in it that could be recomputed on
//! a miss, and its size is the sidebar's.

use std::collections::BTreeMap;

use sift_app::container::Saved;
use sift_app::folder::{Folder, Listing};
use sift_app::saved::{Count, Uncounted};
use sift_foundation::identity::AccountId;
use sift_foundation::limits::L59_READ_STEP_ROWS;
use sift_session::{Delivery, ObservationId, Session, Step, Tag, TagNode};

use crate::Failed;
use crate::accounts::label_of;
use crate::layer::Layer;
use crate::post::{Task, post};
use crate::work::{Job, Sink};

/// What a sidebar's counts are read for. Each kind is refreshed on its own, because they do not
/// take the same time: the folders are a row each, and a saved search can pass a mailbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Counted {
    /// Every account's folders with their unread counts, and its tags.
    Mailboxes,
    /// How many messages each saved search matches.
    SavedSearches,
}

/// How a refresh of the counts ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountAnswer {
    /// Everything was read, and what is published is new.
    Read,
    /// Something could not be read. It keeps the value it had, and the rest is new.
    Failed,
    /// It panicked and was caught — D-47, which forbids reporting one as an ordinary failure.
    Panicked,
}

/// Who a refresh is answered to: the ticket, and how it ended.
type CountSink = Box<dyn FnOnce(u64, CountAnswer) + Send>;

/// What the lane was asked for, what it has read, and who is waiting to hear.
#[derive(Default)]
pub(crate) struct Reads {
    /// Something may have changed a list since the last time they were all read.
    rows_asked: bool,
    /// The latest window of each observation, waiting for the hop. At most one each.
    windows: BTreeMap<u64, Delivery>,
    /// The last ticket issued. Tickets start at one.
    next: u64,
    waiting: Vec<(u64, Counted, CountSink)>,
    /// Answers waiting for the hop.
    done: Vec<(u64, CountSink, CountAnswer)>,
    published: Published,
}

/// The counts as last read.
#[derive(Default)]
struct Published {
    /// By account. An account not here has not been listed yet, which is not the same as one
    /// with no folders.
    folders: BTreeMap<AccountId, Vec<Folder>>,
    tags: BTreeMap<AccountId, Vec<TagNode>>,
    /// By the saved search's identity, with the search it was a count of: one edited since has
    /// no count until it is counted again.
    saved: BTreeMap<i64, (Saved, Option<Count>)>,
}

impl Layer {
    /// Read every account's folders, unread counts and tags again, off the shell's loop.
    /// `answer` is called once, on the loop, when [`Layer::folders`],
    /// [`Layer::account_tags`] and [`Layer::account_tag_tree`] have something newer to say.
    ///
    /// Asked while an earlier refresh is waiting to begin, the two are one: both are answered
    /// by the read that follows. Asked while one is running, it is answered by the next, which
    /// sees what changed after that one passed it.
    ///
    /// # Errors
    /// The layer is shutting down. `answer` is then never called.
    pub fn request_counts(
        &self,
        answer: impl FnOnce(u64, CountAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        self.ask_counts(Counted::Mailboxes, Box::new(answer))
    }

    /// The same for the saved searches, whose counts [`Layer::saved_searches`] carries.
    ///
    /// # Errors
    /// As [`Layer::request_counts`].
    pub fn request_saved_search_counts(
        &self,
        answer: impl FnOnce(u64, CountAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        self.ask_counts(Counted::SavedSearches, Box::new(answer))
    }

    fn ask_counts(&self, counted: Counted, answer: CountSink) -> Result<u64, Failed> {
        let issued = {
            let mut reads = self.reads.lock()?;
            reads.next += 1;
            let issued = reads.next;
            reads.waiting.push((issued, counted, answer));
            issued
        };
        if self.dispatch(Job::Reads) {
            Ok(issued)
        } else {
            // Nothing will run it, which happens only once the layer is shutting down.
            if let Ok(mut reads) = self.reads.lock() {
                reads.waiting.retain(|(ticket, _, _)| *ticket != issued);
            }
            Err(Failed)
        }
    }

    /// Read every observed list again, off the shell's loop, and deliver those that changed.
    pub(crate) fn ask_rows(&self) {
        self.rows_changed();
        let _ = self.dispatch(Job::Reads);
    }

    /// Note that a list may have changed, for a lane that is already running to find.
    pub(crate) fn rows_changed(&self) {
        if let Ok(mut reads) = self.reads.lock() {
            reads.rows_asked = true;
        }
    }

    /// One account's folders as last read, or `None` where they have not been.
    pub(crate) fn published_folders(&self, account: AccountId) -> Option<Vec<Folder>> {
        let reads = self.reads.lock().ok()?;
        reads.published.folders.get(&account).cloned()
    }

    /// One account's tags as last read, or `None` where they have not been.
    pub(crate) fn published_tags(&self, account: AccountId) -> Option<Vec<TagNode>> {
        let reads = self.reads.lock().ok()?;
        reads.published.tags.get(&account).cloned()
    }

    /// The same without the tree: the tags a message carries, in the order they are offered.
    pub(crate) fn published_flat_tags(&self, account: AccountId) -> Option<Vec<Tag>> {
        let reads = self.reads.lock().ok()?;
        reads
            .published
            .tags
            .get(&account)
            .map(|tree| Tag::carried_in(tree))
    }

    /// How many messages `saved` matched when it was last counted, asking what it asks now.
    pub(crate) fn published_count(&self, saved: &Saved) -> Option<Count> {
        let reads = self.reads.lock().ok()?;
        let (counted, count) = reads.published.saved.get(&saved.id)?;
        let same = counted.query == saved.query
            && counted.account == saved.account
            && counted.folder == saved.folder;
        count.filter(|_| same)
    }

    /// Drop what was read for an account that is gone.
    pub(crate) fn unpublish(&self, account: AccountId) {
        if let Ok(mut reads) = self.reads.lock() {
            reads.published.folders.remove(&account);
            reads.published.tags.remove(&account);
        }
    }

    /// Drop everything read: the application it was read from has been replaced.
    pub(crate) fn unpublish_all(&self) {
        if let Ok(mut reads) = self.reads.lock() {
            reads.published = Published::default();
        }
    }

    /// Drop a window computed for an observation that has been cancelled.
    pub(crate) fn withdraw_window(&self, observation: ObservationId) {
        if let Ok(mut reads) = self.reads.lock() {
            reads.windows.remove(&observation.0);
        }
    }

    /// One held step of this lane: whoever is already waiting for the session goes first.
    /// `None` where the layer has been stopped, or its session is poisoned.
    ///
    /// A layer being stopped is looked for at every step, so a read in progress at a quit ends
    /// at the next one — and quit waits for neither (D-70).
    pub(crate) fn read_step<R>(&self, step: impl FnOnce(&mut Session) -> R) -> Option<R> {
        #[cfg(any(test, feature = "test-support"))]
        self.before_read_step();
        self.stand_aside();
        if !self.is_live() {
            return None;
        }
        let mut session = self.session.lock().ok()?;
        Some(step(&mut session))
    }
}

/// How many rows one step examines — L-59.
pub(crate) fn step_rows() -> u32 {
    u32::try_from(L59_READ_STEP_ROWS).unwrap_or(u32::MAX)
}

/// Everything the lane has been asked for, on its thread.
///
/// The lists, a search and a long gesture come first, and again between any two steps of a count:
/// a person is waiting for those, and nobody is waiting for a count.
pub(crate) fn read_now(layer: &Layer) {
    loop {
        do_what_is_waited_for(layer);
        let Some(counted) = layer
            .reads
            .lock()
            .ok()
            .and_then(|reads| reads.waiting.iter().map(|(_, counted, _)| *counted).min())
        else {
            return;
        };
        count_now(layer, counted);
        if !layer.is_live() {
            return;
        }
    }
}

/// Read the lists that were asked for, make the search that was (D-158), and carry out the gesture
/// in progress if there is one (D-156), reading any list asked for meanwhile between two steps of
/// either. A search goes ahead of the gesture: somebody is looking for its answer, and the gesture
/// has already said it is on its way.
fn do_what_is_waited_for(layer: &Layer) {
    loop {
        read_windows_if_asked(layer);
        if !layer.search_on() && !layer.carry_on() {
            return;
        }
    }
}

/// Read every observed list, if anything has changed one since the last time.
fn read_windows_if_asked(layer: &Layer) {
    loop {
        // Lowered before the read rather than after it: a change that lands while the read is
        // in progress may be behind it, and has to be read again.
        let asked = layer
            .reads
            .lock()
            .is_ok_and(|mut reads| core::mem::take(&mut reads.rows_asked));
        if !asked {
            return;
        }
        let Some(observed) = layer.read_step(|session| session.observed()) else {
            return;
        };
        for observation in observed {
            if let Some(delivery) = read_window(layer, observation) {
                if let Ok(mut reads) = layer.reads.lock() {
                    reads.windows.insert(observation.0, delivery);
                }
                layer.while_live(|| post(layer, Task::Listed));
            }
        }
    }
}

/// One observation's window, a step at a time. `None` where it did not change, is no longer
/// wanted, or could not be read — a delivery that did not happen, not a window that was
/// emptied. The next signal tries again.
fn read_window(layer: &Layer, observation: ObservationId) -> Option<Delivery> {
    let mut reading = layer.read_step(|session| session.begin_read(observation))??;
    loop {
        match layer.read_step(|session| session.step(&mut reading, step_rows()))? {
            Ok(Step::More) => {}
            Ok(Step::Nothing) | Err(_) => return None,
            Ok(Step::Changed(delivery)) => return Some(delivery),
        }
    }
}

/// Refresh one kind of count, and answer everyone who was waiting for it when it began.
fn count_now(layer: &Layer, counted: Counted) {
    let mut answering = Vec::new();
    if let Ok(mut reads) = layer.reads.lock() {
        let (now, later) = core::mem::take(&mut reads.waiting)
            .into_iter()
            .partition(|(_, kind, _)| *kind == counted);
        answering = now;
        reads.waiting = later;
    }
    // Caught here rather than by the lane, because the lane's catch would drop the tickets with
    // the job and each is owed exactly one answer.
    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match counted {
        Counted::Mailboxes => read_mailboxes(layer),
        Counted::SavedSearches => count_saved(layer),
    }));
    let answer = match read {
        Ok(Ok(())) => CountAnswer::Read,
        Ok(Err(Failed)) => CountAnswer::Failed,
        Err(_) => CountAnswer::Panicked,
    };
    if let Ok(mut reads) = layer.reads.lock() {
        reads
            .done
            .extend(answering.into_iter().map(|(t, _, sink)| (t, sink, answer)));
    }
    layer.while_live(|| post(layer, Task::Counted));
}

/// Every account's folders and tags, published as each is read.
fn read_mailboxes(layer: &Layer) -> Result<(), Failed> {
    let accounts: Vec<AccountId> = layer
        .read_step(|session| session.app().accounts().map(|(_, open)| open.id).collect())
        .ok_or(Failed)?;
    let mut outcome = Ok(());
    for account in accounts {
        if read_folders(layer, account).is_err() {
            outcome = Err(Failed);
        }
        do_what_is_waited_for(layer);
        let tags = layer.read_step(|session| {
            // Published under the hold that read it: an account whose removal has begun is not
            // there to be read, so nothing can publish it after it was dropped.
            let Some(label) = label_of(session.app(), account) else {
                return Ok(());
            };
            let tags = session.account_tag_tree(&label)?;
            layer.reads.lock()?.published.tags.insert(account, tags);
            Ok::<(), Failed>(())
        });
        if !matches!(tags, Some(Ok(()))) {
            outcome = Err(Failed);
        }
    }
    outcome
}

/// One account's folders with their unread counts.
fn read_folders(layer: &Layer, account: AccountId) -> Result<(), Failed> {
    let mut listing: Option<Listing> = None;
    loop {
        let done = layer
            .read_step(|session| {
                let Some((_, open)) = session.app().accounts().find(|(_, a)| a.id == account)
                else {
                    // Removed since the refresh began. There is nothing to list, which is not
                    // a failure to list it.
                    return Ok(true);
                };
                let listing = listing.get_or_insert_with(|| Listing::new(open));
                let Some(folders) = listing.step(open, step_rows())? else {
                    return Ok(false);
                };
                let mut reads = layer.reads.lock()?;
                reads.published.folders.insert(account, folders);
                Ok::<bool, Failed>(true)
            })
            .ok_or(Failed)??;
        if done {
            return Ok(());
        }
        do_what_is_waited_for(layer);
    }
}

/// How many messages each saved search matches, published as each is counted.
fn count_saved(layer: &Layer) -> Result<(), Failed> {
    let saved = layer
        .read_step(|session| session.app().saved_searches())
        .ok_or(Failed)??;
    let ids: std::collections::BTreeSet<i64> = saved.iter().map(|s| s.id).collect();
    layer
        .reads
        .lock()?
        .published
        .saved
        .retain(|id, _| ids.contains(id));
    let mut outcome = Ok(());
    for search in saved {
        let count = match count_one(layer, &search).ok_or(Failed)? {
            Ok(count) => Some(count),
            // There is nothing left to count, and the shell draws no count rather than a zero.
            Err(Uncounted::Gone(_)) => None,
            // What was last counted stands, and the others are counted all the same.
            Err(Uncounted::Refused(_)) => {
                outcome = Err(Failed);
                continue;
            }
        };
        let mut reads = layer.reads.lock()?;
        reads.published.saved.insert(search.id, (search, count));
    }
    outcome
}

/// One saved search's count, or why it has none. `None` where the lane must stop.
fn count_one(layer: &Layer, search: &Saved) -> Option<Result<Count, Uncounted>> {
    let mut counting = match layer.read_step(|session| session.app().begin_saved_count(search))? {
        Ok(counting) => counting,
        Err(why) => return Some(Err(why)),
    };
    loop {
        match layer.read_step(|session| counting.step(session.app(), step_rows()))? {
            Ok(None) => do_what_is_waited_for(layer),
            Ok(Some(count)) => return Some(Ok(count)),
            Err(why) => return Some(Err(why)),
        }
    }
}

/// Hand each window that was read to the observation that asked for it — on the shell's loop,
/// with no store read.
///
/// **Resolved under the lock, called outside it.** A shell is inside its own main loop when one
/// of these runs, and the list it draws can reach `observe` or `cancel` synchronously from a
/// selection change, and both take the sinks. Holding them across the callback makes that a
/// self-deadlock one call away.
pub(crate) fn deliver_windows(layer: &Layer) {
    let windows = match layer.reads.lock() {
        Ok(mut reads) => core::mem::take(&mut reads.windows),
        Err(_) => return,
    };
    for (observation, delivery) in windows {
        // Looked up for each rather than for all of them first: the callback before this one
        // may have cancelled it, and a cancelled observation is never delivered to — D-48. A
        // sink that is gone is that guarantee doing its job.
        let sink: Option<Sink> = layer
            .sinks
            .lock()
            .ok()
            .and_then(|sinks| sinks.get(&observation).cloned());
        if let Some(sink) = sink {
            // **The window, not the rows entering it.** A shell given only the arrivals has no
            // way to express a removal, so it appends — and a sync that drops a message leaves
            // the row on screen pointing at something the store no longer holds. D-18's change
            // vocabulary is the specified answer, and it is written and tested; nothing carries
            // it to a shell yet, and until something does, the whole window is the honest
            // delivery.
            sink(delivery.observation, delivery.generation, &delivery.window);
        }
    }
}

/// Answer every refresh that has finished — on the shell's loop, with no lock held.
pub(crate) fn deliver_counts(layer: &Layer) {
    let done = match layer.reads.lock() {
        Ok(mut reads) => core::mem::take(&mut reads.done),
        Err(_) => return,
    };
    for (ticket, sink, answer) in done {
        sink(ticket, answer);
    }
}

#[cfg(test)]
pub(crate) mod tests;
