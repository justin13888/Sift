//! The main-loop hop: the ticket slab, posting, and the coalesced timer.

use super::*;

/// The scheduled work a ticket names.
///
/// It is an enum rather than a boxed closure because a closure would put
/// the shell's callback pointers behind a trait object whose lifetime is harder to reason
/// about than the thing it saves.
pub(crate) enum Task {
    /// Deliver whatever the session has to say.
    Deliver { layer: usize },
    /// A wheel fire came due. Hand its work to the worker, which re-arms when it is done.
    Tick { layer: usize },
    /// A server-half search finished on the worker. Deliver it, if it is still wanted.
    Searched { layer: usize },
    /// A password sign-in's check finished on the worker. Answer it, if it is still wanted.
    SignedIn { layer: usize },
    /// Body requests were answered. Hand each to the reader that asked (#258).
    Answered { layer: usize },
    /// A flush the runtime panel asked for finished on the worker. Answer it (#262).
    Flushed { layer: usize },
    /// Account work a shell asked for finished on the worker. Answer it (#271).
    Accounted { layer: usize },
}

struct Slab {
    tasks: BTreeMap<u64, Task>,
    next: u64,
}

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
            // A poisoned slab means a previous delivery panicked while holding it. The
            // barrier turned that into a status rather than an unwind; dropping this
            // delivery is the honest consequence, and the observation stays registered so
            // the next signal tries again.
            return;
        };
        let ticket = slab.next;
        slab.next += 1;
        slab.tasks.insert(ticket, task);
        ticket
    };
    (layer.schedule)(
        layer.schedule_context as *mut core::ffi::c_void,
        crate::entry::sift_run_scheduled,
        ticket,
    );
}

/// Arm the platform timer for the layer's next wheel fire.
///
/// **Nothing armed means no timer at all.** A resident process with no work outstanding must
/// take no wakeups, so an absent deadline arms nothing rather than arming a poll that would
/// wake the machine to discover there was nothing to do.
pub(crate) fn ensure_timer(layer: &Layer) {
    use std::sync::atomic::Ordering;
    // **Claimed with a compare-exchange, not a load then a store.** Two entry points can add
    // an account at once — nothing in this ABI confines callers to one thread, and `Layer` is
    // `Sync` — and a load-then-store lets both observe `false` and both arm. The doubling is
    // permanent, because each fire re-arms its own successor, so a race that happened once
    // spends a wakeup a minute forever against a budget of two.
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
        match layer.session.lock() {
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
    use std::sync::atomic::Ordering;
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
            Some((ticket, at)) if due + sift_foundation::limits::L31_WHEEL_SLACK < at => {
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
pub(crate) fn timer_ran(layer: &Layer, ticket: u64) {
    if let Ok(mut posted) = layer.timer_posted.lock()
        && posted.is_some_and(|(outstanding, _)| outstanding == ticket)
    {
        *posted = None;
    }
}

/// Arm the platform timer. The caller has already claimed `timer_pending`.
pub(crate) fn post_timer(layer: &Layer, delay: core::time::Duration) {
    let ticket = {
        let Ok(mut slab) = slab().lock() else {
            layer
                .timer_pending
                .store(false, std::sync::atomic::Ordering::SeqCst);
            return;
        };
        let ticket = slab.next;
        slab.next += 1;
        slab.tasks.insert(
            ticket,
            Task::Tick {
                layer: core::ptr::from_ref(layer) as usize,
            },
        );
        ticket
    };
    if let Ok(mut posted) = layer.timer_posted.lock() {
        *posted = Some((ticket, std::time::Instant::now() + delay));
    }
    // A poisoned slab is the one path that reaches here with nothing armed, and it must not
    // leave the claim standing — see the release in `ensure_timer` for why.
    (layer.arm_timer)(
        layer.schedule_context as *mut core::ffi::c_void,
        crate::entry::sift_run_scheduled,
        ticket,
        u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
        u64::try_from(sift_foundation::limits::L31_WHEEL_SLACK.as_millis()).unwrap_or(u64::MAX),
    );
}

/// Take a task out of the slab. A ticket run twice resolves to nothing the second time.
pub(crate) fn take(ticket: u64) -> Option<Task> {
    slab().lock().ok()?.tasks.remove(&ticket)
}

/// Discard every ticket the shell has not run.
///
/// D-70's teardown is bounded and waits for nothing, so a posted delivery that never came
/// back is reclaimed here rather than waited for. Called after [`Layer::retire`], so the
/// worker cannot post a ticket behind it.
///
/// **Only this layer's.** The slab is the process's, and clearing all of it would drop
/// another layer's pending fire — whose re-arm happens only when that fire runs, so the
/// other layer would never poll again.
pub(crate) fn abandon_all(layer: &Layer) {
    abandon_for(core::ptr::from_ref(layer) as usize);
}

fn abandon_for(this: usize) {
    if let Ok(mut slab) = slab().lock() {
        slab.tasks.retain(|_, task| match task {
            Task::Deliver { layer }
            | Task::Tick { layer }
            | Task::Searched { layer }
            | Task::SignedIn { layer }
            | Task::Answered { layer }
            | Task::Flushed { layer }
            | Task::Accounted { layer } => *layer != this,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ticket_resolves_once() {
        // A shell that ran a ticket twice — a double-posted block, a loop that drained
        // itself — must not get the delivery twice, and must not reach freed memory.
        let mut slab = slab().lock().expect("slab");
        let ticket = slab.next;
        slab.next += 1;
        slab.tasks.insert(ticket, Task::Deliver { layer: 0 });
        drop(slab);

        assert!(take(ticket).is_some());
        assert!(
            take(ticket).is_none(),
            "a ticket resolved twice, so a delivery would be handed over twice"
        );
    }

    #[test]
    fn shutting_one_layer_down_leaves_anothers_tickets_alone() {
        // Two addresses no real layer has, so a test running beside this one cannot own them.
        let (mine, theirs) = (usize::MAX - 16, usize::MAX - 32);
        let mut slab = slab().lock().expect("slab");
        let (a, b) = (slab.next, slab.next + 1);
        slab.next += 2;
        slab.tasks.insert(a, Task::Tick { layer: mine });
        slab.tasks.insert(b, Task::Tick { layer: theirs });
        drop(slab);

        abandon_for(mine);
        assert!(take(a).is_none(), "the layer shut down kept its ticket");
        assert!(
            take(b).is_some(),
            "another layer's pending fire was dropped, and its re-arm with it"
        );
    }

    #[test]
    fn a_ticket_that_was_never_issued_resolves_to_nothing() {
        assert!(take(u64::MAX).is_none());
    }
}
