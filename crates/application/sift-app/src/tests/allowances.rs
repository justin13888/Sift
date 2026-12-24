//! FR-8's sender allowances, across a restart and between accounts.

use super::*;

/// #219: FR-8's *always allow* is a durable choice. It was held only in the broker's
/// memory, so a relaunch blocked the same sender's images again. Allow a sender, drop the
/// application, reopen the container, and ask the broker about that sender's next document.
#[test]
fn a_senders_allowance_survives_a_restart_and_goes_with_its_account() {
    use sift_broker::broker::{Answer, Reason};
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-sender-allowance-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());
    let store = || {
        Credentials(std::sync::Arc::new(RefusesPasswords {
            keys: keys.clone(),
            refusing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }))
    };
    let address = |token: &str| {
        format!(
            "{}://{token}/0",
            sift_foundation::identifiers::INTERNAL_SCHEME
        )
    };
    // The sender's next document, asked about its first image.
    let ask = |app: &mut App, id: LocalId| {
        let document = app.open_document(id, false, false).expect("opened");
        app.resolve_resource(&address(&document.token), None)
    };

    let mut app = App::new();
    app.credentials = store();
    app.open_container(root).expect("container");
    app.set_window_present(true);
    app.build_filter_engine();
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 5).expect("sync");
    let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
    let id = listed
        .iter()
        .map(|(m, _)| *m)
        .find(|m| {
            app.open_document(*m, false, false)
                .is_ok_and(|d| d.fetching_positions > 0)
        })
        .expect("the corpus has a message with remote content");
    app.account("mail")
        .expect("open")
        .store
        .store
        .execute(
            "INSERT OR REPLACE INTO authentication_result
                     (message_id, signing_domain, sender_policy_pass, alignment_pass)
                 VALUES (?1, 'Signer.TEST', 0, 0)",
            rusqlite::params![id.to_bytes().to_vec()],
        )
        .expect("recorded");
    assert_eq!(
        ask(&mut app, id),
        Answer::Blocked(Reason::NotAllowedBySender),
        "remote content is blocked by default"
    );

    let document = app.open_document(id, false, false).expect("opened");
    app.allow_sender_durably(id, &document.token)
        .expect("allowed");
    assert_ne!(
        ask(&mut app, id),
        Answer::Blocked(Reason::NotAllowedBySender)
    );
    drop(app);

    let mut app = App::new();
    app.credentials = store();
    app.open_container(root).expect("reopened");
    app.set_window_present(true);
    app.build_filter_engine();
    assert_eq!(
        app.resources.allowances(),
        [("mail".to_owned(), "signer.test".to_owned())]
    );
    // The corpus needs no network, so the body is fetched again as a restart would.
    app.reconnect("mail").expect("reconnected");
    assert_ne!(
        ask(&mut app, id),
        Answer::Blocked(Reason::NotAllowedBySender),
        "the sender's allowance was forgotten across the restart"
    );

    // FR-4: the allowance is the account's, and goes when the account does.
    app.forget_account("mail").expect("forgotten");
    assert!(
        app.resources.allowances().is_empty(),
        "an erased account's allowance kept applying"
    );
}

/// A sender with nothing attested cannot be allowed, and nothing is written for it.
#[test]
fn an_unattested_sender_is_neither_allowed_nor_recorded() {
    let mut app = App::new();
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 1).expect("sync");
    let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
    let id = listed.first().expect("a message").0;
    let document = app.open_document(id, false, false).expect("opened");
    assert!(app.allow_sender_durably(id, &document.token).is_err());
    assert!(app.resources.allowances().is_empty());
    let rows: i64 = app
        .account("mail")
        .expect("open")
        .store
        .store
        .query_row("SELECT count(*) FROM sender_allowlist", [], |r| r.get(0))
        .expect("counted");
    assert_eq!(rows, 0);
}

/// A message from an attested sender with remote content, in the account `name`.
fn an_attested_message_with_remote_content(app: &mut App, name: &str) -> LocalId {
    app.add_replayed_account(name).expect("added");
    app.sync(name, 5).expect("sync");
    let listed = crate::list_messages(app.account(name).expect("open")).expect("list");
    let id = listed
        .iter()
        .map(|(m, _)| *m)
        .find(|m| {
            app.open_document(*m, false, false)
                .is_ok_and(|d| d.fetching_positions > 0)
        })
        .expect("the corpus has a message with remote content");
    app.account(name)
        .expect("open")
        .store
        .store
        .execute(
            "INSERT OR REPLACE INTO authentication_result
                     (message_id, signing_domain, sender_policy_pass, alignment_pass)
                 VALUES (?1, 'signer.test', 0, 0)",
            rusqlite::params![id.to_bytes().to_vec()],
        )
        .expect("recorded");
    id
}

/// What the broker answers for the first image of a fresh document of `id`.
fn first_image(app: &mut App, id: LocalId) -> sift_broker::broker::Answer {
    let document = app.open_document(id, false, false).expect("opened");
    app.resolve_resource(
        &format!(
            "{}://{}/0",
            sift_foundation::identifiers::INTERNAL_SCHEME,
            document.token
        ),
        None,
    )
}

/// Written before it is granted: a store that refuses the row grants nothing, so the
/// allowance cannot hold for this run and silently end at the next (#219).
#[test]
fn a_refused_write_grants_no_allowance() {
    use sift_broker::broker::{Answer, Reason};
    let mut app = App::new();
    app.set_window_present(true);
    app.build_filter_engine();
    let id = an_attested_message_with_remote_content(&mut app, "mail");
    app.account("mail")
        .expect("open")
        .store
        .store
        .execute_batch("DROP TABLE sender_allowlist")
        .expect("dropped");
    let document = app.open_document(id, false, false).expect("opened");
    assert!(app.allow_sender_durably(id, &document.token).is_err());
    assert!(app.resources.allowances().is_empty());
    assert_eq!(
        first_image(&mut app, id),
        Answer::Blocked(Reason::NotAllowedBySender),
        "a refused write still granted the allowance"
    );
}

/// The allowlist is account policy: allowing a sender while reading one account does not
/// load that sender's images in another.
#[test]
fn a_senders_allowance_applies_only_in_its_own_account() {
    use sift_broker::broker::{Answer, Reason};
    let mut app = App::new();
    app.set_window_present(true);
    app.build_filter_engine();
    let first = an_attested_message_with_remote_content(&mut app, "first");
    let second = an_attested_message_with_remote_content(&mut app, "second");
    let document = app.open_document(first, false, false).expect("opened");
    app.allow_sender_durably(first, &document.token)
        .expect("allowed");
    assert_ne!(
        first_image(&mut app, first),
        Answer::Blocked(Reason::NotAllowedBySender)
    );
    assert_eq!(
        first_image(&mut app, second),
        Answer::Blocked(Reason::NotAllowedBySender),
        "an allowance granted in one account applied in another"
    );
}

/// An allowlist that cannot be read refuses the container, like an unreadable override
/// table: read as empty, it would put every allowed sender back to blocked unannounced.
#[test]
fn an_unreadable_allowlist_refuses_the_container() {
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "sift-app-unreadable-allowlist-{}",
        std::process::id()
    )));
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let keys = std::sync::Arc::new(Keys::default());
    let store = || {
        Credentials(std::sync::Arc::new(RefusesPasswords {
            keys: keys.clone(),
            refusing: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }))
    };
    let mut app = App::new();
    app.credentials = store();
    app.open_container(root).expect("container");
    app.add_replayed_account("mail").expect("added");
    app.account("mail")
        .expect("open")
        .store
        .store
        .execute_batch("DROP TABLE sender_allowlist")
        .expect("dropped");
    drop(app);

    let mut app = App::new();
    app.credentials = store();
    let refused = app
        .open_container(root)
        .expect_err("opened over an unreadable allowlist");
    assert!(
        refused.to_string().contains("sender_allowlist"),
        "{refused}"
    );
    assert_eq!(refused.reason, container::OpenRefusal::AccountStore);
}
