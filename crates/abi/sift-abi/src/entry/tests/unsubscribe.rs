//! FR-42 and D-138 on the boundary: what crosses about the unsubscribe destination, and how a
//! document already open gains the one its message's header declares.

use super::*;

/// What [`sift_document_unsubscribe`] says of an open document.
#[derive(Debug, PartialEq, Eq)]
struct Offered {
    target: String,
    host: String,
    mail: u8,
    unencrypted: u8,
    unattested: u8,
}

fn offered(app: *mut SiftApp, token: &str) -> Option<Offered> {
    let mut out = core::mem::MaybeUninit::<SiftUnsubscribe>::uninit();
    let status =
        unsafe { sift_document_unsubscribe(app, token.as_ptr(), token.len(), out.as_mut_ptr()) };
    // SAFETY: `Ok` is the entry point's promise that it wrote the record.
    let out = (status == SiftStatus::Ok).then(|| unsafe { out.assume_init() })?;
    let printed = format!("{out:?}");
    assert!(!printed.contains("list.test"), "{printed}");
    Some(Offered {
        target: text(out.link.target),
        host: text(out.host),
        mail: out.link.needs_a_mail_handler,
        unencrypted: out.unencrypted,
        unattested: out.unattested,
    })
}

/// FR-42. Shown, reported as needing a mail handler, and never sent — nothing on this
/// boundary can be made to issue the request.
#[test]
fn the_unsubscribe_destination_crosses_and_says_it_needs_a_mail_handler() {
    let app = start(run_inline, ignored_root());
    let document = open(app, hostile_message(app));
    assert_eq!(document.has_unsubscribe, 1);
    // A readable message says so, rather than leaving the field as the caller set it.
    assert_eq!(
        (document.sealed, document.scheme),
        (SIFT_SEALED_NONE, SIFT_SCHEME_UNKNOWN)
    );
    let offered = offered(app, &text(document.token)).expect("offered");
    assert!(offered.target.starts_with("mailto:"));
    assert_eq!(
        (offered.host.as_str(), offered.mail),
        ("list.test", 1),
        "{offered:?}"
    );
    assert_eq!((offered.unencrypted, offered.unattested), (0, 1));
    let _ = unsafe { sift_shutdown(app) };
}

/// A header read behind an open document replaces what that document offers, without opening it
/// again, and the answer to the reader's own request is what says to read it again.
#[test]
fn a_header_read_later_replaces_the_destination_of_the_document_on_screen() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let token = text(open(app, message).token);
    assert_eq!(offered(app, &token).expect("guessed").mail, 1);
    unsafe { layer(app) }
        .expect("a live layer")
        .session
        .lock()
        .expect("session")
        .app_mut()
        .account("mail")
        .expect("open")
        .store
        .store
        .execute(
            "INSERT OR REPLACE INTO unsubscribe_destination (message_id, destination)
             VALUES (?1, 'http://list.test/leave/9f2c41')",
            [message.bytes.to_vec()],
        )
        .expect("stored");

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
    assert_eq!(heard.answer(app, ticket).reconsidered, Some((0, 0, 1)));
    assert_eq!(
        offered(app, &token),
        Some(Offered {
            target: "http://list.test/leave/9f2c41".to_owned(),
            host: "list.test".to_owned(),
            mail: 0,
            unencrypted: 1,
            unattested: 1,
        })
    );
    let _ = unsafe { sift_shutdown(app) };
}
