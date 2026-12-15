//! #176 — a change stream's hold, run on a thread of its own and handed back.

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
