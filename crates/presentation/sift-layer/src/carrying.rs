//! A gesture over more than L-60 messages, carried out a step at a time (D-156).
//!
//! # Why the reads lane
//!
//! The steps must give way to the shell's loop exactly as a list's read does, and the lane
//! already has that rule (D-152). It is also the one lane nothing on it waits for a provider,
//! so a gesture made during a sync starts at once. A list is read between two steps, because a
//! person who clicks a folder while a gesture runs is still waiting for its rows.
//!
//! # What the shell is told
//!
//! Progress is a state and not a log: at most one hop is outstanding, and it says how far the
//! gesture had got when the loop came round to it. The end of a gesture is said once and never
//! merged into the start of the next.

use std::time::{Duration, Instant};

use sift_foundation::limits::L60_GESTURE_STEP_MESSAGES;
use sift_session::Session;
use sift_session::gesture::{Ended, Progress, Stepped};

use crate::gestures::Done;
use crate::layer::Layer;
use crate::post::{Task, post};
use crate::work::Job;
use crate::{Failed, count, now_millis};

/// How long the lists wait between two readings while a gesture runs. Each is a whole window
/// for every list, and one after every step would be most of what the gesture took.
const ROWS_EVERY: Duration = Duration::from_millis(250);

/// Where a gesture that is carried out in steps has got to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureStage {
    Running,
    /// It changed something, or everything was already as asked. What it left is `skipped`.
    Finished,
    /// It changed nothing it was to change: it was not available over all of the selection, or
    /// no account could record any of it.
    Refused,
}

/// How far a gesture carried out in steps has got, or how it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GestureProgress {
    pub stage: GestureStage,
    /// What it does, or what it is taking back.
    pub intent: &'static str,
    pub undoing: bool,
    /// How many messages it has finished with. Zero while it is still being checked.
    pub done: u32,
    pub total: u32,
    /// How many messages' changes were durably queued. Zero until it ends.
    pub enqueued: u32,
    /// How many were to be changed and were not. Zero until it ends. What is in neither count was
    /// already as asked (FR-15).
    pub skipped: u32,
}

impl GestureProgress {
    fn running(progress: Progress) -> Self {
        Self {
            stage: GestureStage::Running,
            intent: progress.intent,
            undoing: progress.undoing,
            done: count(progress.done),
            total: count(progress.total),
            enqueued: 0,
            skipped: 0,
        }
    }

    fn ended(ended: &Ended) -> Self {
        let progress = Self::running(ended.progress);
        match &ended.outcome {
            Ok(gesture) => Self {
                // One that left nothing out did what was asked, even where that was nothing.
                stage: if gesture.enqueued.is_empty() && !gesture.skipped.is_empty() {
                    GestureStage::Refused
                } else {
                    GestureStage::Finished
                },
                enqueued: count(gesture.enqueued.len()),
                skipped: count(gesture.skipped.len()),
                ..progress
            },
            Err(_) => Self {
                stage: GestureStage::Refused,
                skipped: progress.total,
                ..progress
            },
        }
    }
}

/// What the lane has to tell the shell, and when it last asked for the lists.
#[derive(Default)]
pub(crate) struct Carrying {
    /// Whether a hop is on its way that will say what is here.
    posted: bool,
    running: Option<GestureProgress>,
    ended: Vec<GestureProgress>,
    rows_at: Option<Instant>,
}

/// L-60, as a count of messages.
pub(crate) fn step_messages() -> u32 {
    u32::try_from(L60_GESTURE_STEP_MESSAGES).unwrap_or(u32::MAX)
}

/// Whether a gesture over `messages` is carried out in steps rather than in the call.
pub(crate) fn is_long(messages: usize) -> bool {
    messages > step_messages() as usize
}

impl Layer {
    /// Have the lane carry out the gesture `begun` in the session.
    pub(crate) fn carry(&self, begun: Progress) -> Result<Done, Failed> {
        if !self.dispatch(Job::Reads) {
            // Nothing will run it, which happens only once the layer is shutting down.
            self.locked()?.abandon_gesture();
            return Err(Failed);
        }
        Ok(Done {
            mutated: true,
            enqueued: 0,
            skipped: 0,
            optimistic: false,
            running: true,
            total: count(begun.total),
        })
    }

    /// How far the gesture being carried out in steps has got — for a window that opens while
    /// one is. The rest hear it from [`Host::gesture_progressed`](crate::Host).
    ///
    /// # Errors
    /// None is running, or the session is poisoned.
    pub fn gesture_progress(&self) -> Result<GestureProgress, Failed> {
        self.locked()?
            .gesture_progress()
            .map(GestureProgress::running)
            .ok_or(Failed)
    }

    /// Carry the running gesture on by one step, on the reads lane. Returns whether there was
    /// one to carry on.
    pub(crate) fn carry_on(&self) -> bool {
        let step = |session: &mut Session| session.step_gesture(step_messages(), now_millis());
        match self.read_step(step) {
            None | Some(Stepped::Idle) => false,
            Some(Stepped::More(progress)) => {
                self.say(|carrying| carrying.running = Some(GestureProgress::running(progress)));
                self.ask_rows_sometimes();
                true
            }
            Some(Stepped::Ended(ended)) => {
                self.say(|carrying| {
                    carrying.running = None;
                    carrying.rows_at = None;
                    carrying.ended.push(GestureProgress::ended(&ended));
                });
                // What a gesture made in the call is followed by (D-48).
                self.while_live(|| post(self, Task::Deliver));
                true
            }
        }
    }

    /// Change what the shell is to be told, and post the hop that tells it unless one is out.
    fn say(&self, change: impl FnOnce(&mut Carrying)) {
        let Ok(mut carrying) = self.carrying.lock() else {
            return;
        };
        change(&mut carrying);
        let post_one = !core::mem::replace(&mut carrying.posted, true);
        drop(carrying);
        if post_one {
            self.while_live(|| post(self, Task::Progressed));
        }
    }

    /// Have the lists read again before the next step, if they have not been for a while.
    fn ask_rows_sometimes(&self) {
        let Ok(mut carrying) = self.carrying.lock() else {
            return;
        };
        let now = Instant::now();
        let last = *carrying.rows_at.get_or_insert(now);
        if now.duration_since(last) < ROWS_EVERY {
            return;
        }
        carrying.rows_at = Some(now);
        drop(carrying);
        self.rows_changed();
    }
}

/// Tell the shell how far the gesture has got, and how any since the last hop ended — on its
/// loop, with no lock held.
pub(crate) fn deliver_progress(layer: &Layer) {
    let (ended, running) = {
        let Ok(mut carrying) = layer.carrying.lock() else {
            return;
        };
        carrying.posted = false;
        (
            core::mem::take(&mut carrying.ended),
            carrying.running.take(),
        )
    };
    for progress in ended.iter().chain(&running) {
        layer.host.gesture_progressed(progress);
    }
}

#[cfg(test)]
mod tests;
