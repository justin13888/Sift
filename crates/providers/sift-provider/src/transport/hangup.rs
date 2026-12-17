//! Ending a held answer from outside the thread that waits on it — #327.
//!
//! # Why a hold needs a way to be ended
//!
//! A held answer ([`Request::held`](super::Request::held)) blocks its thread in one socket read
//! for as long as the far end withholds it, up to L-40. Nothing on that thread can end it
//! early, and NFR-33 asks that a path change or a pause tear every connection down within five
//! seconds. So whoever owns a hold keeps a [`Hangup`] for it and runs the hold
//! [`within`](Hangup::within) it; the transport puts each connection it reads on that thread
//! on the line; and [`Hangup::hang_up`], from any other thread, severs the connection on the
//! line and refuses every one after it.
//!
//! # Why it is the thread's, not an argument
//!
//! The hold is reached through the adapter contract's sixth responsibility, which every
//! adapter implements and which knows nothing of sockets. Scoping the line to the thread lets
//! the one owner that needs it (the application, holding a stream) and the one transport that
//! can honour it (the HTTPS one, holding the socket) meet without threading a handle through
//! every adapter and every test double between them. A thread with no line in scope is every
//! thread but a stream's, and its transport does exactly what it did before.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What severs the connection currently on the line.
pub type Sever = Box<dyn FnOnce() + Send>;

/// The shared state of one line.
#[derive(Default)]
struct Line {
    /// Hung up: the connection on the line, if any, has been severed, and no other may be put
    /// on it.
    hung: bool,
    /// What severs the connection being read now.
    on: Option<Sever>,
}

/// A line one hold runs on, which any thread may hang up.
///
/// Cloned between the owner of the hold and the thread running it. Hanging up is final: a
/// line once hung up stays so, and every connection put on it afterwards is refused.
#[derive(Clone, Default)]
pub struct Hangup(Arc<Mutex<Line>>);

impl core::fmt::Debug for Hangup {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let line = self.line();
        f.debug_struct("Hangup")
            .field("hung", &line.hung)
            .field("connected", &line.on.is_some())
            .finish()
    }
}

thread_local! {
    /// The line the hold running on this thread is on, if any.
    static CURRENT: RefCell<Option<Hangup>> = const { RefCell::new(None) };
}

impl Hangup {
    /// A line nobody has hung up.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Hang up: sever the connection on the line now, if there is one, and refuse every one
    /// put on it afterwards. Idempotent, and callable from any thread.
    ///
    /// The severing runs outside the line's lock, so a transport that is just then putting a
    /// connection on it, or taking one off, does not wait behind a socket call.
    pub fn hang_up(&self) {
        let sever = {
            let mut line = self.line();
            line.hung = true;
            line.on.take()
        };
        if let Some(sever) = sever {
            sever();
        }
    }

    /// Whether the line has been hung up.
    #[must_use]
    pub fn is_hung(&self) -> bool {
        self.line().hung
    }

    /// Run `work` with this line in scope on the calling thread, so that the transport it
    /// reaches puts its connections on it. The line in scope before is restored afterwards,
    /// on an unwind as on a return.
    pub fn within<R>(&self, work: impl FnOnce() -> R) -> R {
        /// Puts back the line that was in scope, however `work` ends.
        struct Restore(Option<Hangup>);
        impl Drop for Restore {
            fn drop(&mut self) {
                let previous = self.0.take();
                CURRENT.with(|current| *current.borrow_mut() = previous);
            }
        }
        let previous = CURRENT.with(|current| current.replace(Some(self.clone())));
        let _restore = Restore(previous);
        work()
    }

    /// The line in scope on the calling thread — what a transport consults before it reads.
    #[must_use]
    pub fn current() -> Option<Self> {
        CURRENT.with(|current| current.borrow().clone())
    }

    /// Put a connection on the line for as long as the answer the [`Attached`] guards is read:
    /// `sever` is what [`Self::hang_up`] calls to end that read.
    ///
    /// `None` where the line is already hung up — the connection is refused, and the caller
    /// sends nothing on it.
    #[must_use]
    pub fn attach(&self, sever: Sever) -> Option<Attached<'_>> {
        let mut line = self.line();
        if line.hung {
            return None;
        }
        line.on = Some(sever);
        Some(Attached(self))
    }

    fn line(&self) -> MutexGuard<'_, Line> {
        // The state is a flag and an optional closure; a panic while it was held cannot leave
        // it half-written, so a poisoned lock is read as it stands.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A connection on a line. Dropping it takes the connection off, so a hang-up that comes
/// after the answer was read severs nothing it should not.
#[derive(Debug)]
pub struct Attached<'a>(&'a Hangup);

impl Drop for Attached<'_> {
    fn drop(&mut self) {
        let sever = self.0.line().on.take();
        drop(sever);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn counting(count: &Arc<AtomicUsize>) -> Sever {
        let count = Arc::clone(count);
        Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        })
    }

    #[test]
    fn a_hang_up_severs_the_connection_on_the_line_once() {
        let line = Hangup::new();
        let severed = Arc::new(AtomicUsize::new(0));
        let attached = line.attach(counting(&severed));
        assert!(attached.is_some(), "a fresh line refused a connection");
        line.hang_up();
        line.hang_up();
        assert_eq!(severed.load(Ordering::SeqCst), 1);
        assert!(line.is_hung());
        drop(attached);
        assert_eq!(severed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_line_hung_up_first_refuses_the_connection_and_severs_nothing() {
        let line = Hangup::new();
        line.hang_up();
        let severed = Arc::new(AtomicUsize::new(0));
        assert!(line.attach(counting(&severed)).is_none());
        assert_eq!(severed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn an_answer_already_read_is_not_severed_by_a_later_hang_up() {
        let line = Hangup::new();
        let severed = Arc::new(AtomicUsize::new(0));
        drop(line.attach(counting(&severed)));
        line.hang_up();
        assert_eq!(severed.load(Ordering::SeqCst), 0);
        assert!(line.is_hung());
    }

    #[test]
    fn the_line_is_in_scope_only_within_and_is_restored_on_an_unwind() {
        assert!(Hangup::current().is_none());
        let outer = Hangup::new();
        let inner = Hangup::new();
        outer.within(|| {
            inner.hang_up();
            let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                inner.within(|| {
                    assert!(Hangup::current().is_some_and(|l| l.is_hung()));
                    panic!("the hold failed");
                })
            }));
            assert!(unwound.is_err());
            assert!(
                Hangup::current().is_some_and(|l| !l.is_hung()),
                "the outer line was not restored after the inner one unwound"
            );
        });
        assert!(Hangup::current().is_none());
    }

    #[test]
    fn a_hang_up_from_another_thread_reaches_the_line_in_scope_here() {
        let line = Hangup::new();
        let severed = Arc::new(AtomicUsize::new(0));
        line.within(|| {
            let here = Hangup::current().expect("the line in scope");
            let _attached = here.attach(counting(&severed));
            let there = line.clone();
            std::thread::spawn(move || there.hang_up())
                .join()
                .expect("the hanging-up thread");
            assert_eq!(severed.load(Ordering::SeqCst), 1);
        });
    }
}
