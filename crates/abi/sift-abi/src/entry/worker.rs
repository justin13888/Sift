use super::*;

/// Re-arm the wheel after the set of accounts changed, and make sure a timer exists.
///
/// **Every path that adds or removes an account calls this.** The wheel arms one deadline per
/// account, so a set that changed without re-arming leaves an account nothing polls — which
/// is invisible, because the other accounts keep firing and the wheel looks alive.
pub(super) fn rearm_accounts(layer: &Layer) {
    if let Ok(mut session) = layer.session.lock() {
        session.app_mut().arm_periodic();
    }
    crate::layer::ensure_timer(layer);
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
pub(super) fn run_tick(layer: &Layer) {
    if !layer.dispatch(crate::layer::Job::Fire) {
        // Nothing will run it, which happens only once the layer is shutting down. Released
        // so that the claim is not left standing with no timer behind it.
        layer
            .timer_pending
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Work the worker was handed.
///
/// The layer is the shared handle, so a wheel fire can hand a change stream's thread a weak one
/// of its own (#176).
pub(super) fn run_job(layer: &std::sync::Arc<Layer>, job: crate::layer::Job) {
    use sift_subsystem::Subsystem;
    match job {
        // D-24: a job's allocations are the subsystem's that owns the work, the same tags the
        // soak harness gives a fire and a sync.
        crate::layer::Job::Fire => sift_alloc::tagged(Subsystem::Scheduler, || fire(layer)),
        crate::layer::Job::Sync(name) => {
            sift_alloc::tagged(Subsystem::Sync, || sync_now(layer, &name));
        }
        // D-24 names the full-text index *and its query machinery* as one subsystem, and the
        // server half is that machinery reaching further.
        crate::layer::Job::Search => {
            sift_alloc::tagged(Subsystem::Index, || search_now(layer));
        }
        // A sign-in is an adapter's conversation, as a revocation is.
        crate::layer::Job::SignIn => {
            sift_alloc::tagged(Subsystem::Adapters, || sign_in_now(layer));
        }
        // A body is the pipeline's work once it is here, and the adapter's until then; the
        // adapter's conversation is what this job exists for.
        crate::layer::Job::Bodies => {
            sift_alloc::tagged(Subsystem::Adapters, || serve_bodies(layer));
        }
        // The queue flush the panel asked for is the wheel's flush, asked for now.
        crate::layer::Job::Flush(name) => {
            sift_alloc::tagged(Subsystem::Mutations, || flush_now(layer, &name));
        }
        // Opening the container, completing a sign-in, a removal and a new password are the
        // credential store's and the store's work, and a sign-in's adapter's conversation.
        crate::layer::Job::Accounts => {
            sift_alloc::tagged(Subsystem::Adapters, || accounts_now(layer));
        }
        // D-10's engine is the broker's authority, and the bytes it keeps are the broker's.
        crate::layer::Job::Filter => {
            sift_alloc::tagged(Subsystem::Broker, || build_filter_now(layer));
        }
        // **Not under the session, and not reported.** It touches nothing the session holds —
        // the account is already gone — so taking the lock would only make a gesture wait on
        // a provider for no reason. The outcome has nowhere to go: the call that asked
        // returned long ago, and there is no account left to put a condition on. A refusal
        // leaves a grant the person can revoke from the provider's own console; retrying it
        // would be a network habit on behalf of something that no longer exists.
        crate::layer::Job::Revoke(revocation) => {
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
fn fire(layer: &std::sync::Arc<Layer>) {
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
            self.0.while_live(|| crate::layer::ensure_timer(self.0));
        }
    }
    let _rearm = Rearm(layer);

    let (due, engine) = {
        let Ok(mut session) = layer.session.lock() else {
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
        sift_app::App::perform_held(&mut crate::layer::Held::new(layer), item, &mut report);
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
fn open_streams(layer: &std::sync::Arc<Layer>) {
    let openings = match layer.session.lock() {
        Ok(mut session) => session.app_mut().streams_to_open(),
        Err(_) => return,
    };
    for opening in openings {
        let account = opening.account();
        let spawned = hold_on_thread(
            std::sync::Arc::downgrade(layer),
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
pub(super) fn hold_on_thread<T: Send + Sync + 'static>(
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
    let armed = match layer.session.lock() {
        Ok(mut session) => session.app_mut().stream_ended(rang),
        Err(_) => return,
    };
    if armed {
        layer.while_live(|| crate::layer::hasten_timer(layer));
    }
}

/// One account's sync, on the worker, then the completion hopped to the shell's loop.
fn sync_now(layer: &Layer, name: &str) {
    // A failure is not reported from here, because there is no call left to report it to: the
    // shell returned long ago. What it changed about the account reaches the shell as a D-49
    // condition on the delivery that follows, as a wheel fire's does. The session is taken per
    // store step and released for every round trip — D-122.
    let _ = sift_app::App::sync_held(&mut crate::layer::Held::new(layer), name, 20);
    complete(layer);
}

/// Hand the filter engine's build, which the application has claimed, to the worker (#120).
///
/// Called with the session let go of. Where nothing will run it — the layer is shutting down —
/// the claim is given back.
pub(super) fn ask_filter_build(layer: &Layer) {
    if !layer.dispatch(crate::layer::Job::Filter)
        && let Ok(mut session) = layer.session.lock()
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
        let Ok(mut session) = layer.session.lock() else {
            return;
        };
        let app = session.app_mut();
        (app.finish_filter_build(built), app.bodies_answered())
    };
    // Tens of megabytes to give back, and nobody should wait for it.
    drop(discarded);
    if answered {
        layer.while_live(|| {
            crate::layer::post(
                layer,
                Task::Answered {
                    layer: core::ptr::from_ref(layer) as usize,
                },
            );
        });
    }
}

/// Post a delivery from the worker, if the shell is still there to receive it.
fn complete(layer: &Layer) {
    // A body request whose account this job had out, and did not serve, is served next.
    serve_waiting(layer);
    layer.while_live(|| {
        crate::layer::post(
            layer,
            Task::Deliver {
                layer: core::ptr::from_ref(layer) as usize,
            },
        );
    });
}

/// Tell the shell about a condition that has changed since it was last told.
///
/// **D-67's callbacks, finally invoked.** The set was registered at initialization and stored
/// whole, and nothing on this side ever called one — so FR-2's requirement that
/// re-authentication reach the user *with no window open* could not be met by any shell,
/// because the only thing that could have woken one never fired.
///
/// Called from the main-loop hop, which is where D-48 requires every callback to arrive. The
/// session lock is released before any of them, because a shell is permitted to call back into
/// the layer on the next turn of its loop and holding it here would make that a deadlock
/// waiting for a schedule.
pub(super) fn announce_conditions(layer: &Layer) {
    let Ok(mut session) = layer.session.lock() else {
        return;
    };
    let names: Vec<String> = session
        .app()
        .accounts()
        .map(|(name, _)| name.clone())
        .collect();
    let mut now = Vec::with_capacity(names.len());
    for name in &names {
        let Ok(condition) = session.app_mut().condition_of(name) else {
            continue;
        };
        let Some((_, account)) = session.app().accounts().find(|(n, _)| *n == name) else {
            continue;
        };
        // By the minute, which is the most a status line says of it — *synced 3 min ago* — so
        // two syncs in one minute restate nothing.
        let status = (
            synced_secs(account) / 60,
            unreachable_wire(account.server_unreachable),
            refused_wire(account.access_refused),
        );
        now.push((account.id.as_u128(), condition, status));
    }

    let Ok(mut last) = layer.conditions.lock() else {
        return;
    };
    let Ok(mut statuses) = layer.statuses.lock() else {
        return;
    };
    let mut changed = Vec::new();
    // #250 — the status beside an unchanged condition: told, never logged as a transition.
    let mut restated = Vec::new();
    for (id, condition, status) in now {
        let previous = last.insert(id, condition);
        let said = statuses.insert(id, status);
        if previous != Some(condition) {
            changed.push((id, previous, condition));
        } else if said.is_some_and(|said| said != status) {
            restated.push((id, condition));
        }
    }
    drop(statuses);
    drop(last);
    // NFR-55 — each D-49 transition, by the condition's own identifier and the account's local
    // one, written while the session is still held and before any callback can reenter it.
    for (id, previous, condition) in &changed {
        session
            .app_mut()
            .diagnose_condition(*id, *previous, *condition);
    }
    drop(session);

    for (id, _, condition) in changed {
        let condition = SiftCondition::of(condition).0;
        let account = SiftId::from_u128(id);
        (layer.host.account_condition_changed)(layer.host.context, account, condition);
        // FR-2 is the one that must arrive with nothing on screen, so it gets its own
        // callback rather than being inferred from the condition by a shell that may have no
        // window to infer it in.
        if condition == SiftCondition::NEEDS_AUTHENTICATION.0 {
            (layer.host.reauthentication_needed)(layer.host.context, account);
        }
    }
    for (id, condition) in restated {
        (layer.host.account_condition_changed)(
            layer.host.context,
            SiftId::from_u128(id),
            SiftCondition::of(condition).0,
        );
    }
}

/// Keep a fire's new mail until the next main-loop hop announces it — FR-23.
///
/// Merged per account rather than appended, so that two fires landing before one hop are one
/// announcement, and so that what is held is bounded by the number of accounts however long
/// the main loop is away.
pub(super) fn hold_new_mail(layer: &Layer, arrived: Vec<sift_app::NewMail>) {
    if arrived.is_empty() {
        return;
    }
    let Ok(mut held) = layer.new_mail.lock() else {
        return;
    };
    for new in arrived {
        match held.entry(new.account.as_u128()) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(new);
            }
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                let kept = slot.get_mut();
                kept.delivered = kept.delivered.saturating_add(new.delivered);
                let received = |m: &Option<sift_app::rows::MessageRow>| {
                    m.as_ref().map(|r| (r.received_millis, r.id.as_u128()))
                };
                if received(&new.newest) > received(&kept.newest) {
                    kept.newest = new.newest;
                }
            }
        }
    }
}

/// Tell the shell about the new mail the wheel brought in since it was last told — FR-23.
///
/// Taken whole and the lock released before any call, for the reason [`announce_conditions`]
/// gives: a shell may call back into the layer from its handler.
fn announce_new_mail(layer: &Layer) {
    let arrived = {
        let Ok(mut held) = layer.new_mail.lock() else {
            return;
        };
        core::mem::take(&mut *held)
    };
    for new in arrived.into_values() {
        let row = new.newest.as_ref().map(row_of);
        let rows: &[SiftMessageRow<'_>] = row.as_slice();
        (layer.host.new_mail)(
            layer.host.context,
            SiftId::from_u128(new.account.as_u128()),
            u32::try_from(new.delivered).unwrap_or(u32::MAX),
            SiftRows::new(rows),
        );
    }
}

/// Keep a flush's reconciliation notices until the next main-loop hop announces them — D-38.
///
/// Merged per account and intent, so what is held is bounded by the accounts times the closed
/// intent set however long the main loop is away, and two flushes before one hop are one
/// notice with their counts added.
pub(super) fn hold_notices(layer: &Layer, notices: Vec<sift_foundation::state::State>) {
    use sift_foundation::state::{Parameter, StateId};
    if notices.is_empty() {
        return;
    }
    let Ok(mut held) = layer.notices.lock() else {
        return;
    };
    for notice in notices {
        if notice.id() != StateId::ReconciliationNotice {
            continue;
        }
        if let [
            Parameter::Account(account),
            Parameter::Identified(intent),
            Parameter::Count(count),
        ] = notice.parameters()
        {
            let kept = held.entry((account.as_u128(), *intent)).or_default();
            *kept = kept.saturating_add(*count);
        }
    }
}

/// Tell the shell what the provider refused since it was last told — D-38, the ninth callback.
///
/// Taken whole and the lock released before any call, for the reason [`announce_conditions`]
/// gives.
fn announce_notices(layer: &Layer) {
    let held = {
        let Ok(mut held) = layer.notices.lock() else {
            return;
        };
        core::mem::take(&mut *held)
    };
    for ((account, intent), count) in held {
        (layer.host.reconciliation_notice)(
            layer.host.context,
            SiftId::from_u128(account),
            SiftStr::new(intent),
            u32::try_from(count).unwrap_or(u32::MAX),
        );
    }
}

/// Tell the shell which accounts a refused call may now be asked again for — D-122.
///
/// Run on the main-loop hop a job posts once it has given its adapters back, so an account
/// refused as busy is announced on the first hop that finds it home. One still out stays
/// remembered for a later hop; one removed meanwhile is forgotten, since there is nothing to
/// ask again. Called with no lock held, because a shell may call back on its next turn.
pub(super) fn announce_returned(layer: &Layer) {
    let back: Vec<u128> = {
        // Nothing refused is the common case, and costs no hold of the session.
        if layer.refused.lock().map_or(true, |r| r.is_empty()) {
            return;
        }
        // The session first, then the refusals: the order a refusal itself takes them in.
        let Ok(session) = layer.session.lock() else {
            return;
        };
        let Ok(mut refused) = layer.refused.lock() else {
            return;
        };
        let app = session.app();
        let mut back = Vec::new();
        refused.retain(|name, id| match app.accounts().find(|(n, _)| *n == name) {
            Some((_, open)) if open.lent => true,
            Some(_) => {
                back.push(*id);
                false
            }
            None => false,
        });
        back
    };
    for id in back {
        (layer.host.account_returned)(layer.host.context, SiftId::from_u128(id));
    }
}

/// Compute what changed and hand each batch to the observation that asked for it.
pub(super) fn deliver(layer: &Layer) {
    announce_conditions(layer);
    announce_new_mail(layer);
    announce_notices(layer);
    announce_returned(layer);
    let Ok(mut session) = layer.session.lock() else {
        return;
    };
    let Ok(deliveries) = session.poll() else {
        // A store that could not be read is a delivery that did not happen, not a window
        // that was emptied. The registration keeps the window it had and the next signal
        // tries again — a list that blanked itself on a locked database would be worse.
        return;
    };
    drop(session);

    // **Resolved under the lock, called outside it.** A shell is inside its own main loop when
    // one of these runs, and D-48 lets it call back into the layer on the next turn — but the
    // list it draws can also reach `observe` or `cancel` synchronously from a selection change,
    // and both take this mutex. Holding it across the callback makes that a self-deadlock one
    // call away, in a shell that has just grown several new selection-driven paths.
    let targets: Vec<(usize, Sink)> = {
        let Ok(sinks) = layer.sinks.lock() else {
            return;
        };
        deliveries
            .iter()
            .enumerate()
            // A sink removed by cancellation is the guarantee doing its job: the delivery was
            // computed before the cancel and finds nothing to call.
            .filter_map(|(i, d)| sinks.get(&d.observation.0).map(|sink| (i, *sink)))
            .collect()
    };
    for (index, sink) in targets {
        let d = &deliveries[index];
        // **The window, not the rows entering it.** A shell given only the arrivals has no way
        // to express a removal, so it appends — and a sync that drops a message leaves the row
        // on screen pointing at something the store no longer holds. D-18's change vocabulary
        // is the specified answer and `SiftChange` is written and tested; nothing carries it
        // across this boundary yet, and until something does, the whole window is the honest
        // delivery.
        let rows: Vec<SiftMessageRow<'_>> = d.window.iter().map(row_of).collect();
        (sink.callback)(
            sink.context as *mut c_void,
            SiftObservation(d.observation.0),
            Generation(d.generation.0),
            SiftRows::new(&rows),
        );
    }
}

/// One application row, as the boundary carries it.
///
/// Every string points into the row it came from and is valid for the delivery only, which
/// is D-66's rule: a shell that needs a value beyond the callback copies it.
/// # Safety
/// The row must borrow from layer-owned storage freed only by the call that tells the shell
/// to stop reading it.
pub(super) const unsafe fn extend_row(r: SiftMessageRow<'_>) -> SiftMessageRow<'static> {
    // SAFETY: the caller's obligation. The lifetime is the only thing that changes.
    unsafe { core::mem::transmute::<SiftMessageRow<'_>, SiftMessageRow<'static>>(r) }
}

pub(super) fn row_of(r: &sift_app::rows::MessageRow) -> SiftMessageRow<'_> {
    SiftMessageRow {
        id: SiftId::from_u128(r.id.as_u128()),
        account: SiftId::from_u128(r.account.as_u128()),
        received_millis: r.received_millis,
        origination_millis: r.origination_millis,
        sender: SiftStr::new(&r.sender),
        subject: SiftStr::new(&r.subject),
        snippet: SiftStr::new(&r.snippet),
        unread: u8::from(r.unread),
        flagged: u8::from(r.flagged),
        has_attachments: u8::from(r.has_attachments),
        duplicate_across_accounts: 0,
        corrected: u8::from(r.corrected),
        thread_count: r.thread_count,
    }
}

/// Add an account backed by D-65's recorded corpus rather than by a socket.
///
/// **This is the fixture path, and it is deliberately part of the boundary rather than a
/// test-only door.** D-98 says the shell test harness invokes through the same entry points a
/// shell does; a second door would mean the thing under test is not the thing that ships.
/// What it adds is a real adapter over recorded exchanges — no network, no credential, no
/// account belonging to anybody — which is what lets a shell be driven, and looked at, before
/// a real mailbox is ever connected.
///
/// # Safety
/// `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_add_replayed_account(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    out: *mut SiftId,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            if label.is_null() {
                return Err(());
            }
            // SAFETY: the caller's obligation — already inside this entry point's own
            // `unsafe` block, so no second one.
            let bytes = core::slice::from_raw_parts(label, label_len);
            let name = core::str::from_utf8(bytes).map_err(|_| ())?;
            let Some(layer) = layer(app) else {
                return Err(());
            };
            let id = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                session
                    .app_mut()
                    .add_replayed_account(name)
                    .map_err(|_| ())?
            };
            rearm_accounts(layer);
            crate::layer::post(
                layer,
                Task::Deliver {
                    layer: app as usize,
                },
            );
            Ok(SiftId::from_u128(id.as_u128()))
        })
    }
}

/// Discover an account's folders and walk its delta.
///
/// Folders first, because a delta needs somewhere to put what it finds and D-83 assigns local
/// identity on discovery rather than on first use.
///
/// **It returns at once; the walk runs on the layer's worker** — D-19, #49. What it found
/// arrives the way every delivery does, through D-48's hop, so a shell sees the same thing it
/// saw when this blocked, without its loop stopping for a provider in the meantime.
///
/// `Ok` means the sync is queued, not that it succeeded — and not that the label names an
/// account, which is only known where the sync runs. A failure is not returned from here.
/// What it changed about the account — that it needs authentication, say — reaches the shell
/// as a D-49 condition on the delivery that follows, the way the wheel's own failures do; a
/// transient one is tried again by the next fire. Asking again while a sync for the same
/// account is still queued asks once.
///
/// It does not take the session lock, so it does not wait on a sync already running.
///
/// # Safety
/// `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_sync_account(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
) -> SiftStatus {
    guard(|| {
        if label.is_null() {
            return Err(());
        }
        // SAFETY: the caller's obligation.
        let bytes = unsafe { core::slice::from_raw_parts(label, label_len) };
        let name = core::str::from_utf8(bytes).map_err(|_| ())?;
        // SAFETY: the caller's obligation.
        let Some(layer) = (unsafe { layer(app) }) else {
            return Err(());
        };
        if layer.dispatch(crate::layer::Job::Sync(name.to_owned())) {
            Ok(())
        } else {
            Err(())
        }
    })
}
