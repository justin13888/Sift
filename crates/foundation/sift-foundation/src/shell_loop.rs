//! Which thread is the shell's loop — so a call that would block it is caught in a debug build
//! (#262).
//!
//! D-48 confines a shell's calls to its main loop, and D-122 keeps every provider round trip
//! off that loop. Nothing checked the second rule: a call that reached the network or a disk
//! write of unbounded size from the loop froze the window and passed every test, because a
//! test has no window to freeze.
//!
//! **The thread that initializes the boundary is the loop.** D-48 rule 2 makes that true of
//! every shell, so the mark costs a shell nothing to honour. A blocking operation asks
//! [`assert_off`] first; in a debug build — every test — it panics on the loop, and the panic
//! becomes the boundary's caught-panic status, which no test expects. A release build checks
//! nothing and pays nothing.
//!
//! **A thread-local flag, not a stored thread identifier.** Tests initialize many layers on
//! many threads in one process, in parallel; a process-wide "the loop is thread T" would be
//! overwritten by whichever test started last. A flag per thread is right for all of them at
//! once.

use std::cell::Cell;

thread_local! {
    static ON_LOOP: Cell<bool> = const { Cell::new(false) };
}

/// Mark the calling thread as the shell's loop. Called once, by the boundary's initialization.
pub fn enter() {
    ON_LOOP.with(|on| on.set(true));
}

/// The calling thread is no longer the shell's loop — the boundary was shut down from it.
pub fn leave() {
    ON_LOOP.with(|on| on.set(false));
}

/// Whether the calling thread is the shell's loop.
#[must_use]
pub fn is_current() -> bool {
    ON_LOOP.with(Cell::get)
}

/// Fail a debug build where `what` — an operation that waits on a provider, the network or an
/// unbounded disk write — is about to run on the shell's loop.
///
/// # Panics
/// In a debug build, on the shell's loop. Never in a release build.
#[track_caller]
pub fn assert_off(what: &str) {
    if cfg!(debug_assertions) && is_current() {
        panic!("{what} ran on the shell's loop, which must never wait for one (#262)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_marked_thread_is_the_loop() {
        assert!(!is_current());
        assert_off("nothing");
        enter();
        assert!(is_current());
        let elsewhere = std::thread::spawn(|| {
            assert_off("a round trip on a worker");
            is_current()
        })
        .join()
        .expect("joined");
        assert!(!elsewhere, "another thread was taken for the loop");
        leave();
        assert!(!is_current());
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "shell's loop")]
    fn a_blocking_call_on_the_loop_fails_a_debug_build() {
        enter();
        assert_off("a provider round trip");
    }
}
