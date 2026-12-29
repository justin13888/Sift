//! A gesture over a long selection, carried out a bounded step at a time (D-156).
//!
//! [`Session::invoke`] and [`Session::undo_last`] read and write a whole gesture in one hold of
//! the application, which is right for a selection a person picked by hand. Over a search's every
//! hit it is seconds of work, and a shell's loop shares the application. So past L-60 a gesture is
//! begun here and stepped by whoever holds the session, who lets go of it after each step.
//!
//! # Two passes, and nothing is written in the first
//!
//! The first pass reads what the gesture has to know about each message, and ends by asking
//! whether the action is available over all of them — the question [`Session::action_available`]
//! answers over a selection. A gesture that is refused is therefore refused whole. The second
//! writes: each step is one durable commit to one account's journal. An account that refuses a
//! step keeps the steps it took before and is asked for no more, and the others go on.
//!
//! # What it is over is what was selected when it began
//!
//! The selection is copied, so changing it changes nothing under way. A message the first pass
//! finds no account for has gone since, and is skipped. An account removed after that takes
//! nothing more.

use std::collections::BTreeMap;

use sift_app::budget::Budget;
use sift_foundation::identity::{AccountId, LocalId};
use sift_mutations::intent::Intent;
use sift_presentation::action::{self, Action, Context, MutationKind};
use sift_provider::capability::JunkReporting;

use super::Gesture;
use super::carry::{Carried, intent_of};
use crate::Session;

/// How far a gesture has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// What it does, or what it is taking back.
    pub intent: &'static str,
    pub undoing: bool,
    /// Messages changed, already so, or found to be ones it will not change.
    pub done: usize,
    pub total: usize,
}

/// A gesture that has ended.
#[derive(Debug)]
pub struct Ended {
    pub progress: Progress,
    /// What it did, or why it did nothing.
    pub outcome: Result<Gesture, String>,
}

/// What one step came to.
#[derive(Debug)]
pub enum Stepped {
    /// No gesture is running.
    Idle,
    More(Progress),
    Ended(Ended),
}

/// A gesture between two of its steps.
pub(crate) struct Running {
    purpose: Purpose,
    total: usize,
    /// How many messages the first pass has read.
    read: usize,
    carried: Carried,
    /// Whose each share is. A label can be given to another account while this runs.
    accounts: BTreeMap<String, AccountId>,
}

enum Purpose {
    Invoke {
        action: &'static Action,
        intent: Intent,
        over: Vec<LocalId>,
        from_search: bool,
        /// Whether any message read so far reads as flagged. Asked only for unflag.
        flagged: bool,
        junk_reporting: JunkReporting,
    },
    /// The compensation of what the session's record holds, which nothing else changes while a
    /// gesture runs.
    Undo { of: &'static str },
}

impl Running {
    fn progress(&self) -> Progress {
        let (intent, undoing) = match &self.purpose {
            Purpose::Invoke { intent, .. } => (intent.name(), false),
            Purpose::Undo { of } => (*of, true),
        };
        Progress {
            intent,
            undoing,
            done: if self.read < self.total {
                0
            } else {
                self.carried.settled()
            },
            total: self.total,
        }
    }
}

impl Session {
    /// Begin a gesture over the current selection, for [`step_gesture`](Self::step_gesture) to
    /// carry out. Nothing is read of the selection here, and nothing is written.
    ///
    /// Until it ends there is no second one: every action that changes mail is unavailable, and
    /// so is undo.
    ///
    /// # Errors
    /// One is running, the identifier is not in the register or changes no mail, a required
    /// parameter is missing, or confirmation is required and absent. That the action is
    /// unavailable for another reason is how the gesture ends.
    pub fn begin_invoke(
        &mut self,
        id: &str,
        parameter: Option<&str>,
        confirmed: bool,
    ) -> Result<Progress, String> {
        let action =
            action::by_id(id).ok_or_else(|| format!("no action `{id}` in the register"))?;
        let intent = intent_of(action, parameter, confirmed)?;
        let over = self.selected_once();
        let total = over.len();
        self.begin(
            Purpose::Invoke {
                action,
                intent,
                over,
                from_search: self.app().selection_from_search,
                flagged: false,
                junk_reporting: JunkReporting::None,
            },
            total,
        )
    }

    /// Begin taking the last gesture back, as [`begin_invoke`](Self::begin_invoke) begins one.
    ///
    /// # Errors
    /// One is running, or there is nothing to undo.
    pub fn begin_undo(&mut self) -> Result<Progress, String> {
        let of = self.undoable().ok_or("there is nothing to undo")?.intent;
        self.begin(Purpose::Undo { of }, self.undone.len())
    }

    fn begin(&mut self, purpose: Purpose, total: usize) -> Result<Progress, String> {
        if self.running.is_some() {
            return Err("another gesture is still being carried out".to_owned());
        }
        if total == 0 {
            return Err("there is nothing to do it to".to_owned());
        }
        let running = Running {
            purpose,
            total,
            read: 0,
            carried: Carried::new(self.app_mut().next_intent_id()),
            accounts: BTreeMap::new(),
        };
        let progress = running.progress();
        self.running = Some(running);
        Ok(progress)
    }

    /// How far the gesture being carried out has got, if one is.
    #[must_use]
    pub fn gesture_progress(&self) -> Option<Progress> {
        self.running.as_ref().map(Running::progress)
    }

    /// How many messages an undo would be over.
    #[must_use]
    pub fn undo_len(&self) -> usize {
        self.undone.len()
    }

    /// Let go of a gesture that was begun and will not be stepped.
    pub fn abandon_gesture(&mut self) {
        self.running = None;
    }

    /// Carry the running gesture on by at most `messages`: that many read, and fewer where they
    /// are slow to read, or that many written in one commit.
    ///
    /// `now` is what the intents a step writes are stamped with, and the last step's is when the
    /// undo's countdown starts (D-86).
    pub fn step_gesture(&mut self, messages: u32, now: u64) -> Stepped {
        let Some(mut running) = self.running.take() else {
            return Stepped::Idle;
        };
        let more = if running.read < running.total {
            self.read_some(&mut running, messages)
        } else {
            Ok(self.write_some(&mut running, messages, now))
        };
        let mut progress = running.progress();
        if more.is_err() {
            // Refused by the first pass, whose findings then count for nothing.
            progress.done = 0;
        }
        let outcome = match more {
            Ok(true) => {
                self.running = Some(running);
                return Stepped::More(progress);
            }
            Ok(false) => self.end(running, now),
            Err(why) => Err(why),
        };
        Stepped::Ended(Ended { progress, outcome })
    }

    /// Read what the gesture has to know about its next messages, and after the last, whether
    /// it may be made at all.
    fn read_some(&mut self, running: &mut Running, messages: u32) -> Result<bool, String> {
        let mut budget = Budget::of(messages);
        while running.read < running.total
            && let Some(some) = budget.take()
        {
            let end = running
                .total
                .min(running.read.saturating_add(some as usize));
            for at in running.read..end {
                match &mut running.purpose {
                    Purpose::Invoke {
                        action,
                        intent,
                        over,
                        flagged,
                        ..
                    } => {
                        let Some(message) = over.get(at).copied() else {
                            continue;
                        };
                        if action.mutates == Some(MutationKind::Unflag) && !*flagged {
                            *flagged = self.reads_flagged(message);
                        }
                        self.look_up(&mut running.carried, at, message, intent)?;
                    }
                    Purpose::Undo { .. } => self.look_up_undone(&mut running.carried, at),
                }
            }
            running.read = end;
        }
        if running.read == running.total {
            self.permit(running)?;
            running.accounts = self
                .app()
                .accounts()
                .filter(|(name, _)| running.carried.has_share(name))
                .map(|(name, open)| (name.clone(), open.id))
                .collect();
            running.carried.ready();
        }
        Ok(true)
    }

    /// Whether the action is available over what was read — over the accounts that have any of
    /// it, changed or not, and by the same rule that decides whether a shell draws the action.
    fn permit(&self, running: &mut Running) -> Result<(), String> {
        let Purpose::Invoke {
            action,
            from_search,
            flagged,
            junk_reporting,
            ..
        } = &mut running.purpose
        else {
            return Ok(());
        };
        // Where every message was skipped, each has a reason of its own to report.
        let Some(capabilities) = self.app().capabilities_over(running.carried.owners()) else {
            return Ok(());
        };
        let context = Context {
            selection_len: running.total,
            selection_is_thread: false,
            selection_from_search: *from_search,
            selection_has_flagged: *flagged,
            has_open_message: self.app().open_message.is_some(),
            open_sender_attested: self.app().open_sender_attested(),
            has_window: self.app().has_window,
            capabilities: Some(&capabilities),
        };
        if !action.is_available(&context) {
            return Err(format!("`{}` is not available", action.id));
        }
        *junk_reporting = capabilities.junk_reporting;
        Ok(())
    }

    /// Write the next step. Returns whether there is more.
    fn write_some(&mut self, running: &mut Running, messages: u32, now: u64) -> bool {
        let Running {
            carried, accounts, ..
        } = running;
        let Some((owner, step, rest)) = carried.next_step(messages.max(1) as usize) else {
            return false;
        };
        let holder = self
            .app()
            .accounts()
            .find(|(name, _)| **name == owner)
            .map(|(_, open)| open.id);
        if holder.is_none() || holder != accounts.get(&owner).copied() {
            carried.lose(step);
            carried.lose(rest);
        } else if self.commit_share(carried, &owner, step, now) {
            carried.put_back(owner, rest);
        } else {
            carried.refuse_too(rest);
        }
        carried.has_more()
    }

    fn end(&mut self, running: Running, now: u64) -> Result<Gesture, String> {
        match running.purpose {
            Purpose::Invoke {
                action,
                intent,
                junk_reporting,
                ..
            } => self.record(action, &intent, junk_reporting, running.carried, now),
            Purpose::Undo { .. } => self.record_undone(running.carried),
        }
    }
}

#[cfg(test)]
mod tests;
