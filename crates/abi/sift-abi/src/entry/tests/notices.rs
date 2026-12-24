//! D-38's reconciliation notice across the boundary — the ninth host callback (#316).

use super::*;

/// What `reconciliation_notice` named, in order: the account, the intent, and the count.
type Heard = std::sync::Mutex<Vec<(u128, String, u32)>>;

extern "C" fn heard_notice(context: *mut c_void, account: SiftId, intent: SiftStr<'_>, count: u32) {
    // SAFETY: the context is the test's own leaked `Heard`, and `intent` is live for this call.
    let heard = unsafe { &*context.cast::<Heard>() };
    let intent = unsafe { intent.as_str() }.unwrap_or_default().to_owned();
    heard
        .lock()
        .expect("heard")
        .push((account.to_u128(), intent, count));
}

fn start_hearing(heard: &'static Heard) -> *mut SiftApp {
    ephemeral();
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let host = SiftHostCallbacks {
        context: core::ptr::from_ref(heard).cast_mut().cast(),
        reconciliation_notice: heard_notice,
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

/// The runtime panel's flush of an archive the provider refused reaches the shell as one notice
/// naming the account, the intent and the count, on the hop that answers the flush.
#[test]
fn a_refusal_the_panels_flush_met_reaches_the_shell_as_a_notice() {
    let heard: &'static Heard = Box::leak(Box::default());
    let app = start_hearing(heard);
    let name = "mail";
    let layer = unsafe { layer(app) }.expect("a live layer");
    synced_ends(app);
    let account = {
        let mut session = layer.session.lock().expect("session");
        session.app_mut().account(name).expect("open").id
    };
    Gated::refuse_writes(layer, name);
    assert_eq!(
        unsafe { sift_set_writes_enabled(app, name.as_ptr(), name.len(), 1) },
        SiftStatus::Ok
    );
    let selected: Vec<SiftId> = {
        let mut session = layer.session.lock().expect("session");
        let open = session.app_mut().account(name).expect("open");
        sift_app::list_messages(open)
            .expect("list")
            .iter()
            .take(2)
            .map(|(message, _)| SiftId::from_u128(message.as_u128()))
            .collect()
    };
    assert_eq!(
        unsafe { sift_select(app, selected.as_ptr(), selected.len()) },
        SiftStatus::Ok
    );
    assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);
    assert!(heard.lock().expect("heard").is_empty());

    let flushes: &'static Flushes = Box::leak(Box::default());
    let ticket = ask_flush(app, name, flushes);
    settle(app);
    let answered = flushes.take(ticket).expect("the flush was answered");
    assert_eq!(answered.flush.expect("counts").refused, 2);
    assert_eq!(
        *heard.lock().expect("heard"),
        vec![(account.as_u128(), "archive".to_owned(), 2)]
    );

    // #334: both rows the refusal put back cross the boundary marked, and the one the reader
    // rendered loses its mark while the other keeps it.
    let marked = || -> Vec<u128> {
        let mut session = layer.session.lock().expect("session");
        let open = session.app_mut().account(name).expect("open");
        sift_app::rows::message_rows(open, 100)
            .expect("rows")
            .iter()
            .map(super::super::worker::row_of)
            .filter(|row| row.corrected != 0)
            .map(|row| row.id.to_u128())
            .collect()
    };
    let mut expected: Vec<u128> = selected.iter().map(|id| id.to_u128()).collect();
    let mut found = marked();
    expected.sort_unstable();
    found.sort_unstable();
    assert_eq!(found, expected);

    // The list a shell observes is redrawn when the mark goes, on the hop the render signal
    // posts rather than at the next sync: the delivery that follows carries the row unmarked.
    let deliveries: &'static Marks = Box::leak(Box::default());
    let mut observation = SiftObservation::NONE;
    assert_eq!(
        unsafe {
            sift_observe_messages(
                app,
                SiftId::from_u128(0),
                0,
                100,
                keep_marks,
                core::ptr::from_ref(deliveries).cast_mut().cast(),
                &raw mut observation,
            )
        },
        SiftStatus::Ok
    );
    let delivered = || {
        deliveries
            .lock()
            .expect("deliveries")
            .last()
            .cloned()
            .expect("a delivery")
    };
    let mut first = delivered();
    first.sort_unstable();
    assert_eq!(first, expected, "the observed window carries both marks");
    let before = deliveries.lock().expect("deliveries").len();

    assert_eq!(
        unsafe { sift_reader_attention(app, selected[0], SIFT_ATTENTION_RENDERED) },
        SiftStatus::Ok
    );
    assert_eq!(marked(), vec![selected[1].to_u128()]);
    assert!(
        deliveries.lock().expect("deliveries").len() > before,
        "the mark went and the shell was not told"
    );
    assert_eq!(delivered(), vec![selected[1].to_u128()]);
    let _ = unsafe { sift_cancel_observation(app, observation) };
    let _ = unsafe { sift_shutdown(app) };
}

/// Each delivery's marked rows, in order of delivery.
type Marks = std::sync::Mutex<Vec<Vec<u128>>>;

extern "C" fn keep_marks(
    context: *mut c_void,
    _: SiftObservation,
    _: Generation,
    rows: SiftRows<'_, SiftMessageRow<'_>>,
) {
    // SAFETY: the context is the test's own leaked `Marks`, and the rows are live for the
    // duration of the callback.
    let marks = unsafe { &*context.cast::<Marks>() };
    let marked = unsafe { rows.as_slice() }
        .iter()
        .filter(|row| row.corrected != 0)
        .map(|row| row.id.to_u128())
        .collect();
    marks.lock().expect("marks").push(marked);
}

/// Two flushes before one hop are one notice per account and intent, their counts added — so
/// what the layer holds is bounded however long the shell's loop is away — and a hop with
/// nothing held calls nothing.
#[test]
fn notices_held_across_flushes_are_merged_and_announced_once() {
    use sift_foundation::identity::AccountId;
    use sift_foundation::state::State;

    let heard: &'static Heard = Box::leak(Box::default());
    let app = start_hearing(heard);
    let layer = unsafe { layer(app) }.expect("a live layer");
    let account = AccountId::from_u128(7);
    super::super::worker::hold_notices(
        layer,
        vec![
            State::reconciliation_notice(account, "archive", 1),
            State::reconciliation_notice(account, "flag", 1),
        ],
    );
    super::super::worker::hold_notices(
        layer,
        vec![State::reconciliation_notice(account, "archive", 2)],
    );
    super::super::worker::deliver(layer);
    super::super::worker::deliver(layer);
    assert_eq!(
        *heard.lock().expect("heard"),
        vec![(7, "archive".to_owned(), 3), (7, "flag".to_owned(), 1),]
    );
    let _ = unsafe { sift_shutdown(app) };
}
