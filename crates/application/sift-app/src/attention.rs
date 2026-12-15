//! D-52's mark-read dwell — #261.
//!
//! A message is marked read when the user has read it, and the only evidence of that this
//! process has is a reader that **rendered the whole document** and then **stayed on it, in a
//! focused window, for L-21**. Each half is a report from a reader, through
//! [`App::reader_attention`]:
//!
//! - [`Signal::Rendered`] — the body view finished loading the document it was given. Not
//!   when the request was made, not when the HTML was handed over, and never on a failed or
//!   partial load: a message whose body was not shown has not been read.
//! - [`Signal::Left`] — the reader moved to another message, or closed. The dwell is
//!   cancelled, and its progress with it.
//! - [`Signal::Unfocused`] and [`Signal::Focused`] — the reader's window resigned or became
//!   key. Unfocused **pauses** the dwell, keeping what has elapsed; focused resumes the
//!   remainder.
//!
//! **The timer is the wheel's**, a one-shot [`Work::ReadDwell`] armed for whatever is left of
//! the dwell and cancelled the moment it stops running. No shell owns a timer for this, and
//! nothing sleeps: a reader with nothing in front of it arms nothing at all. The wheel fires
//! late by up to L-31 and never early, so a mark always follows at least the full dwell.
//!
//! When it fires the message gets FR-13's ordinary `MarkRead` intent: queued and journalled
//! like a gesture's, shown through the overlay at once, and issued by the account's own flush
//! under the write-permission gate. A message already read — on the server or through the
//! overlay — gets nothing, and so does one nobody holds any more.

use core::time::Duration;
use std::collections::BTreeMap;

use sift_foundation::identity::LocalId;
use sift_mutations::intent::Intent;
use sift_scheduler::clock::Monotonic;
use sift_scheduler::wheel::{TimerId, Work};

use crate::App;
use crate::settings::Value;

/// The setting D-101 gives D-52's dwell — milliseconds, and zero is off.
pub const DWELL_SETTING: &str = "read.mark-read-dwell-millis";

/// How many messages may be watched at once.
///
/// One per open reader is the steady state — the main window's and each standalone reader's —
/// so this is never reached by a shell that reports [`Signal::Left`]. It bounds the one that
/// does not: past it the longest-watched message is dropped, and its dwell with it, which fails
/// in the direction D-52 calls safe (not marking).
pub const WATCHED: usize = 16;

/// What a reader reports about the message in front of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// The whole document finished loading in the body view.
    Rendered,
    /// The reader moved away from the message, or closed.
    Left,
    /// The reader's window resigned key.
    Unfocused,
    /// The reader's window became key.
    Focused,
}

/// One message a reader has in front of it.
#[derive(Debug)]
struct Watch {
    /// Whether its whole document has finished loading. Nothing runs until it has.
    rendered: bool,
    /// Whether its window is key. Assumed until a reader says otherwise, since a reader
    /// reports the message in a window it is showing.
    focused: bool,
    /// The dwell this watch counts towards, read from the setting when it began.
    dwell: Duration,
    /// How much of it has already been spent in earlier focused stretches.
    spent: Duration,
    /// When the current focused stretch began, while one is running.
    since: Option<Monotonic>,
    /// The one-shot on the wheel, while one is running.
    timer: Option<TimerId>,
    /// When the watch began, in the order they began — what [`WATCHED`] evicts by.
    order: u64,
}

/// Every message a reader has in front of it, and its dwell.
#[derive(Debug, Default)]
pub struct Attention {
    watches: BTreeMap<LocalId, Watch>,
    next: u64,
}

impl Attention {
    /// How many messages are being watched.
    #[must_use]
    pub fn watched(&self) -> usize {
        self.watches.len()
    }
}

impl App {
    /// A reader's report about `message` — D-52, #261. See [the module](self).
    pub fn reader_attention(&mut self, message: LocalId, signal: Signal) {
        match signal {
            Signal::Left => self.stop_watching(message),
            Signal::Unfocused => {
                if let Some(watch) = self.attention.watches.get_mut(&message) {
                    watch.focused = false;
                    self.pause(message);
                } else if let Some(dwell) = self.read_dwell() {
                    // Before the render, so the render that follows does not start a dwell in
                    // a window the user is not looking at.
                    self.watch(message, dwell, false);
                }
            }
            Signal::Focused => {
                if let Some(watch) = self.attention.watches.get_mut(&message) {
                    watch.focused = true;
                    self.resume(message);
                }
            }
            Signal::Rendered => {
                if !self.attention.watches.contains_key(&message) {
                    let Some(dwell) = self.read_dwell() else {
                        return;
                    };
                    self.watch(message, dwell, true);
                }
                // Already read: nothing to wait for, so nothing is armed and no wakeup spent.
                if !self.is_unread(message) {
                    self.stop_watching(message);
                    return;
                }
                if let Some(watch) = self.attention.watches.get_mut(&message) {
                    // A second render of the same message — remote content accepted — keeps the
                    // progress the first one made.
                    watch.rendered = true;
                    self.resume(message);
                }
            }
        }
    }

    /// The wheel fired a [`Work::ReadDwell`]: mark its message read if it is still watched.
    pub(crate) fn dwell_elapsed(&mut self, timer: TimerId) {
        let Some(message) = self
            .attention
            .watches
            .iter()
            .find(|(_, w)| w.timer == Some(timer))
            .map(|(m, _)| *m)
        else {
            // Cancelled after its bucket came due, or dropped. Nothing to do.
            return;
        };
        self.attention.watches.remove(&message);
        if !self.is_unread(message) {
            return;
        }
        let Some(owner) = self
            .owner_of(message)
            .cloned()
            .or_else(|| self.owner_of_stored(message))
        else {
            return;
        };
        let undo_group = self.next_intent_id();
        let now = self.clock.wall_millis();
        // Logged rather than propagated: the fire is shared with every account's work, and a
        // journal that refused this row has refused nothing the user did. The intent is
        // already on the queue, so the overlay shows the message read and the flush still
        // issues it; what the refusal costs is durability, since a restart before that flush
        // forgets the mark. NFR-55's line names the account and the refusal, never the message.
        if self
            .enqueue_intent(&owner, message, &Intent::MarkRead, undo_group, now)
            .is_err()
            && let Ok(account) = self.account(&owner)
        {
            let id = account.id.as_u128();
            self.diagnose(&dwell_refused(id));
        }
    }

    /// D-52's dwell, as the setting holds it — `None` where it is off.
    fn read_dwell(&self) -> Option<Duration> {
        match self.setting(DWELL_SETTING) {
            Ok(Value::Number(millis)) if millis > 0 => {
                Some(Duration::from_millis(u64::try_from(millis).ok()?))
            }
            Ok(Value::Number(_)) => None,
            // A value this build cannot read is the default, as every other setting's is.
            _ => Some(sift_foundation::limits::L21_READ_DWELL),
        }
    }

    /// Whether `message` is unread as the user sees it, through the overlay. A message no
    /// account holds, or one the overlay hides, is not.
    fn is_unread(&self, message: LocalId) -> bool {
        matches!(self.message_row(message), Ok(Some(row)) if row.unread)
    }

    fn watch(&mut self, message: LocalId, dwell: Duration, focused: bool) {
        if self.attention.watches.len() >= WATCHED
            && let Some(oldest) = self
                .attention
                .watches
                .iter()
                .min_by_key(|(_, w)| w.order)
                .map(|(m, _)| *m)
        {
            self.stop_watching(oldest);
        }
        let order = self.attention.next;
        self.attention.next += 1;
        self.attention.watches.insert(
            message,
            Watch {
                rendered: false,
                focused,
                dwell,
                spent: Duration::ZERO,
                since: None,
                timer: None,
                order,
            },
        );
    }

    fn stop_watching(&mut self, message: LocalId) {
        if let Some(watch) = self.attention.watches.remove(&message)
            && let Some(timer) = watch.timer
        {
            self.wheel.cancel(timer);
        }
    }

    /// Start the remainder running, if it may: rendered, focused, and not already running.
    fn resume(&mut self, message: LocalId) {
        let now = self.clock.monotonic();
        let Some(watch) = self.attention.watches.get_mut(&message) else {
            return;
        };
        if !watch.rendered || !watch.focused || watch.timer.is_some() {
            return;
        }
        let remaining = watch.dwell.saturating_sub(watch.spent);
        watch.since = Some(now);
        watch.timer = Some(self.wheel.arm(now.after(remaining), None, Work::ReadDwell));
    }

    /// Stop the remainder running, keeping what elapsed.
    fn pause(&mut self, message: LocalId) {
        let now = self.clock.monotonic();
        let Some(watch) = self.attention.watches.get_mut(&message) else {
            return;
        };
        if let Some(timer) = watch.timer.take() {
            self.wheel.cancel(timer);
        }
        if let Some(since) = watch.since.take() {
            watch.spent = watch.spent.saturating_add(now.since(since));
        }
    }
}

/// NFR-55's line for a dwell's mark-read the journal refused: the account by its local
/// identifier, the intent by name, and the refusal by class.
fn dwell_refused(account: u128) -> sift_observe::log::Event {
    use sift_observe::log::{Event, Value, Word};
    Event::new(
        sift_subsystem::Subsystem::Mutations,
        Word::new("dwell_refused"),
    )
    .account(account)
    .field(Word::new("intent"), Value::Word(Word::new("mark_read")))
    .field(Word::new("refused_by"), Value::Word(Word::new("journal")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_scheduler::clock::Clock;
    use std::sync::{Arc, Mutex};

    /// A clock the test moves by hand.
    #[derive(Clone, Default)]
    struct Hand(Arc<Mutex<(u64, u64)>>);

    impl Clock for Hand {
        fn monotonic(&self) -> Monotonic {
            Monotonic(self.0.lock().expect("clock").0)
        }
        fn wall_millis(&self) -> u64 {
            self.0.lock().expect("clock").1
        }
    }

    impl Hand {
        fn advance(&self, by: Duration) {
            let mut state = self.0.lock().expect("clock");
            state.0 += u64::try_from(by.as_nanos()).expect("fits");
            state.1 += u64::try_from(by.as_millis()).expect("fits");
        }
    }

    const DWELL: Duration = sift_foundation::limits::L21_READ_DWELL;
    /// Past any bucket the dwell could have landed in.
    const LATE: Duration = sift_foundation::limits::L31_WHEEL_SLACK;

    /// An account holding one unread message, on a clock the test drives.
    fn reader() -> (App, Hand, LocalId) {
        let hand = Hand::default();
        hand.advance(Duration::from_secs(1_000_000));
        let mut app = App::with_clock(Box::new(hand.clone()));
        app.add_account("mail", "rich").expect("add");
        let message = LocalId::from_u128(7);
        let account = app.account("mail").expect("open");
        crate::insert_message(account, message, "unread", 1_000).expect("insert");
        (app, hand, message)
    }

    /// Whether any dwell holds a timer on the wheel. The wheel's own count includes the
    /// account's periodic work, which every fire re-arms.
    fn dwell_armed(app: &App) -> bool {
        app.attention.watches.values().any(|w| w.timer.is_some())
    }

    /// Fire what is due — the cheap half, which is where a dwell lands — and return the intents
    /// now queued against `message`.
    fn queued(app: &mut App, message: LocalId) -> Vec<&'static str> {
        let _ = app.begin_fire();
        let account = app.account("mail").expect("open");
        account
            .queue
            .overlay()
            .for_message(message)
            .iter()
            .map(Intent::name)
            .collect()
    }

    #[test]
    fn a_rendered_message_is_marked_read_once_the_dwell_has_elapsed() {
        let (mut app, hand, message) = reader();
        app.reader_attention(message, Signal::Rendered);
        hand.advance(DWELL / 2);
        assert!(
            queued(&mut app, message).is_empty(),
            "marked before the dwell"
        );
        hand.advance(DWELL + LATE);
        assert_eq!(queued(&mut app, message), ["mark-read"]);
        assert!(!app.is_unread(message), "the overlay still shows it unread");
        assert_eq!(app.attention.watched(), 0);
    }

    #[test]
    fn leaving_before_the_dwell_marks_nothing() {
        let (mut app, hand, message) = reader();
        app.reader_attention(message, Signal::Rendered);
        hand.advance(DWELL / 2);
        app.reader_attention(message, Signal::Left);
        hand.advance(DWELL + LATE);
        assert!(queued(&mut app, message).is_empty());
        assert_eq!(app.attention.watched(), 0);
        assert!(!dwell_armed(&app), "the cancelled dwell is still armed");
    }

    #[test]
    fn a_message_that_never_rendered_is_never_marked() {
        // A failed load never reports `Rendered`; the reader still focuses, blurs and leaves.
        let (mut app, hand, message) = reader();
        app.reader_attention(message, Signal::Focused);
        app.reader_attention(message, Signal::Unfocused);
        app.reader_attention(message, Signal::Focused);
        hand.advance(DWELL * 10 + LATE);
        assert!(queued(&mut app, message).is_empty());
        assert!(
            !dwell_armed(&app),
            "a dwell was armed with nothing rendered"
        );
        app.reader_attention(message, Signal::Left);
        assert_eq!(app.attention.watched(), 0);
    }

    #[test]
    fn losing_focus_pauses_the_dwell_and_regaining_it_resumes_the_remainder() {
        let (mut app, hand, message) = reader();
        app.reader_attention(message, Signal::Rendered);
        hand.advance(DWELL / 2);
        app.reader_attention(message, Signal::Unfocused);
        // Elsewhere for far longer than the dwell: nothing is marked.
        hand.advance(DWELL * 10 + LATE);
        assert!(
            queued(&mut app, message).is_empty(),
            "the dwell ran unfocused"
        );
        assert!(!dwell_armed(&app), "a paused dwell kept its timer");

        app.reader_attention(message, Signal::Focused);
        let wake = app.next_wake().expect("the remainder is armed");
        assert!(
            wake <= DWELL / 2 + LATE,
            "the whole dwell restarted rather than its remainder: {wake:?}"
        );
        hand.advance(DWELL / 2 + LATE);
        assert_eq!(queued(&mut app, message), ["mark-read"]);
    }

    #[test]
    fn a_render_in_an_unfocused_window_waits_for_focus() {
        let (mut app, hand, message) = reader();
        app.reader_attention(message, Signal::Unfocused);
        app.reader_attention(message, Signal::Rendered);
        hand.advance(DWELL + LATE);
        assert!(queued(&mut app, message).is_empty());
        app.reader_attention(message, Signal::Focused);
        hand.advance(DWELL + LATE);
        assert_eq!(queued(&mut app, message), ["mark-read"]);
    }

    #[test]
    fn with_the_setting_off_nothing_is_ever_marked() {
        // A setting lives in a container, so this one has a container and an account in it.
        let scratch = std::env::temp_dir().join(format!(
            "sift-attention-off-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&scratch);
        let hand = Hand::default();
        hand.advance(Duration::from_secs(1_000_000));
        let mut app = App::with_clock(Box::new(hand.clone()));
        // In memory: the platform's store would be the developer's keychain.
        app.credentials = crate::Credentials(std::sync::Arc::new(crate::tests::Keys::default()));
        app.open_container(&scratch).expect("container");
        app.add_account("mail", "rich").expect("add");
        let message = LocalId::from_u128(7);
        let account = app.account("mail").expect("open");
        crate::insert_message(account, message, "unread", 1_000).expect("insert");
        app.set_setting(DWELL_SETTING, "0").expect("off");

        app.reader_attention(message, Signal::Rendered);
        app.reader_attention(message, Signal::Focused);
        hand.advance(DWELL * 10 + LATE);
        assert!(queued(&mut app, message).is_empty());
        assert_eq!(app.attention.watched(), 0);
        assert!(!dwell_armed(&app), "an off dwell armed a timer");
        drop(app);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn an_already_read_message_queues_no_intent() {
        let (mut app, hand, message) = reader();
        let account = app.account("mail").expect("open");
        account
            .store
            .store
            .execute(
                "UPDATE message SET flags = ?2 WHERE id = ?1",
                rusqlite::params![message.to_bytes().to_vec(), sift_store::flags::READ],
            )
            .expect("seen");
        assert!(!app.is_unread(message));
        app.reader_attention(message, Signal::Rendered);
        assert!(!dwell_armed(&app), "a dwell was armed for a read message");
        hand.advance(DWELL + LATE);
        assert!(queued(&mut app, message).is_empty());
    }
}
