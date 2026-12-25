//! #406: a stopped change in FR-34's queue, tried again and let go across the boundary.

use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

const NAME: &str = "mail";

/// How a test leaves the queued change.
enum Left {
    Pending,
    Expired,
    Quarantined,
}

/// An application whose one queued change is an archive, `left` so, and the change's identifier.
fn with_a_change(left: &Left) -> (*mut SiftApp, SiftId) {
    leave(start(run_inline, ignored_root()), left)
}

fn leave(app: *mut SiftApp, left: &Left) -> (*mut SiftApp, SiftId) {
    let message = hostile_message(app);
    let _ = unsafe { sift_select(app, &raw const message, 1) };
    assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);
    let layer = unsafe { layer(app) }.expect("a layer");
    let mut session = layer.session.lock().expect("the session");
    let account = session.app_mut().account(NAME).expect("open");
    let id = account.queue.entries()[0].id;
    match left {
        Left::Pending => {}
        Left::Expired => assert_eq!(account.queue.expire(u64::MAX), [id]),
        Left::Quarantined => assert!(account.queue.quarantine(id)),
    }
    drop(session);
    (app, SiftId::from_u128(id))
}

/// The queue's rows: identifier, state, and whether the change may be tried again.
fn queue(app: *mut SiftApp) -> Vec<(SiftId, String, u8)> {
    let mut rows = SiftRows::empty();
    assert_eq!(
        unsafe { sift_queue(app, NAME.as_ptr(), NAME.len(), &raw mut rows) },
        SiftStatus::Ok
    );
    // SAFETY: the table is held by the layer until the next call.
    unsafe { rows.as_slice() }
        .iter()
        .map(|row| (row.id, text(row.state).to_owned(), row.can_retry))
        .collect()
}

fn retry(app: *mut SiftApp, id: SiftId) -> SiftStatus {
    unsafe { sift_retry_intent(app, NAME.as_ptr(), NAME.len(), id, 0) }
}

fn dismiss(app: *mut SiftApp, id: SiftId) -> SiftStatus {
    unsafe { sift_dismiss_intent(app, NAME.as_ptr(), NAME.len(), id) }
}

/// The last condition the shell was told of.
#[derive(Default)]
struct Told(AtomicU32);

extern "C" fn told(context: *mut c_void, _: SiftId, condition: u32) {
    // SAFETY: the context is a test's leaked `Told`.
    let told = unsafe { &*context.cast::<Told>() };
    told.0.store(condition, Ordering::Relaxed);
}

/// Each action is followed by a delivery, so the shell hears that the account no longer needs
/// attention without asking for anything.
#[test]
fn each_action_tells_the_shell_the_account_no_longer_needs_attention() {
    let actions: [fn(*mut SiftApp, SiftId) -> SiftStatus; 2] = [retry, dismiss];
    for act in actions {
        let heard: &'static Told = Box::leak(Box::default());
        let mut callbacks = callbacks();
        callbacks.context = core::ptr::from_ref(heard).cast_mut().cast();
        callbacks.account_condition_changed = told;
        let init = SiftInit {
            container_root: SiftStr::new(ignored_root()),
            schedule: run_inline,
            schedule_context: core::ptr::null_mut(),
            arm_timer: never_fires,
            oauth_clients: SiftStr::new(""),
            registered_schemes: SiftStr::new(""),
            core_dumps_disabled: 1,
        };
        ephemeral();
        let mut app: *mut SiftApp = core::ptr::null_mut();
        assert_eq!(
            unsafe { sift_initialize(callbacks, init, &raw mut app) },
            SiftStatus::Ok
        );
        let (app, id) = leave(app, &Left::Expired);
        // Writes on, so a change that is only waiting is not itself something to attend to.
        assert_eq!(
            unsafe { sift_set_writes_enabled(app, NAME.as_ptr(), NAME.len(), 1) },
            SiftStatus::Ok
        );
        assert_eq!(heard.0.load(Ordering::Relaxed), SiftCondition::ATTENTION.0);
        assert_eq!(act(app, id), SiftStatus::Ok);
        assert_eq!(heard.0.load(Ordering::Relaxed), SiftCondition::HEALTHY.0);
        let _ = unsafe { sift_shutdown(app) };
    }
}

#[test]
fn a_stopped_change_is_tried_again_by_the_identifier_its_row_carries() {
    let (app, id) = with_a_change(&Left::Expired);
    assert_eq!(queue(app), [(id, "Expired".to_owned(), 1)]);
    assert_eq!(retry(app, id), SiftStatus::Ok);
    assert_eq!(queue(app), [(id, "Pending".to_owned(), 0)]);
    assert_eq!(
        retry(app, id),
        SiftStatus::Failed,
        "it is no longer stopped"
    );
    let _ = unsafe { sift_shutdown(app) };
}

#[test]
fn a_stopped_change_is_let_go_and_one_still_in_play_is_not() {
    let (app, id) = with_a_change(&Left::Pending);
    assert_eq!(dismiss(app, id), SiftStatus::Failed);
    assert_eq!(queue(app), [(id, "Pending".to_owned(), 0)]);
    let _ = unsafe { sift_shutdown(app) };

    let (app, id) = with_a_change(&Left::Quarantined);
    assert_eq!(dismiss(app, id), SiftStatus::Ok);
    assert_eq!(queue(app), []);
    assert_eq!(dismiss(app, id), SiftStatus::Failed, "it is not there");
    let _ = unsafe { sift_shutdown(app) };
}
