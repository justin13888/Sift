//! What a shell supplies: D-48's hop, D-25's timer, and D-67's eleven callbacks.

use core::time::Duration;

use crate::GestureProgress;

use sift_app::rows::MessageRow;
use sift_foundation::condition::AccountCondition;
use sift_foundation::identity::{AccountId, LocalId};

/// The shell, as the layer calls it.
///
/// **Two kinds of call, on two rules.** [`Host::schedule`] and [`Host::arm_timer`] are called
/// from any thread, and MUST return at once having only arranged for
/// [`run_scheduled`](crate::run_scheduled) to be called with the ticket on the shell's main
/// loop. The rest are D-67's closed table, always made on that loop and never reentrant: a
/// shell receives, records and returns, and acts on the next turn of the loop.
///
/// **Every method is required.** There is no optional callback: a shell that cannot destroy
/// its windows cannot honour L3, and one that cannot raise re-authentication has an account
/// that stalls silently — which is the failure FR-2 exists to prevent. A twelfth callback is
/// an amendment to D-67's table first.
pub trait Host: Send + Sync {
    /// D-48's hop: arrange for `run_scheduled(ticket)` on the main loop, and return.
    ///
    /// **It must not run it inline.** That would deliver a callback from inside the call that
    /// produced it, which is the reentrancy D-48 forbids outright.
    fn schedule(&self, ticket: u64);

    /// D-25's coalescing platform timer: `run_scheduled(ticket)` on the main loop once `delay`
    /// has passed, up to `leeway` late.
    ///
    /// **The leeway is the whole point.** It is how the kernel is told that this may fire late
    /// and be batched with something else; an exact timer satisfies this signature and fails
    /// NFR-11.
    fn arm_timer(&self, ticket: u64, delay: Duration, leeway: Duration);

    /// Destroy every window — L3. Issued and never awaited.
    fn destroy_every_window(&self);

    /// Re-authentication is needed — FR-2. The one condition that must reach the user with no
    /// window open.
    fn reauthentication_needed(&self, account: AccountId);

    /// The bundle was replaced underneath the running process — FR-26.
    fn bundle_replaced(&self);

    /// A notification was activated — FR-23. The identifiers are the ones [`Host::new_mail`]
    /// carried.
    fn notification_activated(&self, account: AccountId, message: LocalId);

    /// The account's condition changed — D-49 — or what a shell draws beside it did.
    fn account_condition_changed(&self, account: AccountId, condition: AccountCondition);

    /// An authorization callback arrived through the registered scheme — D-36.
    fn authorization_callback(&self, url: &str);

    /// New mail arrived — FR-23. `delivered` is the count; `newest` the most recent of them, or
    /// nothing where it is no longer visible.
    fn new_mail(&self, account: AccountId, delivered: u32, newest: Option<&MessageRow>);

    /// An account a call was refused for is back — D-122.
    fn account_returned(&self, account: AccountId);

    /// The provider refused `intent` on `count` messages — D-38.
    fn reconciliation_notice(&self, account: AccountId, intent: &str, count: u64);

    /// Destroy every body view and keep the windows — L2 (#359). Issued and never awaited.
    fn destroy_every_body_view(&self);

    /// A gesture over a long selection got further, or ended — D-156 (#469). At most one report
    /// is on its way at a time, and its end is always one.
    fn gesture_progressed(&self, progress: &GestureProgress);
}

/// The entries in D-67's closed table, with the requirement each exists for.
pub const HOST_CALLBACKS: &[(&str, &str)] = &[
    ("destroy_every_window", "L3 in memory pressure"),
    ("reauthentication_needed", "FR-2"),
    ("bundle_replaced", "FR-26"),
    ("notification_activated", "FR-23"),
    ("account_condition_changed", "D-49"),
    ("authorization_callback", "D-36"),
    ("new_mail", "FR-23"),
    ("account_returned", "D-122"),
    ("reconciliation_notice", "D-38"),
    ("destroy_every_body_view", "L2 in memory pressure"),
    ("gesture_progressed", "D-156"),
];
