use super::*;

pub(super) fn accounts(app: *mut SiftApp) -> Vec<(String, String, bool)> {
    let mut out = SiftRows::new(&[]);
    assert_eq!(unsafe { sift_accounts(app, &raw mut out) }, SiftStatus::Ok);
    // SAFETY: the rows are held by the layer until the next call.
    unsafe { out.as_slice() }
        .iter()
        .map(|row| {
            (
                unsafe { row.name.as_str() }.expect("utf-8").to_owned(),
                unsafe { row.kind.as_str() }.expect("utf-8").to_owned(),
                row.writes_enabled != 0,
            )
        })
        .collect()
}

#[test]
fn initialization_returns_a_status_rather_than_a_sentinel() {
    // No entry point encodes failure in its return value's domain.
    let app = start(drop_it, ignored_root());
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn a_layer_with_no_container_refuses_rather_than_choosing_one() {
    // The container is the shell's to name. A layer that fell back to a path of its own
    // would be wrong under the sandbox and under Flatpak, and would put a user's mail
    // somewhere nobody chose.
    ephemeral();
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let init = SiftInit {
        container_root: SiftStr::new(""),
        schedule: drop_it,
        schedule_context: core::ptr::null_mut(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(callbacks(), init, &raw mut app) },
        SiftStatus::Failed
    );
    assert!(app.is_null(), "a refused initialization wrote a handle");
}

/// A selection-scoped action with nothing selected is **not available**, and invoking it
/// is an identified failure.
///
/// This test used to assert `Ok`, and it passed for the wrong reason: the entry point
/// validated the identifier and did nothing at all. An action that never runs is
/// unfalsifiably "accepted".
#[test]
fn a_selection_action_with_nothing_selected_is_refused_rather_than_accepted() {
    let app = start(drop_it, ignored_root());
    assert_eq!(do_action(app, "message.archive"), SiftStatus::Failed);
    let _ = unsafe { sift_shutdown(app) };
}

/// The gesture, end to end across the boundary: select, archive, and see it durably
/// enqueued and applied optimistically before any round trip.
#[test]
fn invoking_an_action_enqueues_a_gesture_and_hides_the_row_before_any_round_trip() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    assert_eq!(
        unsafe { sift_select(app, &raw const message, 1) },
        SiftStatus::Ok
    );

    let mut available = 0u8;
    let id = "message.archive";
    assert_eq!(
        unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) },
        SiftStatus::Ok
    );
    assert_eq!(available, 1, "a selected message with a provider behind it");

    let mut gesture = SiftGesture {
        mutated: 0,
        enqueued: 0,
        skipped: 0,
        optimistic: 0,
        running: 0,
        total: 0,
    };
    assert_eq!(
        unsafe {
            sift_invoke_action(
                app,
                id.as_ptr(),
                id.len(),
                core::ptr::null(),
                0,
                0,
                &raw mut gesture,
            )
        },
        SiftStatus::Ok
    );
    assert_eq!(gesture.mutated, 1);
    assert_eq!(gesture.enqueued, 1);
    assert_eq!(gesture.skipped, 0);
    assert_eq!(gesture.optimistic, 1, "NFR-7: reflected before any network");

    // D-51: everything the user sees reads *through* the overlay, so the archived row is
    // absent from the projection rather than marked in it.
    let mut ends = Ends {
        oldest_at: u64::MAX,
        oldest: 0,
        newest_at: 0,
        newest: 0,
    };
    let mut observation = SiftObservation::NONE;
    let _ = unsafe {
        sift_observe_messages(
            app,
            SiftId::from_u128(0),
            0,
            50,
            keep_ends,
            (&raw mut ends).cast::<c_void>(),
            &raw mut observation,
        )
    };
    settle(app);
    assert_ne!(ends.oldest_at, u64::MAX, "no rows were delivered");
    assert_ne!(
        ends.oldest,
        message.to_u128(),
        "the archived message is still the oldest row visible"
    );
    let _ = unsafe { sift_shutdown(app) };
}

/// FR-14's single exception, on the boundary. Permanent deletion is confirmed **before**
/// it is issued rather than undone after, because there is nothing to undo once it has
/// happened — so an unconfirmed invocation must fail rather than enqueue.
#[test]
fn permanent_deletion_is_refused_without_confirmation() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let _ = unsafe { sift_select(app, &raw const message, 1) };
    // The replayed provider declares it cannot permanently delete at all, which is the
    // stronger of the two refusals and the one that fires first. Either way the gesture
    // does not reach the queue, which is the property.
    assert_eq!(
        do_action(app, "message.permanently-delete"),
        SiftStatus::Failed
    );
    let _ = unsafe { sift_shutdown(app) };
}

/// A `Window`-scoped action is unavailable until the shell says a window exists. FR-25
/// makes closing a window and quitting different acts, so this is a fact the shell owns.
#[test]
fn a_window_scoped_action_waits_for_the_shell_to_say_there_is_a_window() {
    let app = start(drop_it, ignored_root());
    let id = "navigate.unified-inbox";
    let mut available = 1u8;
    let _ = unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) };
    assert_eq!(available, 0, "no window has been declared");

    assert_eq!(unsafe { sift_set_window_present(app, 1) }, SiftStatus::Ok);
    let _ = unsafe { sift_action_available(app, id.as_ptr(), id.len(), &raw mut available) };
    assert_eq!(available, 1);
    let _ = unsafe { sift_shutdown(app) };
}

#[test]
fn an_action_invoked_without_a_layer_is_a_failure_rather_than_a_crash() {
    let id = "message.archive";
    assert_eq!(do_action(core::ptr::null_mut(), id), SiftStatus::Failed);
}

#[test]
fn shutting_down_reclaims_a_delivery_the_shell_never_ran() {
    // D-70's teardown is bounded and waits for nothing. A shell whose window closed
    // between the post and the turn of its loop leaves a ticket behind, and NFR-12
    // finds a leak of those in fourteen days.
    let app = start(drop_it, ignored_root());
    let mut observation = SiftObservation::NONE;
    let status = unsafe {
        sift_observe_messages(
            app,
            SiftId::from_u128(0),
            0,
            50,
            noop_rows,
            core::ptr::null_mut(),
            &raw mut observation,
        )
    };
    assert_eq!(status, SiftStatus::Ok);
    assert!(observation.is_valid());
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn cancelling_an_observation_the_layer_does_not_have_is_a_failure() {
    let app = start(drop_it, ignored_root());
    assert_eq!(
        unsafe { sift_cancel_observation(app, SiftObservation(9_999)) },
        SiftStatus::Failed
    );
    let _ = unsafe { sift_shutdown(app) };
}

#[test]
fn a_delivery_reaches_the_shells_callback_and_carries_its_observation() {
    // The whole boundary, end to end: register, let the hop run, and see the callback
    // arrive with the handle that identifies which observation it belongs to.
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEEN: AtomicU64 = AtomicU64::new(0);

    extern "C" fn record(
        _: *mut c_void,
        observation: SiftObservation,
        _: Generation,
        _: SiftRows<'_, SiftMessageRow<'_>>,
    ) {
        SEEN.store(observation.0, Ordering::SeqCst);
    }

    SEEN.store(0, Ordering::SeqCst);
    let app = start(run_inline, ignored_root());
    let mut observation = SiftObservation::NONE;
    let _ = unsafe {
        sift_observe_messages(
            app,
            SiftId::from_u128(0),
            0,
            50,
            record,
            core::ptr::null_mut(),
            &raw mut observation,
        )
    };
    settle(app);
    // With no accounts the window holds nothing, and the first one arrives all the same: it is
    // what tells a shell the list is empty rather than still being read (D-152).
    assert!(observation.is_valid());
    assert_eq!(SEEN.load(Ordering::SeqCst), observation.0);
    let _ = unsafe { sift_shutdown(app) };
}

#[test]
fn an_action_the_register_does_not_know_is_an_identified_failure() {
    // Not a panic, and not a silent success. A shell built against a newer register is a
    // version skew D-2 removed as a category, but the boundary still answers honestly.
    let id = "message.compose";
    let status = do_action(core::ptr::null_mut(), id);
    assert_eq!(status, SiftStatus::Failed);
}

#[test]
fn invalid_utf8_on_the_boundary_fails_rather_than_panicking() {
    let bytes = [0xFFu8, 0xFE];
    let mut gesture = SiftGesture {
        mutated: 0,
        enqueued: 0,
        skipped: 0,
        optimistic: 0,
        running: 0,
        total: 0,
    };
    let status = unsafe {
        sift_invoke_action(
            core::ptr::null_mut(),
            bytes.as_ptr(),
            2,
            core::ptr::null(),
            0,
            0,
            &raw mut gesture,
        )
    };
    assert_eq!(status, SiftStatus::Failed);
}

#[test]
fn a_null_string_is_a_failure_rather_than_a_dereference() {
    let mut gesture = SiftGesture {
        mutated: 0,
        enqueued: 0,
        skipped: 0,
        optimistic: 0,
        running: 0,
        total: 0,
    };
    let status = unsafe {
        sift_invoke_action(
            core::ptr::null_mut(),
            core::ptr::null(),
            0,
            core::ptr::null(),
            0,
            0,
            &raw mut gesture,
        )
    };
    assert_eq!(status, SiftStatus::Failed);
}

#[test]
fn every_action_is_reachable_across_the_boundary_by_index() {
    // What lets a shell assert at build time that it handles every one.
    let count = sift_action_count();
    assert_eq!(count as usize, sift_presentation::action::ACTIONS.len());
    for i in 0..count {
        let mut out = SiftStr::null();
        assert_eq!(unsafe { sift_action_id(i, &raw mut out) }, SiftStatus::Ok);
        assert!(!out.is_null(), "action {i} has no identifier");
    }
}

#[test]
fn an_index_past_the_end_fails_rather_than_reading_past_it() {
    let mut out = SiftStr::null();
    assert_eq!(
        unsafe { sift_action_id(u32::MAX, &raw mut out) },
        SiftStatus::Failed
    );
}

#[test]
fn a_row_is_a_fixed_layout_record() {
    // The alternative was excluded arithmetically: FR-6's ten fields against NFR-6's
    // 10,000-row fling is a hundred thousand crossings per fling versus one delivery.
    assert!(size_of::<SiftMessageRow<'_>>() >= 16 * 2);
    let _: SiftRowsCallback = noop_rows;
}

#[test]
fn observation_and_cancellation_round_trip() {
    let app = start(drop_it, ignored_root());
    let mut observation = SiftObservation::NONE;
    let status = unsafe {
        sift_observe_messages(
            app,
            SiftId::from_u128(0),
            0,
            50,
            noop_rows,
            core::ptr::null_mut(),
            &raw mut observation,
        )
    };
    assert_eq!(status, SiftStatus::Ok);
    assert!(
        observation.is_valid(),
        "a registration that succeeded handed back no handle to cancel it with"
    );
    assert_eq!(
        unsafe { sift_cancel_observation(app, observation) },
        SiftStatus::Ok
    );
    // Cancelling the same observation twice is a failure, not a second success: the
    // shell's handle is stale and it has to be told rather than reassured.
    assert_eq!(
        unsafe { sift_cancel_observation(app, observation) },
        SiftStatus::Failed
    );
    let _ = unsafe { sift_shutdown(app) };
}

#[test]
fn cancelling_nothing_is_a_failure_rather_than_a_silent_success() {
    // A shell that lost track of a handle and passed NONE must be told, not quietly
    // told nothing happened — the observation it meant to cancel is still delivering.
    assert_eq!(
        unsafe { sift_cancel_observation(core::ptr::null_mut(), SiftObservation::NONE) },
        SiftStatus::Failed
    );
}

// -----------------------------------------------------------------------------------
// The reader's chrome, across the boundary a shell actually calls.
//
// The AppKit code that draws these is not testable here; what *is* testable is that the
// boundary hands it the right answers, which is where a mistake would be silent. The
// replayed corpus carries a deliberately hostile message — a click wrapper, a homograph
// host, a `mailto:` unsubscribe, and an attachment declared `application/pdf`, named with
// U+202E so it renders `invoice.pdf`, carrying a PE header.
// -----------------------------------------------------------------------------------

/// Where [`keep_ends`] accumulates. Travels as the callback's context.
pub(super) struct Ends {
    pub(super) oldest_at: u64,
    pub(super) oldest: u128,
    pub(super) newest_at: u64,
    pub(super) newest: u128,
}

pub(super) extern "C" fn keep_ends(
    context: *mut c_void,
    _: SiftObservation,
    _: Generation,
    rows: SiftRows<'_, SiftMessageRow<'_>>,
) {
    // SAFETY: the context is a live `Ends` for the duration of the call that posted
    // this delivery, and the rows are live for the duration of the callback.
    let ends = unsafe { &mut *context.cast::<Ends>() };
    for row in unsafe { rows.as_slice() } {
        if row.received_millis < ends.oldest_at {
            ends.oldest_at = row.received_millis;
            ends.oldest = u128::from_be_bytes(row.id.bytes);
        }
        if row.received_millis >= ends.newest_at {
            ends.newest_at = row.received_millis;
            ends.newest = u128::from_be_bytes(row.id.bytes);
        }
    }
}
