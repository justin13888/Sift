//! D-156 across the boundary: a long gesture's call says it is running, and the eleventh host
//! callback says how it ended (#469).

use super::*;

/// What `gesture_progressed` said: the stage, the intent, and how many were changed and left.
type Heard = std::sync::Mutex<Vec<(SiftGestureStage, String, u32, u32)>>;

extern "C" fn heard_gesture(context: *mut c_void, progress: SiftGestureProgress<'_>) {
    // SAFETY: the context is the test's own leaked `Heard`, and `intent` is live for this call.
    let heard = unsafe { &*context.cast::<Heard>() };
    let intent = unsafe { progress.intent.as_str() }
        .unwrap_or_default()
        .to_owned();
    heard.lock().expect("heard").push((
        progress.stage,
        intent,
        progress.enqueued,
        progress.skipped,
    ));
}

#[test]
fn a_long_gesture_is_running_when_its_call_returns_and_its_end_is_heard() {
    ephemeral();
    let heard: &'static Heard = Box::leak(Box::default());
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let host = SiftHostCallbacks {
        context: core::ptr::from_ref(heard).cast_mut().cast(),
        gesture_progressed: heard_gesture,
        ..callbacks()
    };
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: run_inline,
        schedule_context: core::ptr::null_mut(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(host, init, &raw mut app) },
        SiftStatus::Ok
    );
    synced_ends(app);
    let selected: Vec<SiftId> = {
        let layer = unsafe { layer(app) }.expect("a live layer");
        let mut session = layer.session.lock().expect("session");
        let account = session.app_mut().account("mail").expect("open");
        (0..sift_foundation::limits::L60_GESTURE_STEP_MESSAGES + 1)
            .map(|at| {
                let id = account.ids.next();
                sift_app::insert_message(account, id, "a message", at).expect("insert");
                SiftId::from_u128(id.as_u128())
            })
            .collect()
    };
    let total = u32::try_from(selected.len()).expect("few");
    assert_eq!(
        unsafe { sift_select(app, selected.as_ptr(), selected.len()) },
        SiftStatus::Ok
    );

    let id = "message.archive";
    let mut gesture = core::mem::MaybeUninit::<SiftGesture>::uninit();
    let status = unsafe {
        sift_invoke_action(
            app,
            id.as_ptr(),
            id.len(),
            core::ptr::null(),
            0,
            0,
            gesture.as_mut_ptr(),
        )
    };
    assert_eq!(status, SiftStatus::Ok);
    // SAFETY: the call answered `Ok`, so it wrote this.
    let gesture = unsafe { gesture.assume_init() };
    assert_eq!((gesture.running, gesture.total), (1, total));
    assert_eq!(
        (gesture.mutated, gesture.enqueued, gesture.skipped),
        (1, 0, 0)
    );

    settle(app);
    assert_eq!(
        heard.lock().expect("heard").last(),
        Some(&(SiftGestureStage::FINISHED, "archive".to_owned(), total, 0))
    );
    let mut progress = core::mem::MaybeUninit::uninit();
    assert_ne!(
        unsafe { sift_gesture_progress(app, progress.as_mut_ptr()) },
        SiftStatus::Ok,
        "nothing is running"
    );
    let _ = unsafe { sift_shutdown(app) };
}
