//! D-67 — the boundary's second direction.
//!
//! Everything else on this boundary is the shell asking and the layer answering. These eleven
//! are the layer reaching the shell **on its own initiative**, and they exist because eleven
//! requirements need something to happen when no view asked for it.
//!
//! # What makes them different from an observation
//!
//! An observation is scoped to a view, is cancellable, and carries a generation so a stale
//! delivery can be discarded. A host callback has **none of those**: it is not scoped to
//! any view, it is not cancellable, and it survives the destruction of every window.
//!
//! That last property is the whole point. Sift is resident with no window open, and four
//! of the eleven *must* work in exactly that state: the re-authentication prompt (FR-2 —
//! "the one condition that MUST reach the user with no window open"), the restart prompt
//! when the bundle is replaced (FR-26), a quarantined intent needing attention, and new mail
//! (FR-23), which exists *for* the case where nobody is looking. A window-scoped mechanism
//! would be unable to deliver any of them.
//!
//! Because there is no observation, **D-66's generation discard does not apply**. The set
//! is process-scoped instead: registered once at initialization, unregistered only at
//! shutdown.
//!
//! # The set is closed
//!
//! **A twelfth host callback is an amendment to D-67's table**, not an addition to this
//! struct — the seventh, new mail, was made exactly that way (#53), and the eighth, an
//! account back from a job (#233), after it, the ninth, a write the provider refused (#316),
//! the tenth, L2's body-view teardown (#359), and the eleventh, how far a long gesture has got
//! (#469). D-67 records its own weakness here — eleven entries is enough that one general event
//! channel with an identified payload would be a smaller surface than eleven signatures — and
//! the reason to keep them separate is that a general channel makes the table impossible to
//! enumerate, which is what "closed" was for.
//!
//! # Delivery
//!
//! Under D-48, like everything else: on the shell's own main loop, and **not reentrant**.
//! A shell's rule inside one of these is the same as inside any callback — *receive,
//! record, return; act on the next turn of the loop*.

use crate::entry::{SiftGestureProgress, SiftMessageRow};
use crate::repr::{SiftId, SiftRows, SiftStr};
use core::ffi::c_void;

/// An opaque pointer the shell supplies at registration and receives back with every
/// callback. The layer never dereferences it.
pub type HostContext = *mut c_void;

/// The eleven callbacks the shell registers, once, at initialization.
///
/// Every field is required. There is no "optional callback": a shell that cannot destroy
/// its windows cannot honour L3, and a shell that cannot raise re-authentication has an
/// account that stalls silently — which is the failure FR-2 exists to prevent.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct SiftHostCallbacks {
    /// The shell's context, handed back to every callback below.
    pub context: HostContext,

    /// **Destroy every window** — L3 in memory pressure.
    ///
    /// Destroys every window shell and its view hierarchy, leaving the application shell
    /// that owns the always-on surface. Removing that too would leave the application
    /// unreachable, so L3 is the deepest *in-process* shed and terminates nothing.
    ///
    /// Issued and never awaited: D-93's governor holds no lock a shed target needs and
    /// waits for nothing, because waiting here would mean blocking on a main loop it does
    /// not control — which, against D-48's synchronous cancellation, is a deadlock rather
    /// than a delay.
    pub destroy_every_window: extern "C" fn(HostContext),

    /// **Re-authentication is needed** — FR-2.
    ///
    /// Raised through the always-on surface, because Sift may be resident with nothing on
    /// screen. D-88's classifier is deliberately conservative about reaching here: only a
    /// well-formed provider denial is non-transient, so a captive portal answering with a
    /// login page does not produce this on every account at once.
    pub reauthentication_needed: extern "C" fn(HostContext, account: SiftId),

    /// **The bundle was replaced** — FR-26.
    ///
    /// Sift implements no self-update; the platform channel replaced the bundle underneath
    /// the running process. The shell surfaces a restart prompt rather than continuing
    /// against replaced resources.
    pub bundle_replaced: extern "C" fn(HostContext),

    /// **A notification was activated** — FR-23.
    ///
    /// Opens that message, which under FR-25 may mean opening a window on a process that
    /// has none. The identifiers are the ones [`Self::new_mail`] carried; a shell reads the
    /// row back with `sift_message_row`, because an activation may arrive on a relaunched
    /// process that holds nothing else about it.
    pub notification_activated: extern "C" fn(HostContext, account: SiftId, message: SiftId),

    /// **The account condition changed** — D-49.
    ///
    /// One condition per account, from the enumerated precedence-ordered set. The
    /// discriminant is [`AccountCondition`](sift_foundation::condition::AccountCondition)'s
    /// position in its `ALL`, and under D-66 the shell handles it **exhaustively at build
    /// time** — there is no runtime fallback for an unrecognised value and one must not be
    /// added.
    ///
    /// **Also called, with the condition unchanged, when what a shell draws beside it
    /// changed** — the minute the account last synced, or its *server unreachable* reason
    /// (#250). Both change only at the main-loop hop that ends a sync, so this adds no wakeup;
    /// a shell redraws the account's status from `sift_accounts` either way.
    pub account_condition_changed: extern "C" fn(HostContext, account: SiftId, condition: u32),

    /// **An authorization callback arrived** — D-36.
    ///
    /// Delivered by the platform's own launch machinery through the registered URI scheme.
    /// Not a socket: NFR-24 admits no listening socket for any purpose, and D-36 removes
    /// the loopback redirect rather than excusing it.
    ///
    /// The URL is attacker-reachable — any local application can invoke a registered
    /// scheme — which is why D-88's state parameter is doing real work rather than being
    /// ceremony. A callback whose state matches no flow in progress is **discarded without
    /// comment**.
    pub authorization_callback: extern "C" fn(HostContext, url: SiftStr<'_>),

    /// **New mail arrived** — FR-23.
    ///
    /// One call per account per wheel fire that brought any in — coalesced on the tick the
    /// scheduler was already taking rather than posted per message, so it costs no wakeup of
    /// its own. `delivered` is FR-23's count: delivered by a delta and unread at that moment,
    /// never anything a backfill or a recovery merely discovered.
    ///
    /// `newest` holds the most recently received of them, or no row where it is no longer
    /// visible — put away between the arrival and the announcement — and then there is nothing
    /// for a notification to open. Its strings are borrowed for the call, under D-66's rule.
    ///
    /// Why this is not an observation: FR-23 exists for when there is no window, and an
    /// observation belongs to one. The authorization a platform may require before the first
    /// notification is the shell's to ask for.
    pub new_mail: extern "C" fn(
        HostContext,
        account: SiftId,
        delivered: u32,
        newest: SiftRows<'_, SiftMessageRow<'_>>,
    ),

    /// **An account a call was refused for is back** — D-122.
    ///
    /// A call that needs an account's provider — opening a body, its source, its attachments,
    /// writing one, the runtime panel's flush — is refused with `SiftStatus::Busy` while a job
    /// has that account's adapter out, rather than waiting for the job on the shell's loop.
    /// This says when to ask again: once per account, on the main-loop hop after the job that
    /// had it gives it back, and only where something was refused for it.
    ///
    /// Why this is not an observation: the calls it answers are not observations, and a
    /// standalone reader that was refused has none to be told through.
    pub account_returned: extern "C" fn(HostContext, account: SiftId),

    /// **A write the provider refused** — D-38, the state register's reconciliation notice.
    ///
    /// Sift's own action did not take effect: the provider refused `intent` — its stable
    /// identifier, such as `archive` — on `count` messages of `account`, and settling the
    /// refusal put each row back where the server has it. The shell names what did not take
    /// effect in its own words, without animation, so the notice is the same under reduced
    /// motion. `intent` is borrowed for the call (D-66).
    ///
    /// From any flush — the wheel's, which sends almost every intent with nobody looking, and
    /// the runtime panel's — once per account and intent per main-loop hop, the counts of the
    /// flushes since the last one added. Never where nothing was refused, so it costs nothing at
    /// idle. Why this is not an observation: a refusal is announced whether or not a window is
    /// open to draw it, and it cannot be recomputed once the intent has settled.
    pub reconciliation_notice:
        extern "C" fn(HostContext, account: SiftId, intent: SiftStr<'_>, count: u32),

    /// **Destroy every body view** — L2 in memory pressure (#359).
    ///
    /// Every window stays open; every body view goes, its document closed first and its
    /// engine content process with the last of them — the largest single allocation a window
    /// has, which is what L2 exists to reclaim. A reader that was showing a message keeps its
    /// envelope and says the body was closed to free memory; the next message shown makes a
    /// body view again, as the first one after a window opens does.
    ///
    /// Issued where the governor's own list sheds the body view and keeps the windows — a
    /// climb into L2. A climb into L3 issues [`Self::destroy_every_window`] alone, because the
    /// body views go with their windows. Never awaited, for L3's reason.
    pub destroy_every_body_view: extern "C" fn(HostContext),

    /// **A gesture over a long selection got further, or ended** — D-156 (#469).
    ///
    /// Only for a gesture whose call answered that it is running (`SiftGesture::running`). At most
    /// one report is on its way at a time, and it says how far the gesture had got when the loop
    /// came to it; the end is always reported, and once. Until then every action that changes
    /// mail is unavailable and there is nothing to undo, so a shell asks again for both when it
    /// hears the end.
    ///
    /// Why this is not an observation: every window draws the same progress, and the gesture goes
    /// on when the window it was made in closes. A window opened meanwhile asks
    /// `sift_gesture_progress`.
    pub gesture_progressed: extern "C" fn(HostContext, progress: SiftGestureProgress<'_>),
}

impl core::fmt::Debug for SiftHostCallbacks {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SiftHostCallbacks")
            .field("context", &self.context)
            .finish_non_exhaustive()
    }
}

pub use sift_layer::HOST_CALLBACKS;

#[cfg(test)]
mod tests {
    use super::*;
    use sift_foundation::condition::AccountCondition;

    #[test]
    fn the_table_holds_eleven_entries() {
        // "A twelfth host callback is an amendment to this table." Growing the struct
        // without amending D-67 is the change this notices.
        assert_eq!(HOST_CALLBACKS.len(), 11);
    }

    #[test]
    fn every_callback_names_the_requirement_that_needs_it() {
        // The membership test: an entry that cannot say why it exists is one nobody will
        // know how to remove, and the set stops being closed in practice.
        for (name, why) in HOST_CALLBACKS {
            assert!(!name.is_empty() && !why.is_empty());
        }
    }

    #[test]
    fn the_struct_has_one_field_per_callback_plus_the_context() {
        // Function pointers and the context are all pointer-sized, so the size is a
        // faithful count. A tenth callback changes this and has to change the table too.
        assert_eq!(
            size_of::<SiftHostCallbacks>(),
            size_of::<*const ()>() * (HOST_CALLBACKS.len() + 1)
        );
    }

    #[test]
    fn four_of_them_must_work_with_no_window_open() {
        // The property that makes these host callbacks rather than observations. A
        // window-scoped mechanism could deliver none of the four.
        for name in [
            "reauthentication_needed",
            "bundle_replaced",
            "account_condition_changed",
            "new_mail",
        ] {
            assert!(HOST_CALLBACKS.iter().any(|(n, _)| *n == name));
        }
    }

    #[test]
    fn the_condition_discriminant_covers_every_condition() {
        // The callback carries a u32 index into AccountCondition::ALL. If the set grew past
        // what the shell handles, D-66 requires that be a build failure rather than a
        // runtime case — so the index must at least be able to name every member.
        assert!(u32::try_from(AccountCondition::ALL.len()).is_ok());
        for (i, c) in AccountCondition::ALL.iter().enumerate() {
            let discriminant = u32::try_from(i).expect("fits");
            assert_eq!(
                AccountCondition::ALL[discriminant as usize],
                *c,
                "the discriminant does not round-trip"
            );
        }
    }
}
