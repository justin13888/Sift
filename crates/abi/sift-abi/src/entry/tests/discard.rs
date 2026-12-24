//! #154's discard-and-refill across the boundary.

use super::*;

/// #154's discard-and-refill is asked for, not made on the loop, and answered once. This layer
/// has no container — opening one would reach the login keychain — so the answer is a refusal
/// that names no account and leaves the ones there are; what a container keeps is proved in
/// `sift-app`'s own tests.
#[test]
fn a_discard_and_refill_is_answered_once_and_names_no_account() {
    let app = start(run_inline, ignored_root());
    let name = "mail";
    let mut id = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut id) },
        SiftStatus::Ok
    );
    let answers: &'static AccountAnswers = Box::leak(Box::default());
    let mut ticket = 0;
    assert_eq!(
        unsafe {
            sift_request_discard_and_refill(app, heard_answer, answers.context(), &raw mut ticket)
        },
        SiftStatus::Ok
    );
    let answered = answers.wait(ticket);
    assert_eq!(answered.status, SiftStatus::Failed);
    assert_eq!(answered.account, 0);
    settle(app);
    assert!(answers.take(ticket).is_none(), "answered twice");
    assert_eq!(unsafe { sift_account_count(app) }, 1);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}
