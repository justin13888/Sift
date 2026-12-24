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

/// A request waits in the layer's queue with the login inside it, and what a log or a crash
/// report could print of it is its name.
#[test]
fn a_waiting_login_is_not_shown() {
    let request = crate::layer::AccountRequest::SetImageProxyLogin {
        user: "someone".to_owned(),
        password: "secret".to_owned(),
    };
    assert_eq!(format!("{request:?}"), "SetImageProxyLogin");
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

    let layer = unsafe { layer(app) }.expect("a live layer");
    let mut documents = layer.documents.lock().expect("documents");
    let held = documents.get_mut(&token).expect("open");
    // As it would be had the reader allowed it, which `sift-app`'s consent tests do.
    let image = held.document.withheld[0].clone();
    held.document.allowed.push((0, image));
    let position = held.document.allowed[0].0;
    let address = held.document.allowed[0].1.displayed.clone();
    let first = crate::entry::image_proxy::undelivered(held, vec![(position, "the proxy is down")]);
    assert_eq!(first.len(), 1);
    assert_eq!(text(first[0].rule), "the proxy is down");
    assert_eq!(text(first[0].displayed), address);
    let at = first.as_ptr();

    // Asked again with nothing new, the same rows; with something new, the first still stand.
    let again = crate::entry::image_proxy::undelivered(held, vec![(position, "the proxy is down")]);
    assert_eq!(again.as_ptr(), at);
    let later = crate::entry::image_proxy::undelivered(held, vec![(position, "it said no")]);
    assert_eq!(text(later[0].rule), "it said no");
    // SAFETY: the document holding them is open, and `at` is what it was asked to keep.
    assert_eq!(text(unsafe { &*at }.rule), "the proxy is down");
    drop(documents);
    let _ = unsafe { sift_shutdown(app) };
}
