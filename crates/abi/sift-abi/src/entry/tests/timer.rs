use super::*;

#[test]
fn shutdown_does_not_unwind() {
    assert_eq!(
        unsafe { sift_shutdown(core::ptr::null_mut()) },
        SiftStatus::Ok
    );
}

/// D-25, on the boundary. The wheel was a crate nothing reached: no timer was armed at
/// initialization, so the aligned poll never happened and mail arrived only when
/// somebody clicked. This asserts the layer asks a shell for a timer at all, and that it
/// hands over the leeway that makes coalescing possible.
#[test]
fn initialization_arms_a_coalescing_timer() {
    use std::sync::atomic::Ordering;
    ephemeral();
    TIMERS_ARMED.store(0, Ordering::SeqCst);

    let mut app: *mut SiftApp = core::ptr::null_mut();
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: drop_it,
        schedule_context: core::ptr::null_mut(),
        arm_timer: record_arm,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(callbacks(), init, &raw mut app) },
        SiftStatus::Ok
    );

    // An installation with no accounts has nothing to poll, so nothing is armed — a
    // resident process with no work must take no wakeups. Adding one arms the wheel.
    let name = "mail";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );

    assert!(
        TIMERS_ARMED.load(Ordering::SeqCst) > 0,
        "no timer was ever armed, so nothing periodic can happen"
    );
    assert_eq!(
        LAST_LEEWAY.load(Ordering::SeqCst),
        u64::try_from(sift_foundation::limits::L31_WHEEL_SLACK.as_millis()).unwrap(),
        "the leeway is the coalescing hint; without it D-25 buys nothing"
    );
    // The aligned instant is at most L-30 away, and the wheel fires at the *end* of the
    // bucket containing it — so the bound is the interval plus the slack. Asserting the
    // interval alone fails whenever the wall clock sits just past a minute boundary,
    // which is a phantom CI failure roughly one run in twenty-five.
    let delay = LAST_DELAY.load(Ordering::SeqCst);
    let bound = u64::try_from(
        (sift_foundation::limits::L30_SYNC_POLL + sift_foundation::limits::L31_WHEEL_SLACK)
            .as_millis(),
    )
    .unwrap();
    assert!(
        delay <= bound,
        "the first fire is {delay}ms away, past the aligned interval plus its slack"
    );

    let _ = unsafe { sift_shutdown(app) };
}

/// What a shell was asked to do, counted through the context it supplied — per test,
/// because the tests run in parallel and a static would make them one test with a race.
#[derive(Default)]
pub(super) struct Asked {
    pub(super) posts: std::sync::atomic::AtomicU64,
    timers: std::sync::Mutex<Vec<u64>>,
}

extern "C" fn count_post(context: *mut c_void, _: crate::layer::SiftRun, _: u64) {
    // SAFETY: the context is the test's own `Asked`, which outlives the layer.
    let asked = unsafe { &*context.cast::<Asked>() };
    asked
        .posts
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

extern "C" fn keep_timer(
    context: *mut c_void,
    _: crate::layer::SiftRun,
    ticket: u64,
    _: u64,
    _: u64,
) {
    // SAFETY: as above.
    let asked = unsafe { &*context.cast::<Asked>() };
    asked.timers.lock().expect("timers").push(ticket);
}

/// A layer whose shell posts nothing and keeps every timer ticket it is handed, so a
/// test can fire the wheel itself.
pub(super) fn start_asking(asked: &'static Asked) -> *mut SiftApp {
    ephemeral();
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: count_post,
        schedule_context: core::ptr::from_ref(asked).cast_mut().cast(),
        arm_timer: keep_timer,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(callbacks(), init, &raw mut app) },
        SiftStatus::Ok
    );
    app
}

/// Run `call` on another thread and say whether it returned within a second.
///
/// The calls this is used on are ones that used to wait on the session lock, and the test
/// holds that lock: a call that still waits on it never returns, and a test that simply
/// made the call would hang rather than fail.
pub(super) fn returns_promptly(call: impl FnOnce() + Send + 'static) -> bool {
    let (done, returned) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        call();
        let _ = done.send(());
    });
    returned
        .recv_timeout(std::time::Duration::from_secs(1))
        .is_ok()
}

/// #261 — a rendered message's dwell brings the platform timer forward to meet it, rather
/// than waiting for the next poll, and leaves one live timer rather than adding a second.
#[test]
fn a_rendered_message_brings_the_timer_forward_to_its_dwell() {
    let asked: &'static Asked = Box::leak(Box::default());
    let app = start_asking(asked);
    let name = "mail";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );
    let layer = unsafe { layer(app) }.expect("a live layer");
    let message = SiftId::from_u128(0x261);
    {
        let mut session = layer.session.lock().expect("session");
        let open = session.app_mut().account(name).expect("the account");
        open.store
            .store
            .execute(
                "INSERT OR REPLACE INTO folder (id, remote_id, special_use, display_name,
                                                    watched)
                     VALUES (1, 'INBOX', 'Inbox', 'Inbox', 1)",
                (),
            )
            .expect("folder");
        sift_app::insert_message(
            open,
            sift_foundation::identity::LocalId::from_u128(message.to_u128()),
            "unread",
            1_000,
        )
        .expect("insert");
    }
    let before = asked.timers.lock().expect("timers").clone();
    assert_eq!(before.len(), 1, "adding an account armed one timer");

    assert_eq!(
        unsafe { sift_reader_attention(app, message, SIFT_ATTENTION_RENDERED) },
        SiftStatus::Ok
    );
    let (ticket, due) = layer
        .timer_posted
        .lock()
        .expect("posted")
        .expect("a timer is outstanding");
    assert!(
        due <= std::time::Instant::now()
            + sift_foundation::limits::L21_READ_DWELL
            + sift_foundation::limits::L31_WHEEL_SLACK,
        "the outstanding timer is later than the dwell, so it waits for the next poll"
    );
    let after = asked.timers.lock().expect("timers").clone();
    if after.len() > 1 {
        assert_eq!(after.last(), Some(&ticket));
        assert!(
            !layer.is_waiting(before[0]),
            "the later timer was left live beside the earlier one"
        );
    }
    assert_eq!(
        unsafe { sift_reader_attention(app, message, 9) },
        SiftStatus::Failed,
        "a state the boundary does not define was accepted"
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// #49 — neither a sync a person asked for nor a wheel fire waits on the session.
///
/// Holding the session lock here stands in for work that holds it — which since D-122 is a
/// store step rather than a provider round trip. Before #49 both calls
/// did the work inline, on the shell's loop, and would wait behind it — which is the
/// freeze nobody touched anything to cause.
#[test]
fn a_sync_and_a_wheel_fire_return_without_waiting_for_the_work() {
    let asked: &'static Asked = Box::leak(Box::default());
    let app = start_asking(asked);
    let name = "mail";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );
    let fired = asked
        .timers
        .lock()
        .expect("timers")
        .first()
        .copied()
        .expect("adding an account armed no timer");
    // Adding the account posted a delivery of its own, so what the work posts is counted from
    // here.
    let before = asked.posts.load(std::sync::atomic::Ordering::SeqCst);
    let weak = watch(app);

    let layer = unsafe { layer(app) }.expect("a live layer");
    let held = layer.session.lock().expect("session");

    let handle = app as usize;
    assert!(
        returns_promptly(move || {
            let app = handle as *mut SiftApp;
            let status = unsafe { sift_sync_account(app, name.as_ptr(), name.len()) };
            assert_eq!(status, SiftStatus::Ok);
        }),
        "a sync waited for the session, so it ran on the caller's thread"
    );
    assert!(
        returns_promptly(move || sift_run_scheduled(fired)),
        "a wheel fire waited for the session, so its work ran on the shell's loop"
    );
    // The work is on the worker. Waited for rather than asked: a call returns once its job is
    // queued, which can be before the worker's thread has taken it (#409).
    job_holds(&weak);

    // The provider answers.
    drop(held);
    settle(app);
    {
        let session = layer.session.lock().expect("session");
        let (_, open) = session
            .app()
            .accounts()
            .find(|(n, _)| *n == name)
            .expect("the account");
        assert!(
            !sift_app::list_messages(open).expect("list").is_empty(),
            "the sync that returned early never happened"
        );
    }
    assert_eq!(
        asked.posts.load(std::sync::atomic::Ordering::SeqCst) - before,
        2,
        "the sync and the fire did not each hop one completion to the shell's loop"
    );
    assert_eq!(
        asked.timers.lock().expect("timers").len(),
        2,
        "the fire's work finished and nothing re-armed, so periodic work has ended"
    );

    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// Weak handles on a layer, to watch who holds it, and when it is gone, without keeping it.
pub(super) struct Watched {
    /// Its count is who holds the layer.
    layer: std::sync::Weak<Layer>,
    /// Its count is whether the layer has been dropped: `Testing::dropped_last`.
    dropped_last: std::sync::Weak<()>,
}

/// Watch the layer behind `app`.
pub(super) fn watch(app: *mut SiftApp) -> Watched {
    // SAFETY: `app` came from `sift_initialize` and is live.
    let layer = unsafe { layer(app) }.expect("a live layer");
    Watched {
        layer: layer.weak(),
        dropped_last: layer.dropped_last(),
    }
}

/// Wait until a job on the worker holds its own reference to the layer.
///
/// **The reference, not the worker being busy.** The worker is busy before the job upgrades
/// its weak handle, so a shutdown in that gap would free the layer while the test still holds
/// a lock inside it. Two strong references — the shell's and the job's — is the
/// moment the layer is guaranteed to outlive a quit.
pub(super) fn job_holds(watched: &Watched) {
    let started = std::time::Instant::now();
    while watched.layer.strong_count() < 2 {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the job never started"
        );
        std::thread::yield_now();
    }
}

/// Wait until the layer has been dropped, which after a quit means the job holding it returned
/// and took the layer down with it.
///
/// **Not the layer's own count.** That reaches zero before the drop begins, so a test that
/// waited for it could return, and the process exit, while the worker's thread was still
/// removing the scratch directory — which then stayed behind (#370).
pub(super) fn freed(watched: &Watched) {
    let started = std::time::Instant::now();
    while watched.dropped_last.strong_count() > 0 {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the layer outlived the job that was holding it, so a quit leaks it"
        );
        std::thread::yield_now();
    }
}

/// #49, decision 11 — the timer claim stays held through the worker's fire, so nothing
/// arms a second timer while the fire's work is still running.
///
/// An account added mid-fire claims the timer through `ensure_timer`. Were the claim
/// released when the timer fired, on the main loop, that call would find it free and arm
/// a second timer beside the one the fire re-arms — two wakeups a minute, for good, since
/// each fire re-arms its own successor. Held, the call returns at the claim without even
/// taking the session lock the fire is waiting on.
#[test]
fn the_timer_stays_claimed_while_a_fire_is_still_working() {
    let asked: &'static Asked = Box::leak(Box::default());
    let app = start_asking(asked);
    let name = "mail";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );
    let fired = asked
        .timers
        .lock()
        .expect("timers")
        .first()
        .copied()
        .expect("adding an account armed no timer");
    let weak = watch(app);

    // The fire's work is stuck behind a provider that has not answered.
    let layer = unsafe { layer(app) }.expect("a live layer");
    let held = layer.session.lock().expect("session");
    sift_run_scheduled(fired);
    job_holds(&weak);

    assert!(
        layer
            .timer_pending
            .load(std::sync::atomic::Ordering::SeqCst),
        "the claim was released before the fire's work ran, so a second timer can be armed"
    );
    let handle = app as usize;
    assert!(
        returns_promptly(move || {
            let live = unsafe { super::layer(handle as *mut SiftApp) }.expect("a live layer");
            live.ensure_timer();
        }),
        "a mid-fire claim went past the timer claim and waited on the fire's session"
    );
    assert_eq!(
        asked.timers.lock().expect("timers").len(),
        1,
        "a timer was armed while a fire was still running"
    );

    drop(held);
    settle(app);
    assert_eq!(
        asked.timers.lock().expect("timers").len(),
        2,
        "the fire's own re-arm is the one timer that follows it"
    );

    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// #49 under D-70 — a wheel fire still running when the shell quits neither posts its
/// completion nor re-arms a timer into the shell that is gone.
///
/// The `Rearm` guard runs when the fire finishes, which here is after the quit. Its
/// `ensure_timer` would find the claim free — the guard itself just released it — and the
/// account still due, and would arm a timer through a context the shell may have freed.
/// `while_live` is the only thing between the two.
#[test]
fn a_fire_that_outlives_the_quit_arms_no_timer() {
    let asked: &'static Asked = Box::leak(Box::default());
    let app = start_asking(asked);
    let name = "mail";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );
    let fired = asked
        .timers
        .lock()
        .expect("timers")
        .first()
        .copied()
        .expect("adding an account armed no timer");
    let weak = watch(app);

    let layer = unsafe { layer(app) }.expect("a live layer");
    let held = layer.session.lock().expect("session");
    sift_run_scheduled(fired);
    job_holds(&weak);
    let posts = asked.posts.load(std::sync::atomic::Ordering::SeqCst);
    let root = held.app().root.clone().expect("a scratch root");
    assert!(root.exists(), "the scratch root was never made");

    let handle = app as usize;
    assert!(
        returns_promptly(move || {
            let status = unsafe { crate::entry::sift_shutdown(handle as *mut SiftApp) };
            assert_eq!(status, SiftStatus::Ok);
        }),
        "shutdown waited for a fire in flight, which D-70 forbids"
    );

    // The provider answers after the quit, and the fire runs to its end — re-arm included.
    drop(held);
    freed(&weak);
    assert!(
        !root.exists(),
        "the wait for the layer ended before the layer had removed its scratch directory"
    );
    assert_eq!(
        asked.timers.lock().expect("timers").len(),
        1,
        "a fire that finished after shutdown armed a timer in a shell that is gone"
    );
    assert_eq!(
        asked.posts.load(std::sync::atomic::Ordering::SeqCst),
        posts,
        "a fire that finished after shutdown posted to a shell that is gone"
    );
}

/// The accounts `account_returned` named, in order, for the test that reads them.
pub(super) type Returned = std::sync::Mutex<Vec<u128>>;

pub(super) extern "C" fn record_returned(context: *mut c_void, account: SiftId) {
    // SAFETY: the context is the test's own `Returned`, which is leaked and outlives the
    // layer.
    let returned = unsafe { &*context.cast::<Returned>() };
    returned.lock().expect("returned").push(account.to_u128());
}
