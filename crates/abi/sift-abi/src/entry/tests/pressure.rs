//! D-93's sheds that only a shell can perform, across the boundary — L2's body-view teardown,
//! the tenth host callback (#359), beside L3's window destruction.

use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

/// How many times each view shed was issued.
#[derive(Default)]
struct Shed {
    windows: AtomicU32,
    body_views: AtomicU32,
}

extern "C" fn shed_windows(context: *mut c_void) {
    // SAFETY: the context is the test's own leaked `Shed`.
    unsafe { &*context.cast::<Shed>() }
        .windows
        .fetch_add(1, Ordering::SeqCst);
}

extern "C" fn shed_body_views(context: *mut c_void) {
    // SAFETY: as above.
    unsafe { &*context.cast::<Shed>() }
        .body_views
        .fetch_add(1, Ordering::SeqCst);
}

fn start_shedding(shed: &'static Shed) -> *mut SiftApp {
    ephemeral();
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let host = SiftHostCallbacks {
        context: core::ptr::from_ref(shed).cast_mut().cast(),
        destroy_every_window: shed_windows,
        destroy_every_body_view: shed_body_views,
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
    app
}

fn pressure(app: *mut SiftApp, level: u32) -> u32 {
    let mut tier = 0u32;
    assert_eq!(
        unsafe { sift_memory_pressure(app, level, &raw mut tier) },
        SiftStatus::Ok
    );
    tier
}

/// L2 destroys the body views and keeps the windows; it was a tier that reclaimed none of the
/// allocation it exists for, because nothing could tell a shell to drop one (#359).
#[test]
fn a_warning_reaches_l2_and_destroys_every_body_view_but_no_window() {
    let shed: &'static Shed = Box::leak(Box::default());
    let app = start_shedding(shed);

    assert_eq!(pressure(app, 0), 0);
    assert_eq!(
        shed.body_views.load(Ordering::SeqCst),
        0,
        "shed with no pressure"
    );

    assert_eq!(pressure(app, 1), 2, "a warning did not reach L2");
    assert_eq!(shed.body_views.load(Ordering::SeqCst), 1);
    assert_eq!(
        shed.windows.load(Ordering::SeqCst),
        0,
        "L2 keeps every window"
    );

    // The same warning again is no climb, so nothing is issued twice.
    assert_eq!(pressure(app, 1), 2);
    assert_eq!(shed.body_views.load(Ordering::SeqCst), 1);

    let _ = unsafe { sift_shutdown(app) };
}

/// A climb into L3 destroys the windows, and the body views go with them: issuing L2's shed as
/// well would tear down, on the shell's next turn, views whose windows are about to go.
#[test]
fn a_climb_into_l3_destroys_the_windows_alone() {
    let shed: &'static Shed = Box::leak(Box::default());
    let app = start_shedding(shed);

    assert_eq!(pressure(app, 1), 2);
    assert_eq!(pressure(app, 2), 3);
    assert_eq!(shed.windows.load(Ordering::SeqCst), 1);
    assert_eq!(
        shed.body_views.load(Ordering::SeqCst),
        1,
        "L3 issued L2's shed again"
    );

    let _ = unsafe { sift_shutdown(app) };
}
