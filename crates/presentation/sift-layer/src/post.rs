//! The main-loop hop: the ticket slab, posting, and the coalesced timer.
//!
//! D-48's first rule is that **"every observer callback is delivered on the shell's own main
//! loop. The layer performs the hop; the shell never does."** The reasoning is stated: both
//! toolkits require view mutation on their own loop, and D-19 chose a work-stealing runtime,
//! so a completion lands on an arbitrary worker. If the layer does not hop, both shells grow a
//! hand-rolled marshal and the two will not be the same marshal. A layer cannot hop onto a
//! loop it has no handle to, so the shell supplies one, once: [`Host::schedule`].
//!
//! # Why a ticket rather than a closure
//!
//! A shell that dropped a closure or a context pointer — a window closing between the post and
//! the turn of the loop — would leak what is behind it, and NFR-12 finds that in fourteen
//! days. A ticket is an index into a slab the layer owns, so a shutdown can reclaim every
//! ticket the shell never ran, and a ticket run twice or run after shutdown resolves to
//! nothing.
//!
//! [`Host::schedule`]: crate::Host::schedule

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock, Weak};

use sift_foundation::limits::L31_WHEEL_SLACK;

use crate::accounts::deliver_accounts;
use crate::announce::{announce_returned, deliver};
use crate::bodies::deliver_bodies;
use crate::carrying::deliver_progress;
use crate::flush::deliver_flushes;
use crate::jobs::run_tick;
use crate::layer::Layer;
use crate::reads::{deliver_counts, deliver_windows};
use crate::search::deliver_search;
use crate::searching::deliver_found;
use crate::sign_in::deliver_sign_in;

/// The scheduled work a ticket names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Task {
    /// Say what changed about the accounts, and ask for the lists to be read again.
    Deliver,
    /// A wheel fire came due. Hand its work to the worker, which re-arms when it is done.
    Tick,
    /// A server-half search finished on the worker. Deliver it, if it is still wanted.
    Searched,
    /// A password sign-in's check finished on the worker. Answer it, if it is still wanted.
    SignedIn,
    /// Body requests were answered. Hand each to the reader that asked (#258).
    Answered,
    /// A flush the runtime panel asked for finished on the worker. Answer it (#262).
    Flushed,
    /// Account work a shell asked for finished on the worker. Answer it (#271).
    Accounted,
    /// A list was read. Hand its window to the observation that asked (D-152).
    Listed,
    /// The counts a sidebar draws were read. Answer whoever asked (D-152).
    Counted,
    /// A gesture over a long selection got further, or ended. Tell the shell (D-156).
    Progressed,
    /// A search of what is held was made. Hand it to whoever asked, if it is still wanted (D-158).
    Found,
}

/// One ticket's work, and the layer it is for.
struct Posted {
    layer: Weak<Layer>,
    task: Task,
}

struct Slab {
    tasks: BTreeMap<u64, Posted>,
    next: u64,
}

impl Slab {
    fn insert(&mut self, layer: Weak<Layer>, task: Task) -> u64 {
        let ticket = self.next;
        self.next += 1;
        self.tasks.insert(ticket, Posted { layer, task });
        ticket
    }

    fn abandon(&mut self, layer: &Weak<Layer>) {
        self.tasks
            .retain(|_, posted| !Weak::ptr_eq(&posted.layer, layer));
    }
}

/// The process's, because [`run_scheduled`] is handed a ticket and nothing else.
fn slab() -> &'static Mutex<Slab> {
    static SLAB: OnceLock<Mutex<Slab>> = OnceLock::new();
    SLAB.get_or_init(|| {
        Mutex::new(Slab {
            tasks: BTreeMap::new(),
            next: 1,
        })
    })
}

/// Put a task in the slab and hand the shell its ticket.
pub(crate) fn post(layer: &Layer, task: Task) {
    let ticket = {
        let Ok(mut slab) = slab().lock() else {
            // A poisoned slab means a previous delivery panicked while holding it. Dropping
            // this delivery is the honest consequence, and the observation stays registered so
            // the next signal tries again.
            return;
        };
        slab.insert(layer.me.clone(), task)
    };
    layer.host.schedule(ticket);
}

/// Run a scheduled ticket. **The shell calls this, on its main loop, and nowhere else.**
///
/// The far side of D-48's hop: every answer and every observer callback a shell receives is
/// made from inside this call. A ticket already run, or that belonged to a layer since shut
/// down, resolves to nothing — a window closing between the post and the turn of the loop is
/// ordinary, and the delivery finding nothing to call is what cancellation guarantees.
pub fn run_scheduled(ticket: u64) {
    let Some(posted) = take(ticket) else {
        return;
    };
    let Some(layer) = posted.layer.upgrade() else {
        return;
    };
    let layer = &*layer;
    match posted.task {
        Task::Deliver => deliver(layer),
        Task::Tick => {
            timer_ran(layer, ticket);
            run_tick(layer);
        }
        Task::Searched => {
            // A server search lends adapters too, and this is its hop.
            announce_returned(layer);
            deliver_search(layer);
        }
        Task::Answered => {
            // A body request borrows adapters too, and this is its hop.
            announce_returned(layer);
            deliver_bodies(layer);
        }
        Task::Flushed => {
            // A flush lends its adapter, settles intents and may have been refused: the
            // returned account first, then the answer that reports on it. The list follows
            // once it has been read.
            deliver(layer);
            deliver_flushes(layer);
        }
        Task::SignedIn => {
            // An account added is a condition to announce before the answer that says so.
            deliver(layer);
            deliver_sign_in(layer);
        }
        Task::Accounted => {
            // An account added, removed or opened is a condition to announce before the answer
            // that says so. Its list follows once it has been read.
            deliver(layer);
            deliver_accounts(layer);
        }
        Task::Listed => deliver_windows(layer),
        Task::Counted => deliver_counts(layer),
        Task::Progressed => deliver_progress(layer),
        Task::Found => deliver_found(layer),
    }
}

/// Arm the platform timer for the layer's next wheel fire.
///
/// **Nothing armed means no timer at all.** A resident process with no work outstanding must
/// take no wakeups, so an absent deadline arms nothing rather than arming a poll that would
/// wake the machine to discover there was nothing to do.
pub(crate) fn ensure_timer(layer: &Layer) {
    // **Claimed with a compare-exchange, not a load then a store.** Two entry points can add
    // an account at once — nothing confines callers to one thread, and `Layer` is `Sync` — and
    // a load-then-store lets both observe `false` and both arm. The doubling is permanent,
    // because each fire re-arms its own successor, so a race that happened once spends a wakeup
    // a minute forever against a budget of two.
    if layer
        .timer_pending
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        // One is already outstanding, and the fire it belongs to re-arms from the wheel as it
        // finds it then. Arming a second here would add a wakeup to say nothing new.
        return;
    }
    let next = {
        match layer.locked() {
            Ok(session) => session.app().next_wake(),
            // Release the claim. Holding it would leave the flag true with no timer behind
            // it, and nothing would ever arm one again.
            Err(_) => {
                layer.timer_pending.store(false, Ordering::SeqCst);
                return;
            }
        }
    };
    match next {
        Some(delay) => post_timer(layer, delay),
        // Nothing to schedule. The claim is released so that the next account added can take
        // it — a resident process with no work takes no wakeups, and must still be able to
        // start taking them.
        None => layer.timer_pending.store(false, Ordering::SeqCst),
    }
}

/// Bring the platform timer forward to the wheel's next fire, where that is now earlier than
/// the timer outstanding — #261.
///
/// [`ensure_timer`] arms only where no timer is outstanding, which is right for periodic work:
/// every fire re-arms from the wheel as it finds it. A one-shot armed *between* fires — D-52's
/// read dwell, a couple of seconds out while the next poll is most of a minute away — would
/// otherwise wait for that poll. So the outstanding ticket is withdrawn and one armed for the
/// earlier deadline in its place: still **one** live timer, and the withdrawn one, when the
/// platform fires it, resolves to nothing. A deadline within L-31 of the outstanding timer
/// joins it instead, which is the coalescing the wheel exists for.
pub(crate) fn hasten_timer(layer: &Layer) {
    let Some(next) = layer
        .session
        .lock()
        .ok()
        .and_then(|session| session.app().next_wake())
    else {
        return;
    };
    let due = std::time::Instant::now() + next;
    {
        let Ok(mut posted) = layer.timer_posted.lock() else {
            return;
        };
        match *posted {
            Some((ticket, at)) if due + L31_WHEEL_SLACK < at => {
                // Already taken by the shell's loop: that fire is running, and re-arms from
                // the wheel — which now holds this deadline — when it ends.
                if take(ticket).is_none() {
                    return;
                }
                *posted = None;
            }
            Some(_) => return,
            None => {
                drop(posted);
                // Nothing outstanding arms one; a fire in progress re-arms when it ends.
                ensure_timer(layer);
                return;
            }
        }
    }
    // The claim on `timer_pending` was never let go, so nothing else armed in between.
    debug_assert!(layer.timer_pending.load(Ordering::SeqCst));
    post_timer(layer, next);
}

/// The platform ran `ticket`: it is no longer the outstanding timer.
fn timer_ran(layer: &Layer, ticket: u64) {
    if let Ok(mut posted) = layer.timer_posted.lock()
        && posted.is_some_and(|(outstanding, _)| outstanding == ticket)
    {
        *posted = None;
    }
}

/// Arm the platform timer. The caller has already claimed `timer_pending`.
fn post_timer(layer: &Layer, delay: core::time::Duration) {
    let ticket = {
        let Ok(mut slab) = slab().lock() else {
            // A poisoned slab is the one path that reaches here with nothing armed, and it must
            // not leave the claim standing — see the release in `ensure_timer` for why.
            layer.timer_pending.store(false, Ordering::SeqCst);
            return;
        };
        slab.insert(layer.me.clone(), Task::Tick)
    };
    if let Ok(mut posted) = layer.timer_posted.lock() {
        *posted = Some((ticket, std::time::Instant::now() + delay));
    }
    layer.host.arm_timer(ticket, delay, L31_WHEEL_SLACK);
}

/// Take a task out of the slab. A ticket run twice resolves to nothing the second time.
fn take(ticket: u64) -> Option<Posted> {
    slab().lock().ok()?.tasks.remove(&ticket)
}

/// Whether `ticket` is still waiting to be run.
#[cfg(feature = "test-support")]
pub(crate) fn is_waiting(ticket: u64) -> bool {
    slab()
        .lock()
        .is_ok_and(|slab| slab.tasks.contains_key(&ticket))
}

/// Discard every ticket the shell has not run.
///
/// D-70's teardown is bounded and waits for nothing, so a posted delivery that never came
/// back is reclaimed here rather than waited for. Called after the workers are retired, so
/// neither can post a ticket behind it.
///
/// **Only this layer's.** The slab is the process's, and clearing all of it would drop
/// another layer's pending fire — whose re-arm happens only when that fire runs, so the
/// other layer would never poll again.
pub(crate) fn abandon_all(layer: &Layer) {
    if let Ok(mut slab) = slab().lock() {
        slab.abandon(&layer.me);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::Init;

    /// A shell with no loop: it drops every ticket, as one whose window closed does.
    struct Nobody;

    impl crate::Host for Nobody {
        fn schedule(&self, _: u64) {}
        fn arm_timer(&self, _: u64, _: core::time::Duration, _: core::time::Duration) {}
        fn destroy_every_window(&self) {}
        fn reauthentication_needed(&self, _: crate::model::AccountId) {}
        fn bundle_replaced(&self) {}
        fn notification_activated(&self, _: crate::model::AccountId, _: crate::model::LocalId) {}
        fn account_condition_changed(
            &self,
            _: crate::model::AccountId,
            _: crate::model::AccountCondition,
        ) {
        }
        fn authorization_callback(&self, _: &str) {}
        fn new_mail(
            &self,
            _: crate::model::AccountId,
            _: u32,
            _: Option<&crate::model::MessageRow>,
        ) {
        }
        fn account_returned(&self, _: crate::model::AccountId) {}
        fn reconciliation_notice(&self, _: crate::model::AccountId, _: &str, _: u64) {}
        fn destroy_every_body_view(&self) {}
        fn gesture_progressed(&self, _: &crate::GestureProgress) {}
    }

    fn a_layer() -> Arc<Layer> {
        Layer::start(
            Box::new(Nobody),
            Init {
                container_root: "/nonexistent/sift-layer-ignored-container".to_owned(),
                ephemeral: true,
                ..Init::default()
            },
        )
        .expect("a layer")
    }

    #[test]
    fn a_ticket_resolves_once() {
        // A shell that ran a ticket twice — a double-posted block, a loop that drained
        // itself — must not get the delivery twice.
        let ticket = slab()
            .lock()
            .expect("slab")
            .insert(Weak::new(), Task::Deliver);
        assert!(take(ticket).is_some());
        assert!(
            take(ticket).is_none(),
            "a ticket resolved twice, so a delivery would be handed over twice"
        );
    }

    #[test]
    fn shutting_one_layer_down_leaves_anothers_tickets_alone() {
        let (mine, theirs) = (a_layer(), a_layer());
        let (a, b) = {
            let mut slab = slab().lock().expect("slab");
            (
                slab.insert(mine.me.clone(), Task::Tick),
                slab.insert(theirs.me.clone(), Task::Tick),
            )
        };
        mine.shut_down();
        assert!(take(a).is_none(), "the layer shut down kept its ticket");
        assert!(
            take(b).is_some(),
            "another layer's pending fire was dropped, and its re-arm with it"
        );
        theirs.shut_down();
    }

    #[test]
    fn a_ticket_for_a_layer_that_is_gone_runs_nothing() {
        let layer = a_layer();
        let ticket = slab()
            .lock()
            .expect("slab")
            .insert(layer.me.clone(), Task::Deliver);
        drop(layer);
        run_scheduled(ticket);
        assert!(take(ticket).is_none(), "the ticket was left behind");
    }

    #[test]
    fn a_ticket_that_was_never_issued_resolves_to_nothing() {
        assert!(take(u64::MAX).is_none());
    }
}
