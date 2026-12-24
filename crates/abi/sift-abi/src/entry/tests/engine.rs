//! #120, on the boundary — the filter engine is built on the layer's worker, and a body drawn
//! before it was ready is answered when it is.

use super::*;

fn with_app<T>(app: *mut SiftApp, step: impl FnOnce(&mut sift_app::App) -> T) -> T {
    let layer = unsafe { layer(app) }.expect("a live layer");
    let mut session = layer.session.lock().expect("session");
    step(session.app_mut())
}

fn loaded(app: *mut SiftApp) -> bool {
    with_app(app, |app| app.filter_engine_loaded())
}

#[test]
fn a_window_opens_without_building_the_engine_and_the_worker_installs_it() {
    let app = start(run_inline, ignored_root());
    // The account lane is held, so the build the call asks for cannot have run when it returns:
    // a call that built it itself would come back with it loaded.
    let layer = unsafe { layer(app) }.expect("a live layer");
    {
        let _held = layer.accounts.lock().expect("accounts");
        assert!(layer.dispatch(crate::layer::Job::Accounts));
        assert_eq!(unsafe { sift_set_window_present(app, 1) }, SiftStatus::Ok);
        assert!(!loaded(app), "the window waited for the engine");
    }
    settle(app);
    assert!(loaded(app), "nothing built the engine");

    assert_eq!(unsafe { sift_set_window_present(app, 0) }, SiftStatus::Ok);
    assert!(!loaded(app));
    let _ = unsafe { sift_shutdown(app) };
}

#[test]
fn a_wheel_fire_builds_the_engine_a_window_is_without() {
    // How it returns after a shed: the fire walks the governor back to L0, and the window that
    // stayed open is owed its authority.
    let app = start(run_inline, ignored_root());
    with_app(app, |app| app.set_window_present(true));
    assert!(!loaded(app));
    super::worker::run_tick(unsafe { layer(app) }.expect("a live layer"));
    settle(app);
    assert!(loaded(app));
    let _ = unsafe { sift_shutdown(app) };
}

#[test]
fn a_body_drawn_before_the_engine_is_answered_when_the_worker_has_built_it() {
    let app = start(run_inline, ignored_root());
    let message = ordinary_message(app);
    let id = sift_foundation::identity::LocalId::from_u128(message.to_u128());
    with_app(app, |app| {
        app.set_network_tier(sift_net::tier::Tier::Unrestricted);
        app.set_window_present(true);
        assert!(
            app.start_filter_build(),
            "claimed as the boundary claims it"
        );
        app.allow_remote_content_once(id);
    });
    let drawn = open(app, message);
    assert_eq!(drawn.verifying, 1);

    let heard: &'static Heard = Box::leak(Box::default());
    let mut ticket = 0;
    assert_eq!(
        unsafe {
            sift_request_verdict(
                app,
                message,
                heard_verdict,
                heard.context(),
                &raw mut ticket,
            )
        },
        SiftStatus::Ok
    );
    settle(app);
    assert_eq!(heard.count(), 0, "answered while the engine was out");

    super::worker::ask_filter_build(unsafe { layer(app) }.expect("a live layer"));
    let answer = heard.answer(app, ticket);
    assert_eq!(answer.status, SiftStatus::Ok);
    assert_eq!(answer.reconsidered.map(|(_, more)| more), Some(1));
    let _ = unsafe { sift_shutdown(app) };
}
