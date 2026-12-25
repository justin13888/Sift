//! D-66 — the boundary's representation, stated once.
//!
//! One calling convention, one string representation, one aggregate shape, and build-time
//! exhaustiveness in place of runtime tolerance.
//!
//! D-17 concedes what this costs: every type crossing needs an explicit, stable
//! representation, ownership rules have to be written down rather than inferred, and
//! **memory-safety bugs are possible here in a way they are not elsewhere**. That is why
//! this crate is one of the four where `unsafe` is permitted, and why the surface is kept
//! small enough to read in one place. D-17's own tripwire: *if the ABI surface grows past
//! what one file can hold, that is the signal this was the wrong shape.*
//!
//! # Ownership, in one rule
//!
//! **Every value crossing the boundary is owned by the layer and borrowed by the shell for
//! the duration of the call or callback that delivered it.** A shell that needs a value
//! beyond that copies it. The layer frees nothing a shell might still hold; a shell frees
//! nothing the layer allocated.

use core::marker::PhantomData;
use core::slice;

use sift_layer::model::{AccountId, LocalId};

/// The result of every entry point.
///
/// **No entry point encodes failure in its return value's domain.** Sentinel returns,
/// null-means-error, and a thread-local last-error are all excluded — the first two make
/// the failure case indistinguishable from a legal value at some point in the future, and
/// the third makes it depend on which thread asked.
///
/// The status distinguishes **three** things rather than two, and the third is the point:
/// a caught panic is its own value, everywhere. D-47 catches panics at each pipeline stage
/// and no unwind may cross this boundary, so the shell has to be able to tell "this failed
/// in a way the design anticipated" from "this failed in a way it did not". Collapsing
/// them would make every panic look like an ordinary parse failure, which D-47 forbids
/// explicitly. A fourth, [`SiftStatus::Busy`], is a call refused rather than failed: the
/// shell asks again, which it does not do after a failure. A fifth,
/// [`SiftStatus::Throttled`], is the provider's refusal rather than the layer's, with a delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// `repr(C)` rather than `repr(i32)`: this is a C enum and the C representation is what a C
// header and Swift's importer both expect. Pinning the width instead makes the generator emit
// a C23 typed enum behind a version conditional, which resolves to two types of one name.
#[repr(C)]
pub enum SiftStatus {
    /// The call succeeded and any out-parameters have been written.
    Ok = 0,
    /// The call failed in an identified way. The identified state is delivered separately;
    /// **a failure crossing this boundary is a state, never a message**.
    Failed = 1,
    /// A panic was caught at this entry point. Out-parameters are not written.
    ///
    /// Counted against the subsystem whose tag was current, per D-24, and never absorbed
    /// as an ordinary failure.
    Panicked = 2,
    /// The account the call needs is talking to its provider on the worker's behalf, so
    /// nothing was done and out-parameters are not written — D-122.
    ///
    /// **Refused rather than waited for**, because every entry point that returns this is
    /// called from the shell's main loop, and the job holding the account may take a sync's
    /// whole turn. It is not a failure: asking again succeeds once the account is back, and
    /// the layer says when that is through the `account_returned` host callback (D-67).
    Busy = 3,
    /// The provider asked Sift to wait before asking again — a throttle, or a service that
    /// said it is unavailable for a stated time (#258). Carried beside the delay it asked for
    /// by the answers that can meet it; the shell asks again after that delay, which it does
    /// not do after a failure.
    Throttled = 4,
}

/// A UTF-8 string, as a pointer and a length.
///
/// **Never NUL-terminated, and the length is authoritative** — nothing on this boundary
/// scans for a terminator. Two consequences the shells depend on:
///
/// - **Every truncation on this boundary is one the presentation layer performed
///   deliberately**, under a bound in `limits.md`. None is a property of the encoding. A
///   NUL-terminated representation would let an embedded NUL — which a sender can put in a
///   header — truncate a subject at a point nobody chose, which is precisely the
///   attacker-chooses-the-cut problem the limits register rejects for documents.
/// - **Validity is established once**, where normalization happens, and is not re-checked
///   by the shell.
///
/// # Safety
///
/// Valid only for the duration of the call or callback that delivered it.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct SiftStr<'a> {
    ptr: *const u8,
    len: usize,
    _borrow: PhantomData<&'a str>,
}

impl<'a> SiftStr<'a> {
    #[must_use]
    pub const fn new(s: &'a str) -> Self {
        Self {
            ptr: s.as_ptr(),
            len: s.len(),
            _borrow: PhantomData,
        }
    }

    /// An absent value. Distinct from the empty string: a message with no subject and a
    /// message whose subject is "" are different facts, and a shell renders them
    /// differently.
    #[must_use]
    pub const fn null() -> Self {
        Self {
            ptr: core::ptr::null(),
            len: 0,
            _borrow: PhantomData,
        }
    }

    #[must_use]
    pub const fn is_null(&self) -> bool {
        self.ptr.is_null()
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Recover the string.
    ///
    /// # Safety
    ///
    /// The caller must guarantee the delivery that produced this value is still live, and
    /// that the bytes are the UTF-8 the layer validated. Both hold for a value received in
    /// a call or callback and not stored past it.
    #[must_use]
    pub unsafe fn as_str(&self) -> Option<&'a str> {
        if self.ptr.is_null() {
            return None;
        }
        // SAFETY: the layer only ever constructs this from a live `&str`, so the bytes are
        // valid UTF-8 and the range is initialised. The caller's obligation above covers
        // liveness, which is the half this function cannot check.
        unsafe {
            let bytes = slice::from_raw_parts(self.ptr, self.len);
            Some(core::str::from_utf8_unchecked(bytes))
        }
    }
}

impl core::fmt::Debug for SiftStr<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.is_null() {
            f.write_str("SiftStr(null)")
        } else {
            // SAFETY: borrowed for the lifetime of `self`, which is what Debug has.
            let s = unsafe { self.as_str() };
            write!(f, "SiftStr({s:?})")
        }
    }
}

/// A contiguous, borrowed array of fixed-layout records.
///
/// The alternative — an opaque row handle with a per-field accessor — was excluded
/// arithmetically rather than on taste. FR-6's list row carries about ten fields, and
/// NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
/// hundred thousand boundary crossings per fling, against one delivery.
///
/// # Safety
///
/// Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
/// pointing into layer-owned storage with the same lifetime.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct SiftRows<'a, T> {
    ptr: *const T,
    len: usize,
    _borrow: PhantomData<&'a [T]>,
}

impl<'a, T> SiftRows<'a, T> {
    #[must_use]
    pub const fn new(rows: &'a [T]) -> Self {
        Self {
            ptr: rows.as_ptr(),
            len: rows.len(),
            _borrow: PhantomData,
        }
    }

    #[must_use]
    pub const fn empty() -> Self {
        Self {
            ptr: core::ptr::NonNull::dangling().as_ptr(),
            len: 0,
            _borrow: PhantomData,
        }
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// # Safety
    ///
    /// The caller must guarantee the delivery that produced this value is still live.
    #[must_use]
    pub unsafe fn as_slice(&self) -> &'a [T] {
        // SAFETY: constructed from a live slice; liveness is the caller's obligation.
        unsafe { slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl<T> core::fmt::Debug for SiftRows<'_, T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "SiftRows(len={})", self.len)
    }
}

/// An identifier, as sixteen big-endian bytes.
///
/// D-78's local identity is 128 bits, and **C has no portable 128-bit integer type** — so it
/// crosses as bytes. That is not a workaround: the identity was already defined big-endian
/// *so that lexicographic byte order is numeric order is time order*, because the value is an
/// index key in every account database. The same property is what lets a shell compare two of
/// these with `memcmp` and get D-55's tiebreak.
///
/// D-78 records the cost this is part of: the width is paid in every index, every foreign
/// reference, **and every row crossing this boundary** — for a property only the
/// unified-inbox merge needs, and D-4 concedes that is the feature to cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(C)]
pub struct SiftId {
    pub bytes: [u8; 16],
}

impl SiftId {
    #[must_use]
    pub const fn from_u128(v: u128) -> Self {
        Self {
            bytes: v.to_be_bytes(),
        }
    }

    #[must_use]
    pub const fn to_u128(self) -> u128 {
        u128::from_be_bytes(self.bytes)
    }

    /// Read as an account's identity.
    pub(crate) const fn account(self) -> AccountId {
        AccountId::from_u128(self.to_u128())
    }

    /// Read as an anchor, where zero is every account — D-4 — rather than one nobody has.
    pub(crate) fn anchor(self) -> Option<AccountId> {
        (self.to_u128() != 0).then_some(self.account())
    }

    /// Read as a message's identity.
    pub(crate) const fn message(self) -> LocalId {
        LocalId::from_u128(self.to_u128())
    }
}

/// The generation of an observation.
///
/// D-66's answer to a race D-48 would otherwise deadlock on. Cancellation is synchronous:
/// when it returns, no further callback for that observation will arrive, on any thread,
/// ever. But a delivery may already have been *posted* to the shell's main loop — and a
/// cancellation that waited for posted deliveries would be **waiting on the very loop that
/// called it**, which deadlocks deterministically rather than occasionally.
///
/// So cancellation rendezvous with worker-side work only, and advances the generation. A
/// stale delivery reaching the main loop is discarded by comparing generations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Generation(pub u64);

/// Which observation a delivery belongs to.
///
/// **Distinct from [`Generation`], and the two cannot be one value.** A generation is a
/// per-delivery staleness stamp: it advances on cancellation so that a delivery already
/// posted to the main loop is discarded on arrival. An observation handle is an identity: it
/// says *which* registration a callback is for, and it must not change while that
/// registration lives.
///
/// Collapsing them was a defect rather than a simplification. With one value, two live
/// observations over different sets are indistinguishable — a shell watching a folder list
/// and a message list holds the same handle for both — and cancelling one either cancels
/// every observation or none of them. The shell has no way to tell which it got.
///
/// A handle is never reused within a process, for the same reason a generation is not: a
/// reused handle would let a delivery for a dead observation be accepted by a live one that
/// happened to inherit its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct SiftObservation(pub u64);

impl SiftObservation {
    /// Not a valid observation. What an out-parameter holds if a registration fails.
    pub const NONE: Self = Self(0);

    /// The first handle a process issues. Deliberately not zero.
    pub const FIRST: Self = Self(1);

    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0 + 1)
    }

    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.0 != Self::NONE.0
    }
}

impl Generation {
    pub const FIRST: Self = Self(0);

    /// Advance, which is what cancellation does.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0 + 1)
    }

    /// Whether a delivery posted under `posted` should still be handed to the shell.
    #[must_use]
    pub const fn accepts(self, posted: Self) -> bool {
        posted.0 == self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_string_round_trips() {
        let s = "Ünïcode subject";
        let w = SiftStr::new(s);
        assert_eq!(w.len(), s.len(), "the length is in bytes, not characters");
        assert_eq!(unsafe { w.as_str() }, Some(s));
    }

    #[test]
    fn absent_and_empty_are_different_facts() {
        // A message with no subject and a message whose subject is "" are not the same
        // thing, and a shell renders them differently. A representation that could not
        // distinguish them would force the layer to invent one, which I9 forbids in the
        // body and honesty forbids here.
        let absent = SiftStr::null();
        let empty = SiftStr::new("");
        assert!(absent.is_null());
        assert!(!empty.is_null());
        assert!(absent.is_empty() && empty.is_empty());
        assert_eq!(unsafe { absent.as_str() }, None);
        assert_eq!(unsafe { empty.as_str() }, Some(""));
    }

    #[test]
    fn a_string_is_not_nul_terminated_and_the_length_is_authoritative() {
        // A sender can put a NUL in a header. Under a NUL-terminated representation that
        // would truncate a subject at a point nobody chose — the attacker choosing where
        // the cut falls, which is exactly what the limits register refuses for documents.
        let hostile = "Invoice\u{0000}.pdf.exe";
        let w = SiftStr::new(hostile);
        assert_eq!(w.len(), hostile.len());
        let recovered = unsafe { w.as_str() }.expect("present");
        assert_eq!(recovered, hostile, "the value was cut at the embedded NUL");
        assert!(recovered.contains('\u{0000}'));
    }

    #[test]
    fn rows_cross_as_one_contiguous_borrow() {
        #[derive(Debug, Clone, Copy, PartialEq)]
        #[repr(C)]
        struct Row {
            id: u128,
            unread: u8,
        }
        let rows = [Row { id: 1, unread: 1 }, Row { id: 2, unread: 0 }];
        let w = SiftRows::new(&rows);
        assert_eq!(w.len(), 2);
        assert_eq!(unsafe { w.as_slice() }, &rows);
    }

    #[test]
    fn an_empty_row_array_is_valid_and_not_null() {
        // A dangling-but-aligned pointer rather than null: a shell that does pointer
        // arithmetic on an empty array must not be doing it on null.
        let w = SiftRows::<u8>::empty();
        assert!(w.is_empty());
        assert!(unsafe { w.as_slice() }.is_empty());
    }

    #[test]
    fn the_representation_is_two_words() {
        // Fixed layout is what makes a row array readable from Swift and from C without
        // either side describing it twice.
        assert_eq!(
            size_of::<SiftStr<'_>>(),
            size_of::<*const u8>() + size_of::<usize>()
        );
        assert_eq!(
            size_of::<SiftRows<'_, u8>>(),
            size_of::<*const u8>() + size_of::<usize>()
        );
    }

    #[test]
    fn the_three_statuses_are_distinct_and_success_is_zero() {
        assert_eq!(SiftStatus::Ok as i32, 0);
        assert_ne!(SiftStatus::Failed as i32, SiftStatus::Panicked as i32);
        assert_ne!(SiftStatus::Ok as i32, SiftStatus::Failed as i32);
    }

    #[test]
    fn a_delivery_posted_before_cancellation_is_discarded() {
        // The race D-48 would otherwise deadlock on. Cancellation cannot wait for posted
        // deliveries — it would be waiting on the main loop that called it — so it
        // advances the generation and the stale delivery is dropped on arrival.
        let live = Generation::FIRST;
        let posted = live;
        assert!(
            live.accepts(posted),
            "a delivery under the live generation is handed over"
        );

        let after_cancel = live.next();
        assert!(
            !after_cancel.accepts(posted),
            "a delivery posted before cancellation survived"
        );
    }

    #[test]
    fn an_observation_is_not_a_generation() {
        // The defect this type exists to close. Two observations registered one after the
        // other must be distinguishable, and neither may collide with the generation space —
        // a shell that cancelled by generation would cancel every observation or none.
        let first = SiftObservation::FIRST;
        let second = first.next();
        assert_ne!(first, second);
        assert!(first.is_valid() && second.is_valid());
        assert!(!SiftObservation::NONE.is_valid());
    }

    #[test]
    fn an_observation_handle_is_never_reused() {
        let mut o = SiftObservation::FIRST;
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..1000 {
            assert!(
                seen.insert(o),
                "a handle repeated, so a dead observation's delivery would be accepted"
            );
            o = o.next();
        }
        assert!(
            !seen.contains(&SiftObservation::NONE),
            "NONE was issued as a handle"
        );
    }

    #[test]
    fn generations_do_not_repeat() {
        let mut g = Generation::FIRST;
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..1000 {
            assert!(
                seen.insert(g),
                "a generation repeated, so a stale delivery would pass"
            );
            g = g.next();
        }
    }

    #[test]
    fn a_generation_is_one_word_on_the_wire() {
        assert_eq!(size_of::<Generation>(), size_of::<u64>());
    }
}
