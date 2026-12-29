//! The work the worker is handed: the wheel's fire, a change stream's hold, one account's
//! sync, and the filter engine's build.

use crate::accounts::accounts_now;
use crate::announce::{hold_new_mail, hold_notices};
use crate::bodies::{fetch_ahead_now, render_bodies, serve_bodies, serve_waiting};
use crate::flush::flush_now;
use crate::layer::{Held, Layer};
use crate::post::{Task, ensure_timer, hasten_timer, post};
use crate::reads::read_now;
use crate::search::search_now;
use crate::sign_in::sign_in_now;
use crate::work::Job;

/// Re-arm the wheel after the set of accounts changed, and make sure a timer exists.
///
/// **Every path that adds or removes an account calls this.** The wheel arms one deadline per
/// account, so a set that changed without re-arming leaves an account nothing polls — which
/// is invisible, because the other accounts keep firing and the wheel looks alive.
pub(crate) fn rearm_accounts(layer: &Layer) {
    if let Ok(mut session) = layer.locked() {
        session.app_mut().arm_periodic();
    }
    ensure_timer(layer);
}

/// A wheel fire, on the shell's loop: hand the work to the worker and return — #49.
///
/// **The fire does no work here.** Every sync and flush reaches a provider, and this runs on
/// the main loop by D-48's contract; doing the work inside it was a network round trip that
/// happened on its own, once a minute, on the thread that draws — so a slow or unreachable
/// provider froze the UI at a moment nobody touched anything. It does not even take the
/// session lock, because the worker may be holding it for a store step of work a person
/// started.
///
/// The timer stays claimed until the worker re-arms it, so nothing else arms a second one in
/// between — see [`fire`].
pub(crate) fn run_tick(layer: &Layer) {
    if !layer.dispatch(Job::Fire) {
        // Nothing will run it, which happens only once the layer is shutting down. Released
        // so that the claim is not left standing with no timer behind it.
        layer
            .timer_pending
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Work the worker was handed.
pub(crate) fn run_job(layer: &Layer, job: Job) {
    use sift_subsystem::Subsystem;
    match job {
        // D-24: a job's allocations are the subsystem's that owns the work, the same tags the
        // soak harness gives a fire and a sync.
        Job::Fire => sift_alloc::tagged(Subsystem::Scheduler, || fire(layer)),
        Job::Sync(name) => {
            sift_alloc::tagged(Subsystem::Sync, || sync_now(layer, &name));
        }
        // D-24 names the full-text index *and its query machinery* as one subsystem, and the
        // server half is that machinery reaching further.
        Job::Search => {
            sift_alloc::tagged(Subsystem::Index, || search_now(layer));
        }
        // A sign-in is an adapter's conversation, as a revocation is.
        Job::SignIn => {
            sift_alloc::tagged(Subsystem::Adapters, || sign_in_now(layer));
        }
        // A body is the pipeline's work once it is here, and the adapter's until then; the
        // adapter's conversation is what this job exists for.
        Job::Bodies => {
            sift_alloc::tagged(Subsystem::Adapters, || serve_bodies(layer));
        }
        // Turning a body into a document is the sanitizer's work before anything else's.
        Job::Render => {
            sift_alloc::tagged(Subsystem::Sanitize, || render_bodies(layer));
        }
        // A body nobody has opened is the adapter's conversation, and no more than that.
        Job::Ahead => {
            sift_alloc::tagged(Subsystem::Adapters, || fetch_ahead_now(layer));
        }
        // The queue flush the panel asked for is the wheel's flush, asked for now.
        Job::Flush(name) => {
            sift_alloc::tagged(Subsystem::Mutations, || flush_now(layer, &name));
        }
        // Opening the container, completing a sign-in, a removal and a new password are the
        // credential store's and the store's work, and a sign-in's adapter's conversation.
        Job::Accounts => {
            sift_alloc::tagged(Subsystem::Adapters, || accounts_now(layer));
        }
        // D-10's engine is the broker's authority, and the bytes it keeps are the broker's.
        Job::Filter => {
            sift_alloc::tagged(Subsystem::Broker, || build_filter_now(layer));
        }
        // The lists and the counts are the store's to read, whatever draws them.
        Job::Reads => {
            sift_alloc::tagged(Subsystem::Presentation, || read_now(layer));
        }
        // **Not under the session, and not reported.** It touches nothing the session holds —
        // the account is already gone — so taking the lock would only make a gesture wait on
        // a provider for no reason. The outcome has nowhere to go: the call that asked
        // returned long ago, and there is no account left to put a condition on. A refusal
        // leaves a grant the person can revoke from the provider's own console; retrying it
        // would be a network habit on behalf of something that no longer exists.
        Job::Revoke(revocation) => {
            sift_alloc::tagged(Subsystem::Adapters, || {
                let _ = revocation.send();
            });
        }
    }
}

/// One wheel fire, on the worker: do the work that came due, hop the completion to the
/// shell's loop, and arm the next timer.
///
/// **The session lock is never held across a provider round trip** — D-122. The cheap half —
/// what is due, the governor, the re-arm — runs under one hold; each account's work takes the
/// lock for each of its store steps and lets go of it for every round trip between them. A
/// gesture on the main loop then waits for a store write, not for a provider.
///
/// **The re-arm is unconditional and last.** A fire that did its work and did not re-arm is a
/// process that syncs once and then never again — and because nothing else arms the timer,
/// there would be no second signal to recover from. It re-arms even where the work failed,
/// for the same reason: an account that could not be reached this minute is exactly the one
/// that must be tried next minute.
fn fire(layer: &Layer) {
    // **Re-armed on every exit, including the ones that did no work.** Nothing else arms the
    // timer once the process is running, so an early return that skipped the re-arm would end
    // periodic work for the life of the layer.
    //
    // Be precise about which exits that covers, because the obvious one is not the interesting
    // one. A poisoned session lock is *not* recoverable here — `ensure_timer` reads the same
    // lock and bails on the same condition — and it is not a case worth special-handling
    // either: every other entry point already fails on a poisoned session, so that layer is
    // dead rather than quietly un-scheduled. What this guard genuinely covers is a panic in
    // one account's work, which the worker catches: the layer is healthy afterwards, and a
    // plain early return would have left it healthy and never scheduled again.
    struct Rearm<'a>(&'a Layer);
    impl Drop for Rearm<'_> {
        fn drop(&mut self) {
            // Cleared only now: the claim was held through the work so that nothing else
            // armed a second timer while this fire was still running, and the fire this
            // belongs to is over.
            self.0
                .timer_pending
                .store(false, std::sync::atomic::Ordering::SeqCst);
            // The shell is called from here, so only while it is still there to call.
            self.0.while_live(|| ensure_timer(self.0));
        }
    }
    let _rearm = Rearm(layer);

    let (due, engine) = {
        let Ok(mut session) = layer.locked() else {
            return;
        };
        // The fire may have walked the governor back to L0, which is when the filter engine
        // returns to a window that stayed open.
        let app = session.app_mut();
        (app.begin_fire(), app.start_filter_build())
    };
    if engine {
        ask_filter_build(layer);
    }
    // The rest of the report is dropped: FR-34's panel reads the queue and the conditions
    // directly, and a fire that reported into nothing would be a second source of truth. A
    // wheel fire cannot deepen a tier — it re-ticks the governor against the last level the
    // platform reported, and the tier already satisfies that — so there is no L3 to issue from
    // here either.
    let mut report = sift_app::TickReport::default();
    for item in &due {
        sift_app::App::perform_held(&mut Held::new(layer), item, &mut report);
    }
    // **FR-23's new mail is the one part that is kept**, because it is the one part nothing
    // can recompute: "delivered and unread at that moment" is a fact about this fire. Held for
    // the hop below, which is where D-48 lets a host callback be called.
    hold_new_mail(layer, report.new_mail);
    // D-38's notices are kept for the same reason: a refusal has settled, and nothing
    // afterwards says it happened.
    hold_notices(layer, report.notices);
    // #176: the change streams this fire may hold, after its work — so an account's first
    // stream follows its first sync, and a stream that rang is held again only from a fire.
    open_streams(layer);
    // **Only the completion hops.** The delivery is computed and handed over on the shell's
    // loop, which is where D-48 requires every callback to arrive — never from here.
    complete(layer);
}

/// Hold each change stream the application says to open, each on a thread of its own — #176.
///
/// **A thread per held stream, and why that is not a sleep loop.** The hold is one blocking
/// read that the server answers when something changes, up to L-40: the thread takes no
/// wakeups while it waits, and it does one hold and ends. What happens next is the wheel's — a
/// ring arms the account's sync there, and only a later fire opens the stream again. The
/// application bounds how many are out at once (L-23) and how often each is opened (L-30).
///
/// The thread holds the layer **weakly**, as the worker does: a stream held for half an hour
/// must not keep a layer the shell has shut down alive, and its outcome then has nowhere to go.
/// A thread that cannot be started is handed back as a hold that did not happen, so the
/// account is not left marked as holding one.
fn open_streams(layer: &Layer) {
    let openings = match layer.locked() {
        Ok(mut session) => session.app_mut().streams_to_open(),
        Err(_) => return,
    };
    for opening in openings {
        let account = opening.account();
        let spawned = hold_on_thread(
            layer.me.clone(),
            account,
            move || opening.hold(),
            stream_ended,
        );
        if spawned.is_err() {
            stream_ended(layer, sift_app::Rang::not_held(account));
        }
    }
}

/// Run one `hold` on a thread of its own, and hand what it came to to `ended` — if `target`
/// is still alive by then.
///
/// **A hold that panics is handed back as one that did not happen.** The thread is not the
/// worker, whose jobs are caught; an unwind that ended it here would skip `ended`, and the
/// account would stay marked as holding a stream for the rest of the run — never holding one
/// again, and keeping one of L-23's places.
fn hold_on_thread<T: Send + Sync + 'static>(
    target: std::sync::Weak<T>,
    account: sift_foundation::identity::AccountId,
    hold: impl FnOnce() -> sift_app::Rang + Send + 'static,
    ended: fn(&T, sift_app::Rang),
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("sift-stream".to_owned())
        .spawn(move || {
            use sift_subsystem::Subsystem;
            let rang = sift_alloc::tagged(Subsystem::Adapters, || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(hold))
                    .unwrap_or_else(|_| sift_app::Rang::not_held(account))
            });
            if let Some(target) = target.upgrade() {
                ended(&target, rang);
            }
        })
}

/// A stream's hold came back: record it, and where it rang, bring the platform timer forward
/// to the sync it armed — as a read dwell does (#261).
fn stream_ended(layer: &Layer, rang: sift_app::Rang) {
    let armed = match layer.locked() {
        Ok(mut session) => session.app_mut().stream_ended(rang),
        Err(_) => return,
    };
    if armed {
        layer.while_live(|| hasten_timer(layer));
    }
}

/// One account's sync, on the worker, then the completion hopped to the shell's loop.
fn sync_now(layer: &Layer, name: &str) {
    // A failure is not reported from here, because there is no call left to report it to: the
    // shell returned long ago. What it changed about the account reaches the shell as a D-49
    // condition on the delivery that follows, as a wheel fire's does. The session is taken per
    // store step and released for every round trip — D-122.
    let _ = sift_app::App::sync_held(&mut Held::new(layer), name, 20);
    complete(layer);
}

/// Hand the filter engine's build, which the application has claimed, to the worker (#120).
///
/// Called with the session let go of. Where nothing will run it — the layer is shutting down —
/// the claim is given back.
pub(crate) fn ask_filter_build(layer: &Layer) {
    if !layer.dispatch(Job::Filter)
        && let Ok(mut session) = layer.locked()
    {
        let _ = session.app_mut().finish_filter_build(None);
    }
}

/// Build the filter engine with nothing held, then install it — or discard it, where the last
/// window closed or pressure shed it meanwhile — and hop the answers it settled.
///
/// A build that panics is handed back as one that failed: the claim would otherwise stand, and
/// the engine would never be asked for again.
fn build_filter_now(layer: &Layer) {
    let built = std::panic::catch_unwind(sift_block::engine::Blocker::bundled)
        .ok()
        .map(Box::new);
    let (discarded, answered) = {
        let Ok(mut session) = layer.locked() else {
            return;
        };
        let app = session.app_mut();
        (app.finish_filter_build(built), app.bodies_answered())
    };
    // Tens of megabytes to give back, and nobody should wait for it.
    drop(discarded);
    if answered {
        layer.while_live(|| {
            post(layer, Task::Answered);
        });
    }
}

/// Post a delivery from the worker, if the shell is still there to receive it.
fn complete(layer: &Layer) {
    // A body request whose account this job had out, and did not serve, is served next.
    serve_waiting(layer);
    layer.while_live(|| {
        post(layer, Task::Deliver);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_foundation::identity::AccountId;

    /// Where a test's holds are handed back to: what the layer is to a real one.
    type Heard = std::sync::Mutex<std::sync::mpsc::Sender<sift_app::Rang>>;

    fn heard(target: &Heard, rang: sift_app::Rang) {
        let _ = target.lock().expect("heard").send(rang);
    }

    #[test]
    fn a_hold_that_panics_is_handed_back_as_one_that_did_not_happen() {
        // Review D1: an unwind that skipped the hand-back left the account marked as holding a
        // stream for the rest of the run, and one of L-23's places spent.
        let (send, receive) = std::sync::mpsc::channel();
        let target = std::sync::Arc::new(Heard::new(send));
        let account = AccountId::from_u128(0x176);
        let thread = hold_on_thread(
            std::sync::Arc::downgrade(&target),
            account,
            || panic!("a hold that panicked"),
            heard,
        )
        .expect("started");
        thread
            .join()
            .expect("the panic was caught on the stream's thread");
        assert_eq!(
            receive.try_recv(),
            Ok(sift_app::Rang::not_held(account)),
            "the account was never handed back"
        );
    }

    #[test]
    fn a_holds_outcome_reaches_its_target_as_it_came() {
        let (send, receive) = std::sync::mpsc::channel();
        let target = std::sync::Arc::new(Heard::new(send));
        // Any outcome stands for the hold's own: this one names another account, so it is told
        // apart from the fallback.
        let came = sift_app::Rang::not_held(AccountId::from_u128(2));
        let outcome = came.clone();
        let thread = hold_on_thread(
            std::sync::Arc::downgrade(&target),
            AccountId::from_u128(1),
            move || outcome,
            heard,
        )
        .expect("started");
        thread.join().expect("joined");
        assert_eq!(receive.try_recv(), Ok(came));
    }

    #[test]
    fn a_hold_that_outlives_its_target_hands_nothing_back() {
        // A stream held for half an hour must not keep a layer the shell shut down alive: the
        // thread holds it weakly, and once it is gone the outcome has nowhere to go.
        let (send, receive) = std::sync::mpsc::channel();
        let target = std::sync::Arc::new(Heard::new(send));
        let (release, released) = std::sync::mpsc::channel::<()>();
        let account = AccountId::from_u128(3);
        let thread = hold_on_thread(
            std::sync::Arc::downgrade(&target),
            account,
            move || {
                let _ = released.recv();
                sift_app::Rang::not_held(account)
            },
            heard,
        )
        .expect("started");
        drop(target);
        release.send(()).expect("the hold is waiting");
        thread.join().expect("joined");
        assert_eq!(
            receive.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected),
            "the hold kept its target alive, or reached it after it was gone"
        );
    }
}
