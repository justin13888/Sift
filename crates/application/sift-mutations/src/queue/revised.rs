//! A value that says when it may have changed, so what is derived from it can be kept until then.

use core::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};

/// Which state of the queue a reader saw. Two that are equal held the same entries; two that
/// differ may have.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Revision(u64, u64);

impl Revision {
    pub(super) const fn of<T>(entries: &Revised<T>, confirming: &Revised<T>) -> Self {
        Self(entries.at, confirming.at)
    }
}

/// `T`, with a number that changes whenever `T` is borrowed to be changed.
///
/// Taken where the borrow is, rather than by each function that changes something: a function
/// added later cannot forget to.
#[derive(Debug, Default)]
pub(super) struct Revised<T> {
    value: T,
    /// Zero until it is first changed.
    at: u64,
}

impl<T> Revised<T> {
    /// The number `T` has now. What was derived from it at this number still holds while this
    /// answers the same.
    pub(super) const fn at(&self) -> u64 {
        self.at
    }
}

/// The next number to give out. One sequence for the process, so that a queue put in another's
/// place is never taken for it.
static NEXT: AtomicU64 = AtomicU64::new(1);

impl<T> Deref for Revised<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Revised<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.at = NEXT.fetch_add(1, Ordering::Relaxed);
        &mut self.value
    }
}
