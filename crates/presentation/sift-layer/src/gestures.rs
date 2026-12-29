//! D-98's actions: which exist, which are available, invoking one, and taking it back.

use sift_app::App;
use sift_foundation::identity::LocalId;
use sift_presentation::action;
use sift_provider::capability::JunkReporting;
use sift_session::gesture::Gesture;

use crate::carrying::is_long;
use crate::layer::Layer;
use crate::post::{Task, post};
use crate::{Failed, count, now_millis};

/// Every action's identifier, in the register's order — D-98. A shell binds to these and names
/// none of its own.
pub fn action_ids() -> impl ExactSizeIterator<Item = &'static str> {
    action::ACTIONS.iter().map(|a| a.id)
}

/// What an invocation did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done {
    /// Whether the action changes mail at all. A navigation is a legal gesture that enqueues
    /// nothing.
    pub mutated: bool,
    /// How many messages' changes were durably queued.
    pub enqueued: u32,
    /// How many were to be changed and were not.
    pub skipped: u32,
    /// Whether the overlay hides them before any round trip.
    pub optimistic: bool,
    /// Whether it was only begun: it is over more than L-60 messages, and what it does is said
    /// by [`Host::gesture_progressed`](crate::Host) (D-156). Nothing is counted here yet.
    pub running: bool,
    /// How many messages it is over. What is in neither count was already as asked (FR-15).
    pub total: u32,
}

impl Done {
    fn of(gesture: &Gesture) -> Self {
        Self {
            mutated: gesture.mutates,
            enqueued: count(gesture.enqueued.len()),
            skipped: count(gesture.skipped.len()),
            optimistic: gesture.optimistic,
            running: false,
            total: count(gesture.enqueued.len() + gesture.unchanged.len() + gesture.skipped.len()),
        }
    }
}

/// The gesture an undo would take back — FR-15.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Undoable {
    pub messages: u32,
    /// Whether the timed window applies, as opposed to ordinary reversibility.
    pub timed: bool,
    /// What is left of that window; zero where none applies.
    pub remaining_millis: u64,
    /// What it did, for the affordance to word.
    pub intent: &'static str,
    /// What reporting junk meant for the accounts it acted on (#313).
    pub junk_reporting: JunkReporting,
}

impl Layer {
    /// Invoke an action on the selection — D-98's one door.
    ///
    /// `confirmed` says the user was asked, where the action asks (D-85). What it changed
    /// arrives as a delivery; the queue reaches a provider only through a flush.
    ///
    /// Over more than L-60 messages it is only begun here, and [`Done::running`] says so
    /// (D-156).
    ///
    /// # Errors
    /// The register has no such action, it is unavailable or needed a confirmation it was not
    /// given, or its change could not be journalled.
    pub fn invoke(
        &self,
        action: &str,
        parameter: Option<&str>,
        confirmed: bool,
    ) -> Result<Done, Failed> {
        // An identifier the register does not know is an identified failure rather than a
        // panic: a shell built against a newer register is a version skew D-2 removed as a
        // category, but the boundary still answers honestly rather than aborting.
        let mutates = action::by_id(action).ok_or(Failed)?.mutates.is_some();
        let mut session = self.locked()?;
        if mutates && is_long(session.app().selection.len()) {
            let begun = session.begin_invoke(action, parameter, confirmed);
            drop(session);
            return self.carry(begun.map_err(|_| Failed)?);
        }
        let gesture = session
            .invoke(action, parameter, confirmed, now_millis())
            .map_err(|_| Failed)?;
        drop(session);
        // Anything that could have changed a window is followed by a delivery, posted rather
        // than run: running it here would hand the shell a callback from inside the call that
        // caused it, which is the reentrancy D-48 forbids.
        post(self, Task::Deliver);
        Ok(Done::of(&gesture))
    }

    /// What an undo would take back, if anything is there to.
    ///
    /// # Errors
    /// Nothing is.
    pub fn undoable(&self) -> Result<Undoable, Failed> {
        let session = self.locked()?;
        let record = session.undoable().ok_or(Failed)?;
        Ok(Undoable {
            messages: count(record.messages),
            timed: record.timed,
            remaining_millis: if record.timed {
                record.remaining_millis(now_millis())
            } else {
                0
            },
            intent: record.intent,
            junk_reporting: record.junk_reporting,
        })
    }

    /// Take back the last gesture, as one unit — FR-15 and D-85 — in steps where it is over as
    /// many as [`Layer::invoke`] would be.
    ///
    /// # Errors
    /// There is nothing to undo, or its inverse could not be queued.
    pub fn undo_last(&self) -> Result<Done, Failed> {
        let mut session = self.locked()?;
        if is_long(session.undo_len()) {
            let begun = session.begin_undo();
            drop(session);
            return self.carry(begun.map_err(|_| Failed)?);
        }
        let gesture = session.undo_last(now_millis()).map_err(|_| Failed)?;
        drop(session);
        post(self, Task::Deliver);
        Ok(Done::of(&gesture))
    }

    /// Whether an action is available now. D-98 makes an unavailable one **absent** rather than
    /// disabled, so this decides whether a shell draws it at all.
    ///
    /// # Errors
    /// The register has no such action.
    pub fn action_available(&self, action: &str) -> Result<bool, Failed> {
        action::by_id(action).ok_or(Failed)?;
        Ok(self.locked()?.action_available(action))
    }

    /// D-99's selection, by identity and never by index. `from_search` says it was made over
    /// search results, where permanent delete is absent over several hits — FR-17 (#294). It
    /// takes the place of a selection of every hit that is still being gathered (D-158).
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn select(&self, messages: Vec<LocalId>, from_search: bool) -> Result<(), Failed> {
        self.replace_selection(self.locked()?.app_mut(), messages, from_search);
        Ok(())
    }

    /// Select `messages` in place of what was selected, and of what was still being gathered.
    pub(crate) fn replace_selection(
        &self,
        app: &mut App,
        messages: Vec<LocalId>,
        from_search: bool,
    ) {
        self.withdraw_every();
        self.selection_changed();
        app.selection = messages;
        app.selection_from_search = from_search;
    }

    /// D-40's junk-reporting value over the selection: what the junk actions are worded from.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn selection_junk_reporting(&self) -> Result<JunkReporting, Failed> {
        Ok(self.locked()?.selection_junk_reporting())
    }
}
