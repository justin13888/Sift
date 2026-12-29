//! The C shell, as the layer calls it: D-67's callbacks, D-48's hop and D-25's timer.

use core::ffi::c_void;
use core::time::Duration;

use sift_layer::model::{AccountCondition, AccountId, LocalId, MessageRow};

use super::{SiftArmTimer, SiftInit, SiftSchedule};
use crate::entry::{SiftCondition, SiftGestureProgress, row_of, sift_run_scheduled};
use crate::host::SiftHostCallbacks;
use crate::repr::{SiftId, SiftRows, SiftStr};

/// The function pointers a shell registered, and the contexts they are called with.
#[derive(Debug)]
pub(crate) struct CHost {
    callbacks: SiftHostCallbacks,
    schedule: SiftSchedule,
    /// Shared by the two that post.
    context: *mut c_void,
    arm_timer: SiftArmTimer,
}

// SAFETY: the contexts are opaque: the layer never dereferences one, and only hands each back
// to the function registered beside it. Which thread each function is called on is the contract
// `sift_initialize` states — the two that post from any, the rest from the shell's loop.
unsafe impl Send for CHost {}
// SAFETY: as above. Nothing here is mutated after it is made.
unsafe impl Sync for CHost {}

impl CHost {
    pub(crate) const fn new(callbacks: SiftHostCallbacks, init: &SiftInit) -> Self {
        Self {
            callbacks,
            schedule: init.schedule,
            context: init.schedule_context,
            arm_timer: init.arm_timer,
        }
    }
}

const fn id(account: AccountId) -> SiftId {
    SiftId::from_u128(account.as_u128())
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl sift_layer::Host for CHost {
    fn schedule(&self, ticket: u64) {
        (self.schedule)(self.context, sift_run_scheduled, ticket);
    }

    fn arm_timer(&self, ticket: u64, delay: Duration, leeway: Duration) {
        (self.arm_timer)(
            self.context,
            sift_run_scheduled,
            ticket,
            millis(delay),
            millis(leeway),
        );
    }

    fn destroy_every_window(&self) {
        (self.callbacks.destroy_every_window)(self.callbacks.context);
    }

    fn reauthentication_needed(&self, account: AccountId) {
        (self.callbacks.reauthentication_needed)(self.callbacks.context, id(account));
    }

    fn bundle_replaced(&self) {
        (self.callbacks.bundle_replaced)(self.callbacks.context);
    }

    fn notification_activated(&self, account: AccountId, message: LocalId) {
        (self.callbacks.notification_activated)(
            self.callbacks.context,
            id(account),
            SiftId::from_u128(message.as_u128()),
        );
    }

    fn account_condition_changed(&self, account: AccountId, condition: AccountCondition) {
        (self.callbacks.account_condition_changed)(
            self.callbacks.context,
            id(account),
            SiftCondition::of(condition).0,
        );
    }

    fn authorization_callback(&self, url: &str) {
        (self.callbacks.authorization_callback)(self.callbacks.context, SiftStr::new(url));
    }

    fn new_mail(&self, account: AccountId, delivered: u32, newest: Option<&MessageRow>) {
        let row = newest.map(row_of);
        (self.callbacks.new_mail)(
            self.callbacks.context,
            id(account),
            delivered,
            SiftRows::new(row.as_slice()),
        );
    }

    fn account_returned(&self, account: AccountId) {
        (self.callbacks.account_returned)(self.callbacks.context, id(account));
    }

    fn reconciliation_notice(&self, account: AccountId, intent: &str, count: u64) {
        (self.callbacks.reconciliation_notice)(
            self.callbacks.context,
            id(account),
            SiftStr::new(intent),
            u32::try_from(count).unwrap_or(u32::MAX),
        );
    }

    fn destroy_every_body_view(&self) {
        (self.callbacks.destroy_every_body_view)(self.callbacks.context);
    }

    fn gesture_progressed(&self, progress: &sift_layer::GestureProgress) {
        (self.callbacks.gesture_progressed)(
            self.callbacks.context,
            SiftGestureProgress::of(progress),
        );
    }
}
