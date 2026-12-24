//! D-135 across the boundary: the login's one way in, and the disclosure's way out.

use super::documents::text;
use super::*;

/// The login is asked for, not written on the loop, and answered once. This layer has no
/// container — opening one would reach the login keychain — so the answer is a refusal; where
/// a login goes, and where it never does, is proved in `sift-app`'s own tests.
#[test]
fn a_proxy_login_is_answered_once_and_names_no_account() {
    let app = start(run_inline, ignored_root());
    let answers: &'static AccountAnswers = Box::leak(Box::default());
    let (user, password) = ("someone", "secret");
    let mut ticket = 0;
    assert_eq!(
        unsafe {
            sift_request_image_proxy_login(
                app,
                user.as_ptr(),
                user.len(),
                password.as_ptr(),
                password.len(),
                heard_answer,
                answers.context(),
                &raw mut ticket,
            )
        },
        SiftStatus::Ok
    );
    let answered = answers.wait(ticket);
    assert_eq!(answered.status, SiftStatus::Failed);
    assert_eq!(answered.account, 0);
    settle(app);
    assert!(answers.take(ticket).is_none(), "answered twice");
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn an_image_the_proxy_did_not_deliver_is_named_with_the_reason() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let document = open(app, message);
    assert!(document.fetching_positions > 0, "the fixture has no image");
    let token = text(document.token);

    // Nothing has failed, which is an answer rather than a failure.
    let mut rows = SiftRows::empty();
    let ask = |token: &str, rows: &mut SiftRows<'static, SiftWithheld<'static>>| unsafe {
        sift_document_undelivered(app, token.as_ptr(), token.len(), rows)
    };
    assert_eq!(ask(&token, &mut rows), SiftStatus::Ok);
    assert_eq!(rows.len(), 0);
    assert_eq!(ask("deadbeef", &mut rows), SiftStatus::Failed);

    // As the layer names one had the reader allowed it, which `sift-app`'s consent tests do.
    let handle = unsafe { super::handle(app) }.expect("a live handle");
    let open = handle.layer.document(&token).expect("open");
    let missing = |why: &str| {
        vec![sift_layer::model::Withheld {
            rule: why.to_owned(),
            ..open.document.withheld[0].clone()
        }]
    };
    let address = open.document.withheld[0].displayed.clone();
    // SAFETY: `held` outlives every row read from it below.
    let mut held = unsafe { crate::layer::LentDocument::of(std::sync::Arc::clone(&open)) };
    let first = held.undelivered(missing("the proxy is down"));
    assert_eq!(first.len(), 1);
    assert_eq!(text(first[0].rule), "the proxy is down");
    assert_eq!(text(first[0].displayed), address);
    let at = first.as_ptr();

    // Asked again with nothing new, the same rows; with something new, the first still stand.
    let again = held.undelivered(missing("the proxy is down"));
    assert_eq!(again.as_ptr(), at);
    let later = held.undelivered(missing("it said no"));
    assert_eq!(text(later[0].rule), "it said no");
    // SAFETY: `held` is still here, and `at` is what it was asked to keep.
    assert_eq!(text(unsafe { &*at }.rule), "the proxy is down");
    drop(held);
    let _ = unsafe { sift_shutdown(app) };
}
